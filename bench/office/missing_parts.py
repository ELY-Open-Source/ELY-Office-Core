"""Files that Office wrote, each also without one of its parts, and what Office shows of them.

missing_parts.py start ROOT    write p.png, then run missing_parts.ps1 with excel-make, word-make and powerpoint-make
missing_parts.py cut ROOT      write the fixtures without names or paths of their author, and ROOT/cut with one part less each,
                               then run excel-open, word-open and powerpoint-open into ROOT/<application>.txt
missing_parts.py cut-odf ROOT  the same for the files that excel-odf, word-odf and powerpoint-odf made in ROOT/src
missing_parts.py table ROOT    write office.tsv, where the column of EOC stays as it is
missing_parts.py table-odf     the same for the OpenDocument files, into open.tsv
missing_parts.py compare ROOT  compare Office's answers for the files that EOC saved into ROOT/same and ROOT/edited
"""
import io
import re
import sys
import zipfile
from pathlib import Path

from PIL import Image, ImageDraw

HOME = Path(__file__).resolve().parents[2]
FIXTURES = HOME / "crates/eoc/tests/missing"
BOX = HOME / "crates/eoc-io/src/opc/missing.png"
FILES = {"book": "xlsx", "doc": "docx", "deck": "pptx"}
OPEN = {"book": "ods", "doc": "odt", "deck": "odp"}
APPS = {"book": "excel", "doc": "word", "deck": "powerpoint"}
KEPT = ("[Content_Types].xml", "xl/workbook.xml", "word/document.xml", "ppt/presentation.xml")
KINDS = {"3": "chart", "13": "picture", "1": "shape", "14": "title", "7": "object"}
INLINE = {"1": "object", "3": "picture", "12": "chart"}


def write(parts):
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as archive:
        for name, body in parts.items():
            entry = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            # OpenDocument wants its type first and not compressed.
            method = zipfile.ZIP_STORED if name == "mimetype" else zipfile.ZIP_DEFLATED
            archive.writestr(entry, body, method, 9)
    return data.getvalue()


def read(data):
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        return {name: archive.read(name) for name in archive.namelist()}


def anonymous(parts):
    """Office writes the name, the account and the folder of its user into many parts."""
    text = "".join(body.decode("utf-8", "ignore") for name, body in parts.items() if name.endswith(".xml"))
    names = set(re.findall(r"<(?:dc:creator|cp:lastModifiedBy|meta:initial-creator)>([^<]+)<", text)) - {"Author"}
    for name, body in parts.items():
        if name.endswith(".xlsx"):
            parts[name] = write(anonymous(read(body)))
        elif name.endswith((".xml", ".rels", ".vml")):
            text = body.decode("utf-8")
            if name == "xl/workbook.xml":
                text = re.sub(r'<mc:AlternateContent[^>]*><mc:Choice Requires="x15">.*?</mc:AlternateContent>', "", text)
            for person in names:
                text = text.replace(person, "Author")
            for key, value in (("initials", "A"), ("userId", "Author"), ("providerId", "None")):
                text = re.sub(f'{key}="[^"]*"', f'{key}="{value}"', text)
            parts[name] = text.encode()
    return parts


def label(part):
    # Every object of OpenDocument has a content.xml of its own.
    name = part if part.startswith("Object ") else part.rsplit("/", 1)[-1]
    plain = re.sub(r"[^A-Za-z0-9]", "_", name)
    return f"doc_{plain}" if part.startswith("docProps/") else plain


def removable(parts):
    return [name for name in parts if name not in KEPT]


def start(root):
    for folder in ("src", "cut", "saved"):
        (root / folder).mkdir(parents=True, exist_ok=True)
    Image.new("RGB", (16, 16), (32, 96, 160)).save(root / "p.png")
    box = Image.new("L", (64, 64), 238)
    draw = ImageDraw.Draw(box)
    draw.rectangle((0, 0, 63, 63), outline=128)
    draw.line((0, 0, 63, 63), fill=128)
    draw.line((63, 0, 0, 63), fill=128)
    box.quantize(2).save(BOX, optimize=True)


def cut(root, files=FILES):
    for stem, kind in files.items():
        parts = anonymous(read((root / "src" / f"{stem}.{kind}").read_bytes()))
        (FIXTURES / f"{stem}.{kind}").write_bytes(write(parts))
        (root / "cut" / f"{stem}-whole.{kind}").write_bytes(write(parts))
        for gone in removable(parts):
            rest = {name: body for name, body in parts.items() if name != gone}
            (root / "cut" / f"{stem}-{label(gone)}.{kind}").write_bytes(write(rest))


def book(text):
    sheets = []
    for name, shapes, notes, pivots, tables in re.findall(r"(\w+):sh\[([^\]]*)\]ch\d+co(\d+)pt(\d+)lo(\d+)", text):
        # A note is counted among the shapes as well.
        kinds = "+".join(KINDS[shape] for shape in shapes.split(",") if shape not in ("", "4"))
        sheets.append(f"{name}:{kinds or '-'}/{notes}/{pivots}/{tables}")
    values = re.search(r"A2=(.*?) D1=(.*)", text)
    return f"{' '.join(sheets)} A2={values[1]} D1={values[2].strip()}"


def doc(text):
    found = re.search(r"p(\d+) co(\d+) fn(\d+) in\[(.*?)\] head='(.*?)' num='(.*?)'", text)
    kinds = "+".join(INLINE[shape.split(":")[0]] for shape in found[4].split(",") if shape)
    return f"paragraphs={found[1]} remarks={found[2]} notes={found[3]} {kinds} head={found[5]} list={found[6]}"


def deck(text):
    slides = re.findall(r"\[([^\]]*)\] co(\d+) note='(.*?)'", text)
    return " ".join(
        f"[{'+'.join(KINDS[shape.split(':')[0]] for shape in shapes.split(','))}/{remarks}/{note}]"
        for shapes, remarks, note in slides
    )


RANKS = ("opens", "repairs", "refuses")


def answers(root, stem):
    """What the application does with each case, and what it then shows."""
    found = {}
    for line in (root / f"{APPS[stem]}.txt").read_text("utf-8", "replace").splitlines():
        if line.startswith(f"{stem}-") and "|" in line:
            case, *modes, shown = line.split("|", 2 if stem != "deck" else 1)
            mode = modes[0] if modes else "0"
            failed = shown.startswith(("ERROR", "NULL"))
            found.setdefault(case.removeprefix(f"{stem}-"), {})[mode] = None if failed else shown
    result = {}
    for case, modes in found.items():
        shown = modes.get("0") or modes.get("1")
        does = "opens" if modes.get("0") else "repairs" if modes.get("1") else "refuses"
        result[case] = (does, globals()[stem](shown) if shown else "")
    return result


def table(root, files=FILES, name="office.tsv"):
    target = FIXTURES / name
    old = [line.split("\t") for line in target.read_text("utf-8").splitlines()]
    own = {tuple(row[:2]): row[4] for row in old if len(row) == 5}
    lines = [row[0] for row in old if row[0].startswith("#")]
    for stem, kind in sorted(files.items()):
        names = {label(name): name for name in removable(read((FIXTURES / f"{stem}.{kind}").read_bytes()))}
        rows = []
        for case, (does, facts) in answers(root, stem).items():
            name = "-" if case == "whole" else names[case]
            extra = own.get((stem, name))
            rows.append("\t".join([stem, name, does, facts, *([extra] if extra is not None else [])]))
        lines += sorted(rows)
    target.write_text("\n".join(lines) + "\n", "utf-8", newline="\n")


def compare(root):
    """Office must need no more repair for a file that EOC saved than for the original, and show the same."""
    rows = [line.split("\t") for line in (FIXTURES / "office.tsv").read_text("utf-8").splitlines() if line[0] != "#"]
    for state in ("same", "edited"):
        for stem in FILES:
            found = answers(root / state, stem)
            worse, other, equal, absent = [], [], 0, []
            for file, part, does, facts, *_ in rows:
                if file != stem:
                    continue
                case = "whole" if part == "-" else label(part)
                if case not in found:
                    absent.append(part)
                    continue
                now, shown = found[case]
                if RANKS.index(now) > RANKS.index(does):
                    worse.append(f"{part}: {does} before, {now} now")
                elif now != does or shown != facts:
                    other.append(f"{part}: {does} [{facts}] before, {now} [{shown}] now")
                else:
                    equal += 1
            print(f"{state} {stem}: {equal} equal, {len(worse)} worse, {len(other)} different, {len(absent)} not asked")
            for line in worse + other:
                print("   ", line)


if __name__ == "__main__":
    {"start": start, "cut": cut, "table": table, "compare": compare, "cut-odf": lambda root: cut(root, OPEN),
     "table-odf": lambda root: table(root, OPEN, "open.tsv")}[sys.argv[1]](Path(sys.argv[2]))
