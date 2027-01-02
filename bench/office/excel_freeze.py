"""excel_freeze.py <file>...: keep answers of Excel in tests/excel/look without the name of the user and the folder."""
import re
import sys
import zipfile
from pathlib import Path

KEPT = Path(__file__).resolve().parents[2] / "tests/excel/look"
PRIVATE = re.compile(
    rb"<dc:creator>.*?</dc:creator>|<cp:lastModifiedBy>.*?</cp:lastModifiedBy>"
    rb"|<meta:initial-creator>.*?</meta:initial-creator>"
    rb"|<mc:AlternateContent[^>]*><mc:Choice Requires=\"x15\"><x15ac:absPath.*?</mc:AlternateContent>"
    rb"| refreshedBy=\"[^\"]*\"",
    re.S,
)
NAMED = re.compile(rb"dc:creator|initial-creator|lastModifiedBy|refreshedBy|absPath|Users[\\/]")


def freeze(source):
    target = KEPT / source.name
    if source.suffix not in (".xlsx", ".ods"):
        target.write_bytes(source.read_bytes().replace(b"\r\n", b"\n"))
        return
    with zipfile.ZipFile(source) as book, zipfile.ZipFile(target, "w", zipfile.ZIP_DEFLATED) as clean:
        for item in book.infolist():
            part = PRIVATE.sub(b"", book.read(item))
            if NAMED.search(part):
                raise SystemExit(f"{item.filename} names the user or a folder")
            packed = zipfile.ZIP_STORED if item.filename == "mimetype" else zipfile.ZIP_DEFLATED
            clean.writestr(zipfile.ZipInfo(item.filename, (1980, 1, 1, 0, 0, 0)), part, packed)


if __name__ == "__main__":
    for path in sys.argv[1:]:
        freeze(Path(path))
