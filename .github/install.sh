#!/bin/sh
# Install or update subplease from the latest GitHub release.
#
#   curl -fsSL https://raw.githubusercontent.com/zamkara/subplease/main/.github/install.sh | sh
#
# Environment:
#   SUBPLEASE_INSTALL_DIR  install directory (default: ~/.local/bin)
#   SUBPLEASE_VERSION      a specific tag such as v0.3.0 (default: latest)
#
# The executable is checked against the release's SHA256SUMS. When OpenSSL 3
# is available, SHA256SUMS is also checked against the release signing key.
set -eu

repo=zamkara/subplease
# Keep in sync with .github/release-signing.pub (CI checks this).
keys="WmM/rkeJVYFdqCjjuopBkuC4nBLCHhInCl1P5Vl14no="
dir=${SUBPLEASE_INSTALL_DIR:-"$HOME/.local/bin"}

say() { printf 'subplease installer: %s\n' "$*" >&2; }
die() { say "error: $*"; exit 1; }
need() { command -v "$1" >/dev/null 2>&1 || die "$1 is required"; }

need curl
need uname

case "$(uname -s)" in
Linux) os=unknown-linux-musl ;;
Darwin) os=apple-darwin ;;
*) die "unsupported system $(uname -s); on Windows use install.ps1" ;;
esac
case "$(uname -m)" in
x86_64 | amd64) arch=x86_64 ;;
aarch64 | arm64) arch=aarch64 ;;
*) die "unsupported CPU $(uname -m); build from source with: cargo install subplease --locked" ;;
esac
target="$arch-$os"

if [ -n "${SUBPLEASE_VERSION:-}" ]; then
    tag=$SUBPLEASE_VERSION
else
    tag=$(curl -fsSL -H "Accept: application/vnd.github+json" "https://api.github.com/repos/$repo/releases/latest" |
        sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1)
    [ -n "$tag" ] || die "cannot find the latest release"
fi

asset="subplease-$tag-$target"
base="https://github.com/$repo/releases/download/$tag"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "downloading subplease $tag for $target"
curl -fsSL -o "$tmp/$asset" "$base/$asset" || die "no release file $asset"
curl -fsSL -o "$tmp/SHA256SUMS" "$base/SHA256SUMS" || die "the release has no SHA256SUMS"
curl -fsSL -o "$tmp/SHA256SUMS.sig" "$base/SHA256SUMS.sig" || die "the release is not signed"

if command -v openssl >/dev/null 2>&1 && openssl version 2>/dev/null | grep -q '^OpenSSL [3-9]'; then
    printf '%s' "$(cat "$tmp/SHA256SUMS.sig")" | openssl base64 -d -A > "$tmp/sig.bin"
    verified=no
    for key in $keys; do
        { printf '\060\052\060\005\006\003\053\145\160\003\041\000'; printf '%s' "$key" | openssl base64 -d -A; } > "$tmp/pub.der"
        if openssl pkeyutl -verify -pubin -keyform DER -inkey "$tmp/pub.der" -rawin \
            -in "$tmp/SHA256SUMS" -sigfile "$tmp/sig.bin" >/dev/null 2>&1; then
            verified=yes
        fi
    done
    [ "$verified" = yes ] || die "SHA256SUMS is not signed by the subplease release key"
    say "signature verified"
else
    say "OpenSSL 3 not found: checking the SHA-256 checksum only"
fi

expected=$(awk -v f="$asset" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
[ -n "$expected" ] || die "$asset is not listed in SHA256SUMS"
if command -v sha256sum >/dev/null 2>&1; then
    actual=$(sha256sum "$tmp/$asset" | awk '{ print $1 }')
else
    need shasum
    actual=$(shasum -a 256 "$tmp/$asset" | awk '{ print $1 }')
fi
[ "$actual" = "$expected" ] || die "checksum mismatch for $asset"

chmod 755 "$tmp/$asset"
"$tmp/$asset" --version >/dev/null 2>&1 || die "the downloaded program does not run on this system"
mkdir -p "$dir"
mv -f "$tmp/$asset" "$dir/subplease" || die "cannot write to $dir (set SUBPLEASE_INSTALL_DIR or use sudo)"
say "installed $("$dir/subplease" --version) to $dir/subplease"

case ":$PATH:" in
*":$dir:"*) ;;
*) say "add $dir to your PATH, for example: echo 'export PATH=\"$dir:\$PATH\"' >> ~/.profile" ;;
esac
say "run 'subplease config set-key' once, then 'subplease <folder>'. Later updates: 'subplease -U'"
