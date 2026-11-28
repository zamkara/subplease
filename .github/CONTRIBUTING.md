# Contributing

Thank you for helping. Code, documentation, and messages are in English; translations go in `locales/`.

The Cargo project lives in `.github/` (next to this file) so that the repository root holds only README, CHANGELOG and LICENSE. Paths below are relative to `.github/`, and Cargo commands run there.

## Development workflow

```sh
cargo fmt --all
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets
```

All three must pass without warnings. Fix the cause of a warning; do not add `allow` attributes or skip tests. Keep pure logic free of I/O so it can be unit-tested, and add a test for each bug you fix. See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for where things live.

Never commit API keys, real media, subtitles you do not have the rights to share, or build output. `target/` is ignored, and release binaries belong in GitHub releases, not in Git.

### Dependencies

The runtime dependencies are deliberately few, and all of them are pure Rust:

| Crate | Why |
| --- | --- |
| `ureq` (features `rustls-no-provider`, `rustls-webpki-roots`) | HTTPS client; the standard library has no TLS. Embedded Mozilla roots keep the binary independent of system certificate stores |
| `rustls-graviola` | Pure-Rust crypto provider for rustls: no C compiler at build time, no OpenSSL at run time |
| `serde_json` | Robust JSON decoding of API responses |
| `miniz_oxide` | DEFLATE for ZIP entries and zlib-compressed Matroska tracks |

A new dependency needs a stated reason in the pull request. Run `cargo audit` before a release.

## Translating the interface

Interface messages live in `locales/<code>.txt`, where `<code>` is a language tag such as `de`, `fr`, or `pt-BR`. **Adding a language needs only the new file:** `build.rs` embeds every catalog in the binary automatically, and the language becomes available to `--ui-lang`, `config set-ui-lang`, and locale detection.

1. Copy `locales/en.txt` (the source catalog) to `locales/<code>.txt`.
2. Translate the values. Do not change the keys.
3. Run `cargo test i18n`. The tests reject unknown keys, malformed lines, and placeholders that differ from the English text.

Format:

```text
# comment
key = single-line text with a {placeholder}
multi_line_key =
    | first line
    | second line, leading spaces after "| " are kept
```

- Escapes: `\n` (newline), `\t` (tab), `\\` (backslash). Write literal braces as `{{` and `}}`.
- Keep every `{placeholder}` name exactly as in English. You may reorder placeholders, but you cannot add or remove them.
- Translate whole sentences; the program never assembles sentences from fragments.
- Partial translations are allowed: a missing key falls back to English for that message only. `cargo test` lists what is missing only for catalogs that claim completeness (currently Spanish).
- Keep option names, commands, and file names (`--lang`, `config set-key`, `.srt`) untranslated.

Interface language and subtitle language are separate settings. Supporting a new *subtitle* language means adding a row to `lang::LANGUAGES` with the SubSource language slug. It does not need a catalog.
