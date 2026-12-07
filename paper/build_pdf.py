#!/usr/bin/env python3
"""Build the SSMCP paper from one Markdown source using Pandoc and Typst."""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile

PAPER = Path(__file__).resolve().parent
ROOT = PAPER.parent
AUTHOR = "lightjunction"
TEMPLATE_COMMIT = "174844bda981e48334bf8c02c906abaab61d8ac1"


def run(arguments: list[str], **kwargs) -> str:
    result = subprocess.run(arguments, capture_output=True, text=True, **kwargs)
    if result.returncode:
        raise RuntimeError(result.stderr or result.stdout)
    if result.stderr:
        print(result.stderr, end="")
    return result.stdout


def text_of(node) -> str:
    if isinstance(node, list):
        return "".join(text_of(item) for item in node)
    if not isinstance(node, dict):
        return ""
    kind, value = node.get("t"), node.get("c")
    if kind in {"Str", "MetaString"}:
        return value
    if kind in {"Space", "SoftBreak", "LineBreak"}:
        return " "
    if kind in {"Code", "Math"}:
        return value[-1]
    return text_of(value)


def source_document(source: Path) -> tuple[dict, list, list]:
    document = json.loads(run(["pandoc", str(source), "--from=markdown", "--to=json"]))
    if text_of(document["meta"].get("author")) != AUTHOR:
        raise ValueError("The public paper must use its pseudonymous author metadata.")
    blocks = document["blocks"]
    start = next(i for i, item in enumerate(blocks)
                 if item.get("t") == "Header" and text_of(item["c"][2]) == "摘要")
    end = next(i for i in range(start + 1, len(blocks))
               if blocks[i].get("t") == "Header")
    abstract, body = blocks[start + 1:end], blocks[end:]
    for item in body:
        if item.get("t") == "Header":
            item["c"][0] = max(1, item["c"][0] - 1)
            if text_of(item["c"][2]) == "Abstract":
                item["c"][2] = [{"t": "Str", "c": "English Abstract"}]

    def images(value):
        if isinstance(value, list):
            for item in value:
                images(item)
        elif isinstance(value, dict):
            if value.get("t") == "Image":
                target = value["c"][2][0]
                if re.match(r"[a-zA-Z][a-zA-Z0-9+.-]*:", target):
                    raise ValueError("Paper figures must use local source files.")
                path = (source.parent / target).resolve()
                path.relative_to(PAPER)
                if not path.is_file():
                    raise FileNotFoundError(path.name)
                value["c"][2][0] = "/" + path.relative_to(ROOT).as_posix()
            for child in value.values():
                images(child)

    references = next((i for i, item in enumerate(body)
                       if item.get("t") == "Header"
                       and text_of(item["c"][2]) == "参考文献"), None)
    if references is not None:
        body.insert(references, {"t": "RawBlock", "c": ["typst", "#set par(justify: false)"]})
    images(body)
    return document, abstract, body


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, nargs="?", default=PAPER / "ssmcp-paper.md")
    parser.add_argument("--output", type=Path, default=PAPER / "ssmcp-paper.pdf")
    parser.add_argument("--typst", default="typst", help="Typst executable, version 0.14 or newer")
    args = parser.parse_args()
    source, output = args.source.resolve(), args.output.resolve()
    document, abstract, body = source_document(source)
    temporary_root = ROOT / ".ssmcp/tmp"
    temporary_root.mkdir(parents=True, exist_ok=True)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="paper-typst-", dir=temporary_root) as temporary:
        directory = Path(temporary)
        for name, blocks in [("abstract", abstract), ("body", body)]:
            converted = run(["pandoc", "--from=json", "--to=typst", "--wrap=none"],
                            input=json.dumps({**document, "meta": {}, "blocks": blocks}))
            (directory / f"{name}.typ").write_text(converted, encoding="utf-8")
        relative = directory.relative_to(ROOT).as_posix()
        timestamp = int(dt.datetime(2026, 12, 7, tzinfo=dt.timezone.utc).timestamp())
        run([args.typst, "compile", "--root", str(ROOT),
             "--creation-timestamp", str(timestamp),
             "--input", f"paper-abstract=/{relative}/abstract.typ",
             "--input", f"paper-body=/{relative}/body.typ",
             str(PAPER / "ssmcp-paper.typ"), str(output)], cwd=ROOT)
    sources = [source, PAPER / "ssmcp-paper.typ", PAPER / "build_pdf.py"]
    sources.extend(sorted((PAPER / "figures").glob("*.svg")))
    sources.extend(sorted((PAPER / "vendor/daskol").glob("*.typ")))
    report = {
        "schema_version": 2,
        "author": AUTHOR,
        "paper_version": "0.2",
        "release_date": "2026-12-07",
        "renderer": run([args.typst, "--version"]).strip(),
        "pandoc": run(["pandoc", "--version"]).splitlines()[0],
        "template": {"repository": "https://github.com/daskol/typst-templates",
                     "commit": TEMPLATE_COMMIT, "package": "bloated-neurips 0.8.0",
                     "entrypoint": "neurips2026", "mode": "preprint"},
        "source_sha256": {path.relative_to(ROOT).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
                          for path in sources},
        "pdf": {"file": output.name, "bytes": output.stat().st_size,
                "sha256": hashlib.sha256(output.read_bytes()).hexdigest()},
    }
    (PAPER / "build-info.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
