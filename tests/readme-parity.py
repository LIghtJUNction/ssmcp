"""Check the two root quick starts offline with python3 tests/readme-parity.py."""

import re
from pathlib import Path
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parents[1]


def references(page, text):
    # Compare translated sections by position, while checking each actual anchor.
    for link in re.findall(r'\]\(([^)]+)\)|(?:src|href)="([^"]+)"', text):
        url = link[0] or link[1]
        if url.startswith("https://"):
            yield url
            continue
        path, _, anchor = url.partition("#")
        target = ROOT / path if path else page
        assert target.is_file(), url
        section = None
        if anchor:
            headings = re.findall(r"^#+ (.+)$", target.read_text(encoding="utf-8"), re.M)
            slugs = [re.sub(r"[^\w -]", "", h.lower()).replace(" ", "-") for h in headings]
            assert anchor in slugs, url
            section = slugs.index(anchor)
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
    assert {"ls /_hosts", "read /_hosts/laptop/hello.txt", "complete"} <= inline, name
    manifest = ElementTree.parse(ROOT / "apps/ssmcp-android/AndroidManifest.xml")
    version = manifest.getroot().attrib["{http://schemas.android.com/apk/res/android}versionName"]
    assert f"/android-v{version}/ssmcp-android.apk" in text, name
    return blocks, inline, list(references(page, text))


assert quick_start("README.md") == quick_start("README.zh-CN.md"), "commands or links differ"
