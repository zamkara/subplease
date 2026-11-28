# Testing

## Automated suites

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets
```

No test uses the network or a real API key.

- **Unit tests** (in each module) cover the catalog format and every catalog, locale precedence, language mapping, subtitle parsing and lossless retiming, alignment (offset, frame-rate drift, cuts, incomplete coverage, wrong episodes of the same length, stability after retiming), release-name parsing (all 13 `[Judas] Witch Hat Atelier` episode names, Modern Family names, double episodes, anime numbering, movies), ZIP safety (traversal names, bombs, corruption, RAR), Matroska parsing (ASS, PGS, truncated files), MP4 and AVI duration, config parsing and permissions, the API client (redaction, 429 with `Retry-After`, bounded retries, pagination, language filtering, cross-origin redirects), and the decision rules, including the Modern Family wrong-pack case.
- **Calibration:** `cargo test calibration -- --nocapture` prints the quality distributions behind the thresholds (see ALGORITHM.md).
- **Integration tests** (`tests/integration/`) run the compiled binary against fixtures in temporary folders whose names contain spaces, brackets, and non-ASCII characters. They use a local mock HTTP server for the SubSource API, selected with `SUBPLEASE_API_URL`; plain `http://` is accepted only for loopback addresses. Covered scenarios:
  - the Witch Hat Atelier regression: 13 MKVs with embedded tracks and Indonesian subtitles one second late are retimed, and a second run verifies all 13 without changes;
  - the season-pack download for the same show (pack plus single-episode archive, each downloaded once, no API calls on the second run);
  - Modern Family S01E02, whose pack entry contains another episode: it loses to agreeing single uploads, is not claimed as success when it is the only candidate, and is installed only with `--accept-unverified`;
  - replacement of a wrong existing subtitle (with a backup), and refusal to touch it without a verified replacement;
  - 429 followed by success, rejected and missing keys (no key in any output), HTML instead of JSON, a malformed ZIP, a RAR, an interrupted download, dry run, a movie, and an empty `PATH` (no external programs);
  - help without config or network, usage errors and exit statuses, interface and subtitle language precedence (`LC_ALL`, `LANG`, config, options), config creation with modes 0600/0700, key replacement via stdin, legacy key import, permission tightening, and invalid languages;
  - self-update (`-U`) against a mock GitHub API with a throwaway signing key (accepted only for a loopback URL): installation with backup, untrusted signature, wrong checksum, up-to-date, and refusal without a terminal or `--yes`;
  - discovery: Unicode, brackets, hidden folders, sample files, stale temp files, symbolic-link loops, links outside the target, dangling links, unreadable files, and relative paths from another working directory.

Fixtures are generated in code (`tests/integration/common.rs`): Matroska files with embedded ASS tracks (`media::mkv::testing`), ZIP archives (`archive::testing`), and dialogue timelines from a seeded PRNG. These generators are public but hidden from the documentation (`#[doc(hidden)]`); release builds drop them as unused code. No real media or copyrighted subtitles are stored in the repository.

## Live smoke test (manual)

Live behavior depends on SubSource and on real media, so it is not part of `cargo test`. With a valid key and a few videos:

```sh
subplease config set-key                         # or SUBPLEASE_API_KEY=... for one run
subplease --dry-run --verbose --lang id "/path/to/[Judas] Witch Hat Atelier"
subplease --verbose --lang id "/path/to/[Judas] Witch Hat Atelier"
subplease --verbose --lang id "/path/to/[Judas] Witch Hat Atelier"   # must report all verified, no writes
```

Check that:

1. `verbose.title` names the right SubSource entry and season.
2. The installed subtitles play in sync in mpv or VLC, especially episode 7 (`v2`).
3. The third run reports every file as verified and modifies nothing (`ls -l --time-style=full-iso` before and after).
4. Requests stay under the 60/minute limit. The client spaces requests by 1.1 s.

Contributions of real-world calibration data are welcome: alignment qualities printed with `-v` for subtitles you have confirmed to match or not match. Please share only numbers, not subtitles or media.
