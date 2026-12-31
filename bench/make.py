"""Generates the benchmark inputs into bench/out and checks them against bench/manifest.json.

python -B bench/make.py [prefix ...]          generate files such as D1 or T2/01.xlsx, or everything
python -B bench/make.py --freeze              generate everything and write the manifest
"""
import argparse
import json
import os
import sys
from concurrent.futures import ProcessPoolExecutor
from hashlib import file_digest, sha256
from pathlib import Path

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT))

from gen import plan  # noqa: E402
from gen.catalog import ITEMS  # noqa: E402

OUT = ROOT / "out"
MANIFEST = ROOT / "manifest.json"
# R1 needs files that people made. No generator can stand in for them.
MISSING = [
    {"load": "R1", "need": "at least 10 authorized real files of each input format", "formats": [
        "DOCX", "ODT", "DOC", "RTF", "TXT", "DOTX", "OTT", "DOCM", "XLSX", "ODS", "XLS", "XLTX", "OTS", "CSV", "TSV", "XLSM",
        "PPTX", "ODP", "PPT", "POTX", "OTP", "PPSX", "PPTM"], "status": "unverified"},
    {"load": "R1", "need": "real long documents, large financial and analysis workbooks, multi-master decks with animation and "
                           "narration, and known slow files", "status": "unverified"},
    {"load": "R1", "need": "a held-out set that development never saw, unsealed after the candidate is frozen", "status": "unverified"},
    {"load": "D1 D2", "need": "page counts frozen from Microsoft 365 Word in print layout", "status": "unverified"},
    {"load": "all", "need": "clean images for the first start after installation and after a restart", "status": "unverified"},
]
QUALITY = {"max_missed_permille": 10, "max_freeze_ms": 100, "max_audio_video_offset_ms": 50, "seek_error_frames": 1,
           "schedule_error_p95_refreshes": 1, "private_text_on_audience_frames": 0}


def digest(path):
    with open(path, "rb") as file:
        return file_digest(file, "sha256").hexdigest()


def dump(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def make(name, root=OUT):
    """Writes one file and its expected results. Returns what the manifest records about them."""
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    result = ITEMS[name].make(path)
    expected = dump({"facts": result["facts"], "traces": result["traces"]}).encode()
    with open(f"{path}.json", "xb") as file:
        file.write(expected)
    facts = result["facts"]
    record = {
        "bytes": path.stat().st_size, "sha256": digest(path), "expected_sha256": sha256(expected).hexdigest(),
        "facts": {k: v for k, v in facts.items() if isinstance(v, (int, str)) and k != "format"},
        "assets": {(path.parent / a).relative_to(root).as_posix(): digest(path.parent / a) for a in facts.get("assets", ())},
    }
    return record, {"kernel": result.get("kernel", {}), "traces": list(result["traces"])}


def entry(name, record):
    item = ITEMS[name]
    row = {"path": f"out/{name}", "load": item.load, "group": item.group, "format": item.format, "seed": item.key, **record}
    if not row["assets"]:
        del row["assets"]
    return row


def manifest(results):
    files = {name: {**record, **extra} for name, (record, extra) in results.items()}
    head = {
        "version": 1, "seed": plan.SEED, "generator": "make.py", "expected": "each file has its facts and traces beside it in <path>.json",
        "endpoints": {k: {"start": a, "end": b} for k, (a, b) in plan.ENDPOINTS.items()}, "quality": QUALITY,
    }
    body = {"missing": MISSING, "files": [entry(n, results[n][0]) for n in ITEMS], "sets": plan.sets(),
            "scenarios": list(plan.scenarios(files))}
    lines = [f"{dump(k)}:{dump(v)}" for k, v in head.items()]
    for key, value in body.items():
        rows = ",\n".join(map(dump, value)) if isinstance(value, list) else ",\n".join(f"{dump(k)}:{dump(v)}" for k, v in value.items())
        opening, closing = "[]" if isinstance(value, list) else "{}"
        lines.append(f"{dump(key)}:{opening}\n{rows}\n{closing}")
    return "{\n" + ",\n".join(lines) + "\n}\n"


def frozen():
    return json.loads(MANIFEST.read_text(encoding="utf-8"))


def intact(name, row):
    """Whether an earlier run already left this exact file, its expected results and its assets."""
    path = OUT / name
    wanted = {path: row["sha256"], Path(f"{path}.json"): row["expected_sha256"],
              **{OUT / a: d for a, d in row.get("assets", {}).items()}}
    return all(p.is_file() and digest(p) == d for p, d in wanted.items())


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("prefix", nargs="*")
    parser.add_argument("--freeze", action="store_true")
    parser.add_argument("--jobs", type=int, default=max(1, min(12, (os.cpu_count() or 2) // 2)))
    args = parser.parse_args()
    if args.freeze and args.prefix:
        parser.error("--freeze covers every file")
    names = [n for n in ITEMS if not args.prefix or n.startswith(tuple(args.prefix))]
    if not names:
        parser.error("no such file")
    rows = {} if args.freeze else {r["path"].removeprefix("out/"): r for r in frozen()["files"]}
    todo = [n for n in names if args.freeze or not intact(n, rows[n])]
    failed = 0
    results = {}
    with ProcessPoolExecutor(args.jobs) as pool:
        # The largest files start first so that one of them does not run alone at the end.
        order = sorted(todo, key=lambda n: ITEMS[n].load not in ("T2", "T3"))
        for name, result in zip(order, pool.map(make, order)):
            results[name] = result
            record = result[0]
            same = args.freeze or json.loads(dump(entry(name, record))) == rows[name]
            failed += not same
            print(f"{record['sha256']}  {name}{'' if same else '  differs'}", flush=True)
    if args.freeze:
        MANIFEST.write_bytes(manifest(results).encode())
        print(f"{digest(MANIFEST)}  {MANIFEST.name}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
