import csv
import json
from pathlib import Path

from baseline import HERE


ROOT = Path(__file__).resolve().parent
FIELDS = "id line requirements wire methods before input observe failure".split()
TABLES = ("active", "behaviors", "document", "sheets_slides", "authoring")
NEEDS = ("argument", "desktop", "device", "host", "kernel")


def baseline(name, key):
    with (HERE / name).open(encoding="utf-8", newline="") as source:
        return {row[key]: row for row in csv.DictReader(source)}


def commands():
    return {
        prefix + key: row
        for prefix, name in (("op.", "commands.csv"), ("delta.", "delta_commands.csv"))
        for key, row in baseline(name, "id").items()
    }


def cases(name):
    path = ROOT / (name + ".tsv")
    data = path.read_bytes()
    if b"\r" in data or not data.endswith(b"\n") or b".uno:" in data:
        raise ValueError(path)
    header, *lines = data.decode("utf-8")[:-1].split("\n")
    if header.split("\t") != FIELDS or not lines:
        raise ValueError((path, header))
    result = {}
    for number, line in enumerate(lines, 2):
        cells = line.split("\t")
        if len(cells) != len(FIELDS) or not all(cells) or cells[0] in result:
            raise ValueError((path, number, cells[0]))
        row = dict(zip(FIELDS, cells))
        for key in FIELDS[5:]:
            value = json.loads(row[key])
            if not isinstance(value, dict) or not value or row[key] != json.dumps(
                value, ensure_ascii=False, allow_nan=False, separators=(",", ":")
            ):
                raise ValueError((path, number, key))
            row[key] = value
        result[row["id"]] = row
    return result


def unverified():
    """Cases that do not run yet, each with what it needs and why."""
    path = ROOT / "unverified.tsv"
    data = path.read_bytes()
    header, *lines = data.decode("utf-8")[:-1].split("\n")
    if b"\r" in data or not data.endswith(b"\n") or header != "id\tneed\treason":
        raise ValueError(path)
    result = {}
    for number, line in enumerate(lines, 2):
        cells = line.split("\t")
        if len(cells) != 3 or not all(cell.strip() for cell in cells) or cells[0] in result:
            raise ValueError((path, number, cells[0]))
        result[cells[0]] = cells[1:]
    return result
