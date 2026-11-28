//! Pure matching decisions: which SubSource title, which listings to
//! download, and whether a candidate subtitle belongs to a video.
//!
//! Evidence levels, strongest first:
//! * **Reference**: the candidate aligns with timing that is known to belong
//!   to the video (an embedded subtitle track). This also yields the sync
//!   correction.
//! * **Consensus**: without a reference, independent candidates labelled for
//!   the same episode agree with each other, and the chosen one does not
//!   also match a different episode. This establishes content, not sync.
//! * **Unverified**: a correctly labelled candidate with nothing to confirm
//!   it. Installed only on explicit request (`--accept-unverified`).

use crate::api::models::{SubtitleInfo, TitleKind, TitleResult};
use crate::media::Reference;
use crate::media::name::{self, EpisodeId, Kind, ReleaseTags};
use crate::subtitle::{Subtitle, Timeline};
use crate::sync::{self, Alignment, Transform, Verdict, thresholds};

/// Lowercase alphanumeric words, `&` as "and", leading "the" dropped.
pub fn normalize_title(s: &str) -> String {
    let lowered = s.to_lowercase().replace('&', " and ");
    let words: Vec<String> = lowered
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect();
    let start = usize::from(words.first().is_some_and(|w| w == "the") && words.len() > 1);
    words.get(start..).unwrap_or(&[]).join(" ")
}

/// Strip season labels and years that sites append to series titles.
fn strip_decorations(normalized: &str) -> String {
    let words: Vec<&str> = normalized.split(' ').collect();
    let mut out: Vec<&str> = Vec::new();
    let mut i = 0;
    while let Some(&w) = words.get(i) {
        let next_is_number = words.get(i + 1).is_some_and(|n| n.parse::<u32>().is_ok());
        let ordinal = [
            "first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth",
            "tenth",
        ];
        if w == "season" && next_is_number {
            i += 2;
            continue;
        }
        if ordinal.contains(&w) && words.get(i + 1) == Some(&"season") {
            i += 2;
            continue;
        }
        let is_year = w.len() == 4 && w.parse::<u16>().is_ok_and(|y| (1900..=2099).contains(&y));
        if is_year && i > 0 && i + 1 == words.len() {
            i += 1;
            continue;
        }
        out.push(w);
        i += 1;
    }
    out.join(" ")
}

fn title_matches(result: &TitleResult, wanted: &[String]) -> bool {
    let wanted: Vec<String> = wanted
        .iter()
        .map(|t| strip_decorations(&normalize_title(t)))
        .filter(|t| !t.is_empty())
        .collect();
    std::iter::once(&result.title)
        .chain(&result.alternative_titles)
        .map(|t| strip_decorations(&normalize_title(t)))
        .any(|t| wanted.contains(&t))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TitleChoice {
    Found(TitleResult),
    NoTitle,
    NoSeason { available: Vec<u32> },
    Ambiguous(usize),
}

/// Choose the SubSource entry for a series season or a movie.
pub fn select_title(
    results: &[TitleResult],
    titles: &[String],
    year: Option<u16>,
    season: Option<u32>,
    movie: bool,
) -> TitleChoice {
    let named: Vec<&TitleResult> = results
        .iter()
        .filter(|r| title_matches(r, titles))
        .collect();
    if named.is_empty() {
        return TitleChoice::NoTitle;
    }
    if movie {
        let movies: Vec<&TitleResult> = named
            .iter()
            .copied()
            .filter(|r| r.kind != TitleKind::Series)
            .collect();
        let by_year: Vec<&TitleResult> = match year {
            Some(y) => movies
                .iter()
                .copied()
                .filter(|r| r.year.is_none_or(|ry| ry.abs_diff(y) <= 1))
                .collect(),
            None => movies,
        };
        return match by_year.as_slice() {
            [one] => TitleChoice::Found((*one).clone()),
            [] => TitleChoice::NoTitle,
            many => {
                let exact: Vec<_> = many
                    .iter()
                    .filter(|r| year.is_some() && r.year == year)
                    .collect();
                match exact.as_slice() {
                    [one] => TitleChoice::Found((**one).clone()),
                    _ => TitleChoice::Ambiguous(many.len()),
                }
            }
        };
    }
    let series: Vec<&TitleResult> = named
        .iter()
        .copied()
        .filter(|r| r.kind != TitleKind::Movie)
        .collect();
    let wanted = season.unwrap_or(1);
    let matching: Vec<&TitleResult> = series
        .iter()
        .copied()
        .filter(|r| r.season == Some(wanted))
        .collect();
    match matching.as_slice() {
        [one] => return TitleChoice::Found((*one).clone()),
        [] => {}
        many => {
            // Several entries for the same season: prefer the release year.
            let exact: Vec<_> = many
                .iter()
                .filter(|r| year.is_some() && r.year == year)
                .collect();
            return match exact.as_slice() {
                [one] => TitleChoice::Found((**one).clone()),
                _ => TitleChoice::Ambiguous(many.len()),
            };
        }
    }
    // Entries without season numbers cover the whole show.
    let seasonless: Vec<&TitleResult> = series
        .iter()
        .copied()
        .filter(|r| r.season.is_none())
        .collect();
    if let [one] = seasonless.as_slice() {
        return TitleChoice::Found((*one).clone());
    }
    let mut available: Vec<u32> = series.iter().filter_map(|r| r.season).collect();
    available.sort_unstable();
    available.dedup();
    TitleChoice::NoSeason { available }
}

/// What a SubSource listing claims to contain, from its release names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Episode(EpisodeId),
    Pack,
    Unknown,
}

pub fn listing_scope(info: &SubtitleInfo) -> Scope {
    let parsed: Vec<Kind> = info
        .release_names
        .iter()
        .map(|r| name::parse(r).kind)
        .collect();
    if let Some(id) = parsed.iter().find_map(|k| match k {
        Kind::Episode(id) => Some(id.clone()),
        _ => None,
    }) {
        return Scope::Episode(id);
    }
    if parsed.iter().any(|k| matches!(k, Kind::SeasonPack(_))) {
        return Scope::Pack;
    }
    Scope::Unknown
}

/// Similarity between a listing's release names and the video's release.
pub fn release_score(info: &SubtitleInfo, video: &ReleaseTags) -> i32 {
    let mut best = 0;
    for release in &info.release_names {
        let tags = name::parse(release).release;
        let mut score = 0;
        if let (Some(a), Some(b)) = (&tags.group, &video.group)
            && a.eq_ignore_ascii_case(b)
        {
            score += 40;
        }
        if tags.source.is_some() && tags.source == video.source {
            score += 15;
        }
        if tags.resolution.is_some() && tags.resolution == video.resolution {
            score += 5;
        }
        score += i32::try_from(tags.tokens.intersection(&video.tokens).count()).unwrap_or(0);
        best = best.max(score);
    }
    best - i32::from(info.hearing_impaired)
}

/// A subtitle file extracted from a download, ready for evaluation.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub subtitle_id: u64,
    pub release: String,
    pub entry: String,
    pub label: Option<EpisodeId>,
    pub subtitle: Subtitle,
    pub rank: i32,
}

impl Candidate {
    pub fn timeline(&self) -> &Timeline {
        self.subtitle.timeline()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Evidence {
    Reference { quality: f64, source: String },
    Consensus { agreeing: usize },
    Unverified,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Rejection {
    /// No candidate was found for this video.
    NoCandidates,
    /// Candidates existed but none fit the video's duration.
    DurationMismatch { checked: usize },
    /// The best candidate's alignment with the reference.
    BestAlignment {
        checked: usize,
        quality: f64,
        verdict: Verdict,
    },
    /// The only agreeing candidates also match another episode.
    LabelConflict,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Decision {
    Accept {
        index: usize,
        evidence: Evidence,
        transform: Transform,
    },
    /// A plausible candidate exists but nothing confirms it.
    Unverified {
        index: usize,
        checked: usize,
    },
    Reject(Rejection),
}

/// Facts about a video used for decisions.
#[derive(Debug, Clone, Default)]
pub struct VideoFacts {
    pub duration_ms: Option<i64>,
    pub reference: Option<Reference>,
}

/// Whether a candidate's length fits the video.
pub fn duration_plausible(timeline: &Timeline, duration_ms: Option<i64>) -> bool {
    let Some(d) = duration_ms.filter(|d| *d > 60_000) else {
        return true;
    };
    let end = timeline.last_end();
    end <= d + 60_000 && end >= d * 6 / 10
}

/// Most candidates compared pairwise for consensus.
const CONSENSUS_LIMIT: usize = 10;

/// Decide which candidate (if any) belongs to the video. `other_episodes`
/// holds timelines labelled for different episodes of the same season,
/// used to detect mislabelled pack entries.
pub fn decide(
    video: &VideoFacts,
    candidates: &[Candidate],
    other_episodes: &[&Timeline],
) -> Decision {
    if candidates.is_empty() {
        return Decision::Reject(Rejection::NoCandidates);
    }
    match &video.reference {
        Some(reference) => decide_with_reference(reference, candidates),
        None => decide_by_consensus(video, candidates, other_episodes),
    }
}

fn decide_with_reference(reference: &Reference, candidates: &[Candidate]) -> Decision {
    let mut best: Option<(usize, Alignment, String)> = None;
    for (i, c) in candidates.iter().enumerate() {
        let Some((a, source)) = reference.align(c.timeline()) else {
            continue;
        };
        let key = |a: &Alignment, c: &Candidate| {
            (
                a.verdict() == Verdict::Match,
                a.transform.is_identity(),
                (a.quality * 1000.0) as i64,
                c.rank,
            )
        };
        let better = best
            .as_ref()
            .is_none_or(|(j, b, _)| candidates.get(*j).is_none_or(|bc| key(&a, c) > key(b, bc)));
        if better {
            best = Some((i, a, source.to_string()));
        }
    }
    match best {
        Some((index, a, source)) if a.verdict() == Verdict::Match => Decision::Accept {
            index,
            evidence: Evidence::Reference {
                quality: a.quality,
                source,
            },
            transform: a.transform,
        },
        Some((_, a, _)) => Decision::Reject(Rejection::BestAlignment {
            checked: candidates.len(),
            quality: a.quality,
            verdict: a.verdict(),
        }),
        None => Decision::Reject(Rejection::BestAlignment {
            checked: candidates.len(),
            quality: 0.0,
            verdict: Verdict::Uncertain,
        }),
    }
}

fn decide_by_consensus(
    video: &VideoFacts,
    candidates: &[Candidate],
    other_episodes: &[&Timeline],
) -> Decision {
    let mut usable: Vec<usize> = (0..candidates.len())
        .filter(|&i| {
            candidates.get(i).is_some_and(|c| {
                c.timeline().len() >= sync::MIN_CUES
                    && duration_plausible(c.timeline(), video.duration_ms)
            })
        })
        .collect();
    if usable.is_empty() {
        return Decision::Reject(Rejection::DurationMismatch {
            checked: candidates.len(),
        });
    }
    usable.sort_by_key(|&i| std::cmp::Reverse(candidates.get(i).map_or(0, |c| c.rank)));
    // Identical timing from different uploads is one source, not two.
    let mut distinct: Vec<usize> = Vec::new();
    for i in usable {
        let starts = candidates.get(i).map(|c| c.timeline().starts());
        if !distinct
            .iter()
            .any(|&j| candidates.get(j).map(|c| c.timeline().starts()) == starts)
        {
            distinct.push(i);
        }
    }
    distinct.truncate(CONSENSUS_LIMIT);
    let timeline = |i: usize| candidates.get(i).map(Candidate::timeline);
    let mut support = vec![0usize; distinct.len()];
    for a in 0..distinct.len() {
        for b in a + 1..distinct.len() {
            let (Some(ta), Some(tb)) = (
                distinct.get(a).and_then(|&i| timeline(i)),
                distinct.get(b).and_then(|&i| timeline(i)),
            ) else {
                continue;
            };
            // Near-identical timing is a copy of the same file (re-uploaded or
            // trivially edited), not independent evidence.
            let independent = sync::align(ta, tb).is_some_and(|x| {
                x.quality >= thresholds::AGREE
                    && !(x.transform.is_identity() && x.quality >= thresholds::COPY)
            });
            if independent {
                if let Some(s) = support.get_mut(a) {
                    *s += 1;
                }
                if let Some(s) = support.get_mut(b) {
                    *s += 1;
                }
            }
        }
    }
    let best = (0..distinct.len())
        .max_by_key(|&k| (support.get(k).copied().unwrap_or(0), std::cmp::Reverse(k)));
    let Some(k) = best else {
        return Decision::Reject(Rejection::NoCandidates);
    };
    let Some(&index) = distinct.get(k) else {
        return Decision::Reject(Rejection::NoCandidates);
    };
    let agreeing = support.get(k).copied().unwrap_or(0);
    if agreeing == 0 {
        return Decision::Unverified {
            index,
            checked: candidates.len(),
        };
    }
    let chosen = candidates.get(index).map(Candidate::timeline);
    let conflict = chosen.is_some_and(|t| {
        other_episodes
            .iter()
            .any(|o| sync::agreement(t, o) >= thresholds::AGREE)
    });
    if conflict {
        return Decision::Reject(Rejection::LabelConflict);
    }
    Decision::Accept {
        index,
        evidence: Evidence::Consensus { agreeing },
        transform: Transform::Identity,
    }
}

/// Result of checking an existing subtitle file.
#[derive(Debug, Clone, PartialEq)]
pub enum ExistingCheck {
    Verified {
        quality: f64,
        /// The reference track that matched.
        source: String,
    },
    NeedsRetime(Alignment),
    Mismatch {
        quality: f64,
    },
    Incomplete {
        coverage: f64,
    },
    Uncertain {
        quality: f64,
    },
    /// Too few cues on one side to conclude anything.
    Inconclusive,
    NoReference,
}

pub fn check_existing(reference: Option<&Reference>, subtitle: &Subtitle) -> ExistingCheck {
    let Some(reference) = reference else {
        return ExistingCheck::NoReference;
    };
    let Some((a, source)) = reference.align(subtitle.timeline()) else {
        return ExistingCheck::Inconclusive;
    };
    match a.verdict() {
        Verdict::Match if a.transform.is_identity() => ExistingCheck::Verified {
            quality: a.quality,
            source: source.to_string(),
        },
        Verdict::Match => ExistingCheck::NeedsRetime(a),
        Verdict::Incomplete => ExistingCheck::Incomplete {
            coverage: a.weakest_section,
        },
        Verdict::Uncertain => ExistingCheck::Uncertain { quality: a.quality },
        Verdict::Mismatch => ExistingCheck::Mismatch { quality: a.quality },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::ReferenceSource;
    use crate::subtitle::Cue;
    use crate::sync::testing::{episode, shifted, translate};

    const LEN: i64 = 22 * 60_000;

    fn srt(cues: &[Cue]) -> Subtitle {
        let mut s = String::new();
        for (i, c) in cues.iter().enumerate() {
            s.push_str(&format!(
                "{}\n{} --> {}\nline {i}\n\n",
                i + 1,
                crate::subtitle::time::format_clock(c.start, ','),
                crate::subtitle::time::format_clock(c.end, ',')
            ));
        }
        Subtitle::parse(s.as_bytes(), false).unwrap()
    }

    fn cand(id: u64, cues: &[Cue], label: Option<EpisodeId>) -> Candidate {
        Candidate {
            subtitle_id: id,
            release: format!("r{id}"),
            entry: format!("e{id}.srt"),
            label,
            subtitle: srt(cues),
            rank: 0,
        }
    }

    fn title(
        id: u64,
        t: &str,
        kind: TitleKind,
        season: Option<u32>,
        year: Option<u16>,
    ) -> TitleResult {
        TitleResult {
            id,
            title: t.into(),
            kind,
            season,
            year,
            alternative_titles: vec![],
        }
    }

    #[test]
    fn normalizes_titles() {
        assert_eq!(normalize_title("The Office (US)"), "office us");
        assert_eq!(normalize_title("Law & Order"), "law and order");
        assert_eq!(
            strip_decorations(&normalize_title("Modern Family - Season 1")),
            "modern family"
        );
        assert_eq!(
            strip_decorations(&normalize_title("Modern Family - First Season")),
            "modern family"
        );
        assert_eq!(
            strip_decorations(&normalize_title("Doctor Who 2005")),
            "doctor who"
        );
        assert_eq!(
            normalize_title("Tongari Bōshi no Atorie"),
            "tongari bōshi no atorie"
        );
    }

    #[test]
    fn selects_series_season_and_movies() {
        let results = vec![
            title(
                1,
                "Modern Family - First Season",
                TitleKind::Series,
                Some(1),
                Some(2009),
            ),
            title(
                2,
                "Modern Family - Second Season",
                TitleKind::Series,
                Some(2),
                Some(2010),
            ),
            title(3, "Modern Love", TitleKind::Series, Some(1), None),
        ];
        let mf = vec!["Modern Family".to_owned()];
        assert!(
            matches!(select_title(&results, &mf, None, Some(2), false), TitleChoice::Found(t) if t.id == 2)
        );
        assert_eq!(
            select_title(&results, &mf, None, Some(5), false),
            TitleChoice::NoSeason {
                available: vec![1, 2]
            }
        );
        assert_eq!(
            select_title(&results, &["Lost".into()], None, Some(1), false),
            TitleChoice::NoTitle
        );
        let aliases = vec![
            "Tongari Boushi no Atelier".to_owned(),
            "Witch Hat Atelier".to_owned(),
        ];
        let wha = vec![title(
            9,
            "Witch Hat Atelier",
            TitleKind::Series,
            Some(1),
            Some(2025),
        )];
        assert!(
            matches!(select_title(&wha, &aliases, None, None, false), TitleChoice::Found(t) if t.id == 9)
        );
        let movies = vec![
            title(4, "Dune", TitleKind::Movie, None, Some(1984)),
            title(5, "Dune", TitleKind::Movie, None, Some(2021)),
        ];
        assert!(
            matches!(select_title(&movies, &["Dune".into()], Some(2021), None, true), TitleChoice::Found(t) if t.id == 5)
        );
        assert_eq!(
            select_title(&movies, &["Dune".into()], None, None, true),
            TitleChoice::Ambiguous(2)
        );
    }

    #[test]
    fn classifies_listings() {
        let info = |names: &[&str]| SubtitleInfo {
            id: 1,
            language: None,
            release_names: names.iter().map(|s| s.to_string()).collect(),
            hearing_impaired: false,
        };
        assert_eq!(
            listing_scope(&info(&["Modern.Family.S01E02.720p"])),
            Scope::Episode(EpisodeId::single(Some(1), 2))
        );
        assert_eq!(
            listing_scope(&info(&["Modern.Family.S01.Complete.720p.BluRay"])),
            Scope::Pack
        );
        assert_eq!(listing_scope(&info(&["WEB-DL"])), Scope::Unknown);
        let video = name::parse("[Judas] Witch Hat Atelier - S01E03 [1080p]").release;
        assert!(
            release_score(&info(&["[Judas] Witch Hat Atelier - S01E03"]), &video)
                > release_score(&info(&["[Erai-raws] Witch Hat Atelier - 03"]), &video)
        );
    }

    /// Modern Family S01E02 regression: a season pack's E02 entry holds a
    /// different episode with plausible length. Without a reference track,
    /// the agreeing single-episode uploads must win and the pack entry must
    /// lose. With only the pack entry, nothing may be claimed as verified.
    #[test]
    fn modern_family_wrong_pack_entry_is_not_chosen() {
        let e02 = episode(102, LEN);
        let e03 = episode(103, LEN);
        let label = Some(EpisodeId::single(Some(1), 2));
        let pack_entry = cand(1, &translate(&e03, 1), label.clone());
        let single_a = cand(2, &translate(&e02, 2), label.clone());
        let single_b = cand(3, &shifted(&translate(&e02, 3), 1.0, 1_200), label.clone());
        let mut ranked_pack = pack_entry.clone();
        ranked_pack.rank = 100;
        let facts = VideoFacts {
            duration_ms: Some(LEN),
            reference: None,
        };
        let d = decide(&facts, &[ranked_pack.clone(), single_a, single_b], &[]);
        assert!(
            matches!(d, Decision::Accept { index, evidence: Evidence::Consensus { agreeing: 1 }, .. } if index != 0),
            "{d:?}"
        );
        let d = decide(&facts, &[pack_entry], &[]);
        assert!(matches!(d, Decision::Unverified { .. }), "{d:?}");
        // With a reference track the wrong entry is rejected outright.
        let reference = Reference::single(
            ReferenceSource::Sidecar {
                file_name: "x".into(),
            },
            Timeline::new(e02.clone()),
        );
        let facts = VideoFacts {
            duration_ms: Some(LEN),
            reference: Some(reference),
        };
        let d = decide(&facts, &[ranked_pack], &[]);
        assert!(
            matches!(
                d,
                Decision::Reject(Rejection::BestAlignment {
                    verdict: Verdict::Mismatch,
                    ..
                })
            ),
            "{d:?}"
        );
    }

    #[test]
    fn reuploaded_copies_are_not_independent_evidence() {
        let wrong = translate(&episode(401, LEN), 1);
        let label = Some(EpisodeId::single(Some(1), 2));
        let a = cand(1, &wrong, label.clone());
        let tweaked: Vec<Cue> = wrong
            .iter()
            .map(|c| Cue {
                start: c.start + 20,
                end: c.end + 20,
            })
            .collect();
        let b = cand(2, &tweaked, label);
        let facts = VideoFacts {
            duration_ms: Some(LEN),
            reference: None,
        };
        let d = decide(&facts, &[a, b], &[]);
        assert!(matches!(d, Decision::Unverified { .. }), "{d:?}");
    }

    #[test]
    fn consensus_detects_mislabelled_pack() {
        // Two uploads agree, but both actually contain episode 3, which
        // other candidates label as episode 3.
        let e03 = episode(203, LEN);
        let label = Some(EpisodeId::single(Some(1), 2));
        let a = cand(1, &translate(&e03, 1), label.clone());
        let b = cand(2, &translate(&e03, 2), label);
        let real_e03 = Timeline::new(translate(&e03, 3));
        let facts = VideoFacts {
            duration_ms: Some(LEN),
            reference: None,
        };
        assert_eq!(
            decide(&facts, &[a, b], &[&real_e03]),
            Decision::Reject(Rejection::LabelConflict)
        );
    }

    #[test]
    fn reference_decision_returns_sync_correction() {
        let base = episode(301, LEN);
        let reference = Reference::single(
            ReferenceSource::Sidecar {
                file_name: "x".into(),
            },
            Timeline::new(base.clone()),
        );
        let late = cand(1, &shifted(&translate(&base, 9), 1.0, 1_000), None);
        let wrong = cand(2, &translate(&episode(302, LEN), 9), None);
        let facts = VideoFacts {
            duration_ms: Some(LEN),
            reference: Some(reference),
        };
        match decide(&facts, &[wrong, late], &[]) {
            Decision::Accept {
                index: 1,
                transform: Transform::Linear(l),
                ..
            } => assert!((l.offset_ms + 1000.0).abs() < 120.0),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn duration_filter() {
        let t = Timeline::new(episode(1, LEN));
        assert!(duration_plausible(&t, Some(LEN)));
        assert!(duration_plausible(&t, None));
        assert!(!duration_plausible(&t, Some(LEN * 2)));
        assert!(!duration_plausible(&t, Some(LEN / 2)));
    }
}
