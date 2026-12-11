#!/usr/bin/env bash
# Build the opt-in ARM64 service in its own UID. Never bundle it in the manager.
set -euo pipefail
cd "$(dirname "$0")/.."
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
tools="$sdk/build-tools/${BUILD_TOOLS:-36.0.0}"
jar="$sdk/platforms/android-36/android.jar"
[[ ${1:-} == --release && -r "$jar" && -x "$tools/aapt2" ]] || { echo 'Usage: bash extension/build.sh --release (set ANDROID_HOME)' >&2; exit 1; }
: "${SSMCP_KEYSTORE:?Use the manager release signing key}"
: "${SSMCP_ANDROID_ZIP:?Set SSMCP_ANDROID_ZIP to v0.22.0 ssmcp-magisk-arm64.zip}"
mkdir -p build
work=$(mktemp -d "$PWD/build/publisher.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work"/{java,dex,classes,lib/arm64-v8a}
# The only executable is pinned by the upstream release digest, embedded and
# signed at build time. Android extracts it to the package native library path.
digest=2ae2675cb60b9efe5c88c8577da846779a560957c59e1aeae4b1f0586a00470b
cp "$SSMCP_ANDROID_ZIP" "$work/core.zip"
echo "$digest  $work/core.zip" | sha256sum -c -
unzip -p "$work/core.zip" bin/ssmcp >"$work/lib/arm64-v8a/libssmcp.so"
test -s "$work/lib/arm64-v8a/libssmcp.so"
"$tools/aapt2" compile res/drawable/mark.xml -o "$work/res.zip"
"$tools/aapt2" link -I "$jar" --manifest extension/AndroidManifest.xml --java "$work/java" -o "$work/base.apk" "$work/res.zip"
find extension/src "$work/java" -name '*.java' > "$work/files"
echo src/app/ssmcp/relay/PublisherConfig.java >> "$work/files"
javac -encoding UTF-8 -source 8 -target 8 -Xlint:-options -classpath "$jar" -d "$work/classes" @"$work/files"
jar cf "$work/classes.jar" -C "$work/classes" .
"$tools/d8" --release --min-api 28 --lib "$jar" --output "$work/dex" "$work/classes.jar"
(cd "$work/dex" && zip -q ../base.apk classes*.dex)
(cd "$work" && zip -q base.apk lib/arm64-v8a/libssmcp.so)
"$tools/zipalign" -f -P 16 4 "$work/base.apk" "$work/aligned.apk"
pass=env:SSMCP_STORE_PASS
if [[ -n ${SSMCP_STORE_PASS_FILE:-} ]]; then pass=file:$SSMCP_STORE_PASS_FILE; fi
out=build/ssmcp-service.apk
"$tools/apksigner" sign --ks "$SSMCP_KEYSTORE" --ks-pass "$pass" --out "$out" "$work/aligned.apk"
cert=$("$tools/apksigner" verify --print-certs "$out")
[[ "$cert" != *"CN=Android Debug"* ]] || { echo 'A release signing key is required' >&2; exit 1; }
sha256sum "$out"
