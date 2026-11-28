//! The subtitle run: discover videos, check what exists, fetch what is
//! missing, and report every video's outcome.

pub mod local;
pub mod online;

use crate::api::transport::Transport;
use crate::api::{ApiError, Client};
use crate::i18n::{Localizer, Msg};
use crate::lang::Language;
use crate::matching::VideoFacts;
use crate::media::Reference;
use crate::media::name::ParsedName;
use crate::media::scan::{self, Discovery, Skipped};
use crate::report::{self, Counts, Item, Outcome, Reason};
use crate::subtitle::ParseError;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

/// Options for one run.
#[derive(Debug, Clone)]
pub struct Settings {
    pub language: Language,
    pub dry_run: bool,
    pub offline: bool,
    pub force: bool,
    pub accept_unverified: bool,
    pub verbose: bool,
}

/// Output sink: results go to stdout, notices and errors to stderr.
pub struct Ui {
    pub l: Localizer,
    pub verbose: bool,
}

impl Ui {
    pub fn out(&self, line: &str) {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
    }

    pub fn info(&self, line: &str) {
        let mut err = std::io::stderr().lock();
        let _ = writeln!(err, "{line}");
    }

    pub fn verbose(&self, line: &str) {
        if self.verbose {
            self.info(&format!("  {line}"));
        }
    }
}

/// Everything known about one video.
#[derive(Debug, Clone)]
pub struct Job {
    pub path: PathBuf,
    pub parsed: ParsedName,
    pub folder_titles: Vec<String>,
    /// Facts for download decisions (embedded reference only).
    pub facts: VideoFacts,
    /// Reference for checking existing files (embedded, else sidecar).
    pub check_reference: Option<Reference>,
    pub existing: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PendingWhy {
    Missing,
    Mismatch,
    Unreadable(ParseError),
    Forced,
}

/// A video that needs SubSource.
#[derive(Debug, Clone)]
pub struct Pending {
    pub job: Job,
    pub why: PendingWhy,
    /// Result to report if no better subtitle is found.
    pub fallback: Option<Item>,
}

impl Pending {
    pub fn finish_with(self, outcome: Outcome) -> Item {
        Item {
            path: self.job.path,
            outcome,
        }
    }

    /// Report the stored fallback when there is one (it already describes
    /// the existing file), else this reason for the video.
    pub fn finish_unresolved(self, reason: Reason) -> Item {
        match self.fallback {
            Some(item) => item,
            None => Item {
                path: self.job.path,
                outcome: Outcome::Unresolved(reason),
            },
        }
    }
}

/// How the run ended, for the exit status.
#[derive(Debug, Clone, PartialEq)]
pub enum RunEnd {
    Complete,
    Unresolved,
    NoKey,
    KeyRejected,
    ServiceUnavailable,
}

/// Report discovery side notes and remove stale temp files we own.
fn report_discovery(d: &Discovery, ui: &Ui, dry_run: bool) {
    for (path, why) in &d.skipped {
        let p = path.display().to_string();
        ui.info(&match why {
            Skipped::Unreadable(e) => {
                ui.l.fmt(Msg::RunSkippedUnreadable, &[("path", &p), ("error", e)])
            }
            Skipped::OutsideTarget => ui.l.fmt(Msg::RunSkippedOutside, &[("path", &p)]),
            Skipped::Sample => ui.l.fmt(Msg::RunSkippedSample, &[("path", &p)]),
        });
    }
    if dry_run {
        return;
    }
    for temp in &d.stale_temp {
        if fs::remove_file(temp).is_ok() {
            ui.info(&ui.l.fmt(Msg::RunStaleTemp, &[("path", &temp.display())]));
        }
    }
}

/// Run over already-discovered videos. `client` is `None` when no API key
/// is available or `--offline` was given.
pub fn run<T: Transport>(
    discoveries: &[(PathBuf, Discovery)],
    settings: &Settings,
    client: Option<&mut Client<T>>,
    ui: &Ui,
) -> (Counts, RunEnd) {
    let mut counts = Counts::default();
    let emit = |item: &Item, counts: &mut Counts| {
        counts.add(&item.outcome);
        ui.out(&report::render(&ui.l, item, settings.dry_run));
    };
    let mut pending = Vec::new();
    for (target, d) in discoveries {
        report_discovery(d, ui, settings.dry_run);
        if d.videos.is_empty() {
            ui.info(&ui.l.fmt(Msg::RunNoVideos, &[("path", &target.display())]));
        }
        for video in &d.videos {
            counts.scanned += 1;
            let (job, problem) = local::inspect(video, settings.language);
            if let Some(problem) = problem {
                let error = match problem {
                    crate::media::ProbeProblem::Damaged => ui.l.text(Msg::ProbeDamaged),
                    crate::media::ProbeProblem::Io(e) => e,
                };
                ui.info(&ui.l.fmt(
                    Msg::RunProbeProblem,
                    &[("path", &video.display()), ("error", &error)],
                ));
            }
            if settings.verbose {
                let duration = job.facts.duration_ms.map_or("?".to_owned(), |ms| {
                    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
                });
                ui.verbose(&match &job.check_reference {
                    Some(r) => ui.l.fmt(
                        Msg::VerboseReference,
                        &[
                            ("path", &video.display()),
                            ("duration", &duration),
                            ("reference", &r.source),
                        ],
                    ),
                    None => ui.l.fmt(
                        Msg::VerboseNoReference,
                        &[("path", &video.display()), ("duration", &duration)],
                    ),
                });
            }
            match local::check(job, settings) {
                local::LocalResult::Done(item) => emit(&item, &mut counts),
                local::LocalResult::Pending(p) => pending.push(*p),
            }
        }
    }
    if pending.is_empty() {
        let end = if counts.unresolved > 0 {
            RunEnd::Unresolved
        } else {
            RunEnd::Complete
        };
        return (counts, end);
    }
    let Some(client) = client else {
        let reason = if settings.offline {
            Reason::Offline
        } else {
            Reason::NoKey
        };
        for p in pending {
            let item = p.finish_unresolved(reason.clone());
            emit(&item, &mut counts);
        }
        let end = if settings.offline {
            RunEnd::Unresolved
        } else {
            RunEnd::NoKey
        };
        return (counts, end);
    };
    let (groups, failed) = online::group(pending);
    for item in &failed {
        emit(item, &mut counts);
    }
    let mut stop: Option<ApiError> = None;
    for group in groups {
        if stop.is_some() {
            for p in group.items {
                let item = p.finish_unresolved(Reason::Stopped);
                emit(&item, &mut counts);
            }
            continue;
        }
        let (items, fatal) = online::process(client, group, settings, ui);
        for item in &items {
            emit(item, &mut counts);
        }
        if let Some(e) = fatal {
            ui.info(&ui.l.fmt(
                Msg::ErrorPrefix,
                &[("error", &report::api_error(&ui.l, &e))],
            ));
            stop = Some(e);
        }
    }
    let end = match stop {
        Some(ApiError::KeyRejected(_)) => RunEnd::KeyRejected,
        Some(_) => RunEnd::ServiceUnavailable,
        None if counts.unresolved > 0 => RunEnd::Unresolved,
        None => RunEnd::Complete,
    };
    (counts, end)
}

/// Discover videos for each target path.
pub fn discover_all(paths: &[PathBuf]) -> Result<Vec<(PathBuf, Discovery)>, scan::ScanError> {
    paths
        .iter()
        .map(|p| scan::discover(p).map(|d| (p.clone(), d)))
        .collect()
}
