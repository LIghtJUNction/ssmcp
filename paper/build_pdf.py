#!/usr/bin/env python3
"""Build the public SSMCP paper from Markdown without keeping intermediates.

Usage: python3 paper/build_pdf.py paper/ssmcp-thesis.md
Requires Pandoc, LibreOffice Writer, Noto Serif/Sans CJK SC fonts, python-docx,
pypdf (with compress_identical_objects), and CairoSVG for local SVG figures.
Rendering is offline. Byte reproducibility requires the same fonts and toolchain.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import json
from pathlib import Path
import re
import shutil
import statistics
import subprocess
import tempfile

from docx import Document
from docx.enum.style import WD_STYLE_TYPE
from docx.enum.table import WD_TABLE_ALIGNMENT, WD_CELL_VERTICAL_ALIGNMENT
from docx.enum.text import WD_ALIGN_PARAGRAPH, WD_TAB_ALIGNMENT, WD_TAB_LEADER
from docx.oxml import OxmlElement
from docx.oxml.ns import qn
from docx.shared import Cm, Pt, RGBColor
from pypdf import PdfReader, PdfWriter
from pypdf.generic import ArrayObject, ByteStringObject, NameObject


TITLE = "SSMCP：安全私有的 MCP 服务器聚合网关设计与实现"
ENGLISH_TITLE = (
    "SSMCP: Design and Implementation of a Secure and Private "
    "MCP Server Aggregation Gateway"
)
AUTHOR = "lightjunction"
EMAIL = "lightjunction.me@gmail.com"
AFFILIATION = "郑州大学"
RELEASE_DATE = "2026-12-07"
BODY_FONT = "Noto Serif CJK SC"
HEADING_FONT = "Noto Sans CJK SC"


def run(argv: list[str], **kwargs) -> subprocess.CompletedProcess:
    result = subprocess.run(argv, capture_output=True, text=True, **kwargs)
    if result.returncode:
        raise RuntimeError(f"{argv[0]} failed:\n{result.stdout}\n{result.stderr}")
    return result


def text_of(node) -> str:
    if isinstance(node, list):
        return "".join(text_of(part) for part in node)
    if not isinstance(node, dict):
        return ""
    kind = node.get("t")
    value = node.get("c")
    if kind in {"Str", "Code", "Math"}:
        return value if isinstance(value, str) else value[-1]
    if kind in {"Space", "SoftBreak", "LineBreak"}:
        return " "
    return text_of(value)


def convert_ast(source: Path, temporary: Path) -> dict:
    result = run(["pandoc", str(source), "--from=markdown", "--to=json"])
    document = json.loads(result.stdout)
    document["meta"] = {}
    blocks = document["blocks"]
    if blocks and blocks[0].get("t") == "Header":
        title = text_of(blocks[0]["c"][2]).replace(" ", "")
        if title == TITLE.replace(" ", ""):
            blocks.pop(0)
    # The Markdown keeps its public byline for GitHub readers; the PDF cover
    # already includes it. Remove only that known leading byline paragraph.
    if blocks and blocks[0].get("t") == "Para":
        byline = text_of(blocks[0])
        if all(label in byline for label in ("作者：", "邮箱：", "作者单位：", "版本：")):
            blocks.pop(0)
    headers = [part for part in blocks if part.get("t") == "Header"]
    minimum_level = min((part["c"][0] for part in headers), default=1)
    for part in headers:
        part["c"][0] = max(1, part["c"][0] - minimum_level + 1)

    def visit(value):
        if isinstance(value, list):
            for item in value:
                visit(item)
        elif isinstance(value, dict):
            if value.get("t") == "Image":
                target = value["c"][2][0]
                if re.match(r"[a-zA-Z][a-zA-Z0-9+.-]*:", target):
                    raise ValueError("Paper images must be local source files.")
                image_path = (source.parent / target).resolve()
                image_path.relative_to(source.parent.resolve())
                if not image_path.is_file():
                    raise FileNotFoundError(image_path.name)
                if image_path.suffix.lower() == ".svg":
                    import cairosvg

                    digest = hashlib.sha256(image_path.read_bytes()).hexdigest()[:16]
                    rendered = temporary / f"figure-{digest}.png"
                    cairosvg.svg2png(
                        url=str(image_path), write_to=str(rendered), scale=2.5
                    )
                    image_path = rendered
                value["c"][2][0] = str(image_path)
            for child in value.values():
                visit(child)

    visit(document)
    return document


def font_settings(style, name: str, size: float, bold: bool = False):
    style.font.name = name
    style.font.size = Pt(size)
    style.font.bold = bold
    style.font.color.rgb = RGBColor.from_string("202124")
    properties = style.element.get_or_add_rPr()
    fonts = properties.find(qn("w:rFonts"))
    if fonts is None:
        fonts = OxmlElement("w:rFonts")
        properties.insert(0, fonts)
    for key in ("ascii", "hAnsi", "eastAsia", "cs"):
        fonts.set(qn(f"w:{key}"), name)
    for key in ("asciiTheme", "hAnsiTheme", "eastAsiaTheme", "cstheme"):
        fonts.attrib.pop(qn(f"w:{key}"), None)


def paragraph_xml(paragraph, name: str, value: str = "true"):
    properties = paragraph._p.get_or_add_pPr()
    element = properties.find(qn(f"w:{name}"))
    if element is None:
        element = OxmlElement(f"w:{name}")
        properties.append(element)
    element.set(qn("w:val"), value)


def set_style(document, name: str, font: str, size: float, bold: bool = False):
    style = (
        document.styles[name]
        if name in document.styles
        else document.styles.add_style(name, WD_STYLE_TYPE.PARAGRAPH)
    )
    font_settings(style, font, size, bold)
    return style


def field(paragraph, instruction: str):
    element = OxmlElement("w:fldSimple")
    element.set(qn("w:instr"), instruction)
    paragraph._p.append(element)


def prepare_document(path: Path):
    document = Document(path)
    normal = set_style(document, "Normal", BODY_FONT, 11)
    normal.paragraph_format.line_spacing = Pt(15.4)
    normal.paragraph_format.space_before = Pt(0)
    normal.paragraph_format.space_after = Pt(2)
    normal.paragraph_format.first_line_indent = Pt(22)
    normal.paragraph_format.widow_control = True
    for name in ["Body Text", "First Paragraph", "Compact"]:
        if name in document.styles:
            style = set_style(document, name, BODY_FONT, 11)
            style.paragraph_format.line_spacing = Pt(15.4)
            style.paragraph_format.space_before = Pt(0)
            style.paragraph_format.space_after = Pt(2)
            style.paragraph_format.first_line_indent = Pt(22)
            style.paragraph_format.widow_control = True
    for level, size in [(1, 16), (2, 13), (3, 11.5), (4, 11)]:
        style = set_style(document, f"Heading {level}", HEADING_FONT, size, True)
        style.paragraph_format.first_line_indent = Pt(0)
        style.paragraph_format.space_before = Pt(10 if level > 1 else 4)
        style.paragraph_format.space_after = Pt(5 if level > 1 else 7)
        style.paragraph_format.line_spacing = Pt(size * 1.3)
        style.paragraph_format.keep_with_next = True
        style.paragraph_format.page_break_before = level == 1
        properties = style.element.get_or_add_pPr()
        outline = properties.find(qn("w:outlineLvl"))
        if outline is None:
            outline = OxmlElement("w:outlineLvl")
            properties.append(outline)
        outline.set(qn("w:val"), str(level - 1))
    for name in ["Caption", "Image Caption", "Table Caption"]:
        style = set_style(document, name, HEADING_FONT, 9.5)
        style.paragraph_format.first_line_indent = Pt(0)
        style.paragraph_format.alignment = WD_ALIGN_PARAGRAPH.CENTER
        style.paragraph_format.line_spacing = Pt(13.3)
        style.paragraph_format.space_before = Pt(4)
        style.paragraph_format.space_after = Pt(8)
        style.paragraph_format.keep_with_next = name == "Table Caption"
    for name in ["Source Code", "Verbatim Char"]:
        if name in document.styles:
            style = document.styles[name]
            font_settings(style, "DejaVu Sans Mono", 8.5)
            if style.type == WD_STYLE_TYPE.PARAGRAPH:
                style.paragraph_format.first_line_indent = Pt(0)
                style.paragraph_format.line_spacing = Pt(11.5)
                style.paragraph_format.space_after = Pt(1)
    for name in ["Hyperlink", "FollowedHyperlink"]:
        if name in document.styles:
            document.styles[name].font.color.rgb = RGBColor.from_string("29546E")
            document.styles[name].font.underline = False

    for section in document.sections:
        section.page_width = Cm(21)
        section.page_height = Cm(29.7)
        section.top_margin = Cm(2.25)
        section.bottom_margin = Cm(2.05)
        section.left_margin = Cm(2.4)
        section.right_margin = Cm(2.4)
        section.header_distance = Cm(1.05)
        section.footer_distance = Cm(1.05)
        section.different_first_page_header_footer = True
        header = section.header.paragraphs[0]
        header.text = "SSMCP 安全私有 MCP 聚合网关"
        header.paragraph_format.first_line_indent = Pt(0)
        header.paragraph_format.space_after = Pt(0)
        for item in header.runs:
            item.font.name = HEADING_FONT
            item.font.size = Pt(8)
            item.font.color.rgb = RGBColor.from_string("777777")
        footer = section.footer.paragraphs[0]
        footer.alignment = WD_ALIGN_PARAGRAPH.CENTER
        footer.paragraph_format.first_line_indent = Pt(0)
        field(footer, "PAGE")

    in_references = False
    for paragraph in document.paragraphs:
        paragraph_xml(paragraph, "wordWrap")
        if paragraph.style.name == "Heading 1":
            in_references = paragraph.text.strip() == "参考文献"
        elif in_references:
            paragraph.paragraph_format.left_indent = Pt(22)
            paragraph.paragraph_format.first_line_indent = Pt(-22)
            paragraph.paragraph_format.space_after = Pt(5)
        if paragraph.style.name == "Image Caption":
            estimated_width = 9.5 * sum(
                1 if ord(char) > 255 else 0.55 for char in paragraph.text
            )
            if estimated_width > Cm(16.2).pt and "。" in paragraph.text:
                # Break a long caption at a sentence boundary instead of leaving
                # its last one or two Chinese characters alone on a second line.
                paragraph.text = paragraph.text.replace("。", "。\n", 1)
        if paragraph.style.name.startswith("Heading"):
            paragraph_xml(paragraph, "outlineLvl", str(int(paragraph.style.name.split()[-1]) - 1))
            for item in paragraph.runs:
                item.font.name = HEADING_FONT
        if paragraph._p.xpath(".//w:drawing"):
            paragraph.alignment = WD_ALIGN_PARAGRAPH.CENTER
            paragraph.paragraph_format.first_line_indent = Pt(0)
            # Exact body leading would clip a tall inline figure to one line.
            paragraph.paragraph_format.line_spacing = 1.0
            paragraph.paragraph_format.space_before = Pt(6)
            paragraph.paragraph_format.space_after = Pt(3)
            paragraph.paragraph_format.keep_with_next = True
        if paragraph.style.name.startswith("List") or paragraph._p.xpath("./w:pPr/w:numPr"):
            paragraph.paragraph_format.first_line_indent = None

    available_width = Cm(16.2)
    for shape in document.inline_shapes:
        maximum_height = Cm(17)
        factor = min(1.0, available_width / shape.width, maximum_height / shape.height)
        if factor < 1:
            shape.width = int(shape.width * factor)
            shape.height = int(shape.height * factor)
    for table in document.tables:
        table.alignment = WD_TABLE_ALIGNMENT.CENTER
        table.autofit = False
        widths = [column.width or 1 for column in table.columns]
        if max(widths) - min(widths) < Cm(0.03):
            # Pipe tables have equal implicit widths; allocate space according to
            # their content, while preserving explicit Pandoc column widths.
            def text_width(value):
                return sum(2 if ord(char) > 255 else 1 for char in value)

            weights = []
            for index in range(len(widths)):
                values = [text_width(row.cells[index].text) for row in table.rows]
                typical = statistics.median(values[1:]) if len(values) > 1 else values[0]
                weights.append(max(8, values[0], typical) ** 0.55)
            widths = weights
        total = sum(widths)
        widths = [int(available_width * width / total) for width in widths]
        for column, width in zip(table.columns, widths):
            column.width = width
        for row_index, row in enumerate(table.rows):
            row_properties = row._tr.get_or_add_trPr()
            no_split = OxmlElement("w:cantSplit")
            row_properties.append(no_split)
            if row_index == 0:
                header = OxmlElement("w:tblHeader")
                row_properties.append(header)
            for index, cell in enumerate(row.cells):
                cell.width = widths[min(index, len(widths) - 1)]
                cell.vertical_alignment = WD_CELL_VERTICAL_ALIGNMENT.TOP
                properties = cell._tc.get_or_add_tcPr()
                margins = OxmlElement("w:tcMar")
                for name, value in [("top", "30"), ("bottom", "30"), ("left", "70"), ("right", "70")]:
                    margin = OxmlElement(f"w:{name}")
                    margin.set(qn("w:w"), value)
                    margin.set(qn("w:type"), "dxa")
                    margins.append(margin)
                properties.append(margins)
                borders = OxmlElement("w:tcBorders")
                for side in ("top", "bottom", "left", "right"):
                    border = OxmlElement(f"w:{side}")
                    border.set(qn("w:val"), "single" if side == "bottom" or (row_index == 0 and side == "top") else "nil")
                    border.set(qn("w:color"), "707070" if row_index == 0 else "DADCE0")
                    border.set(qn("w:sz"), "5" if row_index == 0 else "3")
                    borders.append(border)
                properties.append(borders)
                for paragraph in cell.paragraphs:
                    paragraph.paragraph_format.first_line_indent = Pt(0)
                    paragraph.paragraph_format.line_spacing = Pt(13.0)
                    paragraph.paragraph_format.space_after = Pt(2)
                    paragraph.paragraph_format.keep_with_next = row_index == 0
                    paragraph_xml(paragraph, "wordWrap")
                    for item in paragraph.runs:
                        item.font.size = Pt(9.5)
                        if row_index == 0:
                            item.font.bold = True

    headings = []
    for index, paragraph in enumerate(document.paragraphs):
        if paragraph.style.name != "Heading 1":
            continue
        name = f"thesis_section_{index}"
        start = OxmlElement("w:bookmarkStart")
        start.set(qn("w:id"), str(5000 + index))
        start.set(qn("w:name"), name)
        end = OxmlElement("w:bookmarkEnd")
        end.set(qn("w:id"), str(5000 + index))
        paragraph._p.insert(0, start)
        paragraph._p.append(end)
        headings.append((paragraph.text, name))

    for name, size, bold in [("Cover Label", 12, False), ("Cover Title", 21, True), ("Cover English", 13, False), ("Cover Meta", 11, False), ("Contents Title", 16, True), ("Contents Entry", 11, False)]:
        style = set_style(document, name, HEADING_FONT, size, bold)
        style.paragraph_format.first_line_indent = Pt(0)
        style.paragraph_format.line_spacing = Pt(size * 1.4)
    anchor = document.element.body[0]

    def prepend(text: str, style: str):
        paragraph = document.add_paragraph(text, style)
        anchor.addprevious(paragraph._p)
        return paragraph

    label = prepend("毕业论文 · 公开初稿 v0.1", "Cover Label")
    label.alignment = WD_ALIGN_PARAGRAPH.CENTER
    label.paragraph_format.space_before = Pt(72)
    label.paragraph_format.space_after = Pt(30)
    title = prepend("SSMCP：安全私有的 MCP\n服务器聚合网关设计与实现", "Cover Title")
    title.alignment = WD_ALIGN_PARAGRAPH.CENTER
    title.paragraph_format.space_after = Pt(18)
    english = prepend(ENGLISH_TITLE, "Cover English")
    english.alignment = WD_ALIGN_PARAGRAPH.CENTER
    english.paragraph_format.space_after = Pt(48)
    for text in [f"作者  {AUTHOR}", f"邮箱  {EMAIL}", f"作者单位  {AFFILIATION}"]:
        paragraph = prepend(text, "Cover Meta")
        paragraph.alignment = WD_ALIGN_PARAGRAPH.CENTER
        paragraph.paragraph_format.space_after = Pt(10)
    date = prepend(RELEASE_DATE, "Cover Meta")
    date.alignment = WD_ALIGN_PARAGRAPH.CENTER
    date.paragraph_format.space_before = Pt(30)
    date.paragraph_format.space_after = Pt(14)
    license_note = prepend("论文许可 CC BY 4.0", "Cover Meta")
    license_note.alignment = WD_ALIGN_PARAGRAPH.CENTER
    license_note.paragraph_format.space_after = Pt(0)
    toc_title = prepend("目录", "Contents Title")
    toc_title.paragraph_format.page_break_before = True
    toc_title.paragraph_format.space_after = Pt(16)
    toc_entries = []
    for title, bookmark in headings:
        paragraph = prepend("", "Contents Entry")
        paragraph.paragraph_format.space_after = Pt(7)
        paragraph.paragraph_format.tab_stops.add_tab_stop(
            available_width, WD_TAB_ALIGNMENT.RIGHT, WD_TAB_LEADER.DOTS
        )
        toc_entries.append((paragraph, title, bookmark))
    properties = document.core_properties
    properties.title = TITLE
    properties.author = AUTHOR
    properties.last_modified_by = AUTHOR
    properties.subject = "公开初稿 v0.1；安全私有 MCP 聚合网关"
    properties.comments = "CC BY 4.0"
    properties.created = dt.datetime(2026, 12, 7, tzinfo=dt.timezone.utc)
    properties.modified = properties.created
    return document, toc_entries


def set_toc(entries, pages: dict[str, int]):
    for paragraph, title, bookmark in entries:
        paragraph.clear()
        link = OxmlElement("w:hyperlink")
        link.set(qn("w:anchor"), bookmark)
        run_element = OxmlElement("w:r")
        text = OxmlElement("w:t")
        text.text = title
        run_element.append(text)
        link.append(run_element)
        paragraph._p.append(link)
        paragraph.add_run(f"\t{pages.get(title, '–')}")


def outline_pages(reader: PdfReader) -> dict[str, int]:
    pages = {}

    def visit(items):
        for item in items:
            if isinstance(item, list):
                visit(item)
            else:
                page = reader.get_destination_page_number(item)
                if page is not None:
                    pages[str(item.title)] = page + 1

    visit(reader.outline)
    return pages


def normalize_pdf(source: Path, destination: Path, digest: bytes):
    reader = PdfReader(source)
    writer = PdfWriter()
    writer.clone_document_from_reader(reader)
    writer._root_object.pop(NameObject("/Metadata"), None)
    if "/Names" in writer._root_object:
        writer._root_object["/Names"].pop(NameObject("/EmbeddedFiles"), None)
    writer.metadata = {
        "/Title": TITLE,
        "/Author": AUTHOR,
        "/Subject": f"公开初稿 v0.1；{AFFILIATION}；{EMAIL}；CC BY 4.0",
        "/Creator": "SSMCP public paper build",
        "/Producer": "LibreOffice and pypdf",
        "/CreationDate": "D:20261207000000+08'00'",
        "/ModDate": "D:20261207000000+08'00'",
    }
    writer._ID = ArrayObject([ByteStringObject(digest[:16]), ByteStringObject(digest[:16])])
    # Removing a catalog entry alone leaves its timestamped stream orphaned.
    # Purge unreachable objects as well so no stale XMP or hidden content remains.
    writer.compress_identical_objects()
    for page in writer.pages:
        for annotation in page.get("/Annots", []):
            obj = annotation.get_object()
            if obj.get("/Subtype") != "/Link":
                raise ValueError("Unexpected non-link annotation in generated PDF.")
            action = obj.get("/A")
            if action and str(action.get("/URI", "")).lower().startswith("file:"):
                raise ValueError("Local file URI found in generated PDF.")
    destination.parent.mkdir(parents=True, exist_ok=True)
    with destination.open("wb") as stream:
        writer.write(stream)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", nargs="?", type=Path, default=Path(__file__).with_name("ssmcp-thesis.md"))
    parser.add_argument("--output", type=Path)
    arguments = parser.parse_args()
    source = arguments.source.resolve()
    output = (arguments.output or source.with_suffix(".pdf")).resolve()
    office = shutil.which("soffice") or shutil.which("libreoffice")
    if not shutil.which("pandoc") or not office:
        raise SystemExit("Install Pandoc and LibreOffice before building the paper.")
    with tempfile.TemporaryDirectory(prefix="ssmcp-paper-") as directory:
        temporary = Path(directory)
        ast = convert_ast(source, temporary)
        intermediate = temporary / "paper.docx"
        run(
            ["pandoc", "--from=json", "--to=docx", "--standalone", "--output", str(intermediate)],
            input=json.dumps(ast, ensure_ascii=False),
        )
        document, contents = prepare_document(intermediate)
        page_map = {}
        raw_pdf = temporary / "paper.pdf"
        for attempt in range(4):
            set_toc(contents, page_map)
            document.save(intermediate)
            raw_pdf.unlink(missing_ok=True)
            run(
                [office, f"-env:UserInstallation={temporary.joinpath('lo-profile').as_uri()}",
                 "--headless", "--convert-to", 'pdf:writer_pdf_Export:{"ExportBookmarks":{"type":"boolean","value":"true"}}',
                 "--outdir", str(temporary), str(intermediate)],
                timeout=90,
            )
            if not raw_pdf.is_file():
                raise RuntimeError("LibreOffice did not create the paper PDF.")
            current = outline_pages(PdfReader(raw_pdf))
            missing = [title for _, title, _ in contents if title not in current]
            if missing:
                raise RuntimeError("PDF outline missing headings: " + ", ".join(missing))
            current = {title: current[title] for _, title, _ in contents}
            if current == page_map:
                break
            page_map = current
        else:
            raise RuntimeError("Table of contents pagination did not stabilize.")
        digest = hashlib.sha256(source.read_bytes())
        for figure in sorted(source.parent.joinpath("figures").glob("*.svg")):
            digest.update(figure.read_bytes())
        normalize_pdf(raw_pdf, output, digest.digest())
        reader = PdfReader(output)
        print(json.dumps({"output": output.name, "pages": len(reader.pages), "bytes": output.stat().st_size,
                          "sha256": hashlib.sha256(output.read_bytes()).hexdigest(),
                          "author": reader.metadata.author, "contents": page_map}, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
