"""Read the generated DOCX, never the source PDF. Render locally for Tool PC."""
import os
import sys
from functools import lru_cache
from html import escape
from pathlib import Path

import pymupdf as pdf
from docx import Document
from docx.oxml.ns import qn
from docx.table import Table
from docx.text.paragraph import Paragraph
from docx.text.run import Run


@lru_cache(maxsize=16)
def font_for(face, bold, italic):
    # Use only a fixed set of system fonts, never a file path from the document.
    stem = {"Times New Roman": "times", "Calibri": "calibri"}.get(face, "arial")
    index = int(bold) + 2 * int(italic)
    suffix = ("", "b", "i", "z") if stem == "calibri" else ("", "bd", "i", "bi")
    path = Path(os.environ.get("SystemRoot", "C:/Windows")) / "Fonts" / (stem + suffix[index] + ".ttf")
    if path.is_file():
        return pdf.Font(fontfile=str(path))
    return pdf.Font(("helv", "hebo", "heit", "hebi")[index])


def draw_box(page, shape, paragraph):
    attrs = dict(s.split(":", 1) for s in shape.get("style").split(";") if ":" in s)
    left = float(attrs["margin-left"].removesuffix("pt"))
    top = float(attrs["margin-top"].removesuffix("pt"))
    node = next(shape.iter(qn("w:r")))
    run = Run(node, paragraph)
    text = run.text
    if not text.strip():
        return
    font = font_for(run.font.name, bool(run.bold), bool(run.italic))
    size = run.font.size.pt
    width = int(next(node.iter(qn("w:fitText"))).get(qn("w:val"))) / 20
    length = font.text_length(text, fontsize=size)
    if length <= 0:
        return
    height = float(attrs["height"].removesuffix("pt")) - 2
    baseline = top + (height + size * (font.ascender + font.descender)) / 2
    start = pdf.Point(left, baseline)
    color = tuple(c/255 for c in run.font.color.rgb)
    writer = pdf.TextWriter(page.rect)
    writer.append(start, text, font=font, fontsize=size)
    writer.write_text(page, color=color, morph=(start, pdf.Matrix(width/length, 1)))


def fixed_preview(doc, output):
    with pdf.open() as result:
        for para in doc.paragraphs:
            anchor = next(para._p.iter(qn("wp:anchor")), None)
            if anchor is None:
                continue
            extent = anchor.find(qn("wp:extent"))
            page = result.new_page(width=int(extent.get("cx"))/12700,
                                   height=int(extent.get("cy"))/12700)
            ref = next(anchor.iter(qn("a:blip"))).get(qn("r:embed"))
            page.insert_image(page.rect, stream=doc.part.related_parts[ref].blob, keep_proportion=False)
            for shape in para._p.iter("{urn:schemas-microsoft-com:vml}rect"):
                draw_box(page, shape, para)
        if not len(result) or len(result) != len(doc.sections):
            raise ValueError("Số trang bản xem không khớp DOCX.")
        result.subset_fonts()
        result.save(output, garbage=4, deflate=True)


def flow_preview(doc, output):
    # Reflow the paragraphs, embedded pictures and table cells of pdf2docx.
    archive = pdf.Archive()
    images = {}

    def contents(paragraph):
        parts = []
        for node in paragraph._p.iter():
            if node.tag == qn("w:t"):
                parts.append(escape(node.text or ""))
            elif node.tag == qn("w:br"):
                parts.append("<br/>")
            elif node.tag == qn("a:blip"):
                ref = node.get(qn("r:embed"))
                if ref not in doc.part.related_parts:
                    continue
                if ref not in images:
                    part = doc.part.related_parts[ref]
                    images[ref] = "image" + str(len(images)) + Path(str(part.partname)).suffix
                    archive.add(part.blob, images[ref])
                parts.append('<img src="' + escape(images[ref]) + '"/>')
        return "".join(parts)

    body = []
    for block in doc.iter_inner_content():
        if isinstance(block, Paragraph):
            body.append("<p>" + contents(block) + "</p>")
        elif isinstance(block, Table):
            body.append("<table>")
            for row in block.rows:
                body.append("<tr>")
                previous = None
                for cell in row.cells:
                    if previous is not cell._tc:
                        body.append("<td>" + "<br/>".join(contents(p) for p in cell.paragraphs) + "</td>")
                    previous = cell._tc
                body.append("</tr>")
            body.append("</table>")
    css = ("body{font-size:11pt} table{border-collapse:collapse;width:100%}"
           "td{border:0.6pt solid #555;padding:4pt} img{max-width:100%;max-height:680pt}")
    story = pdf.Story(html="".join(body), user_css=css, archive=archive)
    writer = pdf.DocumentWriter(str(output))
    rect = pdf.paper_rect("a4")
    try:
        for _ in range(200):
            device = writer.begin_page(rect)
            more, _ = story.place(rect + (32,32,-32,-32))
            story.draw(device)
            writer.end_page()
            if not more:
                return
        raise ValueError("Bản xem quá dài.")
    finally:
        writer.close()


if __name__ == "__main__":
    source, output, mode = sys.argv[1:]
    doc = Document(source)
    (flow_preview if mode == "flow" else fixed_preview)(doc, output)
