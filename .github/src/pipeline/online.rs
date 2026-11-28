//! Online phase: find the SubSource title, download candidates within a
//! budget, decide per video, and write verified results.

use super::{Pending, PendingWhy, Settings, Ui};
use crate::api::models::SubtitleInfo;
use crate::api::transport::Transport;
use crate::api::{ApiError, Client};
use crate::archive;
use crate::fsio;
use crate::i18n::Msg;
use crate::matching::{self, Candidate, Decision, Evidence, Rejection, Scope, TitleChoice};
use crate::media::name::{EpisodeId, Kind, entry_identity};
use crate::report::{self, Item, Outcome, Reason};
use crate::subtitle::{Subtitle, Timeline};
use crate::sync::{self, Verdict};
use std::collections::BTreeMap;
use std::fs;

/// Downloads allowed for a group of `n` videos. Each costs one request.
fn budget(n: usize) -> usize {
    (8 + 4 * n).min(160)
}

/// Videos sharing a title and season, searched together.
pub struct Group {
    pub titles: Vec<String>,
    pub year: Option<u16>,
    pub season: Option<u32>,
    pub movie: bool,
    pub items: Vec<Pending>,
}

/// Group pending jobs. Jobs without a usable identity are returned as
/// finished items.
pub fn group(pending: Vec<Pending>) -> (Vec<Group>, Vec<Item>) {
    let mut groups: BTreeMap<(String, Option<u32>, bool, Option<u16>), Group> = BTreeMap::new();
    let mut failed = Vec::new();
    for p in pending {
        let mut titles = p.job.parsed.titles.clone();
        for t in &p.job.folder_titles {
            if !titles
                .iter()
                .any(|x| matching::normalize_title(x) == matching::normalize_title(t))
            {
                titles.push(t.clone());
            }
        }
        let (season, movie) = match &p.job.parsed.kind {
            Kind::Episode(id) => (id.season, false),
            Kind::Movie => (None, true),
            Kind::SeasonPack(_) | Kind::Special => {
                failed.push(p.finish_with(Outcome::Unresolved(Reason::NoIdentity)));
                continue;
            }
        };
        let Some(primary) = titles
            .first()
            .map(|t| matching::normalize_title(t))
            .filter(|t| !t.is_empty())
        else {
            failed.push(p.finish_with(Outcome::Unresolved(Reason::NoIdentity)));
            continue;
        };
        let year = p.job.parsed.year;
        let g = groups
            .entry((primary, season, movie, year))
            .or_insert_with(|| Group {
                titles: titles.clone(),
                year: p.job.parsed.year,
                season,
                movie,
                items: Vec::new(),
            });
        g.items.push(p);
    }
    (groups.into_values().collect(), failed)
}

fn episode_of(p: &Pending) -> Option<EpisodeId> {
    match &p.job.parsed.kind {
        Kind::Episode(id) => Some(id.clone()),
        _ => None,
    }
}

/// Label of an archive entry, with the group's season filled in.
fn normalize_label(label: Option<EpisodeId>, season: Option<u32>) -> Option<EpisodeId> {
    label.map(|mut l| {
        if l.season.is_none() {
            l.season = season;
        }
        l
    })
}

struct Evaluated {
    candidates: Vec<Vec<Candidate>>,
    /// Timelines labelled per episode, for mislabel detection.
    labelled: BTreeMap<EpisodeId, Vec<Timeline>>,
}

/// Process one group. Returns finished items, or a fatal API error that
/// should stop the run (the group's items are finished either way).
pub fn process<T: Transport>(
    client: &mut Client<T>,
    group: Group,
    settings: &Settings,
    ui: &Ui,
) -> (Vec<Item>, Option<ApiError>) {
    let fail_all = |items: Vec<Pending>, reason: Reason| -> Vec<Item> {
        items
            .into_iter()
            .map(|p| p.finish_unresolved(reason.clone()))
            .collect()
    };
    let display_title = group.titles.first().cloned().unwrap_or_default();
    ui.info(&ui.l.fmt(
        Msg::RunSearching,
        &[("title", &display_title), ("count", &group.items.len())],
    ));

    // 1. Title.
    let mut choice = TitleChoice::NoTitle;
    for query in &group.titles {
        match client.search(query) {
            Ok(results) => {
                choice = matching::select_title(
                    &results,
                    &group.titles,
                    group.year,
                    group.season,
                    group.movie,
                );
                if let TitleChoice::Found(t) = &choice {
                    ui.verbose(&ui.l.fmt(
                        Msg::VerboseTitle,
                        &[("query", query), ("title", &t.title), ("id", &t.id)],
                    ));
                    break;
                }
            }
            Err(e) => {
                let fatal = e.is_fatal() || matches!(e, ApiError::Network(_) | ApiError::Timeout);
                return (
                    fail_all(group.items, Reason::Api(e.clone())),
                    fatal.then_some(e),
                );
            }
        }
    }
    let title = match choice {
        TitleChoice::Found(t) => t,
        TitleChoice::NoTitle => {
            return (
                fail_all(
                    group.items,
                    Reason::TitleNotFound {
                        title: display_title,
                    },
                ),
                None,
            );
        }
        TitleChoice::NoSeason { available } => {
            let season = group.season.unwrap_or(1);
            return (
                fail_all(
                    group.items,
                    Reason::SeasonNotFound {
                        title: display_title,
                        season,
                        available,
                    },
                ),
                None,
            );
        }
        TitleChoice::Ambiguous(count) => {
            return (
                fail_all(
                    group.items,
                    Reason::TitleAmbiguous {
                        title: display_title,
                        count,
                    },
                ),
                None,
            );
        }
    };

    // 2. Listings.
    let listings = match client.subtitles(title.id, settings.language.api_name) {
        Ok(l) => l,
        Err(e) => {
            let fatal = e.is_fatal() || matches!(e, ApiError::Network(_) | ApiError::Timeout);
            return (
                fail_all(group.items, Reason::Api(e.clone())),
                fatal.then_some(e),
            );
        }
    };
    ui.verbose(
        &ui.l
            .fmt(Msg::VerboseListings, &[("count", &listings.len())]),
    );
    if listings.is_empty() {
        let language = settings.language.english_name.to_owned();
        return (fail_all(group.items, Reason::NoListings { language }), None);
    }

    // 3. Download and evaluate in priority order.
    let (evaluated, fatal) = collect(client, &group, &listings, settings, ui);

    // 4. Decide and write.
    let mut items = Vec::new();
    for (k, pending) in group.items.into_iter().enumerate() {
        let candidates = evaluated
            .candidates
            .get(k)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let own = episode_of(&pending).map(|e| normalize_label(Some(e), group.season));
        let others: Vec<&Timeline> = evaluated
            .labelled
            .iter()
            .filter(|(label, _)| own.as_ref().is_some_and(|o| o.as_ref() != Some(*label)))
            .flat_map(|(_, t)| t.iter())
            .collect();
        let decision = matching::decide(&pending.job.facts, candidates, &others);
        if settings.verbose {
            for c in candidates {
                let detail = match &pending.job.facts.reference {
                    Some(r) => r.align(c.timeline()).map_or("-".to_owned(), |(a, track)| {
                        format!("{:.0}% {} ({track})", a.quality * 100.0, a.transform)
                    }),
                    None => format!("{} cues", c.timeline().len()),
                };
                ui.verbose(&ui.l.fmt(
                    Msg::VerboseCandidate,
                    &[
                        ("id", &c.subtitle_id),
                        ("release", &c.release),
                        ("entry", &c.entry),
                        ("detail", &detail),
                    ],
                ));
            }
        }
        items.push(apply(
            pending,
            decision,
            candidates,
            settings,
            fatal.as_ref(),
        ));
    }
    (items, fatal)
}

/// Download listings in priority order until every video is settled or the
/// budget is spent.
fn collect<T: Transport>(
    client: &mut Client<T>,
    group: &Group,
    listings: &[SubtitleInfo],
    settings: &Settings,
    ui: &Ui,
) -> (Evaluated, Option<ApiError>) {
    let n = group.items.len();
    let mut ev = Evaluated {
        candidates: vec![Vec::new(); n],
        labelled: BTreeMap::new(),
    };
    let scopes: Vec<Scope> = listings.iter().map(matching::listing_scope).collect();
    let episodes: Vec<Option<EpisodeId>> = group.items.iter().map(episode_of).collect();

    // Which videos each listing may serve.
    let serves = |i: usize| -> Vec<usize> {
        (0..n)
            .filter(
                |&k| match (scopes.get(i), episodes.get(k).and_then(Option::as_ref)) {
                    (_, None) => true,
                    (Some(Scope::Episode(id)), Some(v)) => v.accepts(
                        &normalize_label(Some(id.clone()), group.season)
                            .unwrap_or_else(|| id.clone()),
                    ),
                    _ => true,
                },
            )
            .collect()
    };
    let mut order: Vec<(usize, (u8, i32))> = (0..listings.len())
        .filter_map(|i| {
            let served = serves(i);
            let best = served
                .iter()
                .filter_map(|&k| group.items.get(k))
                .map(|p| {
                    listings
                        .get(i)
                        .map_or(0, |l| matching::release_score(l, &p.job.parsed.release))
                })
                .max()?;
            let tier = match scopes.get(i) {
                Some(Scope::Episode(_)) => 0,
                Some(Scope::Pack) => 1,
                _ => 2,
            };
            Some((i, (tier, -best)))
        })
        .collect();
    order.sort_by_key(|(i, key)| (*key, *i));

    let mut settled = vec![false; n];
    let mut downloads = 0;
    for (i, _) in order {
        if settled.iter().all(|s| *s) || downloads >= budget(n) {
            break;
        }
        let served = serves(i);
        if served
            .iter()
            .all(|&k| settled.get(k).copied().unwrap_or(true))
        {
            continue;
        }
        let Some(listing) = listings.get(i) else {
            continue;
        };
        downloads += 1;
        let bytes = match client.download(listing.id) {
            Ok(b) => b,
            Err(e) if e.is_fatal() || matches!(e, ApiError::Network(_) | ApiError::Timeout) => {
                return (ev, Some(e));
            }
            Err(e) => {
                ui.verbose(&ui.l.fmt(
                    Msg::VerboseArchiveError,
                    &[
                        ("id", &listing.id),
                        ("error", &report::api_error(&ui.l, &e)),
                    ],
                ));
                continue;
            }
        };
        let extracted = match archive::extract(&bytes, &format!("{}.srt", listing.id)) {
            Ok(x) => x,
            Err(e) => {
                ui.verbose(&ui.l.fmt(
                    Msg::VerboseArchiveError,
                    &[
                        ("id", &listing.id),
                        ("error", &report::archive_error(&ui.l, &e)),
                    ],
                ));
                continue;
            }
        };
        for (entry, why) in &extracted.skipped {
            ui.verbose(&ui.l.fmt(
                Msg::VerboseSkippedEntry,
                &[
                    ("id", &listing.id),
                    ("entry", entry),
                    ("reason", &report::skip_reason(&ui.l, why)),
                ],
            ));
        }
        let single = extracted.entries.len() == 1;
        let release = listing
            .release_names
            .first()
            .cloned()
            .unwrap_or_else(|| listing.id.to_string());
        for entry in &extracted.entries {
            let subtitle = match Subtitle::parse(&entry.data, settings.language.latin_script) {
                Ok(s) => s,
                Err(e) => {
                    ui.verbose(&ui.l.fmt(
                        Msg::VerboseUnparsedEntry,
                        &[
                            ("id", &listing.id),
                            ("entry", &entry.name),
                            ("reason", &report::parse_error(&ui.l, &e)),
                        ],
                    ));
                    continue;
                }
            };
            let mut label = entry_identity(&entry.name);
            if label.is_none()
                && single
                && let Some(Scope::Episode(id)) = scopes.get(i)
            {
                label = Some(id.clone());
            }
            let label = normalize_label(label, group.season);
            if let Some(l) = &label {
                let slot = ev.labelled.entry(l.clone()).or_default();
                if slot.len() < 2 {
                    slot.push(subtitle.timeline().clone());
                }
            }
            for &k in &served {
                let Some(p) = group.items.get(k) else {
                    continue;
                };
                let usable = match (episodes.get(k).and_then(Option::as_ref), &label) {
                    (None, _) => true,
                    (Some(v), Some(l)) => v.accepts(l),
                    // Unlabelled entries need a reference to be considered.
                    (Some(_), None) => p.job.facts.reference.is_some(),
                };
                if !usable {
                    continue;
                }
                let rank = matching::release_score(listing, &p.job.parsed.release);
                if let Some(list) = ev.candidates.get_mut(k) {
                    list.push(Candidate {
                        subtitle_id: listing.id,
                        release: release.clone(),
                        entry: entry.name.clone(),
                        label: label.clone(),
                        subtitle: subtitle.clone(),
                        rank,
                    });
                }
            }
        }
        for &k in &served {
            let (Some(p), Some(cands)) = (group.items.get(k), ev.candidates.get(k)) else {
                continue;
            };
            let done = match matching::decide(&p.job.facts, cands, &[]) {
                Decision::Accept {
                    evidence: Evidence::Reference { .. },
                    ..
                } => true,
                Decision::Accept {
                    evidence: Evidence::Consensus { agreeing },
                    ..
                } => agreeing >= 2,
                _ => false,
            };
            if let Some(s) = settled.get_mut(k) {
                *s = done;
            }
        }
    }
    (ev, None)
}

fn rejection_reason(r: Rejection, pending: &Pending) -> Reason {
    match r {
        Rejection::NoCandidates => {
            let episode = episode_of(pending)
                .map(|e| e.to_string())
                .unwrap_or_default();
            if episode_of(pending).is_some_and(|e| e.episodes.len() > 1) {
                Reason::DoubleEpisode { episode }
            } else {
                Reason::NoCandidates { episode }
            }
        }
        Rejection::DurationMismatch { checked } => Reason::DurationMismatch { count: checked },
        Rejection::BestAlignment {
            checked, quality, ..
        } => Reason::BestAlignment {
            count: checked,
            quality,
        },
        Rejection::LabelConflict => Reason::LabelConflict,
    }
}

/// Turn a decision into a finished item, writing files as needed.
fn apply(
    pending: Pending,
    decision: Decision,
    candidates: &[Candidate],
    settings: &Settings,
    fatal: Option<&ApiError>,
) -> Item {
    let (index, evidence, transform) = match decision {
        Decision::Accept {
            index,
            evidence,
            transform,
        } => (index, evidence, transform),
        Decision::Unverified { index, .. }
            if settings.accept_unverified && pending.why == PendingWhy::Missing =>
        {
            (index, Evidence::Unverified, sync::Transform::Identity)
        }
        Decision::Unverified { index, .. } => {
            let release = candidates
                .get(index)
                .map(|c| c.release.clone())
                .unwrap_or_default();
            return pending.finish_unresolved(Reason::UnverifiedCandidate { release });
        }
        Decision::Reject(Rejection::NoCandidates) if fatal.is_some() => {
            return pending.finish_unresolved(Reason::Stopped);
        }
        Decision::Reject(r) => {
            let reason = rejection_reason(r, &pending);
            return pending.finish_unresolved(reason);
        }
    };
    // Replacing an existing file needs reference evidence, except when the
    // old file is unreadable or the user forced a new search.
    let may_replace = matches!(
        (&pending.why, &evidence),
        (PendingWhy::Missing, _)
            | (_, Evidence::Reference { .. })
            | (
                PendingWhy::Unreadable(_) | PendingWhy::Forced,
                Evidence::Consensus { .. }
            )
    );
    let Some(candidate) = candidates.get(index) else {
        return pending.finish_unresolved(Reason::PostCheckFailed);
    };
    if !may_replace {
        let release = candidate.release.clone();
        return pending.finish_unresolved(Reason::UnverifiedCandidate { release });
    }
    let mut subtitle = candidate.subtitle.clone().into_player_format();
    if !transform.is_identity() {
        subtitle = subtitle.retimed(&|c| transform.apply_cue(c));
    }
    if let Some(reference) = &pending.job.facts.reference {
        let ok = reference
            .align(subtitle.timeline())
            .is_some_and(|(a, _)| a.verdict() == Verdict::Match && a.transform.is_identity());
        if !ok {
            return pending.finish_unresolved(Reason::PostCheckFailed);
        }
    }
    let dest =
        super::local::destination(&pending.job.path, settings.language, subtitle.extension());
    let release = candidate.release.clone();
    let existing = pending.job.existing.clone();
    if settings.dry_run {
        let outcome = match existing {
            Some(_) => Outcome::Replaced {
                release,
                evidence,
                backup: None,
            },
            None => Outcome::Downloaded { release, evidence },
        };
        return Item {
            path: dest,
            outcome,
        };
    }
    let backup = match &existing {
        Some(old) => match fsio::backup(old) {
            Ok(b) => Some(b),
            Err(e) => return pending.finish_unresolved(Reason::WriteFailed(e.to_string())),
        },
        None => None,
    };
    // Never overwrite any other file at the destination without a backup.
    if existing.as_ref() != Some(&dest)
        && dest.exists()
        && let Err(e) = fsio::backup(&dest)
    {
        return pending.finish_unresolved(Reason::WriteFailed(e.to_string()));
    }
    let bytes = subtitle.to_bytes();
    if let Err(e) = fsio::write_atomic(&dest, &bytes, 0o644) {
        return pending.finish_unresolved(Reason::WriteFailed(e.to_string()));
    }
    if fs::read(&dest).ok().as_deref() != Some(bytes.as_slice()) {
        return pending.finish_unresolved(Reason::PostCheckFailed);
    }
    if let Some(old) = &existing
        && old != &dest
    {
        // The previous file has a different extension; it is backed up.
        if let Err(e) = fs::remove_file(old) {
            return pending.finish_unresolved(Reason::WriteFailed(e.to_string()));
        }
    }
    let outcome = match backup {
        Some(b) => Outcome::Replaced {
            release,
            evidence,
            backup: Some(b),
        },
        None => Outcome::Downloaded { release, evidence },
    };
    Item {
        path: dest,
        outcome,
    }
}
