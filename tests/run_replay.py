import subprocess
import sys
from collections import Counter
from pathlib import Path

from replay import FIELDS, ROOT, TABLES


HEADER = "\t".join([*FIELDS, "status", "stage", "code"])


def invoke(host, expected, *args):
    result = subprocess.run([host, *args], cwd=host.parent, capture_output=True, encoding="utf-8", timeout=120)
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
    for args in [(), ("",), (worker, ""), (worker, "process.sessions", "op.edit.undo")]:
        _, error = invoke(host, 2, *args)
        if error.strip() != "参数错误，请按 eoc-test-host <eoc-worker> [case-id] 格式调用":
            raise AssertionError(error)
    _, error = invoke(host, 2, worker, "host.unknown")
    if error.strip() != "指定的用例编号不存在":
        raise AssertionError(error)
    expected = {}
    for table in TABLES:
        lines = (ROOT / (table + ".tsv")).read_text(encoding="utf-8").split("\n")
        for record in lines[1:-1]:
            key = record.partition("\t")[0]
            if key in expected:
                raise AssertionError(key)
            expected[key] = [record, "passed", "complete", "0"] if table == "active" else [
                record, "unverified", "binding", "missing"
            ]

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

    for key in (case, "sdk.composition", "host.start.negotiate", "op.edit.undo", "delta.track.goto"):
        rows, error = invoke(host, int(expected[key][1] == "unverified"), worker, key)
        if rows != [expected[key]]:
            raise AssertionError((key, rows, error))

    rows, error = invoke(host, 1, worker)
    if rows != list(expected.values()) or "存在尚未接入的基线行为，对应项目仍处于未验证状态" not in error:
        mismatched = [r for r in rows if r != expected.get(r[0].partition("\t")[0])]
        raise AssertionError((len(expected), len(rows), mismatched[:3], error))
    print("replay", len(rows), dict(Counter(row[1] for row in rows)), flush=True)


if __name__ == "__main__":
    _, host_path, worker_path = sys.argv
    check(Path(host_path).resolve(strict=True), Path(worker_path).resolve(strict=True))
