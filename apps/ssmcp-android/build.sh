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
javac -encoding UTF-8 -d "$work/device-approval-checks" \
    src/app/ssmcp/relay/OwnerNotice.java tests/OwnerNoticeTest.java
java -cp "$work/device-approval-checks" app.ssmcp.relay.OwnerNoticeTest
javac -encoding UTF-8 -d "$work/device-approval-checks" \
    src/app/ssmcp/relay/PinCredential.java tests/PinCredentialTest.java \
    src/app/ssmcp/relay/AppLockPolicy.java tests/AppLockPolicyTest.java
java -cp "$work/device-approval-checks" app.ssmcp.relay.PinCredentialTest
java -cp "$work/device-approval-checks" app.ssmcp.relay.AppLockPolicyTest
javac -encoding UTF-8 -d "$work/device-approval-checks" \
    src/app/ssmcp/relay/Directory.java tests/DirectoryTest.java \
    src/app/ssmcp/relay/ImagePreviewPolicy.java tests/ImagePreviewPolicyTest.java
java -cp "$work/device-approval-checks" app.ssmcp.relay.DirectoryTest
java -cp "$work/device-approval-checks" app.ssmcp.relay.ImagePreviewPolicyTest
javac -encoding UTF-8 -d "$work/device-approval-checks" \
    src/app/ssmcp/relay/PluginCommand.java tests/PluginCommandTest.java
java -cp "$work/device-approval-checks" app.ssmcp.relay.PluginCommandTest
javac -encoding UTF-8 -d "$work/device-approval-checks" \
    src/app/ssmcp/relay/AccountIdentity.java tests/AccountIdentityTest.java
java -cp "$work/device-approval-checks" app.ssmcp.relay.AccountIdentityTest
javac -encoding UTF-8 -d "$work/device-approval-checks" \
    src/app/ssmcp/relay/PhoneTraffic.java tests/PhoneTrafficTest.java
java -cp "$work/device-approval-checks" app.ssmcp.relay.PhoneTrafficTest

# Package a separately signed companion, installed only after the user chooses it.
service=build/ssmcp-service.apk
if [[ ${1:-} != --release ]]; then service=build/ssmcp-service-debug.apk; fi
mkdir -p "$work/assets"
if [[ -n ${SSMCP_REUSE_SERVICE_APK:-} ]]; then
  # Manager-only release: reuse the exact already-published 0.26.0.1 companion.
  # A new core/extension release must still compile and verify both native ABIs.
  [[ ${1:-} == --release ]] || { echo 'Companion reuse is release-only' >&2; exit 1; }
  cp -- "$SSMCP_REUSE_SERVICE_APK" "$work/assets/ssmcp-service.apk"
  printf '%s  %s\n' '3b6ad8c0d1f7ea6c8d436dc86cde2c73942f4ebffb5fcab9567ae38dc01c965d' "$work/assets/ssmcp-service.apk" | sha256sum -c -
  "$tools/apksigner" verify "$work/assets/ssmcp-service.apk"
else
  SSMCP_KEYSTORE="$key" bash extension/build.sh "${1:---debug}"
  cp "$service" "$work/assets/ssmcp-service.apk"
fi
# A reused or freshly built companion must match the installed-version gate.
# Keep existing pinned SHA and signing checks; don't ship stale bytes
# merely because their signer is correct.
expected_code=$(sed -n 's/^[[:space:]]*static final long VERSION_CODE=\([0-9][0-9]*\);$/\1/p' src/app/ssmcp/relay/ServiceApk.java)
expected_name=$(sed -n 's/.*android:versionName="\([^"]*\)".*/\1/p' extension/AndroidManifest.xml)
manifest_code=$(sed -n 's/.*android:versionCode="\([0-9][0-9]*\)".*/\1/p' extension/AndroidManifest.xml)
badging=$("$tools/aapt2" dump badging "$work/assets/ssmcp-service.apk")
if [[ ! $expected_code =~ ^[0-9]+$ || $expected_code != "$manifest_code" ||
      ! $expected_name =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ ]] ||
    ! grep -Fq "package: name='app.ssmcp.publisher' versionCode='$expected_code' versionName='$expected_name'" <<< "$badging"; then
  echo 'Companion must match the manager version gate and extension manifest; build both current CLI ABIs' >&2
  exit 1
fi
"$tools/aapt2" compile --dir res -o "$work/res.zip"
"$tools/aapt2" link -I "$jar" --manifest "$manifest" --java "$work/java" "${extra[@]}" -o "$work/base.apk" "$work/res.zip"
# Use the already verified bundled companion manifest as the display-only
# native reference, not a network update check or a hard-coded release guess.
mkdir -p "$work/java/app/ssmcp/relay"
printf 'package app.ssmcp.relay; final class ReleaseReference { static final String CORE="%s"; }\n'   "${expected_name%.*}" > "$work/java/app/ssmcp/relay/ReleaseReference.java"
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
  if [[ -n ${SSMCP_REUSE_SERVICE_APK:-} ]]; then
    companion_cert=$("$tools/apksigner" verify --print-certs "$work/assets/ssmcp-service.apk" | grep 'certificate SHA-256 digest:')
    manager_cert=$(printf '%s\n' "$cert" | grep 'certificate SHA-256 digest:')
    [[ "$manager_cert" == "$companion_cert" ]] || { rm -f "$out"; echo 'Manager and companion signing key mismatch' >&2; exit 1; }
  fi
  if [[ "$cert" == *"CN=Android Debug"* ]]; then
    echo "Refusing a debug-signed release" >&2
    exit 1
  fi
fi
sha256sum "$out"
