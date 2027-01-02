"""Which size, weight and slant Word gives a run whose properties come out of the defaults and of styles.

word_run_styles.py write <folder>        writes word.docx
word_run_styles.py read <folder> <file>  reads the exported word.pdf and writes the answers for the tests
Between the two run font_export.ps1 -App word through the Office lock.

Each run has the font Consolas and the complex font Courier New. The defaults are 10 points and 14 points for complex runs.
"""
import collections, re, sys, zipfile
from pathlib import Path

import font_cases

ORDER = ["rFonts", "b", "bCs", "i", "iCs", "sz", "szCs", "rtl", "cs"]
# The properties of the styles, and last those of a paragraph style that is based on "all".
STYLES = {
    "szCs": '<w:szCs w:val="40"/>', "sz": '<w:sz w:val="40"/>', "bCs": "<w:bCs/>", "b": "<w:b/>", "iCs": "<w:iCs/>", "i": "<w:i/>",
    "all": '<w:b/><w:bCs/><w:i/><w:iCs/><w:sz w:val="40"/><w:szCs w:val="48"/>',
    "rtl": '<w:sz w:val="40"/><w:szCs w:val="48"/><w:rtl/>', "cs": '<w:bCs/><w:sz w:val="40"/><w:szCs w:val="48"/><w:cs/>',
}
BASED = {"below": ("all", '<w:bCs w:val="0"/><w:szCs w:val="24"/>')}
DIRECT = {"-": "", "szCs=52": '<w:szCs w:val="52"/>', "sz=52": '<w:sz w:val="52"/>', "b=0": '<w:b w:val="0"/>', "bCs=0": '<w:bCs w:val="0"/>', "bCs": "<w:bCs/>",
          "iCs=0": '<w:iCs w:val="0"/>'}
SWITCHES = {"-": "", "rtl": "<w:rtl/>", "cs": "<w:cs/>", "rtl=0": '<w:rtl w:val="0"/>'}
CASES = [(p, "-", d, s) for p in ["-", *STYLES, *BASED] for d in DIRECT for s in SWITCHES if s != "rtl=0" or p == "rtl"]
CASES += [(p, c, "-", s) for p in ("-", "szCs", "bCs", "b", "all") for c in STYLES for s in ("-", "rtl", "cs")]
LETTERS = {"AB": "A", "אב": "H", "12": "D"}


def properties(text):
    found = {re.match(r"<w:(\w+)", tag)[1]: tag for tag in re.findall(r"<[^>]+/>", text)}
    return "".join(found[name] for name in ORDER if name in found)


def styles():
    made = '<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>'
    for kind in ("paragraph", "character"):
        for name, text in STYLES.items():
            made += f'<w:style w:type="{kind}" w:customStyle="1" w:styleId="{kind}-{name}"><w:name w:val="{kind}-{name}"/><w:rPr>{properties(text)}</w:rPr></w:style>'
    for name, (base, text) in BASED.items():
        made += (f'<w:style w:type="paragraph" w:customStyle="1" w:styleId="paragraph-{name}"><w:name w:val="paragraph-{name}"/><w:basedOn w:val="paragraph-{base}"/>'
                 f"<w:rPr>{properties(text)}</w:rPr></w:style>")
    return made


def write(folder):
    folder.mkdir(parents=True, exist_ok=True)
    fonts = '<w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:eastAsia="Consolas" w:cs="Courier New"/>'
    plain = '<w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:b w:val="0"/><w:i w:val="0"/><w:sz w:val="20"/><w:rtl w:val="0"/><w:cs w:val="0"/>'
    body = ""
    for number, (paragraph, character, direct, switch) in enumerate(CASES):
        body += (f'<w:p>{"" if paragraph == "-" else f"""<w:pPr><w:pStyle w:val="paragraph-{paragraph}"/></w:pPr>"""}<w:r><w:rPr>{plain}</w:rPr><w:t>#{number:03}#</w:t></w:r>'
                 f'<w:r><w:rPr>{"" if character == "-" else f"""<w:rStyle w:val="character-{character}"/>"""}{properties(fonts + DIRECT[direct] + SWITCHES[switch])}</w:rPr>'
                 f'<w:t xml:space="preserve">{" ".join(LETTERS)}</w:t></w:r></w:p>')
    target = folder / "word.docx"
    font_cases.word_body(target, body)
    with zipfile.ZipFile(target) as file:
        parts = {name: file.read(name).decode() for name in file.namelist()}
    sheet = parts["word/styles.xml"].replace('<w:sz w:val="20"/>', '<w:sz w:val="20"/><w:szCs w:val="28"/>')
    parts["word/styles.xml"] = sheet.replace("</w:docDefaults>", "<w:pPrDefault/></w:docDefaults>" + styles())
    with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as file:
        for name, text in parts.items():
            file.writestr(name, text)
    print(len(CASES), "runs")


def read(folder, target):
    found = {}
    for page in font_cases.named(folder / "word.pdf"):
        rows = collections.defaultdict(list)
        for span in (s for block in page.get_text("rawdict")["blocks"] for line in block.get("lines", []) for s in line["spans"]):
            name = re.sub(r"^[A-Z]{6}\+", "", span["font"])
            look = ("b" if "Bold" in name else "") + ("i" if "Italic" in name else "") or "-"
            for c in span["chars"]:
                rows[round(c["origin"][1])].append((c["origin"][0], c["c"], f'{round(span["size"])}{look}'))
        for row in rows.values():
            row.sort()
            mark = re.search(r"#(\d{3})#", "".join(c for _, c, _ in row))
            if not mark:
                continue
            answer = {}
            for _, c, look in row[:mark.start()] + row[mark.end():]:
                answer |= {key: look for letters, key in LETTERS.items() if c in letters}
            found[int(mark[1])] = answer
    rows = ["# Microsoft 365 16.0.20625.20254 on Windows 11, from bench/office/word_run_styles.py. Size and style of Latin letters, Hebrew letters and digits.",
            "paragraph\tcharacter\tdirect\trun\tlatin\thebrew\tdigits"]
    rows += ["\t".join([*case, *(found[number][key] for key in "AHD")]) for number, case in enumerate(CASES)]
    target.write_text("\n".join(rows) + "\n", encoding="utf8", newline="\n")
    print(len(found), "of", len(CASES), "runs found")


if __name__ == "__main__":
    {"write": write, "read": read}[sys.argv[1]](*map(Path, sys.argv[2:]))
