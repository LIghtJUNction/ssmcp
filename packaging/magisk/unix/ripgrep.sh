#!/usr/bin/env bash
# Build ripgrep for Bionic with the same NDK and Rust target as the publisher.
set -euo pipefail
: "${CARGO_TARGET_DIR:?}" "${CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER:?}"
base=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
bin="$base/../src/ssmcp/bin"
cache="${XDG_CACHE_HOME:-$HOME/.cache}/ssmcp/magisk-unix"
target="$CARGO_TARGET_DIR/magisk-ripgrep"
mkdir -p "$bin" "$cache" "$target"
target=$(cd "$target" && pwd)
work=$(mktemp -d "$target/src.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
crate=ripgrep-16.0.0.crate
sha=bc0622e53bb9c097500ebbd2db7f00e4ec332cd1a2432cad3f127ee21655f41b
if ! printf '%s  %s\n' "$sha" "$cache/$crate" | sha256sum -c --status; then
    curl --proto '=https' -fsSL --retry 2 --max-time 180 -o "$work/$crate" "https://static.crates.io/crates/ripgrep/$crate"
    printf '%s  %s\n' "$sha" "$work/$crate" | sha256sum -c -
    install -m644 "$work/$crate" "$cache/$crate"
fi
tar -xzf "$cache/$crate" -C "$work" --strip-components=1
cd "$work"
CARGO_PROFILE_RELEASE_STRIP=symbols cargo rustc --locked --release --bin rg \
    --target-dir "$target" --target aarch64-linux-android -- -C link-arg=-Wl,-z,max-page-size=16384
install -m755 "$target/aarch64-linux-android/release/rg" "$bin/rg"
install -m644 LICENSE-MIT "$bin/rg-LICENSE"
