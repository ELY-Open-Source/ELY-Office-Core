"""Make the files with tracked changes below tests/fixtures/review, with what Word makes of them when all
changes are accepted or rejected. Run it through the machine's Office lock, from the root of the repository:
python -B bench/office/word_review.py <empty folder>"""
import re, shutil, subprocess, sys, zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
FIXTURES = ROOT / "tests/fixtures/review"
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE = "http://schemas.openxmlformats.org/package/2006"
MAIN = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"
BY = 'w:author="Author" w:date="2026-12-31T21:21:00Z"'
PRIVATE = re.compile(r"userId=|providerId=|[A-Za-z]:\\|\\\\|file:///|mailto:|S::")


def text(value):
    return f'<w:r><w:t xml:space="preserve">{value}</w:t></w:r>'


def moved(tag, key, name, value):
    return f'<w:{tag}RangeStart w:id="{key}" {BY} w:name="{name}"/><w:{tag} w:id="{key + 1}" {BY}>{text(value)}</w:{tag}>'


def end(tag, key):
    return f'<w:{tag}RangeEnd w:id="{key}"/>'


def mark(tag, key):
    return f'<w:pPr><w:rPr><w:{tag} w:id="{key}" {BY}/></w:rPr></w:pPr>'


def moves(path):
    """One move inside paragraphs and one of a whole paragraph. Word itself needs the clipboard or the mouse for these."""
    body = "".join([
        "<w:p>", text("One "), moved("moveFrom", 1, "move1", "two "), end("moveFrom", 1), text("three"), "</w:p>",
        "<w:p>", text("Four "), moved("moveTo", 3, "move1", "two "), end("moveTo", 3), text("five"), "</w:p>",
        # Word closes the range of a whole paragraph behind it.
        "<w:p>", mark("moveFrom", 5), moved("moveFrom", 6, "move2", "Whole paragraph"), "</w:p>", end("moveFrom", 6),
        "<w:p>", text("Six"), "</w:p>",
        "<w:p>", mark("moveTo", 8), moved("moveTo", 9, "move2", "Whole paragraph"), "</w:p>", end("moveTo", 9),
        "<w:p>", text("Seven"), "</w:p>",
    ])
    parts = {
        "[Content_Types].xml": f'<Types xmlns="{PACKAGE}/content-types"><Default Extension="rels" ContentType="application/vnd.'
        f'openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="{MAIN}"/></Types>',
        "_rels/.rels": f'<Relationships xmlns="{PACKAGE}/relationships"><Relationship Id="rId1" Type="{REL}/officeDocument" '
        'Target="word/document.xml"/></Relationships>',
        "word/document.xml": f'<w:document xmlns:w="{W}"><w:body>{body}<w:sectPr/></w:body></w:document>',
    }
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as package:
        for name, xml in parts.items():
            package.writestr(name, xml)


def check(path):
    """Nothing in a kept file may tell who made it."""
    with zipfile.ZipFile(path) as package:
        for name in package.namelist():
            xml = package.read(name).decode("utf8")
            people = set(re.findall(r'(?:author|initials)="([^"]*)"', xml))
            people |= set(re.findall(r"<(?:dc:creator|cp:lastModifiedBy|Company|Manager)>([^<]*)<", xml))
            if people - {"", "Author"} or PRIVATE.search(xml):
                sys.exit(f"{path.name}: {name} holds personal data")


def main():
    folder = Path(sys.argv[1]).resolve()
    folder.mkdir(parents=True, exist_ok=True)
    if any(folder.iterdir()):
        sys.exit(f"{folder} is not empty")
    source = folder / "source"
    source.mkdir()
    moves(source / "moved.docx")
    made = folder / "made"
    script = Path(__file__).with_suffix(".ps1")
    subprocess.run(["pwsh", "-NoProfile", "-File", script, "-Moved", source / "moved.docx", "-Out", made], check=True)
    files = sorted(made.glob("*.docx"))
    names = {f.stem for f in files}
    plain = {n for n in names if not n.endswith(("-accept", "-reject"))}
    if not plain or names != {n + end for n in plain for end in ("", "-accept", "-reject")}:
        sys.exit("a case is incomplete")
    for file in files:
        check(file)
    FIXTURES.mkdir(parents=True, exist_ok=True)
    for file in files:
        shutil.copyfile(file, FIXTURES / file.name)
    print(f"{len(plain)} cases, {len(files)} files")


main()
