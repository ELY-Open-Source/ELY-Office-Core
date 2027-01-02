"""Which pairs of letters and spaces Word kerns next to Chinese text, across runs, fonts and scripts.

word_kerning.py write <folder>               writes word.docx
word_kerning.py read <folder> <file> [pdf]   reads the exported word.pdf, or another one, and writes the answers
Between the two run font_export.ps1 -App word through the Office lock.

Each text stands twice, with and without w:kern. The answer is how far kerning moves each letter, in 1/1000 em.
"""
import collections, re, sys
from pathlib import Path

import font_cases

SIZE = 24
FONTS = ["Times New Roman", "Arial", "Calibri", "Cambria", "Garamond", "Century Gothic"]
# Parts of a text in runs of their own are divided by "|". A part can begin with the switches of its run.
TEXTS = ["项目 Alpha", "项目 Tom", "项目 Vera", "项目 You", "项目 Wolf", "项目 North", "North Alpha", "NA 项目", "NP 项目", "NY 项目", "NL 项目", "NA North",
         "项目 11", "11 项目", "项目 1 A", "1 Alpha", "NA 1", "A 项目 A", "项目  Alpha", "项目， Alpha", "项目 “Alpha”", "项目 (Alpha)", "。 Alpha", "AVA项目AVA",
         "项目 |Alpha", "项目| Alpha", "项目| |Alpha", "North |Alpha", "North| Alpha", "NA| 项目", "项目 |<b>Alpha", "项目 |<color>Alpha", "项目 |<big>Alpha",
         "项目 |<other>Alpha", "<hint>项目 Alpha", "<hint>项目 |Alpha", "项目 Аист", "Nord Аист", "项目 Αθήνα", "カナ Alpha", "한국 Alpha", "项目 AVA 项目 AVA"]
SWITCHES = {"<b>": "<w:b/>", "<color>": '<w:color w:val="FF0000"/>', "<big>": f'<w:sz w:val="{SIZE * 2 + 8}"/>', "<other>": "", "<hint>": ""}
CASES = [(font, text) for font in FONTS for text in TEXTS]


def write(folder):
    folder.mkdir(parents=True, exist_ok=True)
    body = ""
    for number, (font, text) in enumerate(CASES):
        for kern in (0, 2):
            runs = ""
            for part in text.split("|"):
                switch, letters = re.fullmatch(r"(<\w+>)?(.*)", part).groups()
                latin = ("Arial" if font != "Arial" else "Times New Roman") if switch == "<other>" else font
                size = SWITCHES["<big>"] if switch == "<big>" else f'<w:sz w:val="{SIZE * 2}"/>'
                hint = ' w:hint="eastAsia"' if switch == "<hint>" else ""
                mark = SWITCHES.get(switch, "") if switch != "<big>" else ""
                bold, color = (mark, "") if switch == "<b>" else ("", mark)
                runs += (f'<w:r><w:rPr><w:rFonts{hint} w:ascii="{latin}" w:hAnsi="{latin}" w:eastAsia="SimSun"/>{bold}{color}<w:kern w:val="{kern}"/>{size}</w:rPr>'
                         f'<w:t xml:space="preserve">{letters}</w:t></w:r>')
            side = '<w:r><w:rPr><w:rFonts w:ascii="Courier New" w:hAnsi="Courier New"/><w:sz w:val="16"/></w:rPr><w:t>%s</w:t></w:r>'
            body += f'<w:p>{side % f"#{number:03}{kern}#"}{runs}{side % "@"}</w:p>'
    # Word writes this switch into every new file. It kerns the same without it.
    opentype = '<w:compatSetting w:name="enableOpenTypeFeatures" w:uri="http://schemas.microsoft.com/office/word" w:val="1"/>'
    font_cases.word_body(folder / "word.docx", body, switches=opentype)
    print(2 * len(CASES), "lines")


def letters(path):
    """Each marked line as its letters with their places from the mark on."""
    import pymupdf
    found = {}
    for page in pymupdf.open(path):
        rows = collections.defaultdict(list)
        for block in page.get_text("rawdict")["blocks"]:
            for line in block.get("lines", []):
                for span in line["spans"]:
                    for c in span["chars"]:
                        rows[round(c["origin"][1])].append((c["origin"][0], c["c"]))
        for row in rows.values():
            row.sort()
            mark = re.search(r"#(\d{3})(\d)#", "".join(c for _, c in row))
            if mark:
                start = row[mark.start()][0]
                found[int(mark[1]), int(mark[2])] = [(x - start, c) for x, c in row[mark.end():] if c.strip()]
    return found


def read(folder, target, pdf=None):
    found = letters(pdf or folder / "word.pdf")
    rows = ["# Microsoft 365 16.0.20625.20254 on Windows 11, from bench/office/word_kerning.py. How far kerning moves each letter and the end, in 1/1000 em.",
            "font\ttext\tmoved"]
    for number, (font, text) in enumerate(CASES):
        plain, kerned = found[number, 0], found[number, 2]
        assert [c for _, c in plain] == [c for _, c in kerned], (font, text, plain, kerned)
        moved = [round((b - a) * 1000 / SIZE) for (a, _), (b, _) in zip(plain, kerned)]
        rows.append("\t".join([font, text, " ".join(f"{c}{m}" for (_, c), m in zip(plain, moved))]))
    target.write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")
    print(len(rows) - 2, "texts")


if __name__ == "__main__":
    {"write": write, "read": read}[sys.argv[1]](*map(Path, sys.argv[2:]))
