#!/usr/bin/env python3
"""Build the SSMCP paper from one Markdown source using Pandoc and Typst."""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import importlib.metadata
import json
from pathlib import Path
import re
import shutil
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
    if body and body[0].get("t") == "Header" and text_of(body[0]["c"][2]) == "English Abstract":
        body.insert(0, {"t": "RawBlock", "c": ["typst", "#pagebreak(weak: true)"]})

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
        body.insert(references, {"t": "RawBlock", "c": ["typst", "#set par(justify: false)\n#set text(size: 9.5pt)"]})
    # Keep table legends and their data together, in the same order as the source.
    grouped = []
    for item in body:
        if item["t"] == "Table":
            caption = grouped.pop()
            if caption["t"] != "Para" or not text_of(caption["c"]).startswith("表 "):
                raise ValueError("Each table needs a labelled paragraph.")
            grouped.extend([
                {"t": "RawBlock", "c": ["typst", "#block(breakable: false)[\n#align(center)[#text(size: 9.5pt, fill: rgb(\"#193e5b\"))["]},
                caption, {"t": "RawBlock", "c": ["typst", "]]"]},
                item, {"t": "RawBlock", "c": ["typst", "]"]},
            ])
        else:
            if item["t"] == "Header" and text_of(item["c"][2]) in ("1 绪论", "9.7 重复、遗漏与人工核对的代价", "10 结论与展望", "参考文献"):
                grouped.append({"t": "RawBlock", "c": ["typst", "#pagebreak(weak: true)"]})
            grouped.append(item)
    body = grouped
    images(body)
    return document, abstract, body


def paper_metadata(document: dict) -> dict:
    metadata = document["meta"]
    title = text_of(metadata.get("title")).strip()
    if not title:
        raise ValueError("Paper title metadata is required.")
    label = text_of(metadata.get("version")).strip()
    match = re.search(r"(?:^|\s)v?([0-9]+(?:\.[0-9]+)*(?:[-+][A-Za-z0-9.-]+)?)$", label)
    if not match:
        raise ValueError("Paper version metadata must end with a version such as v0.3.")
    date = dt.date.fromisoformat(text_of(metadata.get("date")).strip())
    license_name = text_of(metadata.get("license")).strip()
    if not license_name:
        raise ValueError("Paper license metadata is required.")
    return {"title": title, "version": match.group(1), "label": label, "date": date,
            "license": license_name}


def compile_pdf(args, output: Path, inputs: dict[str, str], timestamp: int) -> str:
    entrypoint = PAPER / "ssmcp-paper.typ"
    if args.typst_backend == "python":
        try:
            import typst
        except ImportError as error:
            raise RuntimeError("The Python Typst backend requires the typst package.") from error
        typst.compile(entrypoint, output, root=ROOT, sys_inputs=inputs, timestamp=timestamp)
        return "typst-py " + importlib.metadata.version("typst")
    command = [args.typst, "compile", "--root", str(ROOT),
               "--creation-timestamp", str(timestamp)]
    for name, value in inputs.items():
        command.extend(["--input", f"{name}={value}"])
    run([*command, str(entrypoint), str(output)], cwd=ROOT)
    return run([args.typst, "--version"]).strip()


def link_citations(typst_body: str) -> str:
    """Link Pandoc's escaped numeric citations to the numbered bibliography."""
    marker = re.compile(r"\\\[(\d+)\\\]")
    entries = re.compile(r"^\\\[(\d+)\\\] ", re.MULTILINE).findall(typst_body)
    if not entries:
        return typst_body
    if entries != [str(i) for i in range(1, len(entries) + 1)]:
        raise ValueError("References must be consecutively numbered.")

    def render(match):
        number = match[1]
        if number not in entries:
            raise ValueError(f"Missing reference {number}")
        label = f"<bib-{number}>"
        if match.start() == 0 or typst_body[match.start() - 1] == "\n":
            return f"#box[{match[0]}]{label}"
        return f"#link({label})[{match[0]}]"

    return marker.sub(render, typst_body)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, nargs="?", default=PAPER / "ssmcp-paper.md")
    parser.add_argument("--output", type=Path, default=PAPER / "ssmcp-paper.pdf")
    parser.add_argument("--typst", default="typst", help="Typst executable, version 0.14 or newer")
    parser.add_argument("--typst-backend", choices=("cli", "python"), default="cli",
                        help="Compiler backend; Python uses the optional typst package")
    args = parser.parse_args()
    source, output = args.source.resolve(), args.output.resolve()
    document, abstract, body = source_document(source)
    metadata = paper_metadata(document)
    temporary_root = ROOT / ".ssmcp/tmp"
    temporary_root.mkdir(parents=True, exist_ok=True)
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="paper-typst-", dir=temporary_root) as temporary:
        directory = Path(temporary)
        for name, blocks in [("abstract", abstract), ("body", body)]:
            converted = run(["pandoc", "--from=json", "--to=typst", "--wrap=none"],
                            input=json.dumps({**document, "meta": {}, "blocks": blocks}))
            if name == "body":
                converted = link_citations(converted)
            (directory / f"{name}.typ").write_text(converted, encoding="utf-8")
        relative = directory.relative_to(ROOT).as_posix()
        timestamp = int(dt.datetime.combine(metadata["date"], dt.time(),
                                           tzinfo=dt.timezone.utc).timestamp())
        inputs = {
            "paper-abstract": f"/{relative}/abstract.typ",
            "paper-body": f"/{relative}/body.typ",
            "paper-title": metadata["title"],
            "paper-date": metadata["date"].isoformat(),
            "paper-label": metadata["label"],
            "paper-license": metadata["license"],
        }
        renderer = compile_pdf(args, output, inputs, timestamp)
    sources = [source, PAPER / "ssmcp-paper.typ", PAPER / "build_pdf.py"]
    sources.extend(sorted((PAPER / "figures").glob("*.svg")))
    sources.extend(sorted((PAPER / "vendor/daskol").glob("*.typ")))
    evidence = [
        PAPER / "validation.json",
        ROOT / "docs/validation/mcpfs-2026-12-08.json",
        ROOT / "docs/validation/wag-2026-12-09.json",
        PAPER / "relay-validation.json",
        PAPER / "append-validation.json",
        PAPER / "trials.json", PAPER / "identity.json", PAPER / "mounts.json",
    ]
    sources.extend(sorted(p for p in PAPER.glob("*.py") if p not in sources))
    report = {
        "schema_version": 4,
        "author": AUTHOR,
        "paper_title": metadata["title"],
        "paper_version": metadata["version"],
        "paper_label": metadata["label"],
        "paper_date": metadata["date"].isoformat(),
        "license": metadata["license"],
        "renderer": renderer,
        "renderer_backend": args.typst_backend,
        "pandoc": run(["pandoc", "--version"]).splitlines()[0],
        "template": {"repository": "https://github.com/daskol/typst-templates",
                     "commit": TEMPLATE_COMMIT, "package": "bloated-neurips 0.8.0",
                     "entrypoint": "neurips2026", "mode": "custom-notice"},
        "source_sha256": {path.relative_to(ROOT).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
                          for path in sources},
        "evidence_sha256": {path.relative_to(ROOT).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
                            for path in evidence},
        "pdf": {"file": output.name, "bytes": output.stat().st_size,
                "sha256": hashlib.sha256(output.read_bytes()).hexdigest()},
    }
    if shutil.which("pdfinfo"):
        information = run(["pdfinfo", str(output)])
        pages = re.search(r"^Pages:\s+(\d+)\s*$", information, re.MULTILINE)
        if pages is None:
            raise ValueError("pdfinfo did not report the generated PDF page count.")
        report["pdf"]["pages"] = int(pages.group(1))
    (PAPER / "build-info.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
