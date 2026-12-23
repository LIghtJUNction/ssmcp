#!/usr/bin/env python3
"""Offline diagnostic. Never extracts, executes, uploads or installs an archive."""
import argparse
import hashlib
import io
import json
import re
import stat
import sys
import zipfile
from pathlib import PurePosixPath, Path

TOOLS = ("ssmcp", "bash", "busybox", "jq", "rg")
MAX_ZIP = 64 * 1024 * 1024
MAX_EXPANDED = 128 * 1024 * 1024
HASH = re.compile(r"^[a-f0-9]{64}$")
VER = re.compile(r"^v([0-9]+)\.([0-9]+)\.([0-9]+)$")
BOOT_FILES = ("system.prop", "sepolicy.rule", "post-fs-data.sh", "post-mount.sh",
              "boot-completed.sh", "late-load.sh")
BOOT_DIRS = ("system/", "vendor/", "product/", "system_ext/", "odm/", "preinit/", "initrc/")


def assert_ok(test, reason):
    if not test:
        raise ValueError(reason)


def archive_bytes(path):
    assert_ok(path.is_file(), "missing module ZIP")
    with path.open("rb") as f:
        data = f.read(MAX_ZIP + 1)
    assert_ok(len(data) <= MAX_ZIP, "oversized module ZIP")
    return data


def digest(path):
    return hashlib.sha256(archive_bytes(path)).hexdigest()


def package(path, expected):
    assert_ok(HASH.fullmatch(expected), "provide trusted lowercase SHA-256")
    data = archive_bytes(path)
    assert_ok(hashlib.sha256(data).hexdigest() == expected, "ZIP SHA-256 mismatch")
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        names = {}
        total = 0
        for info in z.infolist():
            n = info.filename
            pure = PurePosixPath(n.rstrip("/"))
            mode = (info.external_attr >> 16) & 0o170000
            assert_ok(n and not n.startswith("/") and "\\" not in n and
                      not any(x in ("", ".", "..") for x in n.rstrip("/").split("/")) and
                      str(pure) == n.rstrip("/") and not re.search(r"[\x00-\x1f\x7f]", n),
                      "unsafe ZIP path")
            assert_ok(mode in (0, stat.S_IFREG, stat.S_IFDIR) and n not in names,
                      "non-regular or duplicate ZIP entry")
            assert_ok(not info.flag_bits & 1, "encrypted ZIP entry")
            names[n] = info
            total += info.file_size
            assert_ok(total <= MAX_EXPANDED and len(names) <= 1024, "oversized ZIP contents")
        required = {"module.prop", "customize.sh", "service.sh", "control.sh"}
        required.update("bin/" + n for n in TOOLS)
        assert_ok(required <= names.keys() and all(not names[n].is_dir() for n in required),
                  "not a complete SSMCP publisher-only module")
        assert_ok(not any(n.lower().endswith(".apk") for n in names),
                  "manager APK bundle is outside this publisher-only plan")
        assert_ok(z.testzip() is None, "ZIP CRC mismatch")
        props = {}
        for line in z.read("module.prop").decode("utf-8").splitlines():
            if "=" not in line:
                continue
            k, v = line.split("=", 1)
            assert_ok(k not in props, "duplicate module property")
            props[k] = v
        v = VER.fullmatch(props.get("version", ""))
        assert_ok(props.get("id") == "ssmcp" and v is not None and
                  props.get("versionCode", "").isdigit(), "invalid module identity/version")
        major, minor, patch = map(int, v.groups())
        assert_ok(minor < 100 and patch < 100 and
                  int(props["versionCode"]) == major*10000 + minor*100 + patch,
                  "versionCode is inconsistent")
        hashes = {n:hashlib.sha256(z.read("bin/" + n)).hexdigest() for n in TOOLS}
        boot = sorted(n for n in names if n in BOOT_FILES or n.startswith(BOOT_DIRS))
        custom = z.read("customize.sh").decode("utf-8")
        return {"version":props["version"],"versionCode":int(props["versionCode"]),
                "sha256":expected,"hashes":hashes,"boot_payloads":boot,
                "hot_install_opt_in_mentioned":"MODULE_HOT_INSTALL_REQUEST" in custom,
                "hot_run_script_mentioned":"MODULE_HOT_RUN_SCRIPT" in custom}


def runtime(path):
    with path.open("rb") as f:
        data = f.read(4097)
    assert_ok(len(data) <= 4096, "oversized runtime hash document")
    d = json.loads(data)
    assert_ok(isinstance(d, dict) and set(d) == set(TOOLS), "supply exactly five actual runtime SHA-256 values")
    assert_ok(all(isinstance(x,str) and HASH.fullmatch(x) for x in d.values()),
              "invalid runtime SHA-256")
    return d


def run(args):
    old = package(args.rollback_zip, args.rollback_sha256)
    new = package(args.candidate_zip, args.candidate_sha256)
    live = runtime(args.runtime_json)
    assert_ok(new["versionCode"] > old["versionCode"], "candidate must be newer than rollback")
    assert_ok(live["ssmcp"] == old["hashes"]["ssmcp"],
              "actual runtime core differs from supplied rollback archive")
    changes = {n:{"actual":live[n],"rollback":old["hashes"][n],"candidate":new["hashes"][n],
                  "custom_or_different":live[n]!=old["hashes"][n],
                  "candidate_changes_actual":live[n]!=new["hashes"][n]} for n in TOOLS}
    custom = [n for n in TOOLS if changes[n]["custom_or_different"]]
    return {"status":"diagnostic_only", "activation_supported":False,
            "device_mutations":False,"rollback_zip_verified":True,
            "rollback_exact_runtime":not custom,"rollback_artifact_missing_custom_bytes":custom,
            "version_before":old["version"],"version_candidate":new["version"],
            "rollback":old,"candidate":new,"runtime":changes,
            "required":"normal module manager; preserve customized files and private state before any install; "
                       "do not stop the only live publisher or replace active module files",
            "reason":"No verified transactional module-manager hot rollback contract; hook presence alone "
                     "does not establish compatibility or recovery. A boot-only payload needs its boot stage. "
                     "An official manager APK may be updated separately without restarting this publisher."}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--rollback-zip",type=Path,required=True)
    p.add_argument("--rollback-sha256",required=True)
    p.add_argument("--candidate-zip",type=Path,required=True)
    p.add_argument("--candidate-sha256",required=True)
    p.add_argument("--runtime-json",type=Path,required=True)
    try:
        print(json.dumps(run(p.parse_args()),indent=2,sort_keys=True))
    except (OSError, ValueError, RuntimeError, zipfile.BadZipFile) as e:
        print("update plan refused: "+str(e),file=sys.stderr)
        return 1
    return 0

if __name__ == "__main__":
    raise SystemExit(main())
