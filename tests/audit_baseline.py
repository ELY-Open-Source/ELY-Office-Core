import csv
import json
import re
import sys
from itertools import zip_longest
from pathlib import Path

from baseline import BASE, HERE, MAP, OBSERVED, commands, events, functions, history, ipc, source


def compare(name, expected, actual):
    for number, (left, right) in enumerate(zip_longest(expected, actual), 1):
        if left != right:
            raise ValueError((name, number, left, right))


def inspect(host, revision, read):
    files = source.rust_index(host, revision)
    registry = commands.extract(read)
    operations = registry["commands.csv"]
    data = events.extract(read, files, operations)
    return {
        **ipc.extract(read), **registry, **data,
        "names.csv": source.names(files, operations, data["lists.csv"]),
        "requirements.csv": source.requirements(read),
    }


def semantics(rows):
    keep = [i for i, field in enumerate(rows[0]) if not field.endswith("_at")]
    return [[re.sub(r"\.rs:\d+$", ".rs", row[i]) for i in keep] for row in rows]


def patch_records(host, read):
    base = history.patches(host, BASE)
    observed = history.patches(host, OBSERVED)
    for key, row in base.items():
        compare(key, [row], [observed.pop(key)])
    counts = {}
    for name, entries in (("patches.csv", base), ("delta_patches.csv", observed)):
        with (HERE / name).open(encoding="utf-8", newline="") as f:
            header, *rows = csv.reader(f, strict=True)
        compare(name, [history.PATCH_COLUMNS], [header])
        compare(name, entries.values(), [row[:5] for row in rows])
        for row in rows:
            if row[-1]:
                path, line = row[-1].split(":")
                if row[0] not in source.git_lines(read(path))[int(line) - 1]:
                    raise ValueError((row[0], row[-1]))
        counts[name] = len(rows)
    return counts


def audit(host):
    read = source.reader(host, BASE)
    before = inspect(host, BASE, read)
    after = inspect(host, OBSERVED, source.reader(host, OBSERVED))
    data = {**before, **functions.extract(read), "revisions.csv": history.revisions(host)}
    for name, rows in before.items():
        if name in ("commands.csv", "names.csv"):
            data["delta_" + name] = history.changed(rows, after[name], name)
        else:
            compare(name, semantics(rows), semantics(after[name]))
    data["checks.csv"] = events.checks(read, before["commands.csv"])
    data["observed_checks.csv"] = events.checks(source.reader(host, OBSERVED), after["commands.csv"])

    counts = patch_records(host, read)
    for name, rows in data.items():
        with (HERE / name).open(encoding="utf-8", newline="") as f:
            compare(name, rows, csv.reader(f, strict=True))
        counts[name] = len(rows) - 1

    head = source.git(host, "rev-parse", "--verify", "HEAD^{commit}").strip()
    missing = []
    for commit in dict.fromkeys([BASE, OBSERVED, head]):
        if not source.git(host, "ls-tree", commit, "--", MAP):
            missing.append(commit)
    revisions = data["revisions.csv"][1:]
    unmapped = [r[0] for r in revisions if r[3] and not r[4]]
    no_tests = [r[0] for r in revisions if r[3] and not r[5]]
    return {
        "base": BASE, "observed": OBSERVED, "head": head, "checked_rows": counts,
        "host_map": MAP, "missing_at": missing, "worktree_map": (host / MAP).is_file(),
        "unmapped": unmapped, "without_test_path": no_tests, "unreviewed_head": head != OBSERVED,
        "runtime_traces": "unverified",
    }


def main():
    host, = sys.argv[1:]
    report = audit(Path(host).resolve(strict=True))
    print(json.dumps(report, sort_keys=True))
    return int(any(report[key] for key in ("missing_at", "unmapped", "without_test_path", "unreviewed_head")))


if __name__ == "__main__":
    sys.exit(main())
