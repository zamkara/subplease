# Changelog

All notable changes are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/). Each GitHub release uses the section for its version as release notes and names the exact commit it was built from.

## [Unreleased]

## [0.2.0] - 2026-11-28

First public release: a complete rewrite of the earlier single-file prototype.

### Added

- Recursive processing of folders and single videos (`mkv mp4 m4v avi mov webm ts m2ts wmv mpg mpeg flv ogm`), with deterministic order, symbolic-link loop protection, and skipping of hidden folders and sample files.
- Built-in media inspection, with no ffmpeg or ffprobe:
  - Matroska duration and embedded subtitle timing (SRT, ASS/SSA, WebVTT, PGS, VobSub).
  - MP4/MOV and AVI duration.
- Verification of existing subtitles against the video's embedded subtitle timing:
  - Correctly timed files are verified and left untouched.
  - Offsets, frame-rate drift, and different cuts are corrected after a backup (`.orig`).
  - Wrong-episode or incomplete files are replaced only by a verified subtitle.
- Evidence-based downloads from SubSource:
  - Title, alias, season, and episode recognition, including `[Group]` anime names, `S01E07v2`, `1x07`, `- 07`, `S2 - 07`, double episodes, season packs, and movies with years.
  - Ranking of releases and mapping of season-pack entries to episodes.
  - Installation only with reference evidence or with agreement between independent subtitles; otherwise the video is reported as unresolved with a reason. `--accept-unverified` installs unconfirmed subtitles.
- Run summary that counts scanned, verified, fixed, downloaded, skipped-without-verification, and unresolved videos, with a reason for every video, and documented exit statuses.
- Persistent config at `$XDG_CONFIG_HOME/subplease/config.toml`:
  - Created automatically with mode 0600 and written atomically.
  - Key stored with `config set-key`, read from a hidden prompt or `--stdin`; `config unset-key`, `config show` (never prints the key), and `config path`.
  - Automatic import of the legacy `api-key` file; `SUBPLEASE_API_KEY` overrides the stored key for one run.
- Subtitle language selection: `--lang`, then `config set-lang`, then the system locale (`LC_ALL`, `LC_MESSAGES`, `LANG`), then English. Explicit invalid codes are errors. 34 languages are mapped to SubSource's names and to player-friendly file suffixes.
- Localized interface, separate from the subtitle language: `--ui-lang` and `config set-ui-lang`. English and Spanish catalogs are embedded in the binary; a new language needs only one `locales/<code>.txt` file.
- Options: `--dry-run`, `--offline`, `--force`, and `--verbose`; the `languages` command.
- SubSource client:
  - Spaces requests to stay under the free-tier limit and honours `Retry-After` and rate-limit headers.
  - Bounded retries for timeouts, interrupted downloads, and server errors.
  - Drops the key on cross-origin redirects, caches downloads within a run, and validates response types and archive contents.
- Single static binaries for Linux (musl) and native binaries for macOS and Windows, on x86_64 and arm64. TLS is pure Rust (rustls with graviola), with embedded root certificates.

### Security

- API keys never appear in output, logs, process arguments, or server error messages shown to the user.
- ZIP extraction rejects path traversal, encrypted entries, oversized and highly compressed entries, and corrupt data; entry names are never used as output paths.
- Every write goes through a temporary file and an atomic rename; backups never overwrite earlier backups.

[Unreleased]: https://github.com/zamkara/subplease/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/zamkara/subplease/releases/tag/v0.2.0
