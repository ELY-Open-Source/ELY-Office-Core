"""Check a built `eoc` and, when given, another entry point that runs the same shared cases.

A client is called as `<client> <entries> <case> <fonts> <new directory>`. It writes the files of a
successful case and prints one line with the code, the failed action or "-", and the revision.
"""
import json
import os
import re
import signal
import subprocess
import sys
import time
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory

from fixtures.entries import ENTRIES
from fixtures.office import package, relationships
from fixtures.workbook import MIME, REL, SHEET
from run_replay import check_product


FONTS = ENTRIES.parent / "fonts"


def table(name):
    lines = (ENTRIES / name).read_text(encoding="utf-8").splitlines()
    fields = lines[0].split("\t")
    return [dict(zip(fields, line.split("\t"), strict=True)) for line in lines[1:]]


def value(text):
    if text.startswith("="):
        return {"formula": text}
    return float(text) if re.fullmatch(r"-?\d+(\.\d+)?", text) else text


def action(row):
    result = {"id": int(row["id"]), "op": row["op"]}
    if row["op"] == "replace_text":
        return result | {"target": {"bookmark": row["target"]}, "from": row["from"], "to": row["to"]}
    if row["op"] == "set_range":
        sheet, cells = row["target"].split("!")
        values = [[value(v) for v in line.split("|")] for line in row["to"].split(";")]
        return result | {"sheet": sheet, "range": cells, "values": values}
    return result | {"file": row["target"]}


def command(rows, folder):
    source = ENTRIES / rows[0]["source"]
    if rows[0]["op"] == "convert":
        target = rows[0]["target"].rpartition(".")[2]
        return ["convert", source, "--to", target, "--out-dir", folder], None
    manifest = {
        "manifest": 1, "source_sha256": sha256(source.read_bytes()).hexdigest(),
        "expected_revision": int(rows[0]["expected_revision"]), "actions": [action(r) for r in rows],
    }
    fonts = [v for s in ("Latn", "Hans") for v in ("--font-dir", FONTS / s, "--font", "EOC-" + s)]
    return ["edit", source, "--manifest", "-", "--out-dir", folder, "--no-system-fonts", *fonts,
            "--now", "2026-01-02T00:00:00", "--seed", "1"], json.dumps(manifest).encode()


def answer(result):
    body = json.loads(result.stdout)
    if body["exit"] != result.returncode or result.stdout.count(b"\n") != 1:
        raise AssertionError((result.returncode, result.stdout[-600:]))
    return body


def observe(body):
    if body["exit"] == 0:
        revision = body["result"].get("revision")
        return ["Ok", "-", str(revision["current"] if revision else 0)]
    error = body["error"]
    if error["commit"] != "none":
        raise AssertionError(error)
    return [error["code"], str(error.get("action", {"id": 1})["id"]), "0"]


def contents(folder):
    return {p.name: p.read_bytes() for p in folder.iterdir()}


def entries(program, client):
    actions = table("actions.tsv")
    for expected in table("results.tsv"):
        case = expected["case"]
        names = set() if expected["files"] == "-" else set(expected["files"].split("|"))
        wanted = [expected[k] for k in ("code", "action", "revision")]
        with TemporaryDirectory() as left, TemporaryDirectory() as right:
            args, manifest = command([r for r in actions if r["case"] == case], left)
            # An empty environment proves that no installed profile or variable is needed.
            result = subprocess.run([program, *args], input=manifest or b"", capture_output=True, env={}, timeout=300)
            found, files = observe(answer(result)), contents(Path(left))
            if found != wanted or files.keys() != names:
                raise AssertionError((case, wanted, found, sorted(files), result.stderr[-600:]))
            if client:
                result = subprocess.run(
                    [client, ENTRIES, case, FONTS, right], capture_output=True, encoding="utf-8", timeout=300
                )
                other = contents(Path(right))
                if result.returncode or result.stdout.rstrip("\r\n").split("\t") != wanted or other != files:
                    different = [n for n in names if other.get(n) != files[n]]
                    raise AssertionError((case, wanted, result.stdout, different, result.stderr[-600:]))
        print("entry", case, *wanted, "client" if client else "cli", flush=True)


def chain(length):
    rows = "".join(
        f'<row r="{r}"><c r="A{r}"><f>A{r - 1}+1</f></c></row>' for r in range(2, length + 1)
    )
    sheet = f'<worksheet xmlns="{SHEET}"><sheetData><row r="1"><c r="A1"><v>1</v></c></row>{rows}</sheetData></worksheet>'
    return package({
        "_rels/.rels": relationships(("rId1", "officeDocument", "xl/workbook.xml")),
        "xl/workbook.xml": f'<workbook xmlns="{SHEET}" xmlns:r="{REL}"><sheets>'
                           '<sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/_rels/workbook.xml.rels": relationships(("rId1", "worksheet", "worksheets/sheet1.xml")),
        "xl/worksheets/sheet1.xml": sheet,
    }, {
        "xl/workbook.xml": MIME + "spreadsheetml.sheet.main+xml",
        "xl/worksheets/sheet1.xml": MIME + "spreadsheetml.worksheet+xml",
    })


def start(program, *args):
    group = {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP} if os.name == "nt" else {}
    pipe = subprocess.PIPE
    return subprocess.Popen([program, *args], stdin=pipe, stdout=pipe, stderr=pipe, **group)


def interrupt(process):
    process.send_signal(signal.CTRL_BREAK_EVENT if os.name == "nt" else signal.SIGINT)
    # Standard input stays open, so only the signal can end the wait.
    code = process.wait(60)
    stdout, stderr = process.stdout.read(), process.stderr.read()
    for stream in (process.stdin, process.stdout, process.stderr):
        try:
            stream.close()
        except OSError:
            pass
    return subprocess.CompletedProcess(process.args, code, stdout, stderr)


def cancellation(program):
    with TemporaryDirectory() as name:
        folder = Path(name)
        process = start(program, "edit", "-", "--manifest", "missing.json", "--out", folder / "new.docx")
        body = answer(subprocess.CompletedProcess(None, process.wait(60), process.stdout.read()))
        if body["error"]["code"] != "IoError":
            raise AssertionError(body)
        process.communicate()

        process = start(program, "convert", "-", "--to", "docx", "--out", folder / "new.docx")
        # The pipe is smaller than this, so the write returns only once the program is reading.
        process.stdin.write(bytes(1 << 20))
        process.stdin.flush()
        body = answer(interrupt(process))
        if (body["exit"], body["error"]["code"]) != (24, "Cancelled") or contents(folder):
            raise AssertionError((body, contents(folder).keys()))

        source = folder / "chain.xlsx"
        source.write_bytes(chain(400_000))
        started = time.monotonic()
        process = start(program, "recalc", source, "--out", folder / "new.xlsx")
        time.sleep(1)
        if process.poll() is not None:
            raise AssertionError(("finished before the signal", process.stdout.read()))
        body = answer(interrupt(process))
        if body["error"]["code"] != "Cancelled" or contents(folder).keys() != {"chain.xlsx"}:
            raise AssertionError((body, contents(folder).keys()))
        print("cancelled", "stdin", "recalc", f"{time.monotonic() - started:.1f}s", flush=True)


def check(program, client):
    image = program.read_bytes()
    # Panic locations name the crypto crate, and adjacent literals can read "relsofficeDocument".
    check_product(re.sub(rb"msoffice[-_]crypto(?!\.(?:dll|exe|so|dylib))|officeDocument", b"\0", image))
    print("eoc_sha256", sha256(image).hexdigest(), flush=True)
    entries(program, client)
    cancellation(program)


if __name__ == "__main__":
    _, eoc, *others = sys.argv
    client, = others or [None]
    check(Path(eoc).resolve(strict=True), client and Path(client).resolve(strict=True))
