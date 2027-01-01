"""word_numbers.py build <folder>: lists with one paragraph for every number format and value.
word_numbers.py freeze <folder with the results of word_numbers.ps1>: stores Word's labels in tests/word/numbers/labels.txt, with the build."""
import json
import sys
import zipfile
from pathlib import Path

from word_cases import CASES, parts

# ST_NumberFormat, ECMA-376-1 17.18.59, without "bullet", "none" and "custom".
FORMATS = """decimal upperRoman lowerRoman upperLetter lowerLetter ordinal cardinalText ordinalText hex chicago
ideographDigital japaneseCounting aiueo iroha decimalFullWidth decimalHalfWidth japaneseLegal japaneseDigitalTenThousand
decimalEnclosedCircle decimalFullWidth2 aiueoFullWidth irohaFullWidth decimalZero ganada chosung decimalEnclosedFullstop
decimalEnclosedParen decimalEnclosedCircleChinese ideographEnclosedCircle ideographTraditional ideographZodiac
ideographZodiacTraditional taiwaneseCounting ideographLegalTraditional taiwaneseCountingThousand taiwaneseDigital
chineseCounting chineseLegalSimplified chineseCountingThousand koreanDigital koreanCounting koreanLegal koreanDigital2
vietnameseCounting russianLower russianUpper numberInDash hebrew1 hebrew2 arabicAlpha arabicAbjad hindiVowels
hindiConsonants hindiNumbers hindiCounting thaiLetters thaiNumbers thaiCounting""".split()
VALUES = [0, *range(1, 32), 40, 46, 47, 50, 60, 61, 99, 100, 101, 105, 110, 111, 120, 123, 200, 999, 1000, 1001, 1010, 1100,
          1234, 2000, 9999, 10000, 10001, 10010, 11111, 20000, 32767]


# Word gives no label to more than 2,047 lists of one document.
SIZE = 2000


def files():
    rows = [(name, value) for name in FORMATS for value in VALUES]
    return [rows[at:at + SIZE] for at in range(0, len(rows), SIZE)]


def write(path, rows):
    body, kinds, uses = "", "", ""
    for index, name in enumerate(FORMATS):
        kinds += (f'<w:abstractNum w:abstractNumId="{index}"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="{name}"/>'
                  '<w:lvlText w:val="%1"/><w:lvlJc w:val="left"/></w:lvl></w:abstractNum>')
    for number, (name, value) in enumerate(rows, 1):
        uses += (f'<w:num w:numId="{number}"><w:abstractNumId w:val="{FORMATS.index(name)}"/><w:lvlOverride w:ilvl="0">'
                 f'<w:startOverride w:val="{value}"/></w:lvlOverride></w:num>')
        body += (f'<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="{number}"/></w:numPr></w:pPr>'
                 f'<w:r><w:t>{name} {value}</w:t></w:r></w:p>')
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as archive:
        for name, text in parts({"body": body, "numbering": kinds + uses}):
            archive.writestr(name, text)


def build(folder):
    folder.mkdir(parents=True, exist_ok=True)
    for index, rows in enumerate(files()):
        write(folder / f"labels{index}.docx", rows)
        print(f"labels{index}.docx", len(rows))


def freeze(folder):
    labels, build = {}, ""
    for index, rows in enumerate(files()):
        found = json.loads((folder / f"labels{index}.json").read_text("utf-8-sig"))
        if [f"{name} {value}" for name, value in rows] != [row[0] for row in found["rows"]]:
            sys.exit("the results belong to another file")
        build = found["build"].split()[-1]
        for (name, value), (_, label) in zip(rows, found["rows"]):
            labels.setdefault(name, []).append(f"{value}={label}")
    target = CASES / "numbers"
    target.mkdir(exist_ok=True)
    text = f"# Word {build}, written by bench/office/word_numbers.py freeze. format | value=label ...\n"
    text += "".join(f"{name} | {' | '.join(values)}\n" for name, values in labels.items())
    (target / "labels.txt").write_bytes(text.encode())


if __name__ == "__main__":
    {"build": build, "freeze": freeze}[sys.argv[1]](Path(sys.argv[2]))
