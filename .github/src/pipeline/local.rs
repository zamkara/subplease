//! Local phase: inspect each video, check its existing subtitle, retime it
//! when the evidence supports it, and decide whether a download is needed.

use super::{Job, Pending, PendingWhy, Settings};
use crate::fsio;
use crate::lang::{self, Language};
use crate::matching::{self, ExistingCheck, VideoFacts};
use crate::media::{self, Reference, ReferenceSource, name};
use crate::report::{Item, Outcome, Reason};
use crate::subtitle::Subtitle;
use crate::sync::{self, Transform, Verdict};
use std::fs;
use std::path::{Path, PathBuf};

/// Subtitle extensions recognised beside videos.
pub const SIDE_EXTENSIONS: &[&str] = &["srt", "ass", "ssa", "vtt"];

/// A subtitle file beside a video.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecar {
    pub path: PathBuf,
    /// `None` for a file without a language code (`video.srt`).
    pub language: Option<Language>,
    /// Extra markers such as `.forced` or `.sdh`: a partial or special
    /// variant that is never treated as the main subtitle.
    pub variant: bool,
}

/// Subtitle files beside `video`, best candidates first: the main file
/// before variants, `.srt` before other formats, the canonical lowercase
/// suffix before other spellings.
pub fn sidecars(video: &Path) -> Vec<Sidecar> {
    let (Some(dir), Some(stem)) = (
        video.parent(),
        video.file_stem().map(|s| s.to_string_lossy().into_owned()),
    ) else {
        return Vec::new();
    };
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(usize, bool, Sidecar)> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let rest = name.strip_prefix(&stem)?.strip_prefix('.')?;
            let (middle, ext) = match rest.rsplit_once('.') {
                Some((m, x)) => (Some(m), x),
                None => (None, rest),
            };
            let ext_rank = SIDE_EXTENSIONS
                .iter()
                .position(|x| x.eq_ignore_ascii_case(ext))?;
            let (language, variant, canonical) = match middle {
                None => (None, false, true),
                Some(m) => {
                    let mut parts = m.split('.');
                    let code = parts.next().unwrap_or(m);
                    // `.forced`, `.sdh` and similar markers are not languages.
                    let language = lang::parse_language(code)?;
                    (
                        Some(language),
                        parts.next().is_some(),
                        code == language.suffix,
                    )
                }
            };
            let sidecar = Sidecar {
                path: dir.join(&name),
                language,
                variant,
            };
            Some((ext_rank, !canonical, sidecar))
        })
        .collect();
    found.sort_by(|a, b| {
        (a.2.variant, a.0, a.1, &a.2.path).cmp(&(b.2.variant, b.0, b.1, &b.2.path))
    });
    found.into_iter().map(|(_, _, s)| s).collect()
}

/// The existing main subtitle in the requested language, if any.
pub fn existing_subtitle(video: &Path, language: Language) -> Option<PathBuf> {
    sidecars(video)
        .into_iter()
        .find(|s| !s.variant && s.language == Some(language))
        .map(|s| s.path)
}

fn sidecar_reference(video: &Path, language: Language) -> Option<Reference> {
    sidecars(video)
        .into_iter()
        .filter(|s| !s.variant && s.language.is_some_and(|l| l != language))
        .map(|s| s.path)
        .filter_map(|path| {
            let bytes = fs::read(&path).ok()?;
            let sub = Subtitle::parse(&bytes, true).ok()?;
            (sub.timeline().len() >= sync::MIN_CUES).then_some((path, sub))
        })
        .max_by_key(|(_, s)| s.timeline().len())
        .map(|(path, sub)| Reference {
            timeline: sub.timeline().clone(),
            source: ReferenceSource::Sidecar {
                file_name: path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            },
        })
}

/// Destination for a subtitle in `language` with extension `ext`.
pub fn destination(video: &Path, language: Language, ext: &str) -> PathBuf {
    let stem = video
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    video.with_file_name(format!("{stem}.{}.{ext}", language.suffix))
}

/// Inspect a video. Probe problems are returned for reporting.
pub fn inspect(path: &Path, language: Language) -> (Job, Option<media::ProbeProblem>) {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parsed = name::parse(&stem);
    let folder_titles = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|n| name::parse(&n.to_string_lossy()).titles)
        .unwrap_or_default();
    let (probe, problem) = match media::probe(path) {
        Ok(p) => {
            let problem = p.problem.clone();
            (p, problem)
        }
        Err(e) => (
            media::Probe::default(),
            Some(media::ProbeProblem::Io(e.to_string())),
        ),
    };
    let embedded = media::embedded_reference(&probe.tracks);
    let check_reference = embedded
        .clone()
        .or_else(|| sidecar_reference(path, language));
    let job = Job {
        path: path.to_path_buf(),
        parsed,
        folder_titles,
        facts: VideoFacts {
            duration_ms: probe.duration_ms,
            reference: embedded,
        },
        check_reference,
        existing: existing_subtitle(path, language),
    };
    (job, problem)
}

/// Apply a timing correction to an existing file: verify the result
/// against the reference first, back up the original, write atomically.
pub fn retime_file(
    path: &Path,
    subtitle: &Subtitle,
    transform: &Transform,
    reference: &Reference,
    dry_run: bool,
) -> Outcome {
    let fixed = subtitle.retimed(&|c| transform.apply_cue(c));
    let ok = sync::align(&reference.timeline, fixed.timeline())
        .is_some_and(|a| a.verdict() == Verdict::Match && a.transform.is_identity());
    if !ok {
        return Outcome::Unresolved(Reason::PostCheckFailed);
    }
    if dry_run {
        return Outcome::Retimed {
            transform: transform.to_string(),
            backup: None,
        };
    }
    let backup = match fsio::backup(path) {
        Ok(b) => b,
        Err(e) => return Outcome::Unresolved(Reason::WriteFailed(e.to_string())),
    };
    let bytes = fixed.to_bytes();
    if let Err(e) = fsio::write_atomic(path, &bytes, 0o644) {
        return Outcome::Unresolved(Reason::WriteFailed(e.to_string()));
    }
    if fs::read(path).ok().as_deref() != Some(bytes.as_slice()) {
        return Outcome::Unresolved(Reason::PostCheckFailed);
    }
    Outcome::Retimed {
        transform: transform.to_string(),
        backup: Some(backup),
    }
}

/// Either a finished item or a job that needs SubSource.
pub enum LocalResult {
    Done(Item),
    Pending(Box<Pending>),
}

/// Check the existing subtitle of a job (if any).
pub fn check(job: Job, settings: &Settings) -> LocalResult {
    let Some(existing) = job.existing.clone() else {
        return LocalResult::Pending(Box::new(Pending {
            job,
            why: PendingWhy::Missing,
            fallback: None,
        }));
    };
    let done = |outcome| Item {
        path: existing.clone(),
        outcome,
    };
    let subtitle = fs::read(&existing)
        .map_err(|_| crate::subtitle::ParseError::NotSubtitle)
        .and_then(|b| Subtitle::parse(&b, settings.language.latin_script));
    let subtitle = match subtitle {
        Ok(s) => s,
        Err(e) => {
            let fallback = Item {
                path: existing.clone(),
                outcome: Outcome::Unresolved(Reason::ExistingUnreadable(e.clone())),
            };
            return LocalResult::Pending(Box::new(Pending {
                job,
                why: PendingWhy::Unreadable(e),
                fallback: Some(fallback),
            }));
        }
    };
    let pending = |job, why, outcome| {
        LocalResult::Pending(Box::new(Pending {
            job,
            why,
            fallback: Some(Item {
                path: existing.clone(),
                outcome,
            }),
        }))
    };
    match matching::check_existing(job.check_reference.as_ref(), &subtitle) {
        ExistingCheck::Verified { quality } => {
            let reference = job
                .check_reference
                .as_ref()
                .map(|r| r.source.to_string())
                .unwrap_or_default();
            let outcome = Outcome::Verified { reference, quality };
            if settings.force {
                pending(job, PendingWhy::Forced, outcome)
            } else {
                LocalResult::Done(done(outcome))
            }
        }
        ExistingCheck::NeedsRetime(alignment) => match &job.check_reference {
            Some(
                reference @ Reference {
                    source: ReferenceSource::Embedded { .. },
                    ..
                },
            ) => LocalResult::Done(done(retime_file(
                &existing,
                &subtitle,
                &alignment.transform,
                reference,
                settings.dry_run,
            ))),
            Some(reference) => {
                let reason = Reason::SidecarTiming {
                    reference: reference.source.to_string(),
                    transform: alignment.transform.to_string(),
                };
                LocalResult::Done(done(Outcome::Unverified(reason)))
            }
            None => LocalResult::Done(done(Outcome::Unverified(Reason::NoReference))),
        },
        ExistingCheck::Mismatch { quality } => pending(
            job,
            PendingWhy::Mismatch,
            Outcome::Unresolved(Reason::ExistingMismatch { quality }),
        ),
        ExistingCheck::Incomplete { coverage } => pending(
            job,
            PendingWhy::Mismatch,
            Outcome::Unresolved(Reason::ExistingIncomplete { coverage }),
        ),
        ExistingCheck::Uncertain { quality } => pending(
            job,
            PendingWhy::Mismatch,
            Outcome::Unresolved(Reason::ExistingUncertain { quality }),
        ),
        ExistingCheck::Inconclusive => {
            let outcome = Outcome::Unverified(Reason::TooFewCues);
            if settings.force {
                pending(job, PendingWhy::Forced, outcome)
            } else {
                LocalResult::Done(done(outcome))
            }
        }
        ExistingCheck::NoReference => {
            let outcome = Outcome::Unverified(Reason::NoReference);
            if settings.force {
                pending(job, PendingWhy::Forced, outcome)
            } else {
                LocalResult::Done(done(outcome))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(tag: &str, files: &[&str]) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir()
            .join(format!("subplease-local-{tag}-{}", std::process::id()))
            .join("[Judas] Show (2025)");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for f in files {
            fs::write(dir.join(f), "x").unwrap();
        }
        (dir.join("[Judas] Show - S01E01.mkv"), dir)
    }

    fn names(video: &Path) -> Vec<(String, Option<&'static str>, bool)> {
        sidecars(video)
            .into_iter()
            .map(|s| {
                let name = s.path.file_name().unwrap().to_string_lossy().into_owned();
                (name, s.language.map(|l| l.suffix), s.variant)
            })
            .collect()
    }

    #[test]
    fn finds_sidecars_and_prefers_the_main_file() {
        // No two names differ only by case, so this also holds on the
        // case-insensitive file systems of macOS and Windows.
        let (video, dir) = fixture(
            "main",
            &[
                "[Judas] Show - S01E01.id.ass",
                "[Judas] Show - S01E01.id.srt",
                "[Judas] Show - S01E01.en.forced.srt",
                "[Judas] Show - S01E01.en.srt",
                "[Judas] Show - S01E01.srt",
                "[Judas] Show - S01E01.forced.srt",
                "[Judas] Show - S01E01.id.srt.orig",
                "[Judas] Show - S01E01v2.id.srt",
            ],
        );
        assert_eq!(
            names(&video),
            vec![
                ("[Judas] Show - S01E01.en.srt".into(), Some("en"), false),
                ("[Judas] Show - S01E01.id.srt".into(), Some("id"), false),
                ("[Judas] Show - S01E01.srt".into(), None, false),
                ("[Judas] Show - S01E01.id.ass".into(), Some("id"), false),
                (
                    "[Judas] Show - S01E01.en.forced.srt".into(),
                    Some("en"),
                    true
                ),
            ]
        );
        let id = lang::parse_language("id").unwrap();
        let en = lang::parse_language("en").unwrap();
        assert_eq!(
            existing_subtitle(&video, id),
            Some(dir.join("[Judas] Show - S01E01.id.srt"))
        );
        assert_eq!(
            existing_subtitle(&video, en),
            Some(dir.join("[Judas] Show - S01E01.en.srt"))
        );
        assert_eq!(
            destination(&video, id, "srt"),
            dir.join("[Judas] Show - S01E01.id.srt")
        );
        fs::remove_file(dir.join("[Judas] Show - S01E01.en.srt")).unwrap();
        assert_eq!(
            existing_subtitle(&video, en),
            None,
            "a forced variant is not the main subtitle"
        );
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn other_spellings_of_the_language_are_recognised() {
        let (video, dir) = fixture(
            "spelling",
            &[
                "[Judas] Show - S01E01.IND.ass",
                "[Judas] Show - S01E01.ID.srt",
            ],
        );
        let id = lang::parse_language("id").unwrap();
        assert_eq!(
            existing_subtitle(&video, id),
            Some(dir.join("[Judas] Show - S01E01.ID.srt")),
            ".srt is preferred"
        );
        let _ = fs::remove_dir_all(dir.parent().unwrap());
    }
}
