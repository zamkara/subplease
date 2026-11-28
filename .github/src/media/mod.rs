//! Media discovery, naming and inspection.

pub mod container;
pub mod mkv;
pub mod name;
pub mod scan;

use crate::subtitle::Timeline;
use crate::sync::{self, Alignment, Verdict};
use std::fmt;
use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;

/// What the container inspection found.
#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub duration_ms: Option<i64>,
    pub tracks: Vec<mkv::SubtitleTrack>,
    /// Set when the file could not be fully inspected.
    pub problem: Option<ProbeProblem>,
}

/// Why a video could not be fully inspected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeProblem {
    /// Truncated or structurally invalid container.
    Damaged,
    /// Operating-system error text (external data, shown as is).
    Io(String),
}

/// Inspect a video without external programs.
pub fn probe(path: &Path) -> io::Result<Probe> {
    let mut reader = BufReader::with_capacity(64 * 1024, File::open(path)?);
    if mkv::is_matroska(&mut reader)? {
        return Ok(match mkv::read(reader) {
            Ok(info) => Probe {
                duration_ms: info.duration_ms,
                tracks: info.subtitle_tracks,
                problem: None,
            },
            Err(mkv::MkvError::Io(e)) => return Err(e),
            Err(_) => Probe {
                problem: Some(ProbeProblem::Damaged),
                ..Probe::default()
            },
        });
    }
    if container::is_mp4(&mut reader)? {
        return Ok(Probe {
            duration_ms: container::mp4_duration(&mut reader)?,
            ..Probe::default()
        });
    }
    if container::is_avi(&mut reader)? {
        return Ok(Probe {
            duration_ms: container::avi_duration(&mut reader)?,
            ..Probe::default()
        });
    }
    Ok(Probe::default())
}

/// Where reference timing came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferenceSource {
    Embedded {
        track: u64,
        language: Option<String>,
        codec: String,
    },
    /// A subtitle file beside the video in another language.
    Sidecar { file_name: String },
}

impl fmt::Display for ReferenceSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Embedded {
                track,
                language,
                codec,
            } => {
                write!(
                    f,
                    "#{track} {} {codec}",
                    language.as_deref().unwrap_or("und")
                )
            }
            Self::Sidecar { file_name } => f.write_str(file_name),
        }
    }
}

/// One timeline known to belong to the video.
#[derive(Debug, Clone)]
pub struct ReferenceTrack {
    pub source: ReferenceSource,
    pub timeline: Timeline,
}

/// Timing evidence known to belong to the video: one or more timelines.
///
/// Releases often carry many subtitle tracks muxed against the same video
/// (English, French, Arabic, closed captions, …). They share the video's
/// timing but differ in how lines are split, and closed captions add sound
/// descriptions. Measured on real episodes, the single "best-looking" track
/// matched correct Indonesian subtitles at only 0.50–0.67, while the
/// best-matching dialogue track reached 0.88–0.99; wrong episodes stayed at
/// or below 0.32 either way. A candidate is therefore aligned against every
/// track and judged by the best one.
#[derive(Debug, Clone)]
pub struct Reference {
    tracks: Vec<ReferenceTrack>,
}

/// Most tracks used per video: bounds alignment cost on files with many.
const MAX_REFERENCE_TRACKS: usize = 8;
/// A match this strong needs no further tracks.
const GOOD_ENOUGH: f64 = 0.85;

impl Reference {
    /// A reference made of one timeline (for example a sidecar file).
    pub fn single(source: ReferenceSource, timeline: Timeline) -> Self {
        Self {
            tracks: vec![ReferenceTrack { source, timeline }],
        }
    }

    pub fn tracks(&self) -> &[ReferenceTrack] {
        &self.tracks
    }

    /// The first (preferred) track, used to describe the reference.
    pub fn primary(&self) -> Option<&ReferenceSource> {
        self.tracks.first().map(|t| &t.source)
    }

    /// Whether the timing comes from the video file itself.
    pub fn is_embedded(&self) -> bool {
        self.tracks
            .iter()
            .all(|t| matches!(t.source, ReferenceSource::Embedded { .. }))
    }

    /// Align `candidate` against every track and keep the best result: a
    /// clean match first, then higher quality. Returns the track used.
    pub fn align(&self, candidate: &Timeline) -> Option<(Alignment, &ReferenceSource)> {
        let mut best: Option<(Alignment, &ReferenceSource)> = None;
        for track in &self.tracks {
            let Some(a) = sync::align(&track.timeline, candidate) else {
                continue;
            };
            let key = |a: &Alignment| (a.verdict() == Verdict::Match, (a.quality * 1000.0) as i64);
            if best.as_ref().is_none_or(|(b, _)| key(&a) > key(b)) {
                let done = a.verdict() == Verdict::Match && a.quality >= GOOD_ENOUGH;
                best = Some((a, &track.source));
                if done {
                    break;
                }
            }
        }
        best
    }
}

impl fmt::Display for Reference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.tracks.as_slice() {
            [] => Ok(()),
            [one] => write!(f, "{}", one.source),
            [first, rest @ ..] => write!(f, "{} (+{} tracks)", first.source, rest.len()),
        }
    }
}

/// Closed captions and SDH tracks carry sound descriptions; prefer plain
/// dialogue tracks when choosing which to try first.
fn is_captions(t: &mkv::SubtitleTrack) -> bool {
    t.name.as_deref().is_some_and(|n| {
        let n = n.to_ascii_lowercase();
        n.contains("[cc]")
            || n.contains("(cc)")
            || n.contains("sdh")
            || n.contains("hearing")
            || n.split_whitespace().any(|w| w == "cc")
    })
}

/// All embedded tracks that can serve as timing references, best first:
/// dialogue before closed captions, text before images, more cues first.
pub fn embedded_reference(tracks: &[mkv::SubtitleTrack]) -> Option<Reference> {
    let mut usable: Vec<&mkv::SubtitleTrack> = tracks
        .iter()
        .filter(|t| t.timeline.len() >= sync::MIN_CUES && !t.is_signs_only())
        .collect();
    if usable.is_empty() {
        // Only signs-like tracks: still better than nothing.
        usable = tracks
            .iter()
            .filter(|t| t.timeline.len() >= sync::MIN_CUES)
            .collect();
    }
    usable.sort_by_key(|t| {
        (
            is_captions(t),
            !t.codec.is_text(),
            std::cmp::Reverse(t.timeline.len()),
            t.number,
        )
    });
    usable.truncate(MAX_REFERENCE_TRACKS);
    let tracks: Vec<ReferenceTrack> = usable
        .into_iter()
        .map(|t| ReferenceTrack {
            source: ReferenceSource::Embedded {
                track: t.number,
                language: t.language.clone(),
                codec: t.codec_id.clone(),
            },
            timeline: t.timeline.clone(),
        })
        .collect();
    (!tracks.is_empty()).then_some(Reference { tracks })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subtitle::Cue;
    use crate::sync::testing::{episode, translate};

    const LEN: i64 = 23 * 60_000;

    fn track(number: u64, name: &str, cues: Vec<Cue>) -> mkv::SubtitleTrack {
        mkv::SubtitleTrack {
            number,
            codec: mkv::SubtitleCodec::Text,
            codec_id: "S_TEXT/UTF8".into(),
            language: Some("en".into()),
            name: Some(name.into()),
            forced: false,
            timeline: Timeline::new(cues),
        }
    }

    /// Closed captions interleave sound descriptions with dialogue.
    fn with_captions(dialogue: &[Cue], seed: u64) -> Vec<Cue> {
        let mut out = dialogue.to_vec();
        let mut rng = crate::sync::testing::Rng(seed);
        for c in dialogue.iter().step_by(2) {
            let start = c.start - rng.range(1_500, 3_000);
            out.push(Cue {
                start,
                end: start + 900,
            });
        }
        out
    }

    #[test]
    fn captions_are_tried_last_and_best_track_wins() {
        let base = episode(77, LEN);
        let cc = track(5, "English [CC]", with_captions(&base, 1));
        let fr = track(7, "French", translate(&base, 2));
        let reference = embedded_reference(&[cc, fr]).unwrap();
        assert!(matches!(
            reference.primary(),
            Some(ReferenceSource::Embedded { track: 7, .. })
        ));
        let candidate = Timeline::new(translate(&base, 3));
        let (a, source) = reference.align(&candidate).unwrap();
        assert!(
            matches!(source, ReferenceSource::Embedded { track: 7, .. }),
            "{source}"
        );
        assert_eq!(a.verdict(), Verdict::Match);
        let captions_only = Reference::single(
            ReferenceSource::Sidecar {
                file_name: "cc".into(),
            },
            Timeline::new(with_captions(&base, 1)),
        );
        let (cc_only, _) = captions_only.align(&candidate).unwrap();
        assert!(
            a.quality > cc_only.quality,
            "{} vs {}",
            a.quality,
            cc_only.quality
        );
    }

    #[test]
    fn many_tracks_do_not_rescue_a_wrong_episode() {
        let base = episode(91, LEN);
        let tracks: Vec<_> = (0..8)
            .map(|i| track(i + 2, "Lang", translate(&base, 10 + i)))
            .collect();
        let reference = embedded_reference(&tracks).unwrap();
        assert_eq!(reference.tracks().len(), 8);
        let wrong = Timeline::new(translate(&episode(92, LEN), 5));
        let (a, _) = reference.align(&wrong).unwrap();
        assert_eq!(a.verdict(), Verdict::Mismatch, "{a:?}");
    }

    #[test]
    fn signs_only_tracks_are_used_only_as_a_last_resort() {
        let base = episode(5, LEN);
        let mut signs = track(3, "Signs & Songs", base.clone());
        signs.forced = true;
        let dialogue = track(4, "English", base.clone());
        let r = embedded_reference(&[signs.clone(), dialogue]).unwrap();
        assert_eq!(r.tracks().len(), 1);
        assert!(matches!(
            r.primary(),
            Some(ReferenceSource::Embedded { track: 4, .. })
        ));
        assert!(embedded_reference(&[signs]).is_some());
    }
}
