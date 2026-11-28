#!/bin/sh
# Build a release binary without build-machine paths embedded in it.
#
# Usage: .github/scripts/build-release.sh [target-triple]
# Default target: x86_64-unknown-linux-musl (fully static).
set -eu

cd "$(dirname "$0")/.."
target=${1:-x86_64-unknown-linux-musl}
cargo_home=${CARGO_HOME:-$HOME/.cargo}
flags="--remap-path-prefix=$cargo_home=/cargo --remap-path-prefix=$(pwd)=/subplease"

case $target in
*-linux-musl)
    # Same settings as .cargo/config.toml; RUSTFLAGS replaces them.
    flags="$flags -C link-self-contained=yes -C linker-flavor=ld.lld"
    linker_var=CARGO_TARGET_$(printf '%s' "$target" | tr 'a-z-' 'A-Z_')_LINKER
    export "$linker_var=rust-lld"
    ;;
esac

RUSTFLAGS="$flags" cargo build --release --locked --target "$target"

binary=target/$target/release/subplease
if strings "$binary" | grep -F -e "$HOME" -e "$(pwd)" >/dev/null; then
    echo "error: $binary still contains local paths" >&2
    exit 1
fi
sha256sum "$binary"
