#!/usr/bin/env python3
"""Exercise companion packaging and the embedded installer without an SDK or root."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
import zipfile

release = runpy.run_path("scripts/release-artifacts.py")
core_dir = Path("packaging/magisk/src/ssmcp")
_, feed, installer = release["app_inputs"](Path("."))
manifest = (
    b'<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
    b'package="app.ssmcp.relay" android:versionCode="41" android:versionName="0.2.29"/>'
)
apk = b"simulated package manager input"
meta = release["app_metadata"](manifest, feed["version"], apk)
code = meta["versionCode"]
core = {name: (core_dir / name).read_bytes() for name in ("customize.sh", "service.sh")}
core["module.prop"] = (
    "id=ssmcp\nname=SSMCP\nversion=" + feed["version"] + "\nversionCode=" + str(feed["versionCode"]) +
    "\nupdateJson=" + release["RELEASES"] + "/latest/download/" + release["FEED"] + "\n"
).encode()
assert not list(core_dir.rglob("*.apk"))
assert "pm install" not in core["customize.sh"].decode()
assert not (release["expected_assets"]("test") & release["COMPANION_FILES"])
assert release["expected_assets"]("test", {"android_build": {"app": meta}}) == (
    release["expected_assets"]("test") | release["COMPANION_FILES"])
with tempfile.TemporaryDirectory() as tmp:
    root = Path(tmp)
    original = root / "core.zip"
    with zipfile.ZipFile(original, "w") as z:
        for name, data in core.items():
            z.writestr(name, data)
    before = hashlib.sha256(original.read_bytes()).digest()
    # Only replace external Android SDK tools. Exercise the real assembly and verifier.
    release["bundle_android"].__globals__["verify_apk"] = lambda path, info: "a" * 64
    signed = root / "input.apk"
    signed.write_bytes(apk)
    release["bundle_android"](original, signed, root, manifest, feed, installer)
    assert before == hashlib.sha256(original.read_bytes()).digest()
    files = release["archive_files"](root / release["BUNDLE_ZIP"])
    assert files["ssmcp-android.apk"] == apk
    assert b"ssmcp-magisk-with-app-update.json" in files["module.prop"]
    assert b'ssmcp_app "$MODPATH" flash' in files["customize.sh"]
    assert b'ssmcp_app "$MODDIR" boot' in files["service.sh"]
    assert json.loads((root / release["BUNDLE_FEED"]).read_text())["zipUrl"].endswith(release["BUNDLE_ZIP"])
    for name in ("app-install.sh", "customize.sh", "service.sh"):
        subprocess.run(["sh", "-n"], input=files[name], check=True)
    (root / "app-install.sh").write_bytes(files["app-install.sh"])
    pm = root / "pm"
    pm.write_text("""#!/bin/sh
if [ "$1" = list ]; then
    [ "$STATE" != offline ] || exit 1
    if [ -n "$VERSION" ]; then echo "package:app.ssmcp.relay versionCode:$VERSION"; fi
    exit 0
fi
[ "$*" = "install -r --user 0 -S $SIZE" ] || exit 2
cat >received
if [ "$STATE" = conflict ]; then echo Failure; exit 1; fi
echo Success
""")
    pm.chmod(0o700)
    pending = root / release["APP_APK"]
    received = root / "received"

    def run(version="", state="", mode="flash", boot="true", success=True):
        received.unlink(missing_ok=True)
        result = subprocess.run(["sh", "-c", """
            . ./app-install.sh
            ui_print() { echo "$*"; }
            getprop() { echo 1; }
            ssmcp_app "$PWD" "$MODE"
        """], cwd=root, env=dict(os.environ, PATH=tmp + ":" + os.environ["PATH"], MODE=mode,
                                 BOOTMODE=boot, VERSION=str(version), STATE=state, SIZE=str(len(apk))),
            capture_output=True, timeout=4)
        assert (result.returncode == 0) == success, result
        return received.exists()

    for version in ("", code - 1, code, code + 1):
        pending.write_bytes(apk)
        assert run(version) == (not version or version < code)
        assert not pending.exists()
        if received.exists():
            assert received.read_bytes() == apk
        assert not run(mode="boot")
    pending.write_bytes(apk)
    assert not run(boot="false") and pending.exists()
    assert not run(state="offline") and pending.exists()
    assert run(mode="boot") and not pending.exists()
    pending.write_bytes(apk)
    assert run(state="conflict", success=False) and pending.exists()
    assert run(state="conflict", mode="boot", success=False) and not pending.exists()
    pending.write_bytes(b"bad")
    assert not run(success=False)
    try:
        release["verify_companion"](root, core, manifest, feed, installer)
        raise AssertionError("accepted a substituted APK")
    except ValueError:
        pass
print("PASS core isolation, feeds, APK integrity, new install, upgrade, no downgrade, boot retry and conflict")
