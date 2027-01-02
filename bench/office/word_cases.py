"""word_cases.py build <folder>: writes every case of tests/word as a DOCX that embeds its fonts, and a list for word_read.ps1.
word_cases.py freeze <word results>: stores Word's answers (read with -Points) in the case files, with the build.
With -Pdf as well, horizontal positions come from Word's PDF. Inside a cell Word itself only tells where the cell starts.

The embedded fonts are static instances of the test fonts at their default weight. Needs fontTools."""
import json
import re
import sys
import uuid
import zipfile
from io import BytesIO
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CASES = ROOT / "tests" / "word"
PAGE = ('<w:pgSz w:w="6000" w:h="6000"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720" w:header="360" '
        'w:footer="360" w:gutter="0"/>')
KEYS = ("body", "section", "styles", "settings", "defaults", "numbering", "asian")
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
FONTS = {"EOC-Latn": "Latn", "EOC-Hans": "Hans"}


def sections(path):
    found = {}
    for part in re.split(r"^=== ", path.read_text("utf8"), flags=re.M)[1:]:
        name, _, body = part.partition("\n")
        found[name.strip()] = body.rstrip("\n")
    return found


def layouts():
    """The cases themselves, not the answers in other folders."""
    return sorted(path for folder in (".", "aligned", "filled", "unread") for path in (CASES / folder).glob("*.txt"))


def parts(case):
    for part in (CASES / "parts.xml").read_text("utf8").split("=== ")[1:]:
        name, _, body = part.partition("\n")
        body = body.strip()
        for key in KEYS:
            body = body.replace("{" + key + "}", case.get(key) or {"section": PAGE, "asian": "EOC-Hans"}.get(key, ""))
        yield name.strip(), body


def static(script):
    from fontTools.ttLib import TTFont
    from fontTools.varLib import instancer
    font = TTFont(ROOT / f"tests/fixtures/fonts/{script}/font.ttf", recalcTimestamp=False)
    mean = font["OS/2"].xAvgCharWidth  # Word leaves half of it between Latin and Chinese text.
    font = instancer.instantiateVariableFont(font, {axis.axisTag: axis.defaultValue if axis.axisTag != "wght" else 400
                                                    for axis in font["fvar"].axes})
    font["OS/2"].xAvgCharWidth = mean
    out = BytesIO()
    font.save(out)
    return out.getvalue()


def hidden(data, key):
    """ECMA-376-4 obfuscation: the first 32 bytes are combined with the reversed key."""
    mask = bytes.fromhex(key.replace("-", ""))[::-1]
    return bytes(b ^ mask[i % 16] for i, b in enumerate(data[:32])) + data[32:]


def build(folder):
    folder.mkdir(parents=True, exist_ok=True)
    fonts, table, links = {}, "", ""
    for number, (name, script) in enumerate(FONTS.items(), 1):
        key = str(uuid.uuid5(uuid.NAMESPACE_URL, name)).upper()
        fonts[f"word/fonts/font{number}.odttf"] = hidden(static(script), key)
        table += f'<w:font w:name="{name}"><w:embedRegular r:id="f{number}" w:fontKey="{{{key}}}"/></w:font>'
        links += f'<Relationship Id="f{number}" Type="{R}/font" Target="fonts/font{number}.odttf"/>'
    rels = 'xmlns="http://schemas.openxmlformats.org/package/2006/relationships"'
    names = []
    for path in layouts():
        target = folder / f"{path.stem}.docx"
        with zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as archive:
            for name, body in parts(sections(path)):
                if name == "[Content_Types].xml":
                    body = body.replace("<Override", '<Default Extension="odttf" ContentType="application/vnd.openxmlformats-'
                                        'officedocument.obfuscatedFont"/><Override PartName="/word/fontTable.xml" ContentType='
                                        '"application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml"/><Override', 1)
                elif name == "word/_rels/document.xml.rels":
                    body = body.replace("</Relationships>", f'<Relationship Id="fonts" Type="{R}/fontTable" '
                                        'Target="fontTable.xml"/></Relationships>')
                elif name == "word/settings.xml":
                    body = re.sub(r"(<w:settings [^>]*>)", r"\1<w:embedTrueTypeFonts/>", body, count=1)
                archive.writestr(name, body)
            archive.writestr("word/fontTable.xml", f'<w:fonts xmlns:w="{W}" xmlns:r="{R}">{table}</w:fonts>')
            archive.writestr("word/_rels/fontTable.xml.rels", f"<Relationships {rels}>{links}</Relationships>")
            for name, data in fonts.items():
                archive.writestr(name, data)
        names.append(str(target.resolve()))
    (folder / "list.txt").write_text("\n".join(names) + "\n", "utf8")
    print(f"{len(names)} files")


def printed(path):
    """Every word of Word's PDF with its left edge, in printing order."""
    if not path.is_file():
        return []
    import pymupdf
    with pymupdf.open(path) as pdf:
        return [(word[4], word[0], number, word[1]) for number, page in enumerate(pdf, 1) for word in page.get_text("words", sort=False)]


def answer(record, words, ordered=True):
    """One row per line: page | top | x:text | x:text, from the position of every word start.

    Word prints a frame behind the text beside it. Then each word takes the nearest equal one on its page,
    because Word does not count the indent of a first line there when it states a position."""
    rows, found, free = [], iter(words), list(words)
    for start, end, text, *_ in record["layout"]["paragraphs"]:
        if text == "\r\x07":
            continue  # The end of a row, or an empty cell.
        own = [p for p in record["layout"]["points"] if start <= p[0] < end]
        last = None
        for (at, page, x, y), following in zip(own, [p[0] for p in own[1:]] + [end]):
            piece = text[at - start:following - start].rstrip("\r\x07")
            if words and piece.strip() and ordered:
                word, x, *_ = next(found, ("", x))
                if word != piece.strip():
                    return answer(record, words, False)
            elif words and piece.strip():
                near = [w for w in free if w[0] == piece.strip() and w[2] == page and abs(w[3] - y) < 20]
                if not near:
                    return answer(record, [])
                best = min(near, key=lambda w: abs(w[3] - y) + abs(w[1] - x) / 4)
                free.remove(best)
                x = best[1]
            piece = piece.replace("\x0b", "\\n").replace("\x0c", "\\n").replace("\t", "\\t").replace("\x1f", "\u00ad").replace("\x1e", "\u2011")
            if last != (page, y):
                rows.append(f"{page} | {y:.2f}")
                last = page, y
            rows[-1] += f" | {x:.2f}:{piece}"
    return rows


def freeze(folder):
    for path in layouts():
        source = folder / f"{path.stem}.docx.json"
        if not source.is_file():
            print("no answer:", path.stem)
            continue
        record = json.loads(source.read_text("utf-8-sig"))
        if record.get("error") or not record.get("layout"):
            print("not read:", path.stem, record.get("error"))
            continue
        kept = re.split(r"^=== word ", path.read_text("utf8"), flags=re.M)[0].rstrip("\n")
        rows = "\n".join(answer(record, printed(folder / f"{path.stem}.docx.pdf")))
        path.write_bytes(f"{kept}\n=== word {record['build'].split()[-1]}\n{rows}\n".encode())


if __name__ == "__main__":
    {"build": build, "freeze": freeze}[sys.argv[1]](Path(sys.argv[2]))
