//! Media discovery, naming and inspection.

pub mod container;
pub mod mkv;
pub mod name;
pub mod scan;

use crate::subtitle::Timeline;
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

/// Timing evidence known to belong to the video.
#[derive(Debug, Clone)]
pub struct Reference {
    pub timeline: Timeline,
    pub source: ReferenceSource,
}

/// Pick the embedded track that best represents the dialogue timing.
pub fn embedded_reference(tracks: &[mkv::SubtitleTrack]) -> Option<Reference> {
    tracks
        .iter()
        .filter(|t| t.timeline.len() >= crate::sync::MIN_CUES)
        .max_by_key(|t| (!t.is_signs_only(), t.codec.is_text(), t.timeline.len()))
        .map(|t| Reference {
            timeline: t.timeline.clone(),
            source: ReferenceSource::Embedded {
                track: t.number,
                language: t.language.clone(),
                codec: t.codec_id.clone(),
            },
        })
}
