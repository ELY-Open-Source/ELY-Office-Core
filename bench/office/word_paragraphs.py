"""word_paragraphs.py <folder> <answers.tsv>: the new paragraph in every file of word_paragraphs.ps1, one line each.

Columns: set, place, number of the paragraph it was typed in, properties of the paragraph and of its text.
"""
import re
import sys
import zipfile
from pathlib import Path
from xml.dom import minidom


def plain(node):
    text = re.sub(r' xmlns:\w+="[^"]*"| w:rsid\w*="\w*"| w:hint="\w*"', "", node.toxml())
    text = re.sub(r"<w:rFonts ?/>", "", text)
    return re.sub(r"<w:rPr></w:rPr>|<w:rPr/>|<w:pPr></w:pPr>", "", text)


def child(node, name):
    return next((plain(c) for c in node.childNodes if c.nodeName == name), "")


def paragraphs(path):
    body = minidom.parseString(zipfile.ZipFile(path).read("word/document.xml"))
    for p in body.getElementsByTagName("w:p"):
        runs = [c for c in p.childNodes if c.nodeName == "w:r"]
        text = "".join(t.firstChild.data for t in p.getElementsByTagName("w:t"))
        yield text, child(p, "w:pPr"), child(runs[0], "w:rPr") if runs else ""


source, target = map(Path, sys.argv[1:])
lines = []
for folder in ("kinds", "marks"):
    texts = [text for text, _, _ in paragraphs(source / folder / "base.docx")]
    for path in sorted((source / folder).glob("*.*.docx")):
        name, how, _ = path.name.split(".")
        if how not in ("before", "enter-end", "append"):
            continue
        number = len(texts) - 1 if how == "append" else int(name) - 1 if name.isdigit() else texts.index(name)
        _, paragraph, run = next(p for p in paragraphs(path) if p[0] == "NEW")
        lines.append("\t".join((folder, how, str(number), paragraph, run)))
target.write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
