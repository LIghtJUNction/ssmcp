#!/usr/bin/env bash
# Build the CLI service as a separately signed APK with its own UID.
set -euo pipefail
cd "$(dirname "$0")/.."
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
tools="$sdk/build-tools/${BUILD_TOOLS:-36.0.0}"
jar="$sdk/platforms/android-36/android.jar"
[[ ( ${1:-} == --release || ${1:-} == --debug || ${1:-} == --fixture ) && -r "$jar" && -x "$tools/aapt2" ]] || { echo 'Usage: bash extension/build.sh --release (set ANDROID_HOME)' >&2; exit 1; }
: "${SSMCP_KEYSTORE:?Use the manager signing key}"
mkdir -p build
work=$(mktemp -d "$PWD/build/publisher.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work"/{java,dex,classes}
core=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' ../../Cargo.toml | head -n1)
if ! [[ $core =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
    ! grep -Fq "android:versionName=\"$core." extension/AndroidManifest.xml ||
    ! grep -Fq "CLI_VERSION=\"$core\"" extension/src/app/ssmcp/publisher/Publisher.java; then
    echo 'Core and extension versions do not match' >&2; exit 1
fi
# Check the bytes that will be signed even if Cargo replaces the input.
add_cli(){
    local abi=$1 arch=$2 source=$3 expected=$4 elf
    local cli="$work/lib/$abi/libssmcp.so"
    [[ $expected =~ ^[0-9a-f]{64}$ && -f "$source" ]] || { echo "Missing $abi CLI or SHA-256" >&2; exit 1; }
    mkdir -p "$work/lib/$abi"
    cp -- "$source" "$cli"
    printf '%s  %s\n' "$expected" "$cli" | sha256sum -c -
    elf=$(LC_ALL=C readelf -Whl "$cli")
    if ! [[ $elf =~ Class:[[:space:]]+ELF64 && $elf =~ Machine:[[:space:]]+$arch &&
       $elf =~ Type:[[:space:]]+DYN && $elf == *'Requesting program interpreter: /system/bin/linker64]'* ]] ||
       ! LC_ALL=C grep -aEq "ssmcp ${core//./\\.}$" "$cli"; then
       echo "Expected an Android $abi CLI matching $core" >&2; exit 1
    fi
}
add_cli arm64-v8a AArch64 "${SSMCP_ANDROID_CLI:-}" "${SSMCP_ANDROID_CLI_SHA256:-}"
add_cli x86_64 'Advanced Micro Devices X86-64' "${SSMCP_ANDROID_X86_CLI:-}" "${SSMCP_ANDROID_X86_CLI_SHA256:-}"
"$tools/aapt2" compile res/drawable/mark.xml -o "$work/res.zip"
"$tools/aapt2" link -I "$jar" --manifest extension/AndroidManifest.xml --java "$work/java" -o "$work/base.apk" "$work/res.zip"
if [[ $1 == --fixture ]]; then
    sed 's/app.ssmcp.relay"/app.ssmcp.relay.fixture"/' extension/src/app/ssmcp/publisher/Publisher.java > "$work/Publisher.java"
    find "$work/java" -name '*.java' > "$work/files"
    echo "$work/Publisher.java" >> "$work/files"
else
    find extension/src "$work/java" -name '*.java' > "$work/files"
fi
echo src/app/ssmcp/relay/PublisherConfig.java >> "$work/files"
javac -encoding UTF-8 -source 8 -target 8 -Xlint:-options -classpath "$jar" -d "$work/classes" @"$work/files"
jar cf "$work/classes.jar" -C "$work/classes" .
"$tools/d8" --release --min-api 28 --lib "$jar" --output "$work/dex" "$work/classes.jar"
(cd "$work/dex" && zip -q ../base.apk classes*.dex)
(cd "$work" && zip -q base.apk lib/*/libssmcp.so)
"$tools/zipalign" -f -P 16 4 "$work/base.apk" "$work/aligned.apk"
pass=env:SSMCP_STORE_PASS
if [[ -n ${SSMCP_STORE_PASS_FILE:-} ]]; then pass=file:$SSMCP_STORE_PASS_FILE; fi
out=build/ssmcp-service.apk
if [[ $1 != --release ]]; then out=build/ssmcp-service-debug.apk; fi
sign=()
if [[ $1 == --release && -n ${SSMCP_SIGNING_LINEAGE:-} ]]; then
    sign+=(--lineage "$SSMCP_SIGNING_LINEAGE" --rotation-min-sdk-version 28
           --v1-signing-enabled false --v2-signing-enabled false --v3-signing-enabled true)
fi
"$tools/apksigner" sign --ks "$SSMCP_KEYSTORE" --ks-pass "$pass" "${sign[@]}" --out "$out" "$work/aligned.apk"
cert=$("$tools/apksigner" verify --print-certs "$out")
[[ $1 != --release || "$cert" != *"CN=Android Debug"* ]] || { echo 'A release signing key is required' >&2; exit 1; }
for lib in "$work"/lib/*/libssmcp.so; do
    unzip -p "$out" "${lib#"$work/"}" | cmp - "$lib"
done
sha256sum "$out"
