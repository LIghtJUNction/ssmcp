#!/usr/bin/env bash
# Android SDK only. No Gradle downloads or third-party runtime.
set -euo pipefail
cd "$(dirname "$0")"
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
tools="$sdk/build-tools/${BUILD_TOOLS:-36.0.0}"
jar="$sdk/platforms/android-36/android.jar"
[[ -r "$jar" && -x "$tools/aapt2" ]] || { echo 'Set ANDROID_HOME to SDK 36 with build-tools 36.0.0' >&2; exit 1; }
mkdir -p build
work=$(mktemp -d "$PWD/build/intermediate.XXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir -p "$work"/{java,dex,classes}
manifest=AndroidManifest.xml
extra=()
out=build/ssmcp-android.apk
case ${1:-} in
  --release)
    : "${SSMCP_KEYSTORE:?--release requires the release keystore}"
    ;;
  --fixture)
    unset SSMCP_KEYSTORE SSMCP_STORE_PASS_FILE SSMCP_SIGNING_LINEAGE
    ;;
  "") ;;
  *) echo "Usage: ./build.sh [--fixture|--release]" >&2; exit 2 ;;
esac
if [[ ${1:-} == --fixture ]]; then
  # Isolated emulator build permits loopback HTTP. No cleartext in deliverables.
  manifest="$work/AndroidManifest.xml"
  sed 's/app.ssmcp.relay.serviceapk/app.ssmcp.relay.fixture.serviceapk/;s/usesCleartextTraffic="false"/usesCleartextTraffic="true"/;s/<application /<application android:debuggable="true" /' AndroidManifest.xml > "$manifest"
  extra+=(--rename-manifest-package app.ssmcp.relay.fixture)
  out=build/fixture.apk
fi
key=${SSMCP_KEYSTORE:-$HOME/.android/debug.keystore}
if [[ -z ${SSMCP_KEYSTORE:-} ]]; then
  export SSMCP_STORE_PASS=android
  if [[ ! -e "$key" ]]; then
    mkdir -p "$(dirname "$key")"
    keytool -genkeypair -keystore "$key" -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 -storepass android -keypass android -dname 'CN=Android Debug,O=Android,C=US'
  fi
fi
# Exercise issuer binding and untrusted-link handling before assembling an APK.
mkdir -p "$work/device-approval-checks"
javac -encoding UTF-8 -d "$work/device-approval-checks" \
    src/app/ssmcp/relay/DeviceApproval.java tests/DeviceApprovalTest.java
java -cp "$work/device-approval-checks" app.ssmcp.relay.DeviceApprovalTest
# Package a separately signed companion, installed only after the user chooses it.
service=build/ssmcp-service.apk
if [[ ${1:-} != --release ]]; then service=build/ssmcp-service-debug.apk; fi
SSMCP_KEYSTORE="$key" bash extension/build.sh "${1:---debug}"
mkdir -p "$work/assets"
cp "$service" "$work/assets/ssmcp-service.apk"
"$tools/aapt2" compile --dir res -o "$work/res.zip"
"$tools/aapt2" link -I "$jar" --manifest "$manifest" --java "$work/java" "${extra[@]}" -o "$work/base.apk" "$work/res.zip"
find src "$work/java" -name '*.java' > "$work/files"
if [[ ${1:-} == --fixture ]]; then
  sed -i '/\/Main.java$/d' "$work/files"
  sed 's@return new JSONObject().put("access_token",token);@return testsGrant(r,token);@' src/app/ssmcp/relay/Main.java | sed '/^public final class Main extends Surface {/r tests/fixture.java.inc' > "$work/Main.java"
  echo "$work/Main.java" >> "$work/files"
fi
javac -encoding UTF-8 -source 8 -target 8 -Xlint:-options -classpath "$jar" -d "$work/classes" @"$work/files"
jar cf "$work/classes.jar" -C "$work/classes" .
"$tools/d8" --release --min-api 28 --lib "$jar" --output "$work/dex" "$work/classes.jar"
(cd "$work/dex" && zip -q ../base.apk classes*.dex)
(cd "$work" && zip -q -0 base.apk assets/ssmcp-service.apk)
"$tools/zipalign" -f -P 16 4 "$work/base.apk" "$work/aligned.apk"
pass=env:SSMCP_STORE_PASS
if [[ -n ${SSMCP_KEYSTORE:-} && -n ${SSMCP_STORE_PASS_FILE:-} ]]; then
  pass=file:$SSMCP_STORE_PASS_FILE
fi
sign=()
if [[ -n ${SSMCP_SIGNING_LINEAGE:-} ]]; then
  sign+=(--lineage "$SSMCP_SIGNING_LINEAGE" --rotation-min-sdk-version 28
         --v1-signing-enabled false --v2-signing-enabled false --v3-signing-enabled true)
fi
"$tools/apksigner" sign --ks "$key" --ks-pass "$pass" "${sign[@]}" --out "$out" "$work/aligned.apk"
"$tools/apksigner" verify "$out"
if [[ ${1:-} == --release ]]; then
  cert=$("$tools/apksigner" verify --print-certs "$out")
  if [[ "$cert" == *"CN=Android Debug"* ]]; then
    echo "Refusing a debug-signed release" >&2
    exit 1
  fi
fi
sha256sum "$out"
