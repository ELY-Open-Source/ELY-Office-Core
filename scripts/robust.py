import argparse
import json
import os
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
CHECKS = tomllib.loads((ROOT / "specs" / "checks.toml").read_text(encoding="utf-8"))
ROBUST = ["-p", "eoc", "--test", "robust"]
ORDERS = ["-p", "eoc-model", "--test", "orders"]
HISTORY = ["-p", "eoc-model", "--test", "history"]
COVERAGE = [
    "-Cpasses=sancov-module", "-Cllvm-args=-sanitizer-coverage-level=4",
    "-Cllvm-args=-sanitizer-coverage-inline-8bit-counters",
    "-Cllvm-args=-sanitizer-coverage-pc-table", "-Cllvm-args=-sanitizer-coverage-trace-compares",
]


def run(command, **settings):
    environment = os.environ | {key: str(value) for key, value in settings.items() if value is not None}
    print("+", *command, {key: str(value) for key, value in settings.items()}, flush=True)
    return subprocess.run([str(part) for part in command], cwd=ROOT, env=environment)


def check(result):
    if result.returncode:
        raise SystemExit(result.returncode)


def host(toolchain=None):
    prefix = ["rustup", "run", toolchain] if toolchain else []
    lines = subprocess.check_output([*prefix, "rustc", "-vV"], text=True, cwd=ROOT).splitlines()
    return dict(line.split(": ", 1) for line in lines if ": " in line)


def release_cargo():
    # CI keeps the pinned Cargo inside the checkout. Developers set the environment from agents.md.
    binary = ROOT / ".tools" / "bin"
    if binary.is_dir():
        os.environ["PATH"] = str(binary) + os.pathsep + os.environ["PATH"]
        os.environ["CARGO_HOME"] = str(ROOT / ".tools" / "cargo")
        os.environ["CARGO_FORK_AUTO_UPDATE"] = "0"
        if os.name == "nt":
            os.environ["CARGO_SHARE_WORKSPACE_UNITS"] = "0"
        for key in ("TEMP", "TMP", "TMPDIR"):
            os.environ[key] = str(ROOT / ".tools" / "tmp")
    return ["cargo"]


def checking_cargo(install):
    wanted = CHECKS["toolchain"]
    channel = wanted["channel"]
    if install:
        check(run([
            "rustup", "toolchain", "install", channel, "--profile", "minimal", "--no-self-update",
            "--component", ",".join(wanted["components"]),
        ]))
    actual = host(channel)
    if (actual["release"], actual["commit-hash"]) != (wanted["release"], wanted["commit"]):
        raise ValueError((wanted, actual))
    return ["rustup", "run", channel, "cargo"], actual["host"]


def require_host(tool, target):
    if target not in CHECKS[tool]["hosts"]:
        raise ValueError(f"{tool} does not run on {target}")
    print(f"{tool} covers: {CHECKS[tool]['covers']}\n{tool} excludes: {CHECKS[tool]['excludes']}", flush=True)


# The same pinned Cargo and compiler as scripts/ci_rust.py, without its tests.
def setup(options):
    from ci_rust import check_compiler, download_cargo
    for name in ("bin", "cargo", "tmp"):
        (ROOT / ".tools" / name).mkdir(parents=True, exist_ok=True)
    target = os.environ["EOC_TARGET"]
    binary = ROOT / ".tools" / "bin" / ("cargo.exe" if os.name == "nt" else "cargo")
    with binary.open("xb") as file:
        file.write(download_cargo(target, os.environ["CARGO_SHA256"]))
    binary.chmod(0o755)
    check(run(["rustup", "toolchain", "install", "--no-self-update"]))
    channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    check_compiler(target, channel)


def package(options):
    print(f"{CHECKS['fuzzer']['package']}={CHECKS['fuzzer']['version']}")


def regress(options):
    # The same selection as the workspace tests, so nothing is compiled twice.
    command = [*release_cargo(), "test", "--workspace", "--all-features", "--locked", "--target", host()["host"]]
    check(run([*command, "--test", "robust", "--test", "orders", "--test", "generated"]))
    check(run([*command, "--lib", "--bins", "--", "generated"]))
    check(run([*command, "--test", "robust", "--", "--ignored", "--exact", "inventory", "--nocapture"]))


def generated(cargo, output, options, extra=(), flags=None):
    output.mkdir(parents=True)
    command = [*cargo, "test", "--locked", *extra, *ROBUST, "--", "--ignored", "--exact", "generate"]
    with (output / "log.txt").open("wb") as log:
        print("+", *command, flags, flush=True)
        environment = os.environ | {
            "EOC_ROBUST_SEED": str(options.seed), "EOC_ROBUST_OUTPUT": str(output),
            "EOC_ROBUST_JOBS": str(options.jobs),
        }
        for name in ("cases", "seconds", "target"):
            if getattr(options, name) is not None:
                environment[f"EOC_ROBUST_{name.upper()}"] = str(getattr(options, name))
        if flags is not None:
            environment["RUSTFLAGS"] = flags
        result = subprocess.run(command, cwd=ROOT, env=environment, stdout=log, stderr=subprocess.STDOUT)
    report = output / "report.tsv"
    if report.is_file():
        print(report.read_text(encoding="utf-8"), flush=True)
    for path in sorted(output.glob("*.running.seed")):
        print(f"the process stopped in {path.name.split(chr(46))[0]} at seed {path.read_text()}", flush=True)
    if result.returncode:
        lines = (output / "log.txt").read_text(encoding="utf-8", errors="replace").splitlines()
        print("\n".join(line for line in lines if not line.startswith("stage="))[-8000:], flush=True)
    return result


def generate(options):
    check(generated(release_cargo(), options.output.resolve(), options, ["--release"]))


def verdicts(output):
    corpus = (output / "report.tsv").read_text(encoding="utf-8").splitlines()[0]
    return corpus, {
        (path.stem, line.split("\t")[0]): line.split("\t")[1]
        for path in output.glob("*.verdicts") for line in path.read_text(encoding="utf-8").splitlines()
    }


# One seed range through every build of the same code. A seed that hits a known failure is not compared.
def paths(options):
    if options.cases is None:
        raise ValueError("paths needs --cases")
    cargo = release_cargo()
    output = options.output.resolve()
    builds = {"debug": ([], None), "portable": (["--release"], None)}
    if host()["host"].startswith("x86_64"):
        builds["x86-64-v3"] = (["--release"], "-Ctarget-cpu=x86-64-v3")
    else:
        builds["native"] = (["--release"], "-Ctarget-cpu=native")
    results = {}
    for name, (extra, flags) in builds.items():
        check(generated(cargo, output / name, options, extra, flags))
        results[name] = verdicts(output / name)
    corpus, first = results["debug"]
    different, known = [], set()
    for name, (other, rows) in results.items():
        if (other, rows.keys()) != (corpus, first.keys()):
            raise ValueError((name, other, corpus))
        for seed, value in rows.items():
            if "known" in (value, first[seed]):
                known.add(seed)
            elif value != first[seed]:
                different.append(f"{name} {seed}: {value} / debug: {first[seed]}")
    print(f"{', '.join(results)}: {len(first)} inputs, {len(known)} known failures not compared", flush=True)
    if different:
        raise SystemExit("builds disagree\n" + "\n".join(different))


def miri(options):
    cargo, target = checking_cargo(options.install)
    require_host("miri", target)
    flags = "-Zmiri-strict-provenance -Zmiri-symbolic-alignment-check"
    base = [*cargo, "miri", "test", "--locked", "--target-dir", "target/miri"]
    # Each seed gives the threads another order. The remaining tests have one thread.
    for seed in range(options.seed, options.seed + options.seeds):
        for tests in (ORDERS, HISTORY):
            check(run([*base, *tests], MIRIFLAGS=f"{flags} -Zmiri-seed={seed}"))
    if os.name == "nt":
        print("not run: eoc-io and eoc-table, whose Miri command line exceeds the Windows limit", flush=True)
        return
    # encoding_rs asks an x86 processor for its features in assembly, which Miri cannot interpret.
    arm = ["--target", "aarch64-unknown-linux-gnu"]
    for tests in (
        [*arm, "-p", "eoc-io", "--lib", "legacy::rtf::tests"],
        [*arm, "-p", "eoc-io", "--lib", "legacy::doc::tests"],
        ["-p", "eoc-table", "--test", "formula", "--test", "formula_open", "--test", "formula_operators"],
    ):
        # The DOC tests build files whose folders carry the time of their creation.
        check(run([*base, *tests], MIRIFLAGS=f"{flags} -Zmiri-disable-isolation"))


# MSVC ships the AddressSanitizer runtime as a DLL. The worker starts with an empty environment,
# so its copy has to lie beside the program. The default Visual Studio may lack the component.
def windows_runtime(target):
    finder = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio" / "Installer" / "vswhere.exe"
    roots = subprocess.check_output([
        finder, "-all", "-prerelease", "-products", "*", "-property", "installationPath",
    ], text=True).splitlines()
    name = "VC/Tools/MSVC/*/bin/Hostx64/x64/clang_rt.asan_dynamic-x86_64.dll"
    found = sorted((path for root in roots for path in Path(root).glob(name)), key=lambda path: path.parts[-5])
    if not found:
        raise FileNotFoundError(name)
    runtime = found[-1]
    folder = ROOT / "target" / "address" / target / "debug"
    folder.mkdir(parents=True, exist_ok=True)
    shutil.copy2(runtime, folder)
    # The confined worker may read its own program, but no other file without the right of all packages.
    check(run(["icacls", folder / runtime.name, "/grant", "*S-1-15-2-1:(RX)"]))
    os.environ["PATH"] = str(runtime.parent) + os.pathsep + os.environ["PATH"]
    libraries = ROOT / "target" / "address" / "runtime"
    libraries.mkdir(exist_ok=True)
    for path in (runtime.parents[3] / "lib" / "x64").glob("clang_rt.asan*-x86_64.lib"):
        shutil.copy2(path, libraries)
    return [f"-Clink-arg=/LIBPATH:{libraries}"]


# The runtime of ThreadSanitizer calls the atomic functions of compiler_builtins before it is ready.
# With -Zbuild-std they would be checked too, and every program ends with SIGSEGV at its start.
# Not a script for sh, which drops the variables of Cargo that have a hyphen in their names.
PLAIN_BUILTINS = f"""#!{sys.executable}
import os, sys
words = sys.argv[1:]
if "compiler_builtins" in words:
    words.remove("-Zsanitizer=thread")
os.execvp(words[0], words)
"""


def plain_builtins():
    path = ROOT / "target" / "thread" / "rustc.py"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(PLAIN_BUILTINS, encoding="utf-8", newline="\n")
    path.chmod(0o755)
    return path


def sanitized(options, name, tests, **settings):
    cargo, target = checking_cargo(options.install)
    require_host(name, target)
    flags = [f"-Zsanitizer={name}", "--cfg", "sanitizer", *(windows_runtime(target) if os.name == "nt" else [])]
    build = [*cargo, "test", "--locked", "--target", target, "--target-dir", f"target/{name}"]
    if name == "thread":
        build.append("-Zbuild-std")
        if target == "aarch64-unknown-linux-gnu":
            settings["RUSTC_WRAPPER"] = plain_builtins()
            flags.append("-Cunsafe-allow-abi-mismatch=sanitizer")
    for extra in tests:
        check(run([*build, *extra], CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags), **settings))


def address(options):
    # The worker tests cross every unsafe call to the operating system in this workspace.
    leaks = "detect_leaks=0" if sys.platform != "linux" else "detect_leaks=1"
    sanitized(options, "address", (
        ["-p", "eoc-worker"], ROBUST, ORDERS,
    ), ASAN_OPTIONS=leaks, EOC_ORDER_ROUNDS=options.rounds)


def thread(options):
    sanitized(options, "thread", (
        ORDERS, HISTORY,
        ["-p", "eoc-model", "--test", "round_publication"],
        ["-p", "eoc-worker", "--test", "resident"],
        # It calculates against the limit of a minute, which is too short at this speed.
        ["-p", "eoc-worker", "--test", "custody", "--",
         "--skip", "a_stopped_calculation_changes_nothing_and_a_lost_one_is_unknown"],
    ), TSAN_OPTIONS="halt_on_error=1", EOC_ORDER_ROUNDS=options.rounds)


def fuzz(options):
    cargo, target = checking_cargo(options.install)
    print(f"fuzzer excludes: {CHECKS['fuzzer']['excludes']}", flush=True)
    library = Path(options.runtime or CHECKS["fuzzer"]["library"])
    if not library.is_file():
        raise FileNotFoundError(library)
    output = options.output.resolve()
    corpus = output / "corpus"
    corpus.mkdir(parents=True)
    tests = [*cargo, "test", "--locked", "--release", "--target", target, "--target-dir", "target/fuzz", *ROBUST]
    check(run([*tests, "--", "--ignored", "--exact", "emit"], EOC_ROBUST_OUTPUT=corpus, EOC_ROBUST_CASES=60))
    flags = ["--cfg", "fuzzing", "-Zsanitizer=address", "-Cdebug-assertions=on", "-Coverflow-checks=on", *COVERAGE]
    flags.append(f"-Clink-arg={library}")
    if os.name == "nt":
        flags += [*windows_runtime(target), "-Clink-arg=/include:main", "-Clink-arg=/subsystem:console"]
    else:
        flags.append("-Clink-arg=-lstdc++")
    build = [*tests, "--no-run", "--message-format=json-render-diagnostics"]
    environment = os.environ | {"CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags)}
    result = subprocess.run(build, cwd=ROOT, env=environment, stdout=subprocess.PIPE, encoding="utf-8")
    check(result)
    messages = [json.loads(line) for line in result.stdout.splitlines() if line.startswith("{")]
    program, = [
        item["executable"] for item in messages
        if item["reason"] == "compiler-artifact" and item["target"]["name"] == "robust"
    ]
    names = [options.target] if options.target else sorted(path.name for path in corpus.iterdir())
    share = max(1, options.seconds * options.jobs // len(names))
    failed = []
    pending, active = names, []
    while pending or active:
        while pending and len(active) < options.jobs:
            name, pending = pending[0], pending[1:]
            log = (output / f"{name}.log").open("wb")
            command = [
                program, str(corpus / name), f"-seed={options.seed}", f"-max_total_time={share}",
                "-max_len=262144", "-timeout=60", "-rss_limit_mb=4096", "-print_final_stats=1",
                f"-artifact_prefix={output / name}-",
            ]
            process = subprocess.Popen(
                command, stdout=log, stderr=subprocess.STDOUT, cwd=ROOT,
                env=os.environ | {"EOC_ROBUST_TARGET": name},
            )
            active.append((name, process, log))
        name, process, log = active.pop(0)
        code = process.wait()
        log.close()
        lines = (output / f"{name}.log").read_text(encoding="utf-8", errors="replace").splitlines()
        count = [line for line in lines if line.startswith("stat::number_of_executed_units")]
        print(name, f"seed={options.seed}", f"exit={code}", *count, flush=True)
        if code:
            failed.append(name)
            print("\n".join(line for line in lines if not line.startswith("stage="))[-4000:], flush=True)
    if failed:
        raise SystemExit("failed: " + ", ".join(failed))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=[
        "setup", "package", "regress", "generate", "paths", "fuzz", "miri", "address", "thread",
    ])
    parser.add_argument("--seed", type=int, default=0)
    parser.add_argument("--cases", type=int)
    parser.add_argument("--seconds", type=int)
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 1)
    parser.add_argument("--target")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--runtime")
    parser.add_argument("--rounds", type=int, default=20)
    parser.add_argument("--seeds", type=int, default=1)
    parser.add_argument("--install", action="store_true")
    options = parser.parse_args()
    if options.action in ("generate", "paths", "fuzz") and options.output is None:
        parser.error("--output is required")
    globals()[options.action](options)


if __name__ == "__main__":
    main()
