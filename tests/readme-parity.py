"""Check the two root quick starts offline with python3 tests/readme-parity.py."""

import json
import re
from pathlib import Path
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[1]


def heading_positions(text):
    positions = {}
    for index, heading in enumerate(re.findall(r"^#+ (.+)$", text, re.M)):
        base = re.sub(r"[^\w -]", "", heading.lower()).replace(" ", "-")
        slug = base
        suffix = 1
        while slug in positions:
            slug = f"{base}-{suffix}"
            suffix += 1
        positions[slug] = index
    return positions


def references(page, text):
    # Compare translated sections by position, while checking each actual anchor.
    for link in re.findall(r'\]\(([^)]+)\)|(?:src|href)="([^"]+)"', text):
        url = link[0] or link[1]
        guides = {"README.md": "en", "README.zh-CN.md": "zh"}
        if url == f"https://ssmcp.lmm.best/guide/{guides.get(page.name)}":
            yield "hosted localized quick start"
            continue
        # Localized badge labels differ, but the repository, asset and style must match.
        if url.startswith("https://img.shields.io/github/downloads/LIghtJUNction/gh-readmeter/"):
            url = re.sub(r"([?&]label=)[^&]+", r"\1README", url)
        if url.startswith("https://"):
            yield url
            continue
        path, _, anchor = url.partition("#")
        target = ROOT / path if path else page
        assert target.is_file(), url
        section = None
        if anchor:
            positions = heading_positions(target.read_text(encoding="utf-8"))
            assert anchor in positions, url
            section = positions[anchor]
        yield (path or page.name).replace(".zh-CN.md", ".md"), section


def quick_start(name):
    page = ROOT / name
    text = page.read_text(encoding="utf-8")
    fences = re.compile(r"^```(.+?)^```$", re.M | re.S)
    blocks = fences.findall(text)
    inline = set(re.findall(r"`([^`\n]+)`", fences.sub("", text)))
    lines = "\n".join(blocks).splitlines()
    for command in (
        "ssmcp --version",
        "ssmcp -F ./config.toml config validate",
        "ssmcp -F ./config.toml shell 'read /hello.txt'",
        "transfer status ID",
    ):
        assert command in lines, (name, command)
    assert {"ls /_hosts", "read /_hosts/laptop/hello.txt"} <= inline, name
    assert {"transfer status ID", "preparing", "running", "cancelling"} <= inline, name
    assert {"paused", "failed", "cancelled", "complete"} <= inline, name
    manifest = ElementTree.parse(ROOT / "apps/ssmcp-android/AndroidManifest.xml")
    # The source may be ahead of the publicly downloadable Android release.
    feed = json.loads((ROOT / "apps/ssmcp-android/update.json").read_text(encoding="utf-8"))
    version = feed["versionName"]
    assert feed["tag"] == "android-v" + version
    attrs = manifest.getroot().attrib
    ns = "{http://schemas.android.com/apk/res/android}"
    code = int(attrs[ns + "versionCode"])
    assert code >= feed["versionCode"]
    assert (code == feed["versionCode"]) == (attrs[ns + "versionName"] == version)
    # Check the download in the Android row, even if another link mentions the current APK.
    apk_links = re.findall(
        r"^\| *Android [^|\n]*\| *\[[^\]\n]*APK[^\]\n]*\]\(([^)\n]+)\)", text, re.M
    )
    release = "https://github.com/LIghtJUNction/ssmcp/releases/download"
    assert apk_links == [f"{release}/android-v{version}/ssmcp-android.apk"], (name, apk_links)
    return blocks, inline, list(references(page, text))


assert quick_start("README.md") == quick_start("README.zh-CN.md"), "commands or links differ"
