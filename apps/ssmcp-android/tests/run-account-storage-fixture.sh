#!/usr/bin/env bash
# Real AndroidKeyStore regression on a disposable emulator only.
set -euo pipefail
cd "$(dirname "$0")/.."
serial=${1:?Usage: $0 emulator-NNNN (disposable, booted emulator)}
[[ "$serial" =~ ^emulator-[0-9]+$ ]] || { echo 'A disposable emulator serial is required' >&2; exit 2; }
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
: "${sdk:?Set ANDROID_HOME or ANDROID_SDK_ROOT}"
tool="$sdk/build-tools/${BUILD_TOOLS:-36.0.0}"
jar="$sdk/platforms/android-36/android.jar"
adb=("$sdk/platform-tools/adb" -s "$serial")
package=app.ssmcp.relay.accountfixture
[[ "$("${adb[@]}" shell getprop ro.kernel.qemu | tr -d '\r')" == 1 ]]
[[ "$("${adb[@]}" shell getprop sys.boot_completed | tr -d '\r')" == 1 ]]
if "${adb[@]}" shell pm path "$package" | grep -q '^package:'; then
    echo 'Fixture package already exists. Use a fresh disposable emulator.' >&2; exit 2
fi
if "${adb[@]}" reverse --list | grep -q 'tcp:18777'; then
    echo 'Fixture port already forwarded; use a fresh disposable emulator.' >&2; exit 2
fi
work=$(mktemp -d)
fixture_pid= installed= forwarded=
cleanup() {
    [[ -z "$installed" ]] || "${adb[@]}" uninstall "$package" >/dev/null 2>&1 || true
    [[ -z "$forwarded" ]] || "${adb[@]}" reverse --remove tcp:18777 >/dev/null 2>&1 || true
    [[ -z "$fixture_pid" ]] || { kill "$fixture_pid" 2>/dev/null || true; wait "$fixture_pid" 2>/dev/null || true; }
    rm -rf "$work"
}
trap cleanup EXIT
mkdir "$work"/{gen,classes,dex}
# The isolated APK has a distinct application ID, permits loopback HTTP, and includes
# a test entry point. It is never an update or an installable release.
sed 's/app.ssmcp.relay.serviceapk/app.ssmcp.relay.accountfixture.serviceapk/;s/usesCleartextTraffic="false"/usesCleartextTraffic="true"/;s/<application /<application android:debuggable="true" /;s@</application>@<activity android:name="app.ssmcp.relay.AccountStorageFixture" android:exported="true"/></application>@' AndroidManifest.xml > "$work/AndroidManifest.xml"
"$tool/aapt2" compile --dir res -o "$work/res.zip"
"$tool/aapt2" link -I "$jar" --manifest "$work/AndroidManifest.xml" --rename-manifest-package "$package" --java "$work/gen" -o "$work/base.apk" "$work/res.zip"
find src "$work/gen" -name '*.java' > "$work/files"
printf '%s\n' "$PWD/tests/AccountStorageFixture.java" >> "$work/files"
javac -encoding UTF-8 -source 8 -target 8 -Xlint:-options -classpath "$jar" -d "$work/classes" @"$work/files"
jar cf "$work/classes.jar" -C "$work/classes" .
"$tool/d8" --release --min-api 28 --lib "$jar" --output "$work/dex" "$work/classes.jar"
(cd "$work/dex" && zip -q ../base.apk classes*.dex)
"$tool/zipalign" -f -P 16 4 "$work/base.apk" "$work/aligned.apk"
keytool -genkeypair -keystore "$work/debug.jks" -alias fixture -keyalg RSA -keysize 2048 -validity 2 -storepass android -keypass android -dname CN=SSMCPFixture >/dev/null 2>&1
"$tool/apksigner" sign --ks "$work/debug.jks" --ks-pass pass:android --out "$work/accountfixture.apk" "$work/aligned.apk"
"$tool/apksigner" verify "$work/accountfixture.apk"
python3 tests/fixture.py > "$work/fixture.log" 2>&1 & fixture_pid=$!
sleep 1
kill -0 "$fixture_pid"
"${adb[@]}" reverse tcp:18777 tcp:18777
forwarded=1
"${adb[@]}" install "$work/accountfixture.apk"
installed=1
run=$(python3 -c 'import secrets; print(secrets.token_hex(12))')
"${adb[@]}" shell am start -W -n "$package/app.ssmcp.relay.AccountStorageFixture" --es run "$run"
for i in $(seq 1 45); do
    log=$("${adb[@]}" logcat -d -s SSMCPAccountFixture:I)
    if grep -Fq "FAIL $run" <<< "$log"; then printf '%s\n' "$log"; exit 1; fi
    if grep -Fq "PASS $run" <<< "$log"; then printf '%s\n' "$log"; exit 0; fi
    sleep 1
done
printf '%s\n' 'Account fixture timed out' >&2
exit 1
