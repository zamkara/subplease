# subplease

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/assets/subplease-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset=".github/assets/subplease-light.svg">
    <img alt="subplease" src=".github/assets/subplease-light.svg" width="720">
  </picture>
</p>

`subplease` finds subtitles on [SubSource](https://subsource.net) for the videos in a folder. It checks that each subtitle belongs to its video, fixes timing offsets, and saves the result beside the video in a form that common players load automatically:

```text
Sample - S01E07v2.mkv
Sample - S01E07v2.id.srt   <- written by subplease
```

It is a single static executable with no runtime dependencies. It does not need ffmpeg, ffprobe, Python, or a system TLS library.

## What it does

For every video under the given paths (recursively), subplease:

1. **Reads the video itself.** It reads the duration and the timing of embedded subtitle tracks from Matroska/WebM files, and the duration from MP4/MOV and AVI files. Embedded text tracks (SRT/ASS/WebVTT) and image tracks (PGS, VobSub) provide a *timing reference* that is known to belong to the video.
2. **Checks an existing subtitle** in the requested language (`<video>.<lang>.srt|ass|ssa|vtt`) against that reference:
   - The subtitle matches and is in sync: **verified**, left untouched.
   - The subtitle matches but is offset, drifts (frame-rate conversion), or was cut differently: **retimed**. The original is kept as `<file>.orig`, and the corrected file is checked again before it is written atomically.
   - The subtitle belongs to another episode, covers only part of the video, or matches too weakly to judge: a verified replacement is searched for. The existing file is never changed without one.
   - The video has no reference track: **skipped without verification**, reported as such.
3. **Downloads missing subtitles**. It identifies the title, season, and episode from the file name (and the folder name as an alias), selects the SubSource entry, and ranks the candidate releases. It then downloads archives (each at most once per run) and maps each archive entry to an episode before using it. A candidate is installed only when there is evidence for it:
   - **Reference evidence:** its timing aligns with the video's embedded track. Any offset is corrected before writing.
   - **Consensus evidence** (videos without a reference track): independent subtitles for the same episode agree with each other, and the chosen one does not also match a different episode. This catches season packs whose "E02" file is really another episode. Consensus confirms content, not timing, and the report says so.
   - A candidate with neither kind of evidence is **unresolved**: subplease reports it and shows how to accept it with `--accept-unverified`.
4. **Reports every video** with a reason, then a summary with the counts of scanned, verified, fixed, downloaded, skipped-without-verification, and unresolved videos.

Running it twice is safe: the second run verifies the files it wrote or fixed and changes nothing.

## Install

One line installs the latest release, and running it again updates it.

Linux and macOS (installs to `~/.local/bin`):

```sh
curl -fsSL https://raw.githubusercontent.com/zamkara/subplease/main/.github/install.sh | sh
```

Windows (PowerShell; installs to `%LOCALAPPDATA%\Programs\subplease` and adds it to `PATH`):

```powershell
irm https://raw.githubusercontent.com/zamkara/subplease/main/.github/install.ps1 | iex
```

With Cargo: `cargo install subplease --locked`.

Prebuilt executables exist for Linux (static, musl), macOS, and Windows, on x86_64 and arm64. x86_64 builds need a CPU with AVX2, BMI2 and ADX (most CPUs from about 2014 on), because the pure-Rust crypto library requires them. On other CPUs, build from source with Cargo.

### Updating

```sh
subplease -U        # shows what's new and asks before installing
subplease -U --yes  # no question, for scripts
```

An update is installed only if the release's `SHA256SUMS` is signed by the subplease release key (an Ed25519 key whose public half is compiled into the program, from `.github/release-signing.pub`) and the download matches its signed checksum. The new version must start before it replaces the current one, which is kept as `subplease.old`. A copy installed with Cargo is updated with Cargo instead. The installers check the checksum; the Linux/macOS installer also checks the signature when OpenSSL 3 is available.

After an interactive run, subplease checks for a new version at most once a day and prints a one-line notice. It never checks in scripts or pipes, with `--offline`, or when `SUBPLEASE_NO_UPDATE_CHECK` is set. Turn it off with `subplease config set-update-check off`.

### Building from source

To keep the repository root minimal, the Cargo project (manifest, sources, tests, translations) lives in `.github/`; run Cargo commands there. Requirements: Rust 1.89 or newer ([rustup](https://rustup.rs)). No C compiler is needed: TLS uses rustls with the pure-Rust [graviola](https://github.com/ctz/graviola) crypto provider and embedded Mozilla root certificates.

```sh
cd .github                               # the Cargo project lives here
cargo install --path . --locked          # installs ~/.cargo/bin/subplease
```

A release binary is built with:

```sh
cargo build --release --locked           # run inside .github/
# -> .github/target/release/subplease
```

On a glibc Linux host, that binary links dynamically to glibc. It is still one file, but it is not static. For a **fully static** Linux binary, build for musl. `.github/.cargo/config.toml` makes this work with the `rust-lld` linker that ships with rustup, without any system toolchain. The release script also removes build-machine paths from the binary and prints its SHA-256:

```sh
rustup target add x86_64-unknown-linux-musl
scripts/build-release.sh                 # inside .github/; default target: x86_64-unknown-linux-musl
# -> .github/target/x86_64-unknown-linux-musl/release/subplease (static-pie)
```

Release binaries are build artifacts and are not committed to the repository (`target/` is ignored). GitHub Actions builds, signs and publishes them; see [.github/docs/RELEASING.md](.github/docs/RELEASING.md).

## Quick start

1. Create an API key at <https://subsource.net/dashboard/api>.
2. Store it. The key is read from the terminal with echo off, or from standard input:

   ```sh
   subplease config set-key
   # or, non-interactively, without putting the key in shell history:
   subplease config set-key --stdin < keyfile
   ```

3. Run it on a folder or a file:

   ```sh
   subplease .
   subplease ~/Videos/"[Judas] Witch Hat Atelier"
   subplease --lang id movie.mkv
   subplease --dry-run --verbose ~/Videos      # show what would happen
   subplease --offline ~/Videos                # only check existing subtitles
   ```

## Command reference

```text
subplease [options] <video-or-folder>...
subplease config show | path | set-key [--stdin] | unset-key | set-lang <code|auto> | set-ui-lang <code|auto> | set-update-check on|off
subplease languages
subplease -U [--yes]
subplease --help | --version
```

| Option | Meaning |
| --- | --- |
| `-l, --lang <code>` | Subtitle language for this run (`id`, `en`, `pt-BR`, `Indonesian`, `ind`, `auto`, …) |
| `--ui-lang <code>` | Interface language for this run (`en`, `es`, `auto`) |
| `-n, --dry-run` | Report what would change; write nothing |
| `--offline` | Check existing subtitles only; never contact SubSource |
| `--force` | Search again even when the existing subtitle is fine. It is replaced only by a verified subtitle, and backed up |
| `--accept-unverified` | Also install subtitles that nothing could confirm (clearly reported) |
| `-v, --verbose` | Show timing references, SubSource matches and every candidate |
| `-U, --update` | Install the latest signed release (see Updating) |
| `-y, --yes` | With `--update`: do not ask for confirmation |
| `--` | Treat all following arguments as paths (for a folder named `config`) |

**Exit status:** `0` success; `1` internal or file error; `2` usage error (bad option, invalid language, unreadable path, unsupported file); `3` missing or rejected API key; `4` finished, but some videos are unresolved; `5` SubSource or GitHub unavailable (network failure or rate limit).

**Discovery rules:** directories are walked recursively in sorted order. Hidden files and folders are skipped, and `sample` files are skipped and reported. Extensions match case-insensitively (`mkv mp4 m4v avi mov webm ts m2ts wmv mpg mpeg flv ogm`). Symbolic links to files are followed. Symbolic links to folders are followed only when they resolve inside the target folder, which also prevents cycles. Paths with spaces, brackets, non-ASCII, and even non-UTF-8 bytes work.

## Configuration

The config file is created automatically on first use at `$XDG_CONFIG_HOME/subplease/config.toml` (default `~/.config/subplease/config.toml`). The directory has mode `0700` and the file `0600`; looser permissions are tightened and reported. Every write is atomic. It is a small TOML file that you can edit by hand:

```toml
api_key = "..."          # set with `subplease config set-key`; never printed
language = "auto"        # subtitle language, or a code such as "id"
ui_language = "auto"     # interface language, or a code such as "es"
check_updates = true     # daily check for a new version after interactive runs
```

Unknown lines are kept unchanged and reported. A key stored by an older version in `~/.config/subplease/api-key` is imported automatically. The old file is not deleted; delete it yourself once the import is confirmed. The environment variable `SUBPLEASE_API_KEY` overrides the stored key for one run and is never saved. The key is never accepted as a command-line argument, because arguments are visible to other users in the process list.

### Languages

Subtitle language and interface language are independent: you can read Spanish messages and download Indonesian subtitles.

Precedence, for each of them: **command-line option > config file > system locale (`LC_ALL`, then `LC_MESSAGES`, then `LANG`) > English**. An unsupported *system* locale quietly falls back to English. An invalid *explicit* value (option or config) is an error and is never treated as English.

`subplease languages` lists the supported codes. Subtitle files use the code as a suffix (`.id.srt`, `.pt-BR.srt`), which mpv, VLC, Kodi, Plex and Jellyfin recognize. Existing files with other spellings of the same language (`.ID.srt`, `.ind.srt`, `.indonesian.srt`) are recognized as well.

## Known limits

- **SubSource API details.** The [official documentation](https://subsource.net/api-docs) lists endpoints, authentication, and rate limits, but not parameter names or response schemas. The client uses `GET /movies/search?searchType=text&q=…`, `GET /subtitles?movieId=…&language=…&page=…&limit=…` and `GET /subtitles/{id}/download`. It reads fields such as `movieId`, `title`, `type`, `season`, `subtitleId`, `language`, `releaseInfo`, and `pagination.pages`, and accepts common alternatives. The language parameter uses SubSource's lowercase slugs (`indonesian`, `brazilian_portuguese`, `farsi_persian`); listings whose language field differs are dropped. If SubSource changes its schema, run with `-v` and report an issue.
- **Live verification.** The automated tests use a local mock of the API. The live smoke test against SubSource and real videos is described in [.github/docs/TESTING.md](.github/docs/TESTING.md). It needs your API key and media, so it does not run in CI.
- **No reference track, no sync check.** MP4 and AVI files, and MKV files without embedded subtitles, have no timing reference. For these, subplease can confirm content only by consensus between independent subtitles, and can check plausibility by duration. It does not claim that their timing is correct, and it never retimes them. Audio-based synchronization is not implemented.
- **Sidecar references.** A subtitle in another language beside the video (for example `.en.srt`) is used to *verify* an existing subtitle, never to *retime* one, because a separate file may itself be out of sync.
- **Formats.** Supported: SRT, ASS/SSA (written as `.ass`/`.ssa`), and WebVTT (converted to SRT). Archives may be ZIP or a bare subtitle file. Not supported: RAR and 7z archives, ZIP64, encrypted entries, MicroDVD/VobSub `.sub`/`.idx`, and PGS `.sup` files. These are reported, not silently ignored. Legacy encodings: Windows-1252 is accepted for Latin-script languages; other legacy code pages are rejected rather than garbled. Retimed and downloaded files are written as UTF-8 (the original stays in the `.orig` backup).
- **Double episodes** (`S11E17E18`) are matched only by subtitles labeled for both episodes; two single-episode subtitles are not merged.
- **Interruption.** Pressing Ctrl-C stops immediately. Completed files are always whole, because every write goes through a temporary file and an atomic rename. A leftover hidden `.*.subplease-tmp` file is removed on the next run.
- **Hidden key entry** uses `stty` when it is available, and warns if input cannot be hidden. Use `--stdin` in scripts.

## Documentation

- [.github/docs/ARCHITECTURE.md](.github/docs/ARCHITECTURE.md): module layout and data flow
- [.github/docs/ALGORITHM.md](.github/docs/ALGORITHM.md): how matching and synchronization decide, and their limits
- [.github/docs/TESTING.md](.github/docs/TESTING.md): test suites, fixtures, and the live smoke test
- [.github/docs/RELEASING.md](.github/docs/RELEASING.md): making a release, secrets, and rotating the signing key
- [CONTRIBUTING.md](.github/CONTRIBUTING.md): development workflow and translations
