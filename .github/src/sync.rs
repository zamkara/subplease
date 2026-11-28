//! Timing alignment between a candidate subtitle and reference evidence.
//!
//! The reference is a cue timeline that is known to belong to the video,
//! usually an embedded subtitle track. Alignment works on cue onsets:
//!
//! 1. For each plausible time scale (frame-rate conversions), every pair of
//!    candidate/reference onsets within [`MAX_OFFSET_MS`] votes for an offset
//!    bin. The strongest bin gives a coarse transform.
//! 2. Matched onset pairs are refined with a least-squares fit.
//! 3. When a single linear transform leaves parts unmatched, a piecewise
//!    transform is tried (cuts, inserted scenes, ad breaks).
//!
//! Quality is the F1 score of onsets matched within [`MATCH_TOLERANCE_MS`],
//! plus a per-section coverage check so a subtitle that matches only part
//! of the episode is not accepted.

use crate::subtitle::{Cue, Timeline};
use std::collections::HashMap;
use std::fmt;

/// Largest constant offset searched, in milliseconds.
pub const MAX_OFFSET_MS: i64 = 600_000;
/// Onset distance treated as a match after alignment.
pub const MATCH_TOLERANCE_MS: i64 = 400;
const BIN_MS: i64 = 100;
/// Offsets below this are timing noise between independent timers.
pub const MIN_CORRECTION_MS: f64 = 200.0;
/// Minimum cues on each side for any conclusion.
pub const MIN_CUES: usize = 20;
/// Maximum cues on either side. Alignment cost grows with cue density;
/// real dialogue tracks stay far below this (a long film has ~2,000).
pub const MAX_CUES: usize = 6_000;

/// Frame-rate conversion ratios that occur in practice.
const SCALES: [f64; 7] = [
    1.0,
    25.0 / 23.976,
    23.976 / 25.0,
    25.0 / 24.0,
    24.0 / 25.0,
    24.0 / 23.976,
    23.976 / 24.0,
];

/// A linear map `t' = scale * t + offset` in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Linear {
    pub scale: f64,
    pub offset_ms: f64,
}

impl Linear {
    pub const IDENTITY: Self = Self {
        scale: 1.0,
        offset_ms: 0.0,
    };

    pub fn apply(&self, t: i64) -> i64 {
        (self.scale * t as f64 + self.offset_ms).round() as i64
    }
}

/// A transform applied to candidate cue times.
#[derive(Debug, Clone, PartialEq)]
pub enum Transform {
    Identity,
    Linear(Linear),
    /// Segments sorted by `from_ms` (candidate time where each begins).
    Piecewise(Vec<(i64, Linear)>),
}

impl Transform {
    fn segment(&self, t: i64) -> Linear {
        match self {
            Self::Identity => Linear::IDENTITY,
            Self::Linear(l) => *l,
            Self::Piecewise(parts) => parts
                .iter()
                .rev()
                .find(|(from, _)| t >= *from)
                .or(parts.first())
                .map_or(Linear::IDENTITY, |(_, l)| *l),
        }
    }

    pub fn apply(&self, t: i64) -> i64 {
        self.segment(t).apply(t)
    }

    /// Map a whole cue with the segment chosen by its start, so a cue is
    /// never split across segments.
    pub fn apply_cue(&self, cue: Cue) -> Cue {
        let l = self.segment(cue.start);
        Cue {
            start: l.apply(cue.start),
            end: l.apply(cue.end),
        }
    }

    pub fn is_identity(&self) -> bool {
        matches!(self, Self::Identity)
    }
}

impl fmt::Display for Transform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let one = |f: &mut fmt::Formatter<'_>, l: &Linear| {
            write!(f, "{:+.3}s", l.offset_ms / 1000.0)?;
            if (l.scale - 1.0).abs() > 1e-6 {
                write!(f, " ×{:.5}", l.scale)?;
            }
            Ok(())
        };
        match self {
            Self::Identity => f.write_str("+0.000s"),
            Self::Linear(l) => one(f, l),
            Self::Piecewise(parts) => {
                for (i, (from, l)) in parts.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "@{}s ", from / 1000)?;
                    one(f, l)?;
                }
                Ok(())
            }
        }
    }
}

/// Result of aligning a candidate to a reference.
#[derive(Debug, Clone, PartialEq)]
pub struct Alignment {
    pub transform: Transform,
    /// F1 of matched onsets, 0..=1.
    pub quality: f64,
    /// Fraction of reference cues with a matching candidate cue.
    pub reference_coverage: f64,
    /// Lowest coverage over the populated sections of the reference.
    pub weakest_section: f64,
    /// Same as `quality` but without any transform (as the file is now).
    pub quality_as_is: f64,
}

/// Verdict thresholds, calibrated by `tests::calibration_margins` on
/// synthetic cross-language pairs and unrelated episodes of identical
/// length (see `.github/docs/ALGORITHM.md` for the limits of that evidence).
pub mod thresholds {
    /// At or above: the subtitle belongs to the video.
    pub const ACCEPT: f64 = 0.55;
    /// Below: the subtitle does not belong to the video.
    pub const REJECT: f64 = 0.40;
    /// A matching subtitle must cover every section at least this well.
    pub const SECTION_MIN: f64 = 0.25;
    /// Two candidates for the same episode agree at or above this.
    pub const AGREE: f64 = 0.60;
    /// Two candidates aligned as-is at or above this are copies of one file.
    pub const COPY: f64 = 0.97;
}

/// Classification of an alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Match,
    /// Matches overall but leaves a section uncovered.
    Incomplete,
    Uncertain,
    Mismatch,
}

impl Alignment {
    pub fn verdict(&self) -> Verdict {
        if self.quality < thresholds::REJECT {
            Verdict::Mismatch
        } else if self.quality < thresholds::ACCEPT {
            Verdict::Uncertain
        } else if self.weakest_section < thresholds::SECTION_MIN {
            Verdict::Incomplete
        } else {
            Verdict::Match
        }
    }
}

fn nearest(sorted: &[i64], t: i64) -> Option<i64> {
    let i = sorted.partition_point(|&x| x < t);
    let after = sorted.get(i).copied();
    let before = i.checked_sub(1).and_then(|j| sorted.get(j)).copied();
    match (before, after) {
        (Some(b), Some(a)) => Some(if t - b <= a - t { b } else { a }),
        (b, a) => b.or(a),
    }
}

fn count_matches(from: &[i64], to: &[i64], tolerance: i64) -> usize {
    from.iter()
        .filter(|&&t| nearest(to, t).is_some_and(|n| (n - t).abs() <= tolerance))
        .count()
}

fn f1(a: usize, a_total: usize, b: usize, b_total: usize) -> f64 {
    if a_total == 0 || b_total == 0 {
        return 0.0;
    }
    let p = a as f64 / a_total as f64;
    let r = b as f64 / b_total as f64;
    if p + r == 0.0 {
        0.0
    } else {
        2.0 * p * r / (p + r)
    }
}

/// Onset F1 between reference starts and transformed candidate starts.
fn score(reference: &[i64], mapped: &[i64]) -> (f64, f64) {
    let mut sorted = mapped.to_vec();
    sorted.sort_unstable();
    let c = count_matches(&sorted, reference, MATCH_TOLERANCE_MS);
    let r = count_matches(reference, &sorted, MATCH_TOLERANCE_MS);
    (
        f1(c, sorted.len(), r, reference.len()),
        r as f64 / reference.len().max(1) as f64,
    )
}

/// Coarse search: best (scale, offset) by onset-difference voting.
fn vote(reference: &[i64], candidate: &[i64], scales: &[f64]) -> Option<(Linear, usize)> {
    let mut best: Option<(Linear, usize)> = None;
    for &scale in scales {
        let mut bins: HashMap<i64, usize> = HashMap::new();
        for &c in candidate {
            let target = (c as f64 * scale) as i64;
            let lo = reference.partition_point(|&r| r < target.saturating_sub(MAX_OFFSET_MS));
            let hi = reference.partition_point(|&r| r <= target.saturating_add(MAX_OFFSET_MS));
            for &r in reference.get(lo..hi).unwrap_or(&[]) {
                *bins
                    .entry(r.saturating_sub(target).div_euclid(BIN_MS))
                    .or_default() += 1;
            }
        }
        for &bin in bins.keys() {
            let total: usize = (bin - 2..=bin + 2)
                .map(|b| bins.get(&b).copied().unwrap_or(0))
                .sum();
            let better = best.is_none_or(|(_, v)| total > v);
            if better {
                let offset_ms = (bin * BIN_MS + BIN_MS / 2) as f64;
                best = Some((Linear { scale, offset_ms }, total));
            }
        }
    }
    best
}

/// Least-squares refinement over matched onset pairs.
fn refine(reference: &[i64], candidate: &[i64], start: Linear, fit_scale: bool) -> Linear {
    let mut current = start;
    for tolerance in [700, 400, 250] {
        let pairs: Vec<(f64, f64)> = candidate
            .iter()
            .filter_map(|&c| {
                let t = current.apply(c);
                let n = nearest(reference, t)?;
                ((n - t).abs() <= tolerance).then_some((c as f64, n as f64))
            })
            .collect();
        if pairs.len() < MIN_CUES / 2 {
            return current;
        }
        let n = pairs.len() as f64;
        if fit_scale {
            let mx = pairs.iter().map(|p| p.0).sum::<f64>() / n;
            let my = pairs.iter().map(|p| p.1).sum::<f64>() / n;
            let sxx: f64 = pairs.iter().map(|p| (p.0 - mx).powi(2)).sum();
            let sxy: f64 = pairs.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
            if sxx > 0.0 {
                let scale = (sxy / sxx).clamp(current.scale - 0.002, current.scale + 0.002);
                current = Linear {
                    scale,
                    offset_ms: my - scale * mx,
                };
                continue;
            }
        }
        // Median residual: robust to the occasional mismatched pair.
        let mut residuals: Vec<f64> = pairs.iter().map(|(c, r)| r - current.scale * c).collect();
        residuals.sort_by(f64::total_cmp);
        if let Some(&median) = residuals.get(residuals.len() / 2) {
            current.offset_ms = median;
        }
    }
    current
}

/// Turn a fitted linear map into the simplest equivalent transform.
fn simplify(l: Linear, first_ms: i64, span_ms: i64) -> Transform {
    let scale_effect = (l.scale - 1.0).abs() * span_ms as f64;
    if scale_effect < MIN_CORRECTION_MS {
        // Fold the small scale into an offset that is exact at the middle
        // of the subtitle.
        let middle = first_ms as f64 + span_ms as f64 / 2.0;
        let offset = l.offset_ms + (l.scale - 1.0) * middle;
        if offset.abs() < MIN_CORRECTION_MS {
            Transform::Identity
        } else {
            Transform::Linear(Linear {
                scale: 1.0,
                offset_ms: offset.round(),
            })
        }
    } else {
        Transform::Linear(Linear {
            scale: l.scale,
            offset_ms: l.offset_ms.round(),
        })
    }
}

/// Coverage of reference cues per section (tenths of the reference span).
fn weakest_section(reference: &[i64], mapped: &[i64]) -> f64 {
    let (Some(&first), Some(&last)) = (reference.first(), reference.last()) else {
        return 0.0;
    };
    let span = (last - first).max(1);
    let mut sorted = mapped.to_vec();
    sorted.sort_unstable();
    let mut sections = [(0usize, 0usize); 10];
    for &r in reference {
        let i = usize::try_from((r - first) * 10 / span).unwrap_or(0).min(9);
        if let Some(s) = sections.get_mut(i) {
            s.0 += 1;
            if nearest(&sorted, r).is_some_and(|n| (n - r).abs() <= MATCH_TOLERANCE_MS) {
                s.1 += 1;
            }
        }
    }
    sections
        .iter()
        .filter(|(total, _)| *total >= 5)
        .map(|(total, hit)| *hit as f64 / *total as f64)
        .fold(1.0, f64::min)
}

/// Piecewise alignment: local offsets per window of candidate cues, merged
/// into stable runs.
fn piecewise(reference: &[i64], candidate: &[i64], scale: f64) -> Option<Transform> {
    const WINDOW: usize = 24;
    const MIN_RUN: usize = 15;
    if candidate.len() < 2 * MIN_RUN {
        return None;
    }
    // Local offset around every STEP-th cue; neighbours share the result.
    const STEP: usize = 3;
    let mut local: Vec<Option<f64>> = Vec::with_capacity(candidate.len());
    for i in 0..candidate.len() {
        if i % STEP != 0 {
            let previous = local.last().copied().flatten();
            local.push(previous);
            continue;
        }
        let lo = i.saturating_sub(WINDOW / 2);
        let hi = (lo + WINDOW).min(candidate.len());
        let window = candidate.get(lo..hi)?;
        let found = vote(reference, window, &[scale]).and_then(|(l, votes)| {
            (votes * 2 >= window.len()).then(|| refine(reference, window, l, false).offset_ms)
        });
        local.push(found);
    }
    // Group consecutive cues with consistent offsets into runs.
    let mut runs: Vec<(usize, usize, f64)> = Vec::new();
    for (i, off) in local.iter().enumerate() {
        let Some(off) = *off else { continue };
        match runs.last_mut() {
            Some((_, end, value)) if (*value - off).abs() <= 300.0 && *end + 3 >= i => {
                *end = i;
            }
            _ => runs.push((i, i, off)),
        }
    }
    runs.retain(|(s, e, _)| e - s + 1 >= MIN_RUN);
    // Merge neighbours that ended up with the same offset.
    let mut merged: Vec<(usize, usize, f64)> = Vec::new();
    for run in runs {
        match merged.last_mut() {
            Some(last) if (last.2 - run.2).abs() <= 300.0 => last.1 = run.1,
            _ => merged.push(run),
        }
    }
    if merged.len() < 2 || merged.len() > 8 {
        return None;
    }
    let mut parts = Vec::new();
    for (k, (s, e, _)) in merged.iter().enumerate() {
        let slice = candidate.get(*s..=*e)?;
        let fitted = refine(
            reference,
            slice,
            Linear {
                scale,
                offset_ms: local.get(*s).copied().flatten()?,
            },
            false,
        );
        let from = if k == 0 {
            i64::MIN
        } else {
            let prev_end = merged
                .get(k - 1)
                .and_then(|p| candidate.get(p.1))
                .copied()?;
            let this_start = *candidate.get(*s)?;
            (prev_end + this_start) / 2
        };
        parts.push((from, fitted));
    }
    Some(Transform::Piecewise(parts))
}

fn evaluate(reference: &[i64], candidate: &[i64], transform: Transform) -> Alignment {
    let mapped: Vec<i64> = candidate.iter().map(|&c| transform.apply(c)).collect();
    let (quality, reference_coverage) = score(reference, &mapped);
    let (quality_as_is, _) = score(reference, candidate);
    Alignment {
        weakest_section: weakest_section(reference, &mapped),
        transform,
        quality,
        reference_coverage,
        quality_as_is,
    }
}

/// Align `candidate` to `reference`. Returns `None` when either side has
/// too few cues to support a conclusion, or more than [`MAX_CUES`].
pub fn align(reference: &Timeline, candidate: &Timeline) -> Option<Alignment> {
    let usable = |n: usize| (MIN_CUES..=MAX_CUES).contains(&n);
    if !usable(reference.len()) || !usable(candidate.len()) {
        return None;
    }
    let r = reference.starts();
    let c = candidate.starts();
    let span = candidate.last_end() - candidate.first_start();
    let (coarse, _) = vote(&r, &c, &SCALES)?;
    let fitted = refine(&r, &c, coarse, true);
    let linear = evaluate(&r, &c, simplify(fitted, candidate.first_start(), span));
    // An identity result must not hide a slightly better small offset that
    // the noise floor rejected; but a real correction must beat identity.
    let as_is = evaluate(&r, &c, Transform::Identity);
    let mut best = if !linear.transform.is_identity() && linear.quality <= as_is.quality + 0.02 {
        as_is
    } else {
        linear
    };
    if best.verdict() != Verdict::Match
        && let Some(pw) = piecewise(&r, &c, fitted.scale)
    {
        let alt = evaluate(&r, &c, pw);
        if alt.quality >= best.quality + 0.10 && alt.weakest_section >= best.weakest_section {
            best = alt;
        }
    }
    Some(best)
}

/// Agreement between two candidate subtitles for the same episode. Uses the
/// same alignment, so two copies with different offsets still agree.
pub fn agreement(a: &Timeline, b: &Timeline) -> f64 {
    align(a, b).map_or(0.0, |x| x.quality)
}

#[cfg(test)]
pub mod testing {
    //! Deterministic synthetic timelines for tests and calibration.
    use crate::subtitle::{Cue, Timeline};

    /// Small deterministic PRNG (SplitMix64).
    pub struct Rng(pub u64);

    impl Rng {
        pub fn next_u64(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
            lo + (self.next_u64() % (hi - lo + 1) as u64) as i64
        }

        pub fn chance(&mut self, percent: u64) -> bool {
            self.next_u64() % 100 < percent
        }
    }

    /// A dialogue track for an episode of `length_ms`, with realistic gaps
    /// and cue durations.
    pub fn episode(seed: u64, length_ms: i64) -> Vec<Cue> {
        let mut rng = Rng(seed);
        let mut t = rng.range(2_000, 30_000);
        let mut cues = Vec::new();
        while t < length_ms - 5_000 {
            let duration = rng.range(900, 5_500);
            cues.push(Cue {
                start: t,
                end: t + duration,
            });
            // Mostly short gaps, sometimes long silent scenes.
            let gap = if rng.chance(8) {
                rng.range(8_000, 45_000)
            } else {
                rng.range(80, 3_500)
            };
            t += duration + gap;
        }
        cues
    }

    /// Simulate an independent translation of the same episode: timers
    /// jitter boundaries, merge and split lines, and drop some cues.
    pub fn translate(cues: &[Cue], seed: u64) -> Vec<Cue> {
        let mut rng = Rng(seed);
        let mut out: Vec<Cue> = Vec::new();
        let mut i = 0;
        while let Some(&c) = cues.get(i) {
            i += 1;
            if rng.chance(5) {
                continue;
            }
            let jitter = rng.range(-180, 180);
            let mut cue = Cue {
                start: c.start + jitter,
                end: c.end + rng.range(-180, 180),
            };
            if rng.chance(10)
                && let Some(next) = cues.get(i)
            {
                cue.end = next.end;
                i += 1;
            }
            if rng.chance(8) && cue.end - cue.start > 2_000 {
                let mid = (cue.start + cue.end) / 2;
                out.push(Cue {
                    start: cue.start,
                    end: mid,
                });
                cue.start = mid + 40;
            }
            out.push(cue);
        }
        out
    }

    pub fn shifted(cues: &[Cue], scale: f64, offset: i64) -> Vec<Cue> {
        cues.iter()
            .map(|c| Cue {
                start: (c.start as f64 * scale) as i64 + offset,
                end: (c.end as f64 * scale) as i64 + offset,
            })
            .collect()
    }

    pub fn timeline(cues: Vec<Cue>) -> Timeline {
        Timeline::new(cues)
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    const EPISODE: i64 = 24 * 60_000;

    fn pair(seed: u64) -> (Timeline, Vec<Cue>) {
        let base = episode(seed, EPISODE);
        let reference = timeline(base.clone());
        (reference, translate(&base, seed ^ 0xABCD))
    }

    #[test]
    fn same_episode_in_sync_is_identity_match() {
        for seed in 1..=20 {
            let (reference, cand) = pair(seed);
            let a = align(&reference, &timeline(cand)).unwrap();
            assert_eq!(a.verdict(), Verdict::Match, "seed {seed}: {a:?}");
            assert!(a.transform.is_identity(), "seed {seed}: {}", a.transform);
        }
    }

    #[test]
    fn detects_one_second_offset() {
        for seed in 1..=20 {
            let (reference, cand) = pair(seed);
            let late = timeline(shifted(&cand, 1.0, 1000));
            let a = align(&reference, &late).unwrap();
            assert_eq!(a.verdict(), Verdict::Match, "seed {seed}");
            match a.transform {
                Transform::Linear(l) => {
                    assert!((l.offset_ms + 1000.0).abs() < 120.0, "seed {seed}: {l:?}");
                    assert_eq!(l.scale, 1.0);
                }
                other => panic!("seed {seed}: {other:?}"),
            }
            assert!(
                a.quality_as_is < thresholds::REJECT,
                "1 s late must not pass as-is"
            );
        }
    }

    #[test]
    fn detects_frame_rate_drift() {
        for seed in 1..=10 {
            let (reference, cand) = pair(seed);
            let drifted = timeline(shifted(&cand, 23.976 / 25.0, 2_500));
            let a = align(&reference, &drifted).unwrap();
            assert_eq!(a.verdict(), Verdict::Match, "seed {seed}: {a:?}");
            let Transform::Linear(l) = a.transform else {
                panic!("seed {seed}: {:?}", a.transform)
            };
            assert!(
                (l.scale - 25.0 / 23.976).abs() < 0.001,
                "seed {seed}: {l:?}"
            );
        }
    }

    #[test]
    fn rejects_unrelated_episode_of_same_length() {
        let mut worst: f64 = 0.0;
        for seed in 1..=60 {
            let reference = timeline(episode(seed, EPISODE));
            let other = timeline(translate(&episode(seed + 1000, EPISODE), seed));
            let a = align(&reference, &other).unwrap();
            worst = worst.max(a.quality);
            assert_eq!(a.verdict(), Verdict::Mismatch, "seed {seed}: {a:?}");
        }
        assert!(
            worst < thresholds::REJECT - 0.05,
            "margin too small: {worst}"
        );
    }

    #[test]
    fn piecewise_fixes_inserted_scene() {
        for seed in 1..=10 {
            let (reference, cand) = pair(seed);
            // The candidate's release lacks a 40 s scene at the midpoint.
            let cut = EPISODE / 2;
            let edited: Vec<Cue> = cand
                .iter()
                .map(|c| {
                    if c.start >= cut {
                        Cue {
                            start: c.start - 40_000,
                            end: c.end - 40_000,
                        }
                    } else {
                        *c
                    }
                })
                .collect();
            let a = align(&reference, &timeline(edited)).unwrap();
            assert_eq!(a.verdict(), Verdict::Match, "seed {seed}: {a:?}");
            assert!(
                matches!(a.transform, Transform::Piecewise(_)),
                "seed {seed}: {}",
                a.transform
            );
        }
    }

    #[test]
    fn flags_incomplete_coverage() {
        let mut flagged = 0;
        for seed in 1..=10 {
            let (reference, cand) = pair(seed);
            // Only the first 70 % of the episode is subtitled.
            let partial: Vec<Cue> = cand
                .into_iter()
                .filter(|c| c.start < EPISODE * 7 / 10)
                .collect();
            let a = align(&reference, &timeline(partial)).unwrap();
            assert_ne!(a.verdict(), Verdict::Match, "seed {seed}: {a:?}");
            flagged += 1;
        }
        assert_eq!(flagged, 10);
    }

    #[test]
    fn retimed_result_is_stable() {
        let (reference, cand) = pair(7);
        let late = timeline(shifted(&cand, 1.0, 1000));
        let a = align(&reference, &late).unwrap();
        let fixed: Vec<Cue> = late
            .cues()
            .iter()
            .map(|&c| a.transform.apply_cue(c))
            .collect();
        let again = align(&reference, &timeline(fixed)).unwrap();
        assert!(again.transform.is_identity(), "{}", again.transform);
        assert_eq!(again.verdict(), Verdict::Match);
    }

    #[test]
    fn too_few_cues_gives_no_conclusion() {
        let short = timeline(episode(1, 60_000));
        let (reference, _) = pair(1);
        assert!(short.len() < MIN_CUES);
        assert!(align(&reference, &short).is_none());
    }

    #[test]
    fn oversized_timelines_are_refused_quickly() {
        let dense: Vec<Cue> = (0..20_000)
            .map(|i| Cue {
                start: i * 500,
                end: i * 500 + 400,
            })
            .collect();
        let (reference, _) = pair(1);
        let started = std::time::Instant::now();
        assert!(align(&reference, &timeline(dense.clone())).is_none());
        assert!(align(&timeline(dense), &reference).is_none());
        assert!(started.elapsed().as_secs() < 1);
    }

    #[test]
    fn transform_display() {
        assert_eq!(
            Transform::Linear(Linear {
                scale: 1.0,
                offset_ms: -1000.0
            })
            .to_string(),
            "-1.000s"
        );
        assert_eq!(Transform::Identity.to_string(), "+0.000s");
    }
}

#[cfg(test)]
mod calibration {
    use super::testing::*;
    use super::*;

    /// Quality distributions over many seeds and episode lengths. Matching
    /// pairs simulate independent translations; non-matching pairs are
    /// different episodes of exactly the same length. Run with
    /// `cargo test calibration -- --nocapture` to see the numbers.
    #[test]
    fn calibration_margins() {
        let mut matches = Vec::new();
        let mut mismatches = Vec::new();
        for (k, minutes) in [12i64, 24, 45].into_iter().enumerate() {
            let len = minutes * 60_000;
            for seed in 0..40u64 {
                let s = seed + 1000 * k as u64;
                let base = episode(s, len);
                let reference = timeline(base.clone());
                if let Some(a) = align(&reference, &timeline(translate(&base, s ^ 0x55))) {
                    matches.push(a.quality);
                }
                let other = timeline(translate(&episode(s + 500, len), s));
                if let Some(a) = align(&reference, &other) {
                    mismatches.push(a.quality);
                }
            }
        }
        let min_match = matches.iter().copied().fold(1.0, f64::min);
        let max_mismatch = mismatches.iter().copied().fold(0.0, f64::max);
        println!(
            "calibration: {} matching pairs, min quality {min_match:.3}; {} unrelated pairs, max quality {max_mismatch:.3}",
            matches.len(),
            mismatches.len()
        );
        assert_eq!(matches.len(), 120);
        assert!(
            min_match >= thresholds::ACCEPT + 0.05,
            "matching pairs too close to ACCEPT: {min_match}"
        );
        assert!(
            max_mismatch <= thresholds::REJECT - 0.05,
            "unrelated pairs too close to REJECT: {max_mismatch}"
        );
    }
}
