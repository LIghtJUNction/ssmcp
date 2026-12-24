#!/usr/bin/env python3
"""Build and verify release files. Never create tags, upload, or promote releases."""
import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import stat
import struct
import subprocess
import tarfile
import time
import urllib.request
import zipfile

REPOSITORY = os.environ.get("SSMCP_RELEASE_REPO", "LIghtJUNction/ssmcp").strip() or "LIghtJUNction/ssmcp"
RELEASES = f"https://github.com/{REPOSITORY}/releases"
MANIFEST = "RELEASE-MANIFEST.json"
RUST_VERSION = "1.101.0"
TARGETS = (
    "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
    "x86_64-apple-darwin", "aarch64-apple-darwin",
    "x86_64-pc-windows-msvc", "aarch64-pc-windows-msvc",
)
ANDROID_ZIP = "ssmcp-magisk-arm64.zip"
ANDROID_RECORD = "ssmcp-magisk-build.json"
UNIX_SOURCES = "ssmcp-magisk-unix-sources.tar.gz"
FEED = "ssmcp-magisk-update.json"
CHANGELOG = "ssmcp-magisk-changelog.md"
MCPFS_NOTICES = (
    "vendor/mcpfs/LICENSE", "vendor/mcpfs/NOTICE", "vendor/mcpfs/README.ssmcp.md",
)
MAX_ARCHIVE = 128 * 1024 * 1024
MAX_EXPANDED = 512 * 1024 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def run(arguments, cwd=None, data=None, env=None):
    return subprocess.check_output([str(arg) for arg in arguments], cwd=cwd, input=data, env=env)


def git(repo, *arguments):
    return run(["git", *arguments], cwd=repo)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def file_digest(path):
    with Path(path).open("rb") as stream:
        checksum = hashlib.sha256()
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            checksum.update(chunk)
    return checksum.hexdigest()


def write_json(path, value):
    Path(path).write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def read_json(path):
    return json.loads(Path(path).read_text(encoding="utf-8"))


def source_file(repo, sha, path):
    return git(repo, "show", f"{sha}:{path}")


def source_paths(repo, sha):
    return git(repo, "ls-tree", "-r", "--name-only", "-z", sha).decode().split("\0")[:-1]


def version_of(tag):
    require(re.fullmatch(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", tag), "use a stable vMAJOR.MINOR.PATCH tag")
    return tag[1:]


def assignment(text, name):
    match = re.search(rf'^{re.escape(name)}\s*=\s*(.+?)\s*$', text, re.M)
    require(match is not None, f"missing {name}")
    return match[1].strip().strip('"')


def check_source(repo, tag, sha, working=True):
    version = version_of(tag)
    require(re.fullmatch(r"[0-9a-f]{40}", sha), "source_sha must be a full lowercase commit SHA")
    actual = git(repo, "rev-parse", "--verify", f"refs/tags/{tag}^{{commit}}").decode().strip()
    require(actual == sha, "the existing tag does not identify source_sha; do not move the tag")
    if working:
        require(git(repo, "rev-parse", "HEAD").decode().strip() == sha, "checkout must be at the exact tagged commit")
        require(not git(repo, "status", "--porcelain", "--untracked-files=no").strip(), "tracked source files must be clean")
    cargo = source_file(repo, sha, "Cargo.toml").decode()
    toolchain = source_file(repo, sha, "rust-toolchain.toml").decode()
    require(assignment(toolchain, "channel") == RUST_VERSION, "release workflow must match the pinned Rust toolchain")
    package = re.search(r"(?ms)^\[package\]\s*\n(.*?)(?=^\[|\Z)", cargo)
    require(package is not None and assignment(package[1], "version") == version, "Cargo version differs from tag")
    lock = source_file(repo, sha, "Cargo.lock").decode()
    require(re.search(rf'(?m)^name = "ssmcp"\nversion = "{re.escape(version)}"$', lock), "Cargo.lock package version differs from tag")
    plugin = json.loads(source_file(repo, sha, "packaging/omarchy/manifest.json"))
    require(plugin["version"] == version, "Omarchy manifest version differs from tag")
    kam = source_file(repo, sha, "packaging/magisk/kam.toml").decode()
    require(assignment(kam, "version") == tag, "Kam module version differs from tag")
    major, minor, patch = map(int, version.split("."))
    require(minor < 100 and patch < 100, "review Android versionCode encoding before using three-digit components")
    code = major * 10000 + minor * 100 + patch
    require(int(assignment(kam, "versionCode")) == code, "Kam versionCode differs from the release version")
    require(assignment(kam, "updateJson") == f"{RELEASES}/latest/download/{FEED}", "module update feed must use the official latest release")
    feed = json.loads(source_file(repo, sha, "packaging/magisk/update.json"))
    require(feed == {
        "version": tag, "versionCode": code,
        "zipUrl": f"{RELEASES}/download/{tag}/{ANDROID_ZIP}",
        "changelog": f"{RELEASES}/download/{tag}/{CHANGELOG}",
    }, "Android feed must identify this exact tag and its assets")
    return version


def fresh_directory(path):
    path = Path(path).resolve()
    path.mkdir(parents=True, exist_ok=True)
    require(path.is_dir() and not path.is_symlink() and not any(path.iterdir()), f"output directory must be empty: {path}")
    return path


def safe_archive_name(name):
    path = PurePosixPath(name)
    require(name and not name.startswith("/") and "\\" not in name and ":" not in name
            and not any(part in ("..", ".") for part in path.parts), f"unsafe archive name: {name}")
    return str(path)


def archive_files(path):
    path = Path(path)
    require(path.is_file() and not path.is_symlink() and path.stat().st_size <= MAX_ARCHIVE, f"invalid or oversized archive: {path.name}")
    files = {}
    total = 0
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            require(len(archive.infolist()) <= 4096, "too many ZIP entries")
            for entry in archive.infolist():
                name = safe_archive_name(entry.filename)
                mode = entry.external_attr >> 16
                require(not stat.S_ISLNK(mode), "ZIP links are not accepted")
                if entry.is_dir():
                    continue
                require(stat.S_IFMT(mode) in (0, stat.S_IFREG), "ZIP special files are not accepted")
                total += entry.file_size
                require(entry.file_size <= MAX_ARCHIVE and total <= MAX_EXPANDED and name not in files, "oversized or duplicate ZIP entry")
                with archive.open(entry) as stream:
                    content = stream.read(MAX_ARCHIVE + 1)
                require(len(content) == entry.file_size and len(content) <= MAX_ARCHIVE, "ZIP entry size mismatch")
                files[name] = content
    else:
        with tarfile.open(path, "r:gz") as archive:
            for count, entry in enumerate(archive):
                require(count < 4096, "too many tar entries")
                name = safe_archive_name(entry.name)
                if entry.isdir():
                    continue
                require(entry.isfile(), "tar links and special files are not accepted")
                total += entry.size
                require(entry.size <= MAX_ARCHIVE and total <= MAX_EXPANDED and name not in files, "oversized or duplicate tar entry")
                with archive.extractfile(entry) as stream:
                    content = stream.read(MAX_ARCHIVE + 1)
                require(len(content) == entry.size and len(content) <= MAX_ARCHIVE, "tar entry size mismatch")
                files[name] = content
    return files


def check_executable(data, target):
    if "linux" in target:
        require(len(data) >= 64 and data[:6] == b"\x7fELF\x02\x01", f"not a little-endian ELF64 executable: {target}")
        machine = struct.unpack_from("<H", data, 18)[0]
        require(machine == (183 if target.startswith("aarch64") else 62), f"ELF architecture mismatch: {target}")
        if target in ("aarch64-linux-android", "aarch64-linux-musl"):
            offset = struct.unpack_from("<Q", data, 32)[0]
            size, count = struct.unpack_from("<HH", data, 54)
            interpreters = []
            for index in range(count):
                header = offset + index * size
                require(size >= 56 and header + 56 <= len(data), "invalid ELF program headers")
                if struct.unpack_from("<I", data, header)[0] == 3:
                    start = struct.unpack_from("<Q", data, header + 8)[0]
                    length = struct.unpack_from("<Q", data, header + 32)[0]
                    require(length <= 256 and start + length <= len(data), "invalid ELF interpreter")
                    interpreters.append(data[start:start + length].rstrip(b"\0"))
            if target == "aarch64-linux-musl":
                require(not interpreters and struct.unpack_from("<H", data, 16)[0] == 3 and count,
                        "Android shell tools must be static PIE executables")
            else:
                require(interpreters == [b"/system/bin/linker64"], "Android archive must contain an Android-linked binary")
    elif "apple" in target:
        require(len(data) >= 8 and data[:4] == b"\xcf\xfa\xed\xfe", "expected a native 64-bit Mach-O executable")
        require(struct.unpack_from("<I", data, 4)[0] == (0x0100000C if target.startswith("aarch64") else 0x01000007), "Mach-O architecture mismatch")
    else:
        require(len(data) >= 64 and data[:2] == b"MZ", "expected a PE executable")
        offset = struct.unpack_from("<I", data, 60)[0]
        require(offset + 26 <= len(data) and data[offset:offset + 4] == b"PE\0\0", "invalid PE signature")
        require(struct.unpack_from("<H", data, offset + 4)[0] == (0xAA64 if target.startswith("aarch64") else 0x8664), "PE architecture mismatch")
        require(struct.unpack_from("<H", data, offset + 24)[0] == 0x20B, "expected PE32+")


def native_name(target):
    return f"ssmcp-{target}." + ("zip" if "windows" in target else "tar.gz")


def native_required(repo, sha, target):
    suffix = ".exe" if "windows" in target else ""
    names = {"ssmcp" + suffix, "ssmcpd" + suffix, "LICENSE", "README.md", "README.zh-CN.md"}
    if "linux" in target:
        names.update(MCPFS_NOTICES)
        names.update(path for path in source_paths(repo, sha) if path.startswith(("packaging/systemd/", "packaging/omarchy/")))
    return names


def check_native(repo, sha, target, path):
    files = archive_files(path)
    require(set(files) == native_required(repo, sha, target), f"native archive file set differs: {target}")
    suffix = ".exe" if "windows" in target else ""
    for name in ("ssmcp", "ssmcpd"):
        check_executable(files[name + suffix], target)
    for name in set(files) - {"ssmcp" + suffix, "ssmcpd" + suffix}:
        require(files[name] == source_file(repo, sha, name), f"native package data differs from frozen source: {name}")
    return files


def tar_bytes(path, files, epoch):
    with Path(path).open("wb") as output, gzip.GzipFile(filename="", mode="wb", fileobj=output, mtime=0) as zipped:
        with tarfile.open(fileobj=zipped, mode="w", format=tarfile.PAX_FORMAT) as archive:
            for name, (data, mode) in sorted(files.items()):
                entry = tarfile.TarInfo(name)
                entry.size, entry.mode, entry.mtime = len(data), mode, epoch
                archive.addfile(entry, io.BytesIO(data))


def package_native(args, repo):
    version = check_source(repo, args.tag, args.source_sha)
    rustc = run(["rustc", "-vV"], cwd=repo).decode().strip()
    cargo = run(["cargo", "-V"], cwd=repo).decode().strip()
    require(f"host: {args.target}" in rustc.splitlines(), "native compiler host differs from target")
    require(f"release: {RUST_VERSION}" in rustc.splitlines() and cargo.startswith(f"cargo {RUST_VERSION} "), "native build must use the pinned Rust and Cargo versions")
    require(re.fullmatch(r"[1-9][0-9]*", args.run_id), "a GitHub Actions run ID is required")
    output = fresh_directory(args.out)
    binaries = Path(args.bin_dir).resolve()
    suffix = ".exe" if "windows" in args.target else ""
    files = {}
    versions = {}
    for program in ("ssmcp", "ssmcpd"):
        path = binaries / (program + suffix)
        reported = run([path, "--version"]).decode().strip()
        require(reported == f"{program} {version}", "built executable version differs from tag")
        versions[program] = reported
        files[program + suffix] = (path.read_bytes(), 0o755)
    for name in native_required(repo, args.source_sha, args.target) - set(files):
        files[name] = (source_file(repo, args.source_sha, name), 0o644)
    epoch = int(git(repo, "show", "-s", "--format=%ct", args.source_sha))
    archive = output / native_name(args.target)
    if suffix:
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zipped:
            for name, (data, mode) in sorted(files.items()):
                entry = zipfile.ZipInfo(name, time.gmtime(max(epoch, 315532800))[:6])
                entry.create_system = 3
                entry.external_attr = (stat.S_IFREG | mode) << 16
                entry.compress_type = zipfile.ZIP_DEFLATED
                zipped.writestr(entry, data)
    else:
        tar_bytes(archive, files, epoch)
    check_native(repo, args.source_sha, args.target, archive)
    write_json(output / f"ssmcp-{args.target}.build.json", {
        "schema_version": 1, "tag": args.tag, "source_sha": args.source_sha,
        "target": args.target, "asset": archive.name, "sha256": file_digest(archive),
        "workflow_run_id": args.run_id,
        "workflow_run_url": f"https://github.com/{REPOSITORY}/actions/runs/{args.run_id}",
        "rustc": rustc, "cargo": cargo, "executable_versions": versions,
    })


APP_APK = "ssmcp-android.apk"
APP_FEED = "ssmcp-android-update.json"
BUNDLE_ZIP = "ssmcp-magisk-arm64-with-app.zip"
BUNDLE_FEED = "ssmcp-magisk-with-app-update.json"
COMPANION_FILES = {APP_APK, APP_FEED, BUNDLE_ZIP, BUNDLE_FEED}


def app_metadata(manifest, tag, apk):
    from xml.etree import ElementTree
    root = ElementTree.fromstring(manifest)
    ns = "{http://schemas.android.com/apk/res/android}"
    code, name = int(root.attrib[ns + "versionCode"]), root.attrib[ns + "versionName"]
    require(root.attrib["package"] == "app.ssmcp.relay" and 0 < code <= 2147483647 and
            re.fullmatch(r"\d{1,5}\.\d{1,5}\.\d{1,5}", name), "invalid Android app identity")
    require(0 < len(apk) <= 16 * 1024 * 1024, "invalid APK size")
    return {"tag": tag, "versionCode": code, "versionName": name, "size": len(apk), "sha256": digest(apk)}


def verify_apk(path, meta):
    sdk = os.environ.get("ANDROID_HOME") or os.environ["ANDROID_SDK_ROOT"]
    tools = Path(sdk) / "build-tools" / os.environ.get("BUILD_TOOLS", "36.0.0")
    signer = run([tools / "apksigner", "verify", "--print-certs", path]).decode()
    fingerprints = re.findall(r"(?m)^Signer #\d+ certificate SHA-256 digest: ([0-9a-f]{64})$", signer)
    require(len(fingerprints) == 1, "a single verified APK signer is required")
    badging = run([tools / "aapt2", "dump", "badging", path]).decode()
    expected = f"package: name='app.ssmcp.relay' versionCode='{meta['versionCode']}' versionName='{meta['versionName']}' "
    require(badging.startswith(expected) and "application-debuggable" not in badging and
            "minSdkVersion:'28'" in badging, "wrong Android app, version, minSdk or fixture build")
    return fingerprints[0]


def companion_feed(feed):
    return dict(feed, zipUrl=f"{RELEASES}/download/{feed['version']}/{BUNDLE_ZIP}")


def companion_payload(core, apk, meta, installer):
    require(not any(name.lower().endswith(".apk") or name == "app-install.sh" for name in core),
            "core modules must not contain an app")
    payload = core.copy()
    prop = core["module.prop"].decode()
    old = f"updateJson={RELEASES}/latest/download/{FEED}"
    require(prop.splitlines().count(old) == 1 and "name=SSMCP" in prop.splitlines(), "unexpected module properties")
    payload["module.prop"] = prop.replace(old, old.replace(FEED, BUNDLE_FEED)).replace(
        "name=SSMCP\n", "name=SSMCP + App\n").encode()
    script = installer.decode()
    for field, key in (("HASH", "sha256"), ("SIZE", "size"), ("CODE", "versionCode"), ("NAME", "versionName")):
        script = script.replace("@APK_" + field + "@", str(meta[key]))
    payload["app-install.sh"] = script.encode()
    payload[APP_APK] = apk
    customize = core["customize.sh"]
    anchor = b'ssmcp_init_locale\n'
    require(customize.count(anchor) == 1, "review companion Android version guard")
    payload["customize.sh"] = customize.replace(anchor, anchor +
        b'[ "$API" -ge 28 ] || abort "SSMCP App requires Android 9+. Use the core ZIP for Android 8."\n') + (
        b'\n. "$MODPATH/app-install.sh"\nssmcp_app "$MODPATH" flash || true\n')
    service = core["service.sh"]
    anchor = b'. "$MODDIR/state.sh"\n'
    require(service.count(anchor) == 1, "review companion boot hook")
    payload["service.sh"] = service.replace(anchor, anchor +
        b'if [ -f "$MODDIR/ssmcp-android.apk" ]; then\n'
        b'    . "$MODDIR/app-install.sh"\n    ssmcp_app "$MODDIR" boot &\nfi\n')
    return payload


def bundle_android(core_path, apk_path, output, manifest, feed, installer):
    core = archive_files(core_path)
    require(Path(apk_path).stat().st_size <= 16 * 1024 * 1024, "oversized APK")
    apk = Path(apk_path).read_bytes()
    props = core["module.prop"].decode().splitlines()
    require("id=ssmcp" in props and f"version={feed['version']}" in props and
            f"versionCode={feed['versionCode']}" in props, "wrong core ZIP version")
    if manifest is None:
        manifest = apk_manifest_from_badging(apk_path)
    meta = app_metadata(manifest, feed["version"], apk)
    signer = verify_apk(apk_path, meta)
    payload = companion_payload(core, apk, meta, installer)
    output.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(output / BUNDLE_ZIP, "w", zipfile.ZIP_DEFLATED) as archive:
        with zipfile.ZipFile(core_path) as original:
            for item in original.infolist():
                if not item.is_dir():
                    archive.writestr(item, payload.pop(item.filename))
        for name, data in payload.items():
            archive.writestr(name, data)
    (output / APP_APK).write_bytes(apk)
    write_json(output / APP_FEED, meta)
    write_json(output / BUNDLE_FEED, companion_feed(feed))
    verify_companion(output, core, manifest, feed, installer)
    return {"apk_signer_sha256": signer, "versionCode": meta["versionCode"], "sha256": meta["sha256"]}


def verify_companion(directory, core, manifest, feed, installer):
    apk = (directory / APP_APK).read_bytes()
    meta = app_metadata(manifest, feed["version"], apk) if manifest is not None else read_json(directory / APP_FEED)
    require(read_json(directory / APP_FEED) == meta, "APK metadata or digest mismatch")
    require(read_json(directory / BUNDLE_FEED) == companion_feed(feed), "companion update channel mismatch")
    require(archive_files(directory / BUNDLE_ZIP) == companion_payload(core, apk, meta, installer),
            "companion ZIP differs from the core, installer or standalone APK")


def apk_manifest_from_badging(apk_path):
    sdk = os.environ.get("ANDROID_HOME") or os.environ["ANDROID_SDK_ROOT"]
    tools = Path(sdk) / "build-tools" / os.environ.get("BUILD_TOOLS", "36.0.0")
    badging = run([tools / "aapt2", "dump", "badging", apk_path]).decode()
    m = re.match(r"package: name='([^']+)' versionCode='(\d+)' versionName='([^']+)'", badging)
    require(m is not None, "could not read package metadata from APK badging")
    pkg, code, name = m.groups()
    return (
        f'<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
        f'package="{pkg}" android:versionCode="{code}" android:versionName="{name}"/>'
    ).encode()


def app_inputs(repo, sha=None, manifest_path=None):
    def read(name):
        return source_file(repo, sha, name) if sha else (repo / name).read_bytes()
    if manifest_path:
        manifest = Path(manifest_path).read_bytes()
    else:
        try:
            manifest = read("apps/ssmcp-android/AndroidManifest.xml")
        except Exception:
            manifest = None
    return (manifest, json.loads(read("packaging/magisk/update.json")), read("packaging/magisk/app-install.sh"))


def check_unix_sources(repo, sha, path):
    files = archive_files(path)
    for name in ("build.sh", "busybox.features", "sources.lock"):
        require(files.pop("sources/" + name, None) == source_file(repo, sha, "packaging/magisk/unix/" + name),
                f"wrong Unix build recipe: {name}")
    for line in source_file(repo, sha, "packaging/magisk/unix/sources.lock").decode().splitlines():
        checksum, url = line.split()
        require(digest(files.pop("sources/" + url.rsplit("/", 1)[1], b"")) == checksum,
                f"wrong or missing Unix source: {url}")
    require(not files, "unexpected files in Unix source archive")


def check_android(repo, sha, tag, path):
    files = archive_files(path)
    require("module.prop" in files and "bin/ssmcp" in files and "bin/ssmcpd" not in files, "invalid Android module payload")
    require(not any(name.lower().endswith(".apk") or name == "app-install.sh" for name in files),
            "core module contains an Android app")
    properties = dict(line.split("=", 1) for line in files["module.prop"].decode().splitlines() if "=" in line and not line.startswith("#"))
    kam = source_file(repo, sha, "packaging/magisk/kam.toml").decode()
    for name, value in {"id": "ssmcp", "version": tag, "versionCode": assignment(kam, "versionCode"), "description": assignment(kam, "description"), "updateJson": f"{RELEASES}/latest/download/{FEED}"}.items():
        require(properties.get(name) == value, f"generated module.prop has the wrong {name}")
    check_executable(files["bin/ssmcp"], "aarch64-linux-android")
    check_executable(files.get("bin/rg", b""), "aarch64-linux-android")
    for tool in ("bash", "busybox", "jq"):
        check_executable(files.get("bin/" + tool, b""), "aarch64-linux-musl")
    require(all(files.get("bin/" + name) for name in ("bash-COPYING", "busybox-LICENSE", "musl-COPYRIGHT",
                                                           "jq-COPYING", "oniguruma-COPYING", "rg-LICENSE")),
            "missing Unix runtime licenses")
    require(files.get("bin/unix-sources.lock") == source_file(repo, sha, "packaging/magisk/unix/sources.lock"),
            "Unix runtime lock differs from frozen source")
    prefix = "packaging/magisk/src/ssmcp/"
    for name in source_paths(repo, sha):
        if name.startswith(prefix):
            require(files.get(name[len(prefix):]) == source_file(repo, sha, name), f"Android source file changed or missing: {name}")
    for locale in ("en", "zh-CN"):
        require(files.get(f"bin/locale-{locale}.txt") == source_file(repo, sha, f"src/client/android-{locale}.txt"), "Android locale payload differs from source")
    return files


def build_android(args, repo):
    check_source(repo, args.tag, args.source_sha)
    output = fresh_directory(args.out)
    kam, ndk = Path(args.kam).resolve(), Path(args.ndk).resolve()
    properties = ndk / "source.properties"
    require(kam.is_file() and properties.is_file(), "provide the existing Kam binary and NDK root")
    ndk_version = assignment(properties.read_text(), "Pkg.Revision")
    kam_version = run([kam, "--version"]).decode().strip()
    target_dir = Path(args.target_dir).resolve()
    environment = dict(os.environ, ANDROID_NDK_HOME=str(ndk), CARGO_TARGET_DIR=str(target_dir))
    subprocess.run([str(kam), "build", "packaging/magisk"], cwd=repo, env=environment, check=True)
    check_source(repo, args.tag, args.source_sha)
    built = repo / "packaging/magisk/dist" / ANDROID_ZIP
    payload = check_android(repo, args.source_sha, args.tag, built)
    binary = target_dir / "aarch64-linux-android/release/ssmcp"
    require(digest(payload["bin/ssmcp"]) == file_digest(binary), "module does not contain the just-built Android binary")
    sources = target_dir / "magisk-unix" / UNIX_SOURCES
    check_unix_sources(repo, args.source_sha, sources)
    shutil.copyfile(sources, output / UNIX_SOURCES)
    destination = output / ANDROID_ZIP
    shutil.copyfile(built, destination)
    write_json(output / ANDROID_RECORD, {
        "schema_version": 1, "tag": args.tag, "source_sha": args.source_sha,
        "target": "aarch64-linux-android", "api_level": 26, "asset": ANDROID_ZIP,
        "sha256": file_digest(destination), "binary_sha256": digest(payload["bin/ssmcp"]),
        "unix_sources_sha256": file_digest(sources),
        "unix_toolchain": run(["aarch64-linux-gnu-gcc", "--version"]).decode().splitlines()[0],
        "kam_version": kam_version, "kam_sha256": file_digest(kam),
        "ndk_version": ndk_version, "ndk_source_properties_sha256": file_digest(properties),
        "rustc": run(["rustc", "-vV"], cwd=repo).decode().strip(),
        "cargo": run(["cargo", "-V"], cwd=repo).decode().strip(),
        "cargo_lock_sha256": digest(source_file(repo, args.source_sha, "Cargo.lock")),
        "build_command": "kam build packaging/magisk (existing API 26 hook)",
        "build_environment": "local Linux", "rooted_device_tested": False,
    })


def unique_file(directory, name):
    found = list(Path(directory).rglob(name))
    require(len(found) == 1 and found[0].is_file() and not found[0].is_symlink(), f"expected exactly one {name}")
    return found[0]


def replace_assignment(text, name, value):
    text, count = re.subn(rf"(?m)^{re.escape(name)}=.*$", f"{name}={value}", text)
    require(count == 1, f"recipe must contain exactly one {name}")
    return text


def mcpfs_aur_recipe(recipe, binary):
    # Published recipes retain their old archive hashes. Adapt only the recipes
    # generated for this release, whose source and Linux archives contain mcpfs.
    recipe = replace_assignment(recipe, "license", "('MIT' 'Apache-2.0')")
    optional = re.search(r"(?ms)^optdepends=\((.*?)\)$", recipe)
    require(optional is not None, "recipe must contain optdepends")
    dependencies = optional[1]
    for package, description in (
        ("fuse3", "native MCP filesystem mounting"),
        ("bash", "MCP filesystem tool wrappers"),
    ):
        if not re.search(rf"['\"]{re.escape(package)}(?::|['\"])", dependencies):
            dependencies += f"\n            '{package}: {description}'"
    recipe = recipe[:optional.start(1)] + dependencies + recipe[optional.end(1):]
    license_source = '"$srcdir/LICENSE"' if binary else "LICENSE"
    anchor = f'  install -Dm644 {license_source} "$pkgdir/usr/share/licenses/$pkgname/LICENSE"'
    sources = [f'"$srcdir/{path}"' if binary else path for path in MCPFS_NOTICES]
    install = '  install -Dm644 -t "$pkgdir/usr/share/licenses/$pkgname/mcpfs" ' + " ".join(sources)
    if install not in recipe:
        require(recipe.count(anchor) == 1, "recipe must install its root license exactly once")
        recipe = recipe.replace(anchor, anchor + "\n" + install)
    return recipe


def source_archive(repo, sha, version, output):
    original = git(repo, "archive", "--format=tar", sha)
    files = {}
    with tarfile.open(fileobj=io.BytesIO(original), mode="r:") as archive:
        for entry in archive:
            if entry.isdir() or entry.name.startswith(("packaging/aur/", "packaging/aur-bin/")):
                continue
            require(entry.isfile(), f"source archive contains unsupported link or special file: {entry.name}")
            files[f"ssmcp-{version}/{entry.name}"] = (archive.extractfile(entry).read(), entry.mode)
    epoch = int(git(repo, "show", "-s", "--format=%ct", sha))
    tar_bytes(output, files, epoch)


def assemble(args, repo):
    version = check_source(repo, args.tag, args.source_sha)
    output = fresh_directory(args.out)
    aur = fresh_directory(args.aur_dir)
    records = []
    linux = None
    for target in TARGETS:
        archive = unique_file(args.native_dir, native_name(target))
        record = read_json(unique_file(args.native_dir, f"ssmcp-{target}.build.json"))
        require(record.get("tag") == args.tag and record.get("source_sha") == args.source_sha
                and record.get("target") == target and record.get("asset") == archive.name
                and record.get("sha256") == file_digest(archive), f"native provenance mismatch: {target}")
        require(record.get("executable_versions") == {"ssmcp": f"ssmcp {version}", "ssmcpd": f"ssmcpd {version}"}, "native executable versions were not recorded correctly")
        require(f"release: {RUST_VERSION}" in record.get("rustc", "").splitlines()
                and f"host: {target}" in record.get("rustc", "").splitlines()
                and record.get("cargo", "").startswith(f"cargo {RUST_VERSION} "), "native provenance must record the pinned compiler and Cargo")
        contents = check_native(repo, args.source_sha, target, archive)
        if target == TARGETS[0]:
            linux = contents
        shutil.copyfile(archive, output / archive.name)
        records.append(record)
    require(len({record.get("workflow_run_id") for record in records}) == 1 and re.fullmatch(r"[1-9][0-9]*", records[0].get("workflow_run_id", "")), "all six native packages must come from one frozen-source workflow run")
    android = unique_file(args.android_dir, ANDROID_ZIP)
    record = read_json(unique_file(args.android_dir, ANDROID_RECORD))
    require(record.get("tag") == args.tag and record.get("source_sha") == args.source_sha
            and record.get("target") == "aarch64-linux-android" and record.get("sha256") == file_digest(android), "Android provenance mismatch")
    payload = check_android(repo, args.source_sha, args.tag, android)
    require(record.get("binary_sha256") == digest(payload["bin/ssmcp"]), "Android binary digest mismatch")
    for field in ("kam_sha256", "ndk_source_properties_sha256", "cargo_lock_sha256"):
        require(re.fullmatch(r"[0-9a-f]{64}", record.get(field, "")), f"missing Android {field}")
    require(record["cargo_lock_sha256"] == digest(source_file(repo, args.source_sha, "Cargo.lock")), "Android dependency lock differs from frozen source")
    sources = unique_file(args.android_dir, UNIX_SOURCES)
    require(record.get("unix_sources_sha256") == file_digest(sources), "Unix source provenance mismatch")
    check_unix_sources(repo, args.source_sha, sources)
    shutil.copyfile(sources, output / UNIX_SOURCES)
    shutil.copyfile(android, output / ANDROID_ZIP)
    if args.apk:
        record["app"] = bundle_android(android, args.apk, output, *app_inputs(repo, args.source_sha))
    for name in ("ssmcp", "ssmcpd"):
        (output / name).write_bytes(linux[name])
        (output / name).chmod(0o755)
    for name in ("install.sh", "install.ps1"):
        (output / name).write_bytes(source_file(repo, args.source_sha, "scripts/" + name))
    (output / FEED).write_bytes(source_file(repo, args.source_sha, "packaging/magisk/update.json"))
    require(args.notes.startswith("docs/") and ".." not in PurePosixPath(args.notes).parts, "release notes must be a tracked docs/ path")
    notes = source_file(repo, args.source_sha, args.notes)
    require(0 < len(notes) <= 64 * 1024, "release notes are empty or too large")
    (output / CHANGELOG).write_bytes(notes)
    source = output / f"ssmcp-{version}-source.tar.gz"
    source_archive(repo, args.source_sha, version, source)
    recipes = {}
    for folder, name in (("aur", "ssmcp"), ("aur-bin", "ssmcp-bin")):
        recipe = source_file(repo, args.source_sha, f"packaging/{folder}/PKGBUILD").decode()
        recipe = mcpfs_aur_recipe(recipe, binary=folder == "aur-bin")
        recipe = replace_assignment(recipe, "pkgver", version)
        recipe = replace_assignment(recipe, "pkgrel", "1")
        if folder == "aur":
            recipe = replace_assignment(recipe, "sha256sums", f"('{file_digest(source)}')")
        else:
            for architecture in ("x86_64", "aarch64"):
                checksum = file_digest(output / native_name(f"{architecture}-unknown-linux-gnu"))
                recipe = replace_assignment(recipe, f"sha256sums_{architecture}", f"('{checksum}')")
        directory = aur / name
        directory.mkdir()
        (directory / "PKGBUILD").write_text(recipe, encoding="utf-8")
        srcinfo = run(["makepkg", "--printsrcinfo"], cwd=directory)
        require(f"\tpkgver = {version}\n".encode() in srcinfo, "generated .SRCINFO version mismatch")
        (directory / ".SRCINFO").write_bytes(srcinfo)
        recipes[f"{name}/PKGBUILD"] = (recipe.encode(), 0o644)
        recipes[f"{name}/.SRCINFO"] = (srcinfo, 0o644)
    epoch = int(git(repo, "show", "-s", "--format=%ct", args.source_sha))
    tar_bytes(output / f"ssmcp-{version}-aur-recipes.tar.gz", recipes, epoch)
    write_json(output / MANIFEST, {
        "schema_version": 1, "repository": REPOSITORY, "tag": args.tag,
        "version": version, "source_sha": args.source_sha, "complete": False,
        "source_archive_excludes": ["packaging/aur", "packaging/aur-bin"],
        "source_note": "AUR recipes use final artifact hashes and are published separately; later recipe metadata commits do not move this tag.",
        "native_builds": records, "android_build": record,
        "assets": {path.name: {"sha256": file_digest(path), "size": path.stat().st_size} for path in sorted(output.iterdir())},
    })
    print(f"Prepared {output}; AUR recipes: {aur}")
    print(f"Build ssmcp-bin with the generated recipe and the two verified Linux archives, then place ssmcp-bin-{version}-1-x86_64.pkg.tar.zst in {output} and run finalize.")


def expected_assets(version, manifest=None):
    companion = COMPANION_FILES if (manifest or {}).get("android_build", {}).get("app") else set()
    return companion | {native_name(target) for target in TARGETS} | {
        "ssmcp", "ssmcpd", "install.sh", "install.ps1", ANDROID_ZIP, UNIX_SOURCES, FEED, CHANGELOG,
        f"ssmcp-{version}-source.tar.gz", f"ssmcp-{version}-aur-recipes.tar.gz",
        f"ssmcp-bin-{version}-1-x86_64.pkg.tar.zst", MANIFEST, "SHA256SUMS",
    }


def check_arch(repo, sha, version, directory):
    package = directory / f"ssmcp-bin-{version}-1-x86_64.pkg.tar.zst"
    require(package.is_file() and not package.is_symlink() and package.stat().st_size <= MAX_ARCHIVE, "missing or invalid Arch binary package")
    info = run(["bsdtar", "-xOf", package, ".PKGINFO"]).decode()
    for line in ("pkgname = ssmcp-bin", f"pkgver = {version}-1", "arch = x86_64"):
        require(line in info.splitlines(), f"Arch package metadata mismatch: {line}")
    names = set(run(["bsdtar", "-tf", package]).decode().splitlines())
    linux = archive_files(directory / native_name(TARGETS[0]))
    expected = {
        "usr/bin/ssmcp": "ssmcp", "usr/bin/ssmcpd": "ssmcpd",
        "usr/share/licenses/ssmcp-bin/LICENSE": "LICENSE",
        "usr/share/doc/ssmcp/README.md": "README.md",
        "usr/share/doc/ssmcp/README.zh-CN.md": "README.zh-CN.md",
    }
    for source in native_required(repo, sha, TARGETS[0]):
        if source.startswith("packaging/omarchy/") and source.endswith((".qml", ".js", ".json")):
            expected["usr/share/ssmcp/omarchy/" + source[len("packaging/omarchy/"):]] = source
        elif source.startswith("packaging/systemd/") and source.endswith(".service"):
            relative = source[len("packaging/systemd/"):]
            expected["usr/lib/systemd/" + ("system/" + relative if "/" not in relative else relative)] = source
        elif source in MCPFS_NOTICES:
            expected["usr/share/licenses/ssmcp-bin/mcpfs/" + PurePosixPath(source).name] = source
    for name, source in expected.items():
        require(name in names, f"Arch package is missing {name}")
        require(run(["bsdtar", "-xOf", package, name]) == linux[source], f"Arch payload differs from the official native archive: {name}")
    actual_files = {name for name in names if not name.endswith("/")}
    require(actual_files == set(expected) | {".PKGINFO", ".BUILDINFO", ".MTREE"}, "Arch package contains missing or unexpected installed files")


def finalize(args, repo):
    version = check_source(repo, args.tag, args.source_sha, working=False)
    directory = Path(args.directory).resolve()
    manifest = read_json(directory / MANIFEST)
    require(manifest.get("tag") == args.tag and manifest.get("source_sha") == args.source_sha, "staged manifest identity mismatch")
    if manifest.get("complete") is True:
        verify_directory(args.tag, args.source_sha, directory)
        print("Already finalized; verified without rewriting the manifest")
        return
    required = expected_assets(version, manifest)
    present = {path.name for path in directory.iterdir() if path.is_file()}
    require(present - {"SHA256SUMS"} == required - {"SHA256SUMS"}, f"release assets differ; missing={sorted(required - present - {'SHA256SUMS'})}, extra={sorted(present - required)}")
    for name in present:
        require(not (directory / name).is_symlink(), "release assets cannot be symlinks")
    arch = f"ssmcp-bin-{version}-1-x86_64.pkg.tar.zst"
    prepared = required - {MANIFEST, "SHA256SUMS", arch}
    require(set(manifest.get("assets", {})) == prepared, "prepared manifest does not cover the original assembled files")
    for name in prepared:
        require(manifest["assets"][name] == {"sha256": file_digest(directory / name), "size": (directory / name).stat().st_size}, f"assembled asset was replaced before finalize: {name}")
    for target in TARGETS:
        check_native(repo, args.source_sha, target, directory / native_name(target))
    core = check_android(repo, args.source_sha, args.tag, directory / ANDROID_ZIP)
    if manifest["android_build"].get("app"):
        verify_companion(directory, core, *app_inputs(repo, args.source_sha))
    check_arch(repo, args.source_sha, version, directory)
    manifest["complete"] = True
    manifest["assets"][arch] = {"sha256": file_digest(directory / arch), "size": (directory / arch).stat().st_size}
    write_json(directory / MANIFEST, manifest)
    checksums = "".join(f"{file_digest(directory / name)}  {name}\n" for name in sorted(required - {"SHA256SUMS"}))
    (directory / "SHA256SUMS").write_text(checksums, encoding="ascii")
    verify_directory(args.tag, args.source_sha, directory)
    print(f"Verified {len(required)} release assets in {directory}")


def checksum_entries(text):
    result = {}
    for line in text.splitlines():
        match = re.fullmatch(r"([0-9a-f]{64})  ([A-Za-z0-9_.-]+)", line)
        require(match is not None and match[2] not in result, "invalid or duplicate SHA256SUMS entry")
        result[match[2]] = match[1]
    return result


def verify_manifest(tag, sha, manifest):
    version = version_of(tag)
    require(manifest.get("schema_version") == 1 and manifest.get("repository") == REPOSITORY
            and manifest.get("tag") == tag and manifest.get("version") == version
            and manifest.get("source_sha") == sha and manifest.get("complete") is True,
            "release manifest is incomplete or has the wrong source identity")
    require(set(manifest.get("assets", {})) == expected_assets(version, manifest) - {MANIFEST, "SHA256SUMS"}, "manifest must cover the complete asset set")
    records = manifest.get("native_builds", [])
    require(len(records) == len(TARGETS) and {record.get("target") for record in records} == set(TARGETS), "manifest must identify all six native builds")
    require(len({record.get("workflow_run_id") for record in records}) == 1, "native packages must come from one workflow run")
    for record in records:
        target = record["target"]
        require(record.get("tag") == tag and record.get("source_sha") == sha
                and record.get("asset") == native_name(target)
                and record.get("sha256") == manifest["assets"][native_name(target)]["sha256"], "native build provenance disagrees with final asset hashes")
        require(f"release: {RUST_VERSION}" in record.get("rustc", "").splitlines()
                and f"host: {target}" in record.get("rustc", "").splitlines()
                and record.get("cargo", "").startswith(f"cargo {RUST_VERSION} "), "native toolchain provenance is incomplete")
    android = manifest.get("android_build", {})
    require(android.get("tag") == tag and android.get("source_sha") == sha
            and android.get("sha256") == manifest["assets"][ANDROID_ZIP]["sha256"], "Android provenance disagrees with final asset hashes")
    require(android.get("unix_sources_sha256") == manifest["assets"][UNIX_SOURCES]["sha256"],
            "Unix source archive disagrees with final asset hashes")
    if android.get("app"):
        require(android["app"]["sha256"] == manifest["assets"][APP_APK]["sha256"] and
                re.fullmatch(r"[0-9a-f]{64}", android["app"]["apk_signer_sha256"]), "app provenance mismatch")
    return version


def verify_directory(tag, sha, directory):
    directory = Path(directory)
    manifest = read_json(directory / MANIFEST)
    version = verify_manifest(tag, sha, manifest)
    required = expected_assets(version, manifest)
    files = {path.name for path in directory.iterdir() if path.is_file()}
    require(files == required, "release directory has missing or unexpected files")
    checksums = checksum_entries((directory / "SHA256SUMS").read_text())
    require(set(checksums) == required - {"SHA256SUMS"}, "checksum list must cover every published file")
    for name, expected in checksums.items():
        require(not (directory / name).is_symlink() and file_digest(directory / name) == expected, f"checksum mismatch: {name}")
        if name in manifest["assets"]:
            require(manifest["assets"][name] == {"sha256": expected, "size": (directory / name).stat().st_size}, f"manifest mismatch: {name}")


def public_file(tag, name, maximum=262144):
    url = f"{RELEASES}/download/{tag}/{name}"
    with urllib.request.urlopen(url, timeout=30) as response:
        require(response.geturl().startswith("https://"), "release redirects must remain HTTPS")
        data = response.read(maximum + 1)
    require(len(data) <= maximum, "published metadata exceeds its size limit")
    return data


def verify_published(tag, sha):
    version_of(tag)
    require(re.fullmatch(r"[0-9a-f]{40}", sha), "source_sha must be a full lowercase commit SHA")
    raw = public_file(tag, MANIFEST)
    manifest = json.loads(raw)
    version = verify_manifest(tag, sha, manifest)
    checksums = checksum_entries(public_file(tag, "SHA256SUMS").decode())
    require(set(checksums) == expected_assets(version, manifest) - {"SHA256SUMS"}, "published checksum list is incomplete")
    require(checksums[MANIFEST] == digest(raw), "published manifest checksum mismatch")
    for name, asset in manifest["assets"].items():
        require(asset["sha256"] == checksums[name], f"published checksum metadata disagree: {name}")
    feed_bytes = public_file(tag, FEED)
    require(digest(feed_bytes) == checksums[FEED], "published Android feed checksum mismatch")
    feed = json.loads(feed_bytes)
    require(feed["version"] == tag and feed["zipUrl"] == f"{RELEASES}/download/{tag}/{ANDROID_ZIP}"
            and feed["changelog"] == f"{RELEASES}/download/{tag}/{CHANGELOG}", "published Android feed does not target this release")
    if manifest["android_build"].get("app"):
        for name in (BUNDLE_FEED, APP_FEED):
            data = public_file(tag, name, 8192)
            require(digest(data) == checksums[name], f"published {name} checksum mismatch")
            parsed = json.loads(data)
            if name == BUNDLE_FEED:
                require(parsed == companion_feed(feed), "wrong companion update channel")
            else:
                require(parsed["tag"] == tag and parsed["sha256"] == checksums[APP_APK] and
                        parsed["size"] == manifest["assets"][APP_APK]["size"] and
                        parsed["versionCode"] == manifest["android_build"]["app"]["versionCode"],
                        "wrong published APK metadata")
    print(f"Verified published manifest and feed for {tag} at {sha}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    bundle = commands.add_parser("bundle-android", help="Add a signed app alongside a local core ZIP")
    bundle.add_argument("--repo", default=".")
    for option in ("core", "apk", "out"):
        bundle.add_argument("--" + option, required=True)
    for name in ("check-source", "package-native", "build-android", "assemble", "finalize", "verify", "verify-published"):
        command = commands.add_parser(name)
        command.add_argument("--tag", required=True)
        command.add_argument("--source-sha", required=True)
        command.add_argument("--repo", default=".")
        if name == "package-native":
            command.add_argument("--target", choices=TARGETS, required=True)
            command.add_argument("--bin-dir", required=True)
            command.add_argument("--out", required=True)
            command.add_argument("--run-id", required=True)
        elif name == "build-android":
            for option in ("kam", "ndk", "target-dir", "out"):
                command.add_argument("--" + option, required=True)
        elif name == "assemble":
            command.add_argument("--apk", help="Include the signed APK, companion ZIP and both update feeds")
            for option in ("native-dir", "android-dir", "out", "aur-dir", "notes"):
                command.add_argument("--" + option, required=True)
        elif name in ("finalize", "verify"):
            command.add_argument("--directory", required=True)
    args = parser.parse_args()
    repo = Path(args.repo).resolve()
    if args.command == "bundle-android":
        print(bundle_android(Path(args.core), args.apk, Path(args.out), *app_inputs(repo)))
    elif args.command == "check-source":
        check_source(repo, args.tag, args.source_sha)
        print(f"Verified existing tag {args.tag} at {args.source_sha}")
    elif args.command == "package-native":
        package_native(args, repo)
    elif args.command == "build-android":
        build_android(args, repo)
    elif args.command == "assemble":
        assemble(args, repo)
    elif args.command == "finalize":
        finalize(args, repo)
    elif args.command == "verify":
        verify_directory(args.tag, args.source_sha, args.directory)
        print("Verified complete release directory")
    else:
        verify_published(args.tag, args.source_sha)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.CalledProcessError, KeyError) as error:
        raise SystemExit(f"release-artifacts: {error}") from error
