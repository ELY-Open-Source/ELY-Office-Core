import hashlib
import io
import os
import subprocess
import sys
import tarfile
import urllib.request
import zipfile
from pathlib import Path

from release_imports import check_imports, release_programs


CARGO_VERSION = "0.103.0-6"


def download_cargo(target, sha256):
    suffix = "zip" if target.endswith("-windows-msvc") else "tar.gz"
    archive = f"cargo-{CARGO_VERSION}-{target}.{suffix}"
    url = f"https://github.com/huacnlee/cargo/releases/download/v{CARGO_VERSION}/{archive}"
    with urllib.request.urlopen(url, timeout=90) as response:
        data = response.read()
    digest = hashlib.sha256(data).hexdigest()
    print(archive, digest, flush=True)
    if digest != sha256:
        raise ValueError((archive, sha256, digest))
    if suffix == "zip":
        with zipfile.ZipFile(io.BytesIO(data)) as package:
            return package.read("cargo.exe")
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as package:
        with package.extractfile("cargo") as executable:
            return executable.read()


def run(*args):
    print("+", *args, flush=True)
    subprocess.run(args, check=True)


def check_compiler(target, release):
    version = subprocess.check_output(["rustc", "-vV"], text=True)
    print(version, flush=True)
    if not {f"host: {target}", f"release: {release}"}.issubset(version.splitlines()):
        raise ValueError((target, release, version))


def prepare(target):
    """Install the pinned tools inside the checkout and return their folder."""
    root = Path.cwd()
    if os.name == "nt":
        if not root.is_relative_to(Path(r"Z:\Documents\Github\Rust")):
            raise ValueError(root)
        os.environ["CARGO_SHARE_WORKSPACE_UNITS"] = "0"
    tools = root / ".tools"
    for name in ("bin", "cargo", "tmp"):
        (tools / name).mkdir(parents=True, exist_ok=True)
    for key in ("TEMP", "TMP", "TMPDIR"):
        os.environ[key] = str(tools / "tmp")
    os.environ["CARGO_HOME"] = str(tools / "cargo")
    os.environ["CARGO_FORK_AUTO_UPDATE"] = "0"
    # The runner for Linux x64 has 14 GB of free disk, which debug symbols alone can fill.
    for key in ("CARGO_PROFILE_DEV_DEBUG", "CARGO_PROFILE_TEST_DEBUG", "CARGO_INCREMENTAL"):
        os.environ[key] = "0"
    binary = tools / "bin" / ("cargo.exe" if os.name == "nt" else "cargo")
    payload = download_cargo(target, os.environ["CARGO_SHA256"])
    with binary.open("xb") as f:
        f.write(payload)
    binary.chmod(0o755)
    os.environ["PATH"] = str(binary.parent) + os.pathsep + os.environ["PATH"]
    os.environ.pop("RUSTUP_TOOLCHAIN", None)
    run("rustup", "toolchain", "install", "--no-self-update")
    check_compiler(target, "1.100.1")
    run("cargo", "--version")
    return tools


def package(target):
    tools = prepare(target)
    run("cargo", "fetch", "--locked")
    run(sys.executable, "-B", "scripts/licenses.py", "update", "--check")
    run(sys.executable, "-B", "scripts/package.py", "build", tools / "release")


def main():
    target = os.environ["EOC_TARGET"]
    if sys.argv[1:] == ["package"]:
        return package(target)
    if sys.argv[1:]:
        raise ValueError(sys.argv)
    tools = prepare(target)
    for pattern in (
        "test_workspace*.py", "test_baseline*.py", "test_replay*.py", "test_format*.py",
        "test_scenario_inputs.py", "test_spelling_resources.py", "test_licenses.py", "test_release.py",
        "test_bench_[mw]*.py", "test_bench_sheets.py",
    ):
        run(sys.executable, "-B", "-m", "unittest", "discover", "-s", "tests", "-p", pattern)
    options = ["--workspace", "--locked", "--target", target]
    # All files at once exceed the length of a Windows command line.
    for manifest in sorted(Path("crates").glob("*/Cargo.toml")):
        run("cargo", "fmt", "--manifest-path", str(manifest), "--check")
    run("cargo", "clippy", *options, "--all-targets", "--all-features", "--", "-D", "warnings")
    run("cargo", "test", *options, "--all-features", "--no-fail-fast")
    example = ["--example", "eoc-test-host"]
    run("cargo", "test", *options, *example)
    command = ["cargo", "build", *options, "--release", "--lib", "--bins", *example,
               "--example", "entry-client", "--message-format=json"]
    print("+", *command, flush=True)
    result = subprocess.run(command, stdout=subprocess.PIPE, encoding="utf-8")
    print(result.stdout, end="", flush=True)
    result.check_returncode()
    release = ["--release", "--locked", "--target", target]
    run("cargo", "test", *release, "-p", "eoc-render", "--lib", "simd", "--", "--nocapture")
    run("cargo", "test", *release, "-p", "eoc", "--test", "simd", "--", "--nocapture")
    programs = release_programs(result.stdout)
    for executable in programs.values():
        check_imports(executable)
    run(sys.executable, "-B", "scripts/licenses.py", "update", "--check")
    shipped = [part for name, path in programs.items() if name != "eoc-test-host" for part in ("--binary", path)]
    run(sys.executable, "-B", "scripts/licenses.py", "write", tools / "sbom", "--target", target, *shipped)
    run(sys.executable, "-B", "tests/run_replay.py", programs["eoc-test-host"], programs["eoc-worker"])
    host = programs["eoc-test-host"]
    run(sys.executable, "-B", "tests/run_cli.py", programs["eoc"], host.with_name("entry-client" + host.suffix))
    run("cargo", "clean")
    run("rustup", "toolchain", "install", "1.100.0", "--profile", "minimal", "--no-self-update")
    os.environ["RUSTUP_TOOLCHAIN"] = "1.100.0"
    check_compiler(target, "1.100.0")
    run("cargo", "test", *options, "--all-features", "--no-fail-fast")
    run("cargo", "test", *options, *example)


if __name__ == "__main__":
    main()
