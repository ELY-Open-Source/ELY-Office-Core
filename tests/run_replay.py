import hashlib
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

from replay import FIELDS, ROOT, TABLES, baseline, unverified


HEADER = "\t".join([*FIELDS, "status", "stage", "code"])


# Literals are packed together, so one ending in "s" can precede an OOXML or ODF name. Mach-O cuts shared symbol prefixes.
HARMLESS = re.compile(rb"\x00msoffice_crypto\.[0-9a-f]{16}-cgu\.[0-9]{1,3}(?=\x00)|[0-9A-Za-z]{4,16}_15msoffice_crypto"
                         rb"|[/\\]msoffice-crypto-[0-9]+\.[0-9]+\.[0-9]+[/\\]src[/\\]|soffice(?:Document|:[a-z])|[a-z]sOffice(?=[A-Z])|AptosOffice")


def check_product(image):
    restricted = [tag for tag, row in baseline("wire.csv", "tag").items() if row["dev_only"] == "1"]
    tokens = [*restricted, ".uno:", "eoc-test-host", "soffice", "LibreOfficeKit", "com.sun.star.ServiceManager",
              "Word.Application", "Excel.Application", "PowerPoint.Application", "api.cloudconvert.com"]
    if not image:
        raise ValueError("empty_image")
    folded = image.lower()
    harmless = {found.start() + found[0].lower().index(b"soffice") for found in HARMLESS.finditer(image)}
    problems = set()
    for token in tokens:
        for encoding in ("ascii", "utf-16-le"):
            needle = token.lower().encode(encoding)
            offset = folded.find(needle)
            while offset >= 0:
                if token != "soffice" or encoding != "ascii" or offset not in harmless:
                    problems.add((token, encoding, image[max(0, offset - 48):offset + len(needle) + 48]))
                offset = folded.find(needle, offset + len(needle))
    if problems:
        raise ValueError((len(problems), sorted(problems)[:20]))


def check_fresh(binary, sources):
    """A failed build leaves the previous program in place, and its results say nothing about these sources."""
    built = binary.stat().st_mtime_ns
    newer = sorted(str(path) for path in sources if path.stat().st_mtime_ns > built)
    if newer:
        raise ValueError((binary.name, "older than its sources", newer[:5]))


def sources():
    crates = ROOT.parents[1] / "crates"
    worker = crates / "eoc-worker"
    # The build ID of the worker covers these crates, so a change in any of them links it again.
    library = [path for crate in crates.iterdir() if crate.name not in ("eoc-cli", "eoc-ffi")
               for path in (crate / "src").rglob("*.rs")]
    host = [*(worker / "tests/common").glob("*.rs"), *(worker / "examples/eoc-test-host").rglob("*.rs"), *ROOT.glob("*.tsv")]
    if not library or len(host) < 2:
        raise ValueError(crates)
    return library, host


def invoke(host, expected, *args):
    result = subprocess.run(
        [host, *args], cwd=host.parent, env={}, capture_output=True, encoding="utf-8", timeout=120
    )
    if result.returncode != expected:
        raise AssertionError((args, expected, result.returncode, result.stdout[-600:], result.stderr))
    if expected == 2:
        if result.stdout or not result.stderr.strip():
            raise AssertionError((result.stdout, result.stderr))
        return [], result.stderr
    lines = result.stdout.split("\n")
    if lines[0] != HEADER or lines[-1] or len(lines) < 3:
        raise AssertionError((lines[0], len(lines)))
    return [line.rsplit("\t", 3) for line in lines[1:-1]], result.stderr


def check(host, worker):
    library, own = sources()
    check_fresh(worker, library)
    check_fresh(host, library + own)
    image = worker.read_bytes()
    check_product(image)
    print("worker_sha256", hashlib.sha256(image).hexdigest(), flush=True)
    for args in [(), ("",), (worker, ""), (worker, "process.sessions", "op.edit.undo")]:
        _, error = invoke(host, 2, *args)
        if error.strip() != "参数错误，请按 eoc-test-host <eoc-worker> [case-id] 格式调用":
            raise AssertionError(error)
    _, error = invoke(host, 2, worker, "host.unknown")
    if error.strip() != "指定的用例编号不存在":
        raise AssertionError(error)
    expected, open_cases = {}, unverified()
    for table in TABLES:
        lines = (ROOT / (table + ".tsv")).read_text(encoding="utf-8").split("\n")
        for record in lines[1:-1]:
            key = record.partition("\t")[0]
            if key in expected:
                raise AssertionError(key)
            expected[key] = [record, "unverified", "binding", open_cases[key][0]] if key in open_cases else [
                record, "passed", "complete", "0"
            ]
    if not open_cases.keys() <= expected.keys():
        raise AssertionError(open_cases.keys() - expected.keys())

    missing = worker.with_name("missing-eoc-worker")
    if missing.exists():
        raise FileExistsError(missing)
    case = "process.handshake"
    rows, error = invoke(host, 1, missing, case)
    if (len(rows) != 1 or rows[0][:2] != [expected[case][0], "failed"]
            or not rows[0][2] or not rows[0][3].startswith("Io(")
            or f"用例 {case} 实测失败，请查看阶段与错误码记录" not in error or str(missing) in error):
        raise AssertionError((rows, error))

    rows, error = invoke(host, 1, missing)
    if len(rows) != len(expected):
        raise AssertionError((len(expected), len(rows), error))
    for row, (key, target) in zip(rows, expected.items()):
        if key.startswith("process."):
            if row[:2] != [target[0], "failed"] or not row[2] or not row[3].startswith("Io("):
                raise AssertionError(row)
        elif row != target:
            raise AssertionError((key, row))

    probes = [key for key in expected if key.startswith("process.reject_")]
    if len(probes) != 3:
        raise AssertionError(probes)
    for key in (case, *probes, "process.resident_policy", "process.resident_adoption",
                "process.resident_retirement", "process.instance_queues", "process.instance_recovery",
                "process.instance_isolation", "process.instance_batch",
                "host.start.takeover", "sdk.composition", "sdk.grapheme_paste",
                "sdk.pointer_ime", "sdk.paint_drag", "sdk.typing_history", "sdk.atomic_batch",
                "sdk.regex_batch", "sdk.accessibility", "sdk.picture_crop",
                "sdk.font_pick", "sdk.vertical_hit", "sdk.word_report", "sdk.word_review", "sdk.word_merge", "sdk.word_fields", "sdk.word_layout", "sdk.word_pagination",
                "sdk.word_incremental", "sdk.word_spelling", "sdk.table_workbook",
                "sdk.table_calculation", "sdk.table_organization", "sdk.table_exchange",
                "sdk.table_comments", "sdk.table_script", "sdk.table_functions", "sdk.table_precision", "sdk.table_arrays", "sdk.table_sparse", "sdk.table_parallel", "sdk.table_save", "sdk.show_structure", "sdk.show_motion", "sdk.show_session", "sdk.show_design", "sdk.cpu_tiles", "sdk.frozen_rtl",
                "host.paint.seams", "host.paint.frozen_rtl", "host.start.negotiate", "op.edit.undo",
                "host.policy.stale", "delta.track.goto", "op.cells.border", "authoring.sdk.path",
                "authoring.desktop.path"):
        rows, error = invoke(host, int(expected[key][1] == "unverified"), worker, key)
        if rows != [expected[key]]:
            raise AssertionError((key, rows, error))
        if key == "process.instance_recovery":
            counts = [line for line in error.splitlines() if line.startswith(f"case={key} ")]
            if counts != [f"case={key} stage=restore affected=100 restored=100"]:
                raise AssertionError(counts)
            print(counts[0], flush=True)
        if key.startswith(("process.resident_", "process.instance_")) and "stage=transport " in error:
            raise AssertionError((key, error))
        if key == "process.resident_adoption":
            costs = [line for line in error.splitlines() if line.startswith(f"case={key} ")]
            pattern = (rf"case={re.escape(key)} stage=adoption launch_ns=[1-9]\d* takeover_ns=[1-9]\d* "
                       r"replenishment_ns=[1-9]\d* on_demand_ns=[1-9]\d*")
            if len(costs) != 1 or not re.fullmatch(pattern, costs[0]):
                raise AssertionError(costs)
            print(costs[0], flush=True)
        if key in probes:
            observed = [line for line in error.splitlines() if line.startswith(f"case={key} ")
                        and "stage=peer_close " not in line]
            if observed != [
                f"case={key} stage=wire18 status=Corrupt replies=0 document=unchanged",
                f"case={key} stage=control status=Corrupt replies=0 document=unchanged",
                f"case={key} stage=dev status=Unauthorized ready=0",
            ]:
                raise AssertionError((key, observed))
            print(*observed, sep="\n", flush=True)

    rows, error = invoke(host, 1, worker)
    if rows != list(expected.values()) or "存在尚未接入的基线行为，对应项目仍处于未验证状态" not in error:
        mismatched = [r for r in rows if r != expected.get(r[0].partition("\t")[0])]
        raise AssertionError((len(expected), len(rows), mismatched[:3], error))
    print("replay", len(rows), dict(Counter(row[1] for row in rows)), flush=True)


if __name__ == "__main__":
    _, host_path, worker_path = sys.argv
    check(Path(host_path).resolve(strict=True), Path(worker_path).resolve(strict=True))
