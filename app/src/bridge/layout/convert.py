"""Tool PC local DOCX worker. Only Rust supplies paths and page indexes."""
import io
import os
import subprocess
import unicodedata
from difflib import SequenceMatcher
import sys
import zipfile
from pathlib import Path

import numpy as np
import pymupdf as pdf
from docx import Document
from docx.enum.section import WD_SECTION
from docx.oxml import OxmlElement, parse_xml
from docx.oxml.ns import qn
from docx.shared import Pt, RGBColor

PIPELINE = None


def vietnamese_words(tesseract, pix):
    if not tesseract:
        return []
    args = [tesseract, "stdin", "stdout", "--tessdata-dir", str(Path(tesseract).parent/"tessdata"),
            "-l", "vie", "--psm", "11", "-c", "tessedit_create_tsv=1"]
    try:
        result = subprocess.run(args, input=pix.tobytes("png"), capture_output=True,
                                timeout=120, check=True, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        words = []
        for line in result.stdout.decode("utf-8").splitlines():
            parts = line.split("\t", 11)
            if len(parts) == 12 and parts[0] == "5" and parts[11].strip():
                x,y,w,h = map(int,parts[6:10])
                words.append((x+w/2,y+h/2,float(parts[10]),parts[11]))
        return words
    except (OSError, subprocess.SubprocessError, ValueError):
        return []


def normalized(text):
    return "".join(c for c in unicodedata.normalize("NFD", text.lower().replace("đ","d")) if c.isalnum())


def scan(pixels, pix, tesseract):
    global PIPELINE
    if PIPELINE is None:
        root = str(Path(sys.executable).parent / "models")
        os.environ.update(PADDLE_PDX_CACHE_HOME=root, HF_HOME=root,
                          PADDLE_PDX_MODEL_SOURCE="BOS", PADDLE_PDX_DISABLE_MODEL_SOURCE_CHECK="True")
        from paddleocr import PPStructureV3
        PIPELINE = PPStructureV3(
            device="cpu", cpu_threads=2, enable_mkldnn=False,
            text_detection_model_name="PP-OCRv5_mobile_det",
            text_recognition_model_name="latin_PP-OCRv5_mobile_rec",
            use_doc_orientation_classify=False, use_doc_unwarping=False,
            use_textline_orientation=False, use_seal_recognition=False,
            use_formula_recognition=False, use_chart_recognition=False,
            use_table_recognition=False, use_region_detection=False)
    result = next(iter(PIPELINE.predict(pixels[:, :, ::-1].copy())))
    words = vietnamese_words(tesseract, pix)
    ocr = result["overall_ocr_res"]
    protected = [b["coordinate"] for b in result["layout_det_res"]["boxes"]
                 if b["label"] in {"image", "figure", "seal", "chart", "formula", "logo"}]
    for box, text, score in zip(ocr["rec_boxes"], ocr["rec_texts"], ocr["rec_scores"]):
        x, y, r, b = box
        if any(l <= (x+r)/2 <= h and t <= (y+b)/2 <= d for l,t,h,d in protected):
            continue
        matches = sorted((cx, conf, value) for cx,cy,conf,value in words if x<=cx<=r and y<=cy<=b)
        if matches:
            other = " ".join(w for _,_,w in matches)
            if text != other:
                similar = SequenceMatcher(None, normalized(text), normalized(other)).ratio()
                if similar < .76 or min(c for _,c,_ in matches) < 84:
                    continue
                text = other
        elif score < .96:
            continue
        yield box, text, (b-y)*.96, "Arial", 0, 0


def spans(page, scale):
    for block in page.get_text("dict", flags=pdf.TEXTFLAGS_DICT & ~pdf.TEXT_PRESERVE_IMAGES)["blocks"]:
        for line in block.get("lines", []):
            if line["dir"][0] < .999:
                continue
            for s in line["spans"]:
                if s.get("alpha", 255) == 0 or s["flags"] & 1:
                    continue
                box = pdf.Rect(s["bbox"]) * page.rotation_matrix
                font = s["font"].lower()
                face = "Times New Roman" if "times" in font or s["flags"] & 4 else "Calibri" if "calibri" in font else "Arial"
                yield [v*scale for v in box], s["text"], s["size"]*scale, face, s["flags"], s["color"]


def backdrop(paragraph, pix, width, height):
    picture = paragraph.add_run().add_picture(io.BytesIO(pix.tobytes("png")), Pt(width), Pt(height))
    inline = picture._inline
    anchor = OxmlElement("wp:anchor")
    for k, v in dict(distT=0, distB=0, distL=0, distR=0, simplePos=0,
                     relativeHeight=0, behindDoc=1, locked=1, layoutInCell=1, allowOverlap=1).items():
        anchor.set(k, str(v))
    origin = OxmlElement("wp:simplePos")
    origin.set("x","0")
    origin.set("y","0")
    anchor.append(origin)
    for axis in "HV":
        pos = OxmlElement("wp:position" + axis)
        pos.set("relativeFrom", "page")
        offset = OxmlElement("wp:posOffset")
        offset.text = "0"
        pos.append(offset)
        anchor.append(pos)
    for child in list(inline):
        if child.tag == qn("wp:docPr"):
            anchor.append(OxmlElement("wp:wrapNone"))
        anchor.append(child)
    inline.getparent().replace(inline, anchor)


def textbox(para, num, rect, text, size, face, flags, color):
    x, y, w, h = rect
    style = ("position:absolute;mso-position-horizontal-relative:page;"
             "mso-position-vertical-relative:page;z-index:2;"
             f"margin-left:{x:.2f}pt;margin-top:{y:.2f}pt;width:{w+1:.2f}pt;height:{h+2:.2f}pt")
    shape = parse_xml(f'<v:rect xmlns:v="urn:schemas-microsoft-com:vml" id="PC{num}" '
                      f'style="{style}" stroked="f" filled="f"><v:textbox inset="0,0,0,0" '
                      'style="mso-wrap-style:none"/></v:rect>')
    pict = OxmlElement("w:pict")
    pict.append(shape)
    para.add_run()._r.append(pict)
    body = OxmlElement("w:txbxContent")
    shape[0].append(body)
    from docx.text.paragraph import Paragraph
    node = OxmlElement("w:p")
    body.append(node)
    p = Paragraph(node, para)
    p.paragraph_format.space_after = p.paragraph_format.space_before = Pt(0)
    p.paragraph_format.line_spacing = Pt(h)
    run = p.add_run(text)
    run.font.name = face
    run.font.size = Pt(size)
    run.bold, run.italic = bool(flags & 16), bool(flags & 2)
    run.font.color.rgb = RGBColor.from_string(f"{color:06X}")
    fit = OxmlElement("w:fitText")
    fit.set(qn("w:val"), str(round(w*20)))
    fit.set(qn("w:id"), str(num))
    run._r.get_or_add_rPr().append(fit)


def fixed(doc, output, mode, tesseract):
    word = Document()
    count = flat = 0
    for i, page in enumerate(doc):
        width, height = page.rect.width, page.rect.height
        scaled = None
        if max(width, height) > 1584:
            # Keep large CAD sheets proportional within the Word page limit.
            ratio = 1583 / max(width, height)
            width, height = width * ratio, height * ratio
            scaled = pdf.open()
            sheet = scaled.new_page(width=width, height=height)
            sheet.show_pdf_page(sheet.rect, doc, i)
            page = sheet
        if not (36 <= width <= 1584 and 36 <= height <= 1584):
            raise ValueError("Khổ trang ngoài giới hạn Word")
        section = word.add_section(WD_SECTION.NEW_PAGE) if i else word.sections[0]
        section.page_width, section.page_height = Pt(width), Pt(height)
        section.top_margin = section.bottom_margin = section.left_margin = section.right_margin = Pt(0)
        para = word.add_paragraph()
        para.paragraph_format.space_after = Pt(0)
        scale = min(2.5, 2600/max(width,height))
        pix = page.get_pixmap(matrix=pdf.Matrix(scale,scale), colorspace=pdf.csRGB, alpha=False)
        rgb = np.frombuffer(pix.samples, np.uint8).reshape(pix.height,pix.width,3)
        candidates = list(spans(page,scale)) if mode != "image" and not page.rotation else []
        if mode == "ai" and not any(t.strip() for _,t,*_ in candidates):
            candidates = scan(rgb, pix, tesseract)
        before = count
        for box, text, size, face, flags, color in candidates:
            x,y,r,b = map(round,box)
            if (not text.strip() or any(ord(c)<32 or c=="�" for c in text)
                    or x<1 or y<1 or r>=pix.width or b>=pix.height or r-x<4 or b-y<5
                    or not 4<=size/scale<=120):
                continue
            # Keep artwork, rules and dark/complex backgrounds in the original pixels.
            region = rgb[y:b,x:r]
            ink = region.min(axis=2)<210
            if not ink.any() or ink.mean()>.5 or ink.all(axis=0).any() or ink.all(axis=1).any():
                continue
            if any(edge.mean()>.18 for edge in (ink[0],ink[-1],ink[:,0],ink[:,-1])):
                continue
            if np.mean(region.max(axis=2)-region.min(axis=2)>45)>.04 and not color:
                continue
            count += 1
            textbox(para,count,(x/scale,y/scale,(r-x)/scale,(b-y)/scale),text,size/scale,face,flags,color)
            pix.set_rect(pdf.IRect(x,y,r,b),(255,255,255))
        flat += int(before == count)
        backdrop(para,pix,width,height)
    word.save(output)
    print(f"PC_RESULT={count} vùng chữ sửa được · {flat} trang giữ nguyên ảnh.")


def main(source, output, mode, spec, tesseract=""):
    with pdf.open(source) as doc:
        if not doc.is_pdf or doc.needs_pass:
            raise ValueError("Cần PDF không khóa")
        indexes = [int(n)-1 for n in spec.split(",")]
        if not 1 <= len(indexes) <= 100 or not all(0<=n<len(doc) for n in indexes):
            raise ValueError("Chọn từ 1 đến 100 trang hợp lệ")
        doc.select(indexes)
        if mode == "flow":
            from pdf2docx import Converter
            converter = Converter(stream=doc.tobytes())
            try:
                converter.convert(output, ignore_page_error=False, multi_processing=False)
            finally:
                converter.close()
            print("PC_RESULT=pdf2docx · Kiểm tra lại bảng, ngắt dòng và số trang.")
        else:
            fixed(doc, output, mode, tesseract)
    with zipfile.ZipFile(output) as z:
        if "word/document.xml" not in z.namelist() or z.testzip():
            raise ValueError("DOCX không hợp lệ")


if __name__ == "__main__":
    main(*sys.argv[1:])
