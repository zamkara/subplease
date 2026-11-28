# Architecture

`src/main.rs` only calls `subplease::app::run`. Everything else is a library crate (`src/lib.rs`), so integration tests and future front ends can reuse it.

## Layers

Pure logic (no I/O, unit-tested without files or network):

| Module | Responsibility |
| --- | --- |
| `lang` | Subtitle language table (filename suffix ↔ SubSource name), locale detection, precedence of `--lang` / config / locale |
| `i18n` | Message catalogs (`locales/*.txt`), the `Msg` identifiers, fallback, placeholder rendering, UI language precedence |
| `subtitle` | Decoding (UTF-8/16, Windows-1252), SRT/ASS/WebVTT parsing, timing extraction, lossless retiming |
| `sync` | Alignment of a candidate timeline against a reference: offset, frame-rate scale, piecewise cuts, quality, coverage |
| `media::name` | Release-name parsing: titles and aliases, year, `S01E07v2`, double episodes, `1x07`, anime `- 07`, season packs, release tags |
| `matching` | Title selection, listing classification and ranking, and the evidence-based decision (reference / consensus / unverified) |
| `report` | Per-video `Outcome` and `Reason` types, counts, and localized rendering |
| `cli` | Command grammar → `Command` |

I/O behind small interfaces:

| Module | Responsibility |
| --- | --- |
| `media` (`mkv`, `container`, `scan`) | Video discovery; Matroska reader (duration and embedded subtitle timing); MP4 and AVI duration; choosing the reference track |
| `archive` | ZIP reader with size, ratio, entry-count, CRC, and name checks |
| `api` | SubSource client: pacing, `Retry-After`, bounded retries, same-origin redirects, per-run caches. `api::transport::Transport` abstracts HTTP; `UreqTransport` is the production implementation |
| `config` | Config file location, parsing, private atomic writes, legacy key import, the redacted `Secret` type |
| `fsio` | Atomic writes (temp file in the same directory, fsync, rename) and non-overwriting `.orig` backups |
| `update` | Signed self-update: latest release lookup, Ed25519 signature and SHA-256 checks, self-test, swap with `.old` backup, daily check |

Orchestration:

| Module | Responsibility |
| --- | --- |
| `pipeline::local` | Inspect each video, check its existing subtitle, retime when justified, decide what needs SubSource |
| `pipeline::online` | Group videos by title and season, find the title, plan downloads within a budget, evaluate candidates, write results |
| `pipeline` | Runs both phases, prints outcomes, decides how the run ended |
| `app` | Dispatch, config commands, secure key entry, exit statuses |

There are no circular dependencies: pure modules never import I/O modules, and only `pipeline` and `app` combine them. There is no global mutable state; the localizer, settings and client are passed explicitly.

## Data flow of a run

```text
cli::parse ─► app::run ─► config::Store::load_or_create ─► i18n / lang resolution
                     │
                     ▼
            media::scan::discover ─► for each video:
                                        media::probe (mkv/mp4/avi)
                                        media::embedded_reference / sidecar reference
                                        pipeline::local::check ─► Verified | Retimed | Unverified | Pending
                     │
                     ▼ (Pending, unless --offline or no key)
            pipeline::online::group ─► per (title, season):
                                        api::Client::search ─► matching::select_title
                                        api::Client::subtitles ─► matching::listing_scope / release_score
                                        api::Client::download ─► archive::extract ─► subtitle::Subtitle::parse
                                        matching::decide ─► write via fsio (backup + atomic)
                     │
                     ▼
            report::render per video, report::summary, exit status
```

## Adding things

- **A subtitle language:** add a row to `lang::LANGUAGES` with the filename suffix and SubSource's language slug. The `table_is_consistent` test checks uniqueness.
- **An interface translation:** add `locales/<code>.txt` (see .github/CONTRIBUTING.md). `build.rs` embeds every catalog automatically.
- **A user-visible message:** add a variant to `i18n/messages.rs` and the English text to `locales/en.txt`. The tests fail if either side is missing.
- **A container format:** add a reader next to `media/container.rs` and dispatch to it in `media::probe`.
