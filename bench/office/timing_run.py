"""Times EOC against the installed Microsoft Office in paired rounds, using the eoc-bench driver and bench/manifest.json.

python -B bench/office/timing_run.py prepare <eoc-bench.exe> <commit>             copy the driver to a local disk, compile the adapter
python -B bench/office/timing_run.py run --lock <office.py> <name> <scenario>...  one measured run, at most 15 minutes
python -B bench/office/timing_run.py overhead --lock <office.py>                  cost of single calls into each application

Scenarios are given without their "kernel/" prefix. Records go to bench/out/office, which is not committed.
"""
import argparse
import ctypes
import json
import platform
import shutil
import subprocess
import sys
import time
from hashlib import file_digest, sha256
from pathlib import Path

HERE = Path(__file__).resolve().parent
BENCH = HERE.parent
OUT = BENCH / "out" / "office"
DRIVER, BUILDS = OUT / "eoc-bench.exe", OUT / "builds.json"
# A run that is still going keeps the library of its own sources open.
LIBRARY = OUT / f"timing-{sha256(b''.join(p.read_bytes() for p in sorted(HERE.glob('timing_*.cs')))).hexdigest()[:12]}.dll"
APPS = {"doc": ("word", "WINWORD.EXE", []), "table": ("excel", "EXCEL.EXE", ["evaluated"]),
        "show": ("powerpoint", "POWERPNT.EXE", ["width", "height"])}
# Seconds one run may hold the lock, and the part of it kept for the last pair and for Office to quit by itself.
LIMIT, GRACE, LAST = 900, 200, 60


def digest(path):
    with open(path, "rb") as file:
        return file_digest(file, "sha256").hexdigest()


def powershell():
    """The program itself. The name on the search path can be a store alias, which cannot be read or hashed."""
    ask = [shutil.which("pwsh"), "-NoProfile", "-Command", "(Get-Process -Id $PID).Path"]
    return subprocess.run(ask, capture_output=True, text=True, check=True).stdout.strip()


def scenarios():
    rows = json.loads((BENCH / "manifest.json").read_text(encoding="utf-8"))["scenarios"]
    return {r["id"].removeprefix("kernel/"): r for r in rows if r["layer"] == "kernel"}


def adapter(*more):
    return ["-NoProfile", "-NoLogo", "-ExecutionPolicy", "Bypass", "-File", str(HERE / "timing_adapter.ps1"), "-Library", str(LIBRARY), *more]


def busy(seconds=2.0):
    """Share of all processor time that was in use, since other programs of this PC can disturb a run."""
    def read():
        parts = [ctypes.c_ulonglong() for _ in range(3)]
        if not ctypes.windll.kernel32.GetSystemTimes(*map(ctypes.byref, parts)):
            raise ctypes.WinError()
        idle, kernel, user = (p.value for p in parts)
        return idle, kernel + user
    before = read()
    time.sleep(seconds)
    after = read()
    return round(1 - (after[0] - before[0]) / (after[1] - before[1]), 4)


def plan(app, chosen, seconds, args):
    name, program, unreported = APPS[app]
    trial = {"scenarios": [f"kernel/{c}" for c in chosen], "files": args.files, "rounds": args.rounds}
    if args.settle is not None:
        trial["settle_ms"] = args.settle
    if args.interval is not None:
        trial["interval_ms"] = args.interval
    pipe = f"eoc-timing-{args.name}-{app}"
    session = ["-App", name, "-Screen", args.screen, "-Pipe", pipe, *(["-Cold"] if args.cold else [])]
    return {
        "label": f"M365-{args.screen}", "machine": f"{platform.node()} {platform.processor()}", "limit_s": seconds,
        "candidate": {"path": str(DRIVER), "args": ["adapter"]},
        "baseline": {"path": powershell(), "args": adapter("-Relay", pipe), "processes": [program],
                     "unreported": unreported},
        "adapter_sha256": digest(LIBRARY), "session": session, "pipe": pipe, "trial": trial,
    }


def locked(args, seconds, command):
    return subprocess.run([sys.executable, args.lock, "quiet", str(seconds), *command]).returncode


def run(args):
    known = scenarios()
    unknown = [s for s in args.scenarios if s not in known]
    if unknown:
        sys.exit(f"not in the manifest: {unknown}")
    cold = [s for s in args.scenarios if known[s]["state"] == "process_cold"]
    if cold and not args.cold:
        sys.exit(f"these start Office again in every round, which needs --cold: {cold}")
    if not GRACE < args.seconds <= LIMIT:
        sys.exit(f"a run holds the machine for {GRACE} to {LIMIT} seconds")
    plans = []
    groups = {app: chosen for app in APPS if (chosen := [s for s in args.scenarios if known[s]["app"] == app])}
    if args.seconds // len(groups) <= GRACE:
        sys.exit("not enough time for every application")
    for app, chosen in groups.items():
        path = OUT / f"{args.name}-{app}.plan.json"
        with open(path, "x", encoding="utf-8") as file:
            json.dump(plan(app, chosen, args.seconds // len(groups) - GRACE, args), file, indent=1)
        plans.append(str(path))
    return locked(args, args.seconds + 30, [sys.executable, "-B", __file__, "measure", *plans])


def measure(args):
    """Runs inside the lock. The driver's exit status only says that a development run proves nothing."""
    worst = 0
    for path in map(Path, args.plans):
        record = path.with_name(path.name.replace(".plan.json", ".jsonl"))
        load = {"busy_before": busy()}
        started = time.time()
        plan = json.loads(path.read_text(encoding="utf-8"))
        shell = powershell()
        session = subprocess.Popen([shell, *adapter(*plan["session"])])
        # The lock ends only this script, so the driver has to be stopped here before the lock is given up.
        try:
            code = subprocess.run([DRIVER, "run", BENCH / "manifest.json", path, record], timeout=plan["limit_s"] + LAST).returncode
        except subprocess.TimeoutExpired:
            code = 124
        # Office is asked to quit and never ended by force, since that changes what it recovers for the user.
        end = time.time() + GRACE - LAST - 10
        try:
            subprocess.run([shell, *adapter("-Relay", plan["pipe"])], input=b'{"do":"end"}\n', timeout=end - time.time())
            left = session.wait(max(1, end - time.time()))
        except subprocess.TimeoutExpired:
            left = 3
        load["left"] = left
        if left:
            print(f"Office did not quit after {path.name}. It was left alone: tell the lead.", flush=True)
            code = 3
        load |= {"busy_after": busy(), "seconds": round(time.time() - started), "exit": code}
        record.with_suffix(".load.json").write_text(json.dumps(load), encoding="utf-8")
        print(path.name, load, flush=True)
        worst = max(worst, 0 if code == 1 else code)
        if left:
            break
    return worst


def prepare(args):
    OUT.mkdir(parents=True, exist_ok=True)
    if not (DRIVER.exists() and DRIVER.samefile(args.driver)):
        shutil.copyfile(args.driver, DRIVER)
    if not LIBRARY.exists():
        subprocess.run([powershell(), *adapter("-Compile")], check=True)
    # The table names the commit of every driver that made a record.
    known = json.loads(BUILDS.read_text(encoding="utf-8")) if BUILDS.exists() else {}
    known[digest(DRIVER)] = args.commit
    BUILDS.write_text(json.dumps(known, indent=1), encoding="utf-8")
    print(digest(DRIVER), args.commit, digest(LIBRARY))
    return 0


def overhead(args):
    return locked(args, 300, [sys.executable, "-B", __file__, "calls"])


def calls(_):
    rows = []
    for name, _program, _unreported in APPS.values():
        done = subprocess.run([powershell(), *adapter("-App", name, "-Calls", "2000")], capture_output=True, text=True, check=True)
        rows.append(json.loads(done.stdout.strip().splitlines()[-1]))
        print(rows[-1], flush=True)
    (OUT / "overhead.json").write_text(json.dumps(rows), encoding="utf-8")
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    part = commands.add_parser("prepare")
    part.add_argument("driver")
    part.add_argument("commit", help="commit that the driver was built from")
    part.set_defaults(act=prepare)
    part = commands.add_parser("run")
    part.add_argument("--lock", required=True)
    part.add_argument("--files", type=int, default=10, help="inputs per scenario")
    part.add_argument("--rounds", type=int, default=1, help="pairs per input")
    part.add_argument("--screen", choices=("default", "still"), default="default")
    part.add_argument("--cold", action="store_true", help="allow scenarios that start Office in every round")
    part.add_argument("--seconds", type=int, default=LIMIT, help="longest time that the run holds the lock")
    part.add_argument("--settle", type=int, help="milliseconds of memory sampling after the operation")
    part.add_argument("--interval", type=int, help="milliseconds between memory samples")
    part.add_argument("name")
    part.add_argument("scenarios", nargs="+")
    part.set_defaults(act=run)
    part = commands.add_parser("measure")
    part.add_argument("plans", nargs="+")
    part.set_defaults(act=measure)
    part = commands.add_parser("overhead")
    part.add_argument("--lock", required=True)
    part.set_defaults(act=overhead)
    commands.add_parser("calls").set_defaults(act=calls)
    args = parser.parse_args()
    return args.act(args)


if __name__ == "__main__":
    sys.exit(main())
