"""Decks with a placeholder that has no frame of its own, to ask PowerPoint where it draws it.

placeholder_frames.py decks ROOT    write ROOT/cut/<case>.pptx from crates/eoc/tests/missing/deck.pptx,
                                    then run placeholder_frames.ps1 into ROOT/answers.txt through .tools/office.py
placeholder_frames.py table ROOT    write crates/eoc/tests/powerpoint/placeholder_frames.tsv
"""
import re
import sys
from pathlib import Path

from PIL import Image, ImageChops

from missing_parts import FIXTURES, HOME, read, write

SLIDE = "ppt/slides/slide2.xml"
LINKS = "ppt/slides/_rels/slide2.xml.rels"
MASTER = "ppt/slideMasters/slideMaster1.xml"
TARGET = HOME / "crates/eoc/tests/powerpoint/placeholder_frames.tsv"

LOOK = (
    '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="00AA00"/></a:solidFill>'
    '<a:ln w="25400"><a:solidFill><a:srgbClr val="AA0000"/></a:solidFill></a:ln>'
)


def frame(width, height):
    return f'<a:xfrm><a:off x="1000000" y="2000000"/><a:ext cx="{width}" cy="{height}"/></a:xfrm>'


# case: layout, placeholder of the slide, edits as (part, what, value)
CASES = {
    "title-in-layout": (6, '<p:ph type="title"/>', []),
    "title-not-in-layout": (7, '<p:ph type="title"/>', []),
    "centered-title-not-in-layout": (7, '<p:ph type="ctrTitle"/>', []),
    "body-not-in-layout": (6, '<p:ph type="body" idx="99"/>', []),
    "body-first-index-not-in-layout": (6, '<p:ph type="body" idx="1"/>', []),
    "subtitle-not-in-layout": (6, '<p:ph type="subTitle" idx="1"/>', []),
    "object-not-in-layout": (6, '<p:ph idx="99"/>', []),
    "picture-not-in-layout": (6, '<p:ph type="pic" idx="99"/>', []),
    "chart-not-in-layout": (6, '<p:ph type="chart" idx="99"/>', []),
    "table-not-in-layout": (6, '<p:ph type="tbl" idx="99"/>', []),
    "date-other-index": (6, '<p:ph type="dt" idx="99"/>', []),
    "footer-other-index": (6, '<p:ph type="ftr" idx="99"/>', []),
    "number-other-index": (6, '<p:ph type="sldNum" idx="99"/>', []),
    "body-other-index-in-layout": (9, '<p:ph type="body" idx="99"/>', []),
    "picture-other-index-in-layout": (9, '<p:ph type="pic" idx="99"/>', []),
    "title-index-of-body": (9, '<p:ph type="title" idx="2"/>', []),
    "body-index-of-picture": (9, '<p:ph type="body" idx="1"/>', []),
    "object-index-of-body": (9, '<p:ph idx="2"/>', []),
    "title-without-master-frame": (6, '<p:ph type="title"/>', [(MASTER, "unframe", "title")]),
    "title-without-master-shape": (6, '<p:ph type="title"/>', [(MASTER, "remove", "title")]),
    "body-without-master-frame": (2, '<p:ph idx="1"/>', [(MASTER, "unframe", "body")]),
    "body-without-master-shape": (2, '<p:ph idx="1"/>', [(MASTER, "remove", "body")]),
    "title-in-no-place": (7, '<p:ph type="title"/>', [(MASTER, "remove", "title")]),
    "body-in-no-place": (7, '<p:ph type="body" idx="99"/>', [(MASTER, "remove", "body")]),
    "footer-in-no-place": (7, '<p:ph type="ftr" idx="99"/>', [(MASTER, "remove", "ftr")]),
    "text-box": (6, "", []),
    "text-box-unwrapped": (6, "", [(SLIDE, "body", '<a:bodyPr wrap="none"/>')]),
    "text-box-fitting": (6, "", [(SLIDE, "body", "<a:bodyPr><a:spAutoFit/></a:bodyPr>")]),
    "body-unwrapped": (6, '<p:ph type="body" idx="99"/>', [(SLIDE, "body", '<a:bodyPr wrap="none"/>')]),
    "body-fitting": (6, '<p:ph type="body" idx="99"/>', [(SLIDE, "body", "<a:bodyPr><a:spAutoFit/></a:bodyPr>")]),
    "body-filled": (6, '<p:ph type="body" idx="99"/>', [(SLIDE, "look", LOOK)]),
    "box-zero": (6, "", [(SLIDE, "look", frame(0, 0))]),
    "box-zero-unwrapped": (6, "", [(SLIDE, "look", frame(0, 0)), (SLIDE, "body", '<a:bodyPr wrap="none"/>')]),
    "box-zero-filled": (6, "", [(SLIDE, "look", frame(0, 0) + LOOK)]),
    "box-zero-width": (6, "", [(SLIDE, "look", frame(0, 1_000_000))]),
    "box-zero-height": (6, "", [(SLIDE, "look", frame(3_000_000, 0))]),
}


def shapes(text):
    return re.findall(r"<p:sp>.*?</p:sp>", text, re.S)


def deck(layout, placeholder, edits):
    parts = {name: body.decode() if name.endswith((".xml", ".rels")) else body
             for name, body in read((FIXTURES / "deck.pptx").read_bytes()).items()}
    own = {what: value for part, what, value in edits if part == SLIDE}
    for part, what, kind in edits:
        if part == SLIDE:
            continue
        shape, = [s for s in shapes(parts[part]) if f'<p:ph type="{kind}"' in s]
        new = "" if what == "remove" else re.sub(r"<a:xfrm>.*?</a:xfrm>", "", shape, flags=re.S)
        parts[part] = parts[part].replace(shape, new)
    parts[LINKS] = re.sub(r"slideLayout\d+\.xml", f"slideLayout{layout}.xml", parts[LINKS])
    title, = shapes(parts[SLIDE])
    text = title.replace('<p:ph type="title"/>', placeholder).replace("Title two", "Framed where")
    text = text.replace("<p:spPr/>", f"<p:spPr>{own.get('look', '')}</p:spPr>")
    text = text.replace("<a:bodyPr/>", own.get("body", "<a:bodyPr/>"))
    # The chart would hide what lies below it.
    rest = re.sub(r"<p:graphicFrame>.*?</p:graphicFrame>", "", parts[SLIDE], flags=re.S)
    parts[SLIDE] = rest.replace(title, text)
    return {name: body.encode() if isinstance(body, str) else body for name, body in parts.items()}


def decks(root):
    (root / "cut").mkdir(parents=True, exist_ok=True)
    for name, case in CASES.items():
        (root / "cut" / f"{name}.pptx").write_bytes(write(deck(*case)))


def drawn(path):
    picture = Image.open(path).convert("RGB")
    return ImageChops.difference(picture, Image.new("RGB", picture.size, (255, 255, 255))).getbbox() is not None


def table(root):
    """The chart is taken off the slide, so whatever its picture shows belongs to the one shape."""
    answers = dict(line.split("|", 1) for line in (root / "answers.txt").read_text("utf-8").splitlines() if "|" in line)
    lines = [
        "# Microsoft PowerPoint 16.0.20625: where a shape without a frame of its own lies, and whether it is drawn.",
        "# case, layout, placeholder, change of the master, own bodyPr, own frame and look,"
        " left, top, width and height in points, drawn",
    ]
    for name, (layout, placeholder, edits) in CASES.items():
        own = {what: value for part, what, value in edits if part == SLIDE}
        change = " ".join(f"{what}:{value}" for part, what, value in edits if part == MASTER)
        place = answers[name].split("|")[:4]
        shown = "drawn" if drawn(root / "cut" / f"{name}.png") else "not drawn"
        row = [name, str(layout), placeholder, change, own.get("body", ""), own.get("look", ""), *place, shown]
        lines.append("\t".join(field or "-" for field in row))
    TARGET.write_text("\n".join(lines) + "\n", "utf-8", newline="\n")


if __name__ == "__main__":
    {"decks": decks, "table": table}[sys.argv[1]](Path(sys.argv[2]))
