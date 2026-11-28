#!/bin/sh
# Print GitHub release notes for a version: its CHANGELOG.md section, the
# exact commit, the downloadable files and their checksums.
#
# Usage: .github/scripts/release-notes.sh <version> <commit-sha> <SHA256SUMS-file>
set -eu

version=$1
commit=$2
sums=$3
repo=https://github.com/zamkara/subplease
changelog="$(dirname "$0")/../../CHANGELOG.md"

section=$(awk -v v="$version" '
    $0 ~ "^## \\[" v "\\]" { found = 1; next }
    found && /^## \[/ { exit }
    found && /^\[[^]]+\]: / { exit }
    found { print }
' "$changelog")

if [ -z "$(printf '%s' "$section" | tr -d '[:space:]')" ]; then
    echo "error: CHANGELOG.md has no content for $version" >&2
    exit 1
fi

cat <<EOF
$section

## Build

- Version: \`$version\` ([crates.io](https://crates.io/crates/subplease/$version))
- Tag: \`v$version\`
- Commit: [\`$commit\`]($repo/commit/$commit)

## Install or update

Linux and macOS:

\`\`\`sh
curl -fsSL https://raw.githubusercontent.com/zamkara/subplease/main/.github/install.sh | sh
\`\`\`

Windows (PowerShell):

\`\`\`powershell
irm https://raw.githubusercontent.com/zamkara/subplease/main/.github/install.ps1 | iex
\`\`\`

Already installed (v0.3.0 or later): \`subplease -U\`. With Cargo: \`cargo install subplease --locked\`.

## Downloads

| Platform | File |
| --- | --- |
| Linux x86_64 (static, musl) | \`subplease-v$version-x86_64-unknown-linux-musl.tar.gz\` |
| Linux arm64 (static, musl) | \`subplease-v$version-aarch64-unknown-linux-musl.tar.gz\` |
| macOS Intel | \`subplease-v$version-x86_64-apple-darwin.tar.gz\` |
| macOS Apple silicon | \`subplease-v$version-aarch64-apple-darwin.tar.gz\` |
| Windows x86_64 | \`subplease-v$version-x86_64-pc-windows-msvc.zip\` |
| Windows arm64 | \`subplease-v$version-aarch64-pc-windows-msvc.zip\` |

Each archive contains the \`subplease\` executable, README, CHANGELOG and LICENSE. The bare executables (\`subplease-v$version-<target>\`, \`.exe\` on Windows) are what the installers and \`subplease -U\` download. \`SHA256SUMS.sig\` is an Ed25519 signature of \`SHA256SUMS\` made with the release key in \`.github/release-signing.pub\`.
x86_64 builds require a CPU with AVX2, BMI2 and ADX (most CPUs since about 2014).


## SHA-256 checksums

\`\`\`text
$(cat "$sums")
\`\`\`
EOF
