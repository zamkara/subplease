//! Per-video outcomes, run counts, and their localized rendering.

use crate::api::ApiError;
use crate::archive::{ArchiveError, SkipReason};
use crate::i18n::{Localizer, Msg};
use crate::matching::Evidence;
use crate::subtitle::ParseError;
use crate::subtitle::encoding::DecodeError;
use std::path::{Path, PathBuf};

/// Why a video could not be completed or verified.
#[derive(Debug, Clone, PartialEq)]
pub enum Reason {
    NoReference,
    SidecarTiming {
        reference: String,
        transform: String,
    },
    TooFewCues,
    ExistingMismatch {
        quality: f64,
    },
    ExistingIncomplete {
        coverage: f64,
    },
    ExistingUncertain {
        quality: f64,
    },
    ExistingUnreadable(ParseError),
    NoIdentity,
    TitleNotFound {
        title: String,
    },
    SeasonNotFound {
        title: String,
        season: u32,
        available: Vec<u32>,
    },
    TitleAmbiguous {
        title: String,
        count: usize,
    },
    NoListings {
        language: String,
    },
    NoCandidates {
        episode: String,
    },
    DoubleEpisode {
        episode: String,
    },
    DurationMismatch {
        count: usize,
    },
    BestAlignment {
        count: usize,
        quality: f64,
    },
    LabelConflict,
    UnverifiedCandidate {
        release: String,
    },
    PostCheckFailed,
    WriteFailed(String),
    Offline,
    NoKey,
    Api(ApiError),
    Stopped,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Verified {
        reference: String,
        quality: f64,
    },
    Retimed {
        transform: String,
        backup: Option<PathBuf>,
    },
    Downloaded {
        release: String,
        evidence: Evidence,
    },
    Replaced {
        release: String,
        evidence: Evidence,
        backup: Option<PathBuf>,
    },
    /// Kept as is; nothing could check it.
    Unverified(Reason),
    Unresolved(Reason),
}

/// A finished video: the path shown to the user and its outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    /// The subtitle file for written or checked subtitles, else the video.
    pub path: PathBuf,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub scanned: usize,
    pub verified: usize,
    pub fixed: usize,
    pub downloaded: usize,
    pub unverified: usize,
    pub unresolved: usize,
    pub unverified_installs: usize,
}

impl Counts {
    pub fn add(&mut self, outcome: &Outcome) {
        match outcome {
            Outcome::Verified { .. } => self.verified += 1,
            Outcome::Retimed { .. } | Outcome::Replaced { .. } => self.fixed += 1,
            Outcome::Downloaded { evidence, .. } => {
                self.downloaded += 1;
                if *evidence == Evidence::Unverified {
                    self.unverified_installs += 1;
                }
            }
            Outcome::Unverified(_) => self.unverified += 1,
            Outcome::Unresolved(_) => self.unresolved += 1,
        }
    }
}

fn pct(x: f64) -> String {
    format!("{:.0}", (x * 100.0).clamp(0.0, 100.0))
}

fn show(path: &Path) -> String {
    path.display().to_string()
}

pub fn api_error(l: &Localizer, e: &ApiError) -> String {
    match e {
        ApiError::KeyRejected(m) => l.fmt(Msg::ApiKeyRejected, &[("message", m)]),
        ApiError::RateLimited { retry_after_secs } => {
            l.fmt(Msg::ApiRateLimited, &[("seconds", retry_after_secs)])
        }
        ApiError::NotFound => l.text(Msg::ApiNotFound),
        ApiError::BadRequest(m) => l.fmt(Msg::ApiBadRequest, &[("message", m)]),
        ApiError::Status(s) => l.fmt(Msg::ApiStatus, &[("status", s)]),
        ApiError::Service(m) => l.fmt(Msg::ApiService, &[("message", m)]),
        ApiError::Timeout => l.text(Msg::ApiTimeout),
        ApiError::Network(m) => l.fmt(Msg::ApiNetwork, &[("error", m)]),
        ApiError::Interrupted(m) => l.fmt(Msg::ApiInterrupted, &[("error", m)]),
        ApiError::BadResponse(d) => l.fmt(Msg::ApiBadResponse, &[("detail", d)]),
        ApiError::TooLarge => l.text(Msg::ApiTooLarge),
        ApiError::BadBaseUrl => l.fmt(Msg::ApiBadBaseUrl, &[("env", &crate::api::BASE_URL_ENV)]),
    }
}

pub fn parse_error(l: &Localizer, e: &ParseError) -> String {
    match e {
        ParseError::Decode(DecodeError::Empty) => l.text(Msg::ParseEmpty),
        ParseError::Decode(DecodeError::Binary) => l.text(Msg::ParseBinary),
        ParseError::Decode(DecodeError::UnsupportedEncoding) => {
            l.text(Msg::ParseUnsupportedEncoding)
        }
        ParseError::UnsupportedFormat(f) => l.fmt(Msg::ParseUnsupportedFormat, &[("format", f)]),
        ParseError::NotSubtitle => l.text(Msg::ParseNotSubtitle),
        ParseError::NoCues => l.text(Msg::ParseNoCues),
        ParseError::TooLarge => l.text(Msg::ParseTooLarge),
    }
}

pub fn archive_error(l: &Localizer, e: &ArchiveError) -> String {
    match e {
        ArchiveError::UnsupportedContainer(kind) => {
            l.fmt(Msg::ArchiveUnsupportedContainer, &[("kind", kind)])
        }
        ArchiveError::Malformed(_) => l.text(Msg::ArchiveMalformed),
        ArchiveError::TooLarge => l.text(Msg::ArchiveTooLarge),
        ArchiveError::Zip64 => l.text(Msg::ArchiveZip64),
    }
}

pub fn skip_reason(l: &Localizer, r: &SkipReason) -> String {
    match r {
        SkipReason::Encrypted => l.text(Msg::SkipEncrypted),
        SkipReason::UnsupportedCompression(m) => l.fmt(Msg::SkipCompression, &[("method", m)]),
        SkipReason::UnsafeName => l.text(Msg::SkipUnsafeName),
        SkipReason::UnsupportedFormat(f) => l.fmt(Msg::SkipUnsupportedFormat, &[("format", f)]),
        SkipReason::TooLarge => l.text(Msg::SkipTooLarge),
        SkipReason::SuspiciousRatio => l.text(Msg::SkipSuspiciousRatio),
        SkipReason::Corrupt => l.text(Msg::SkipCorrupt),
        SkipReason::NotSubtitle => l.text(Msg::SkipNotSubtitle),
    }
}

/// Alignment quality below which a reference match is flagged for a manual
/// check. Real translations score lower than the synthetic calibration
/// predicts, so a pass close to the acceptance threshold is not certain.
pub const BORDERLINE_BELOW: f64 = 0.70;

pub fn evidence(l: &Localizer, e: &Evidence) -> String {
    match e {
        Evidence::Reference { quality, source } => {
            let msg = if *quality < BORDERLINE_BELOW {
                Msg::EvidenceBorderline
            } else {
                Msg::EvidenceReference
            };
            l.fmt(msg, &[("reference", source), ("quality", &pct(*quality))])
        }
        Evidence::Consensus { agreeing } => l.fmt(Msg::EvidenceConsensus, &[("count", agreeing)]),
        Evidence::Unverified => l.text(Msg::EvidenceUnverified),
    }
}

pub fn reason(l: &Localizer, r: &Reason) -> String {
    match r {
        Reason::NoReference => l.text(Msg::ReasonNoReference),
        Reason::SidecarTiming {
            reference,
            transform,
        } => l.fmt(
            Msg::ReasonSidecarTiming,
            &[("reference", reference), ("transform", transform)],
        ),
        Reason::TooFewCues => l.text(Msg::ReasonTooFewCues),
        Reason::ExistingMismatch { quality } => {
            l.fmt(Msg::ReasonExistingMismatch, &[("quality", &pct(*quality))])
        }
        Reason::ExistingIncomplete { coverage } => l.fmt(
            Msg::ReasonExistingIncomplete,
            &[("coverage", &pct(*coverage))],
        ),
        Reason::ExistingUncertain { quality } => {
            l.fmt(Msg::ReasonExistingUncertain, &[("quality", &pct(*quality))])
        }
        Reason::ExistingUnreadable(e) => l.fmt(
            Msg::ReasonExistingUnreadable,
            &[("error", &parse_error(l, e))],
        ),
        Reason::NoIdentity => l.text(Msg::ReasonNoIdentity),
        Reason::TitleNotFound { title } => l.fmt(Msg::ReasonTitleNotFound, &[("title", title)]),
        Reason::SeasonNotFound {
            title,
            season,
            available,
        } => {
            let list = if available.is_empty() {
                "-".to_owned()
            } else {
                available
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            l.fmt(
                Msg::ReasonSeasonNotFound,
                &[("title", title), ("season", season), ("available", &list)],
            )
        }
        Reason::TitleAmbiguous { title, count } => l.fmt(
            Msg::ReasonTitleAmbiguous,
            &[("title", title), ("count", count)],
        ),
        Reason::NoListings { language } => l.fmt(Msg::ReasonNoListings, &[("language", language)]),
        Reason::NoCandidates { episode } => l.fmt(Msg::ReasonNoCandidates, &[("episode", episode)]),
        Reason::DoubleEpisode { episode } => {
            l.fmt(Msg::ReasonDoubleEpisode, &[("episode", episode)])
        }
        Reason::DurationMismatch { count } => {
            l.fmt(Msg::ReasonDurationMismatch, &[("count", count)])
        }
        Reason::BestAlignment { count, quality } => l.fmt(
            Msg::ReasonBestAlignment,
            &[("count", count), ("quality", &pct(*quality))],
        ),
        Reason::LabelConflict => l.text(Msg::ReasonLabelConflict),
        Reason::UnverifiedCandidate { release } => {
            l.fmt(Msg::ReasonUnverifiedCandidate, &[("release", release)])
        }
        Reason::PostCheckFailed => l.text(Msg::ReasonPostCheckFailed),
        Reason::WriteFailed(e) => l.fmt(Msg::ReasonWriteFailed, &[("error", e)]),
        Reason::Offline => l.text(Msg::ReasonOffline),
        Reason::NoKey => l.text(Msg::ReasonNoKey),
        Reason::Api(e) => l.fmt(Msg::ReasonApi, &[("error", &api_error(l, e))]),
        Reason::Stopped => l.text(Msg::ReasonStopped),
    }
}

/// One line describing a finished video.
pub fn render(l: &Localizer, item: &Item, dry_run: bool) -> String {
    let path = show(&item.path);
    let backup = |b: &Option<PathBuf>| {
        b.as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    match &item.outcome {
        Outcome::Verified { reference, quality } => l.fmt(
            Msg::OutcomeVerified,
            &[
                ("path", &path),
                ("reference", reference),
                ("quality", &pct(*quality)),
            ],
        ),
        Outcome::Retimed { transform, .. } if dry_run => l.fmt(
            Msg::OutcomeWouldRetime,
            &[("path", &path), ("transform", transform)],
        ),
        Outcome::Retimed {
            transform,
            backup: b,
        } => l.fmt(
            Msg::OutcomeRetimed,
            &[
                ("path", &path),
                ("transform", transform),
                ("backup", &backup(b)),
            ],
        ),
        Outcome::Downloaded {
            release,
            evidence: e,
        } => l.fmt(
            if dry_run {
                Msg::OutcomeWouldDownload
            } else {
                Msg::OutcomeDownloaded
            },
            &[
                ("path", &path),
                ("release", release),
                ("evidence", &evidence(l, e)),
            ],
        ),
        Outcome::Replaced {
            release,
            evidence: e,
            ..
        } if dry_run => l.fmt(
            Msg::OutcomeWouldReplace,
            &[
                ("path", &path),
                ("release", release),
                ("evidence", &evidence(l, e)),
            ],
        ),
        Outcome::Replaced {
            release,
            evidence: e,
            backup: b,
        } => l.fmt(
            Msg::OutcomeReplaced,
            &[
                ("path", &path),
                ("release", release),
                ("evidence", &evidence(l, e)),
                ("backup", &backup(b)),
            ],
        ),
        Outcome::Unverified(r) => l.fmt(
            Msg::OutcomeUnverified,
            &[("path", &path), ("reason", &reason(l, r))],
        ),
        Outcome::Unresolved(r) => l.fmt(
            Msg::OutcomeUnresolved,
            &[("path", &path), ("reason", &reason(l, r))],
        ),
    }
}

pub fn summary(l: &Localizer, c: &Counts, dry_run: bool) -> String {
    let mut text = l.fmt(
        Msg::Summary,
        &[
            ("scanned", &c.scanned),
            ("verified", &c.verified),
            ("fixed", &c.fixed),
            ("downloaded", &c.downloaded),
            ("unverified", &c.unverified),
            ("unresolved", &c.unresolved),
        ],
    );
    if c.unverified_installs > 0 {
        text.push('\n');
        text.push_str(&l.fmt(
            Msg::SummaryUnverifiedInstalls,
            &[("count", &c.unverified_installs)],
        ));
    }
    if dry_run {
        text.push('\n');
        text.push_str(&l.text(Msg::SummaryDryRun));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_every_category() {
        let mut c = Counts {
            scanned: 6,
            ..Counts::default()
        };
        for o in [
            Outcome::Verified {
                reference: "r".into(),
                quality: 0.9,
            },
            Outcome::Retimed {
                transform: "+1s".into(),
                backup: None,
            },
            Outcome::Downloaded {
                release: "x".into(),
                evidence: Evidence::Unverified,
            },
            Outcome::Replaced {
                release: "x".into(),
                evidence: Evidence::Consensus { agreeing: 1 },
                backup: None,
            },
            Outcome::Unverified(Reason::NoReference),
            Outcome::Unresolved(Reason::Offline),
        ] {
            c.add(&o);
        }
        assert_eq!(
            (
                c.verified,
                c.fixed,
                c.downloaded,
                c.unverified,
                c.unresolved,
                c.unverified_installs
            ),
            (1, 2, 1, 1, 1, 1)
        );
        let text = summary(&Localizer::new("en"), &c, false);
        assert!(text.contains("6 video(s) scanned"));
        assert!(text.contains("--accept-unverified"));
    }

    #[test]
    fn renders_without_placeholders_left() {
        let l = Localizer::new("es");
        let reasons = [
            Reason::SeasonNotFound {
                title: "T".into(),
                season: 3,
                available: vec![1, 2],
            },
            Reason::Api(ApiError::RateLimited {
                retry_after_secs: 30,
            }),
            Reason::ExistingUnreadable(ParseError::NoCues),
            Reason::BestAlignment {
                count: 4,
                quality: 0.31,
            },
        ];
        for r in &reasons {
            let item = Item {
                path: "a [b] ü.mkv".into(),
                outcome: Outcome::Unresolved(r.clone()),
            };
            let line = render(&l, &item, false);
            assert!(!line.contains('{'), "{line}");
            assert!(line.contains("a [b] ü.mkv"));
        }
    }
}

#[cfg(test)]
mod borderline_tests {
    use super::*;

    #[test]
    fn low_reference_quality_is_flagged() {
        let l = Localizer::new("en");
        let low = evidence(
            &l,
            &Evidence::Reference {
                quality: 0.58,
                source: "#4 en S_TEXT/ASS".into(),
            },
        );
        assert!(low.contains("borderline") && low.contains("58%"), "{low}");
        let high = evidence(
            &l,
            &Evidence::Reference {
                quality: 0.91,
                source: "#4".into(),
            },
        );
        assert!(!high.contains("borderline"), "{high}");
        let es = evidence(
            &Localizer::new("es"),
            &Evidence::Reference {
                quality: 0.58,
                source: "x".into(),
            },
        );
        assert!(es.contains("límite"), "{es}");
    }
}
