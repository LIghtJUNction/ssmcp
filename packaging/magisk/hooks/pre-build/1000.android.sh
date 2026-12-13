#!/usr/bin/env bash
set -euo pipefail

module=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$module/../.."
ndk=${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-${ANDROID_NDK:-}}}
: "${ndk:?Set ANDROID_NDK_HOME to the Android NDK}"
toolchain=("$ndk"/toolchains/llvm/prebuilt/*/bin/aarch64-linux-android26-clang)
cc=${toolchain[0]}
test -x "$cc"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$cc"
export CC_aarch64_linux_android="$cc"
export AR_aarch64_linux_android="${cc%/*}/llvm-ar"

version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
grep -Fxq "version = \"v$version\"" "$module/kam.toml"
bash "$module/unix/build.sh"
bash "$module/unix/ripgrep.sh"
cargo rustc --locked --release --target aarch64-linux-android --bin ssmcp -- -C link-arg=-Wl,-z,max-page-size=16384
install -Dm755 "$CARGO_TARGET_DIR/aarch64-linux-android/release/ssmcp" "$module/src/ssmcp/bin/ssmcp"
for locale in en zh-CN; do
    install -Dm644 "src/client/android-$locale.txt" "$module/src/ssmcp/bin/locale-$locale.txt"
done
legacy="$module/src/ssmcp/bin/ssmcpd"
if [[ -f "$legacy" ]]; then
    unlink "$legacy"
fi
