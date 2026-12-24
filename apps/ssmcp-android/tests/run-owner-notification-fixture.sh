#!/usr/bin/env bash
# Disposable emulator only. Builds a minimal isolated fixture, not a release APK.
set -euo pipefail
cd "$(dirname "$0")/.."
serial=${1:?Usage: $0 emulator-NNNN}
[[ "$serial" =~ ^emulator-[0-9]+$ ]] || { echo 'A disposable emulator serial is required' >&2; exit 2; }
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
: "${sdk:?Set ANDROID_HOME}"
tool="$sdk/build-tools/${BUILD_TOOLS:-36.0.0}"
jar="$sdk/platforms/android-36/android.jar"
adb=("$sdk/platform-tools/adb" -s "$serial")
package=app.ssmcp.relay.noticefixture
[[ "$("${adb[@]}" shell getprop ro.kernel.qemu | tr -d '\r')" == 1 ]]
[[ "$("${adb[@]}" shell getprop sys.boot_completed | tr -d '\r')" == 1 ]]
if "${adb[@]}" shell pm path "$package" | grep -q '^package:'; then echo 'Fixture package already exists' >&2; exit 2; fi
if "${adb[@]}" reverse --list | grep -q 'tcp:18777'; then echo 'Fixture port already forwarded' >&2; exit 2; fi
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
sed 's/app.ssmcp.relay.serviceapk/app.ssmcp.relay.noticefixture.serviceapk/;s/<application /<application android:debuggable="true" android:networkSecurityConfig="@xml\/fixture_notice_trust" /;s@</manifest>@<instrumentation android:name="app.ssmcp.relay.OwnerNotificationFixture" android:targetPackage="app.ssmcp.relay.noticefixture"/></manifest>@' AndroidManifest.xml > "$work/AndroidManifest.xml"
cp -a res "$work/res"
mkdir -p "$work/res/raw" "$work/res/xml"
# Temporary fixture-only trust anchor for loopback HTTPS. Neither the real
# manifest nor any production trust policy is changed.
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj '/CN=SSMCP Notice Fixture' \
    -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,digitalSignature,keyEncipherment' \
    -addext 'subjectAltName=IP:127.0.0.1' -keyout "$work/tls-key.pem" -out "$work/res/raw/fixture_notice_ca.pem" >/dev/null 2>&1
chmod 600 "$work/tls-key.pem"
cat > "$work/res/xml/fixture_notice_trust.xml" <<'XML'
<network-security-config>
    <domain-config cleartextTrafficPermitted="false">
        <domain includeSubdomains="false">127.0.0.1</domain>
        <trust-anchors><certificates src="@raw/fixture_notice_ca"/></trust-anchors>
    </domain-config>
</network-security-config>
XML
"$tool/aapt2" compile --dir "$work/res" -o "$work/res.zip"
"$tool/aapt2" link -I "$jar" --manifest "$work/AndroidManifest.xml" --rename-manifest-package "$package" --java "$work/gen" -o "$work/base.apk" "$work/res.zip"
find src "$work/gen" -name '*.java' > "$work/files"
printf '%s\n' "$PWD/tests/OwnerNotificationFixture.java" >> "$work/files"
javac -J-Xmx256m -encoding UTF-8 -source 8 -target 8 -Xlint:-options -classpath "$jar" -d "$work/classes" @"$work/files"
jar cf "$work/classes.jar" -C "$work/classes" .
"$tool/d8" -JXmx256m --release --min-api 28 --lib "$jar" --output "$work/dex" "$work/classes.jar"
(cd "$work/dex" && zip -q ../base.apk classes*.dex)
"$tool/zipalign" -f -P 16 4 "$work/base.apk" "$work/aligned.apk"
keytool -genkeypair -keystore "$work/debug.jks" -alias fixture -keyalg RSA -keysize 2048 -validity 2 -storepass android -keypass android -dname CN=SSMCPNoticeFixture >/dev/null 2>&1
"$tool/apksigner" sign --ks "$work/debug.jks" --ks-pass pass:android --out "$work/noticefixture.apk" "$work/aligned.apk"
"$tool/apksigner" verify "$work/noticefixture.apk"
PYTHONDONTWRITEBYTECODE=1 python3 tests/owner-notification-fixture.py "$work/res/raw/fixture_notice_ca.pem" "$work/tls-key.pem" > "$work/fixture.log" 2>&1 & fixture_pid=$!
sleep 1
kill -0 "$fixture_pid"
"${adb[@]}" reverse tcp:18777 tcp:18777
forwarded=1
"${adb[@]}" install --no-incremental "$work/noticefixture.apk"
installed=1
run=$(python3 -c 'import secrets; print(secrets.token_hex(12))')
timeout 90s "${adb[@]}" shell am instrument -w -e run "$run" "$package/app.ssmcp.relay.OwnerNotificationFixture"
log=$("${adb[@]}" logcat -d -s SSMCPNoticeFixture:I)
printf '%s\n' "$log"
grep -Fq "PASS $run" <<< "$log"
! grep -Fq "FAIL $run" <<< "$log"
