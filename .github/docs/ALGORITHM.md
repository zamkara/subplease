# Matching and synchronization

This document explains how subplease decides that a subtitle belongs to a video, how it corrects timing, and how far that evidence can be trusted.

## Timing reference

A *reference* is a cue timeline known to belong to the video:

- **Embedded tracks** (preferred) are read from Matroska files without external tools. All dialogue tracks are kept (up to 8: plain dialogue before closed captions, text before images), and a candidate is judged by the track it matches best; see "Observed on real files" below. Text tracks (SRT/ASS/WebVTT) give cue start and end from block timestamps and `BlockDuration`. For ASS, sign, song and karaoke styles and vector drawings are dropped, so only dialogue remains. PGS gives intervals from "show" and "clear" composition segments. Tracks flagged forced or named "Signs & Songs" are used only if nothing better exists. At least 20 cues are required.
- **Sidecar files** in another language (`video.en.srt`) are used only to verify an existing subtitle, never to retime one or to choose a download. A sidecar has no guaranteed relation to the video.

Video duration (Matroska `Duration`, MP4 `mvhd`, AVI `avih`) is a plausibility check only. Two episodes of one series often have the same length, so duration never proves identity.

## Alignment (`src/sync.rs`)

The input is two lists of cue onsets: reference `r` and candidate `c`.

1. **Coarse vote.** For each plausible scale `s` (1, 25/23.976, 24/23.976, 25/24 and their inverses), every pair `(c_i, r_j)` with `|r_j − s·c_i| ≤ 600 s` votes for the offset bin `round((r_j − s·c_i) / 100 ms)`. Votes are summed over five neighboring bins, and the strongest bin across all scales wins.
2. **Refinement.** Candidate onsets matched to a reference onset (within 700, then 400, then 250 ms) are fitted with least squares (scale and offset), or with the median residual when only the offset is fitted.
3. **Simplification.** If the scale changes the end of the episode by less than 200 ms, it is dropped. An offset below 200 ms is treated as noise between independent timers (identity). A correction must also beat the as-is quality by more than 0.02. This makes a second run stable: a file that was just corrected aligns as identity.
4. **Piecewise.** If the linear result is not a clean match, local offsets are computed for windows of 24 cues. Stable runs of at least 15 cues are merged into segments, which handles different cuts, inserted scenes, and ad breaks. The piecewise transform is used only if it improves quality by at least 0.10 without reducing section coverage.

Timelines with fewer than 20 or more than 6,000 cues are not aligned. Such results are inconclusive, which also bounds the running time on hostile input.

**Quality** is the F1 score of onsets that coincide within 400 ms after the transform: the precision over candidate cues and the recall over reference cues. **Section coverage** splits the reference into ten equal time sections and takes the lowest fraction of matched reference cues among sections with at least five cues.

| Verdict | Rule |
| --- | --- |
| Match | quality ≥ 0.55 and every section ≥ 25 % covered |
| Incomplete | quality ≥ 0.55 but some section < 25 % (missing part, wrong cut) |
| Uncertain | 0.40 ≤ quality < 0.55 |
| Mismatch | quality < 0.40 |

Retiming rewrites only timestamp fields. Each cue is mapped by the segment of its start, results are clamped so that no cue is negative or inverted, and text (including numbers that look like timestamps) is untouched. Before anything is written, the corrected subtitle is aligned again and must be a Match with identity transform.

### Calibration and its limits

`sync::calibration::calibration_margins` runs 120 matching pairs (simulated independent translations: ±180 ms jitter, 5 % dropped lines, merged and split lines) and 120 non-matching pairs (different episodes of exactly the same length) at 12, 24 and 45 minutes. At the time of writing, matching pairs scored at least 0.857 and unrelated pairs at most 0.271. Both are far from the thresholds.

That calibration is synthetic. Real translations can re-segment dialogue more aggressively than the simulation, and real non-matching episodes share structure (opening songs, recap segments). The thresholds keep wide margins for that reason, and Uncertain results are never acted on. Calibrating on real matching and non-matching episodes is a valuable contribution; see TESTING.md.

Cross-language alignment works because translated subtitles are almost always timed from the same dialogue. It does not work against an embedded track that only contains signs, or against a track of a different cut. The Incomplete and Uncertain verdicts exist for those cases.

## Choosing a download (`src/matching.rs`, `src/pipeline/online.rs`)

1. **Title.** The search runs for each title alias: the filename title, aliases in parentheses or after `aka`, and the folder name. A result matches when its normalized title or alternative title equals an alias, ignoring case, punctuation, a leading "The", and decorations such as "Season 1", "First Season", or a trailing year. Series need the right season (an entry without a season counts if it is the only one). Movies use the year to disambiguate, and ambiguity is reported, not guessed.
2. **Listings** are classified by their release names as a specific episode, a season pack, or unknown. Listings that name a different episode are not downloaded for this video. Specific episodes are tried first, then packs, each ordered by release similarity (group +40, source +15, resolution +5, shared tokens). Hearing-impaired versions get a small penalty.
3. **Archive entries** are labeled by their own file names (`S01E02`, `1x02`, `Episode 2`, `- 02`, `02.srt`). A single-entry archive may inherit the listing's label. An entry without a label is considered only for a video with a reference, where alignment decides.
4. **Budget.** At most 8 + 4 × (videos in the group) downloads (capped at 160) are made, and each archive is downloaded at most once per run. Downloading stops early for a video once a reference match exists, or once three independent subtitles agree.
5. **Decision:**
   - *With a reference*, the best aligned candidate must be a Match. It is corrected if needed, verified again, and written.
   - *Without a reference*, candidates must fit the video's duration. Identical timelines, and near-copies that align as-is at ≥ 0.97, count as one source. A candidate needs at least one other independent candidate that agrees with it (alignment quality ≥ 0.60). It must also not agree with a candidate labeled as a different episode of the same season, because that would mean the labels cannot be trusted. Such a result is reported as content confirmed, timing not checked.
   - Otherwise the video is unresolved, with the reason and the next step.

## Existing files

| Check result | Action |
| --- | --- |
| Match, identity | verified |
| Match, needs correction, embedded reference | back up to `.orig`, retime, verify again, write atomically |
| Match, needs correction, sidecar reference | report; do not change |
| Mismatch / Incomplete / Uncertain | search; replace (with backup) only with a reference-verified download; otherwise leave unchanged and report unresolved |
| Unreadable | search; replace (with backup) with reference- or consensus-verified download |
| No reference | skipped without verification (`--force` searches; replacement still needs evidence) |

Backups never overwrite each other (`.orig`, `.orig.2`, …).

## Observed on real files

Measured on 13 real anime episodes, each with 10 to 12 embedded subtitle tracks (English dialogue, English closed captions, French, German, Italian, Spanish, Portuguese, Russian, Arabic, Polish), against 26 Indonesian subtitles from several releases. A maintainer checked that the correct subtitles play in sync.

| Reference used | Correct pairs | Wrong pairs (another episode, same length) |
| --- | --- | --- |
| One track, chosen by cue count (0.3.0) | 0.495 – 0.674 | 0.220 – 0.321 |
| Best of all dialogue tracks (0.3.1) | 0.85 – 0.99 | 0.221 – 0.321 |

The single track that 0.3.0 chose was often the closed-caption track, whose sound descriptions ("[music]") are not dialogue. Other episodes' English dialogue tracks also scored low. Every track in a file is muxed against the same video, so all are valid references. Taking the best of them lifts correct pairs far above the acceptance threshold and leaves wrong pairs unchanged. Two episodes that 0.3.0 rejected (50% and 63%) verify at 88% and 90% with the same subtitles, and swapping those two subtitles is rejected at 23–25%.

Still open:

- Onset matching is strict: translations that split or merge lines differently lose score even when their timing is right. With several reference tracks this matters less, because usually one of them splits lines the same way.
- Videos with a single embedded track (or only closed captions) keep the old behaviour; a match below 70% is reported as borderline.
- More labelled real-world pairs, especially other shows and live-action content, are the most useful contribution to calibration (see TESTING.md).
