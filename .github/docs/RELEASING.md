# Releasing

Releases are built and published by `.github/workflows/release.yml` when a `v*` tag is pushed. A release:

1. checks that the tag matches the `version` in `Cargo.toml` and that `CHANGELOG.md` has a section for it, then runs formatting, clippy, all tests, and `cargo publish --dry-run`;
2. builds six targets: Linux x86_64 and arm64 (static musl), macOS Intel and Apple silicon, and Windows x86_64 and arm64. Each build is smoke-tested with `--version` and `--help`;
3. writes `SHA256SUMS` for every file and signs it as `SHA256SUMS.sig`. Before publishing, it verifies the signature against `.github/release-signing.pub`;
4. creates the GitHub release `subplease vX.Y.Z (<short commit>)`. The notes contain the changelog section, the full commit hash, install commands, the download table, and the checksums;
5. publishes the crate to crates.io (skipped if that version is already there, so a failed run can be re-run).

## Repository secrets

| Secret | Content |
| --- | --- |
| `RELEASE_SIGNING_KEY` | The Ed25519 private key in PKCS#8 PEM form (`-----BEGIN PRIVATE KEY-----` …). Without it, the release job stops instead of publishing unsigned files. A maintainer keeps a local copy at `.github/release-signing.key`, which `.gitignore` excludes; never commit it. |
| `CRATES_KEY` | A crates.io API token with the `publish-new` and `publish-update` scopes for `subplease`. |

## Making a release

```sh
# 1. Set the version in .github/Cargo.toml and move the changelog entries from
#    "Unreleased" into a new "## [X.Y.Z] - YYYY-MM-DD" section (update the links at the end).
# 2. Check locally:
cargo fmt --all --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-targets --locked
# 3. From the repository root: commit, tag the exact commit, and push both:
cd ..
git commit -am "Release X.Y.Z"
git tag -a vX.Y.Z -m "subplease vX.Y.Z ($(git rev-parse --short HEAD))"
git push origin main vX.Y.Z
```

## Rotating the signing key

Installed copies trust only the keys compiled into them, so rotate in two releases:

1. Generate a new key: `openssl genpkey -algorithm ed25519 -out new.pem`. Its public key in the format of `release-signing.pub` is `openssl pkey -in new.pem -pubout -outform DER | tail -c 32 | base64`.
2. Add that line to `.github/release-signing.pub` and to `keys="…"` in `.github/install.sh` (space-separated; CI checks that they match). Release a version that is still signed with the **old** key; it now trusts both keys.
3. Replace the `RELEASE_SIGNING_KEY` secret with `new.pem`, remove the old key from both files, and release again.

Copies older than step 2 cannot verify releases signed only with the new key. Their users must update once with the install command. If the private key leaks, rotate immediately and say so in the changelog.
