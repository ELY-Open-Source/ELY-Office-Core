"""How Word orders a run and which of its two sets of properties it takes, for w:bidi, w:rtl and w:cs.

word_runs.py write <folder>        writes word.docx
word_runs.py read <folder> <file>  reads the exported word.pdf and writes the answers for the tests
Between the two run font_export.ps1 -App word through the Office lock.

Each run has the font Consolas at 10 points and the complex font Courier New at 16. A mark in Arial stands before it.
"""
import collections, re, sys
from pathlib import Path

import font_cases

TEXTS = ["AB", "12", "אב", "אב AB", "AB אב", "אב AB.", "אב 12", "12 אב", "AB 12", "12 AB", "אב 12 גד", "1.5", "1,5 אב", "1/2", "-5", "5%", "(5)", "12.", "אב12"]
SWITCHES = {"-": "", "rtl": "<w:rtl/>", "cs": "<w:cs/>", "cs rtl": "<w:cs/><w:rtl/>", "rtl=0": '<w:rtl w:val="0"/>'}
LOOKS = {"-": "", "b i": "<w:b/><w:i/>", "bCs iCs": "<w:bCs/><w:iCs/>"}
CASES = [(bidi, switch, look, text) for bidi in ("-", "bidi") for switch in SWITCHES for look in LOOKS for text in TEXTS if bidi == "-" or look == "-"]
SETS = {"Consolas": "normal", "CourierNewPS": "complex"}


def write(folder):
    folder.mkdir(parents=True, exist_ok=True)
    body = ""
    for number, (bidi, switch, look, text) in enumerate(CASES):
        body += (f'<w:p>{"<w:pPr><w:bidi/></w:pPr>" if bidi == "bidi" else ""}<w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/></w:rPr><w:t>#{number:03}#</w:t></w:r>'
                 f'<w:r><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Consolas" w:cs="Courier New"/>{LOOKS[look]}<w:sz w:val="20"/><w:szCs w:val="32"/>{SWITCHES[switch]}</w:rPr><w:t>{text}</w:t></w:r></w:p>')
    font_cases.word_body(folder / "word.docx", body)
    print(len(CASES), "runs")


def read(folder, target):
    found = {}
    for page in font_cases.named(folder / "word.pdf"):
        rows = collections.defaultdict(list)
        for span in (s for block in page.get_text("rawdict")["blocks"] for line in block.get("lines", []) for s in line["spans"]):
            for c in span["chars"]:
                rows[round(c["origin"][1])].append((c["origin"][0], c["c"], re.sub(r"^[A-Z]{6}\+", "", span["font"]), round(span["size"])))
        for chars in rows.values():
            chars.sort()
            mark = re.search(r"#(\d{3})#", "".join(c[1] for c in chars))
            if mark:
                found[int(mark[1])] = [c for c in chars if c[1].strip() and c[2] != "ArialMT"]
    rows = ["# Microsoft 365 16.0.20625.20254 on Windows 11, from bench/office/word_runs.py. Parts from the left: text, set of properties, size, style.",
            "paragraph\trun\tlook\ttext\tparts"]
    for number, case in enumerate(CASES):
        parts = []
        for _, sign, font, size in found.get(number, []):
            family, _, style = font.removesuffix("MT").partition("-")
            # Letters that neither font has come from a third one, which another list holds.
            key = (SETS.get(family, "other"), str(size), ("b" if "Bold" in style else "") + ("i" if "Italic" in style else "") or "-")
            if parts and parts[-1][1:] == key:
                parts[-1] = (parts[-1][0] + sign, *key)
            else:
                parts.append((sign, *key))
        rows.append("\t".join([*case, " ".join("|".join(part) for part in parts)]))
    target.write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")
    print(len(found), "of", len(CASES), "runs found")


if __name__ == "__main__":
    {"write": write, "read": read}[sys.argv[1]](*map(Path, sys.argv[2:]))
