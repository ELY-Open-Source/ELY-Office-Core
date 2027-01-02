"""Build one release archive for this machine, or verify one by extracting it and running the examples in it.

python -B scripts/package.py build <new directory>     needs a clean checkout, or --commit for an exported tree
python -B scripts/package.py verify <archive>
python -B scripts/package.py clients                   only the C clients of verify, against a debug build
"""
import argparse
import gzip
import io
import json
import os
import posixpath
import re
import shutil
import subprocess
import sys
import tarfile
import time
import tomllib
from functools import partial
from hashlib import sha256
from pathlib import Path, PurePosixPath
from tempfile import TemporaryDirectory
from urllib.request import urlopen

from release_imports import check_imports, release_programs

ROOT = Path(__file__).resolve().parents[1]
SPEC = tomllib.loads((ROOT / "specs/release.toml").read_text("utf-8"))
SUMS = "SHA256SUMS"
WINDOWS, MACOS = sys.platform == "win32", sys.platform == "darwin"
SUFFIX = ".exe" if WINDOWS else ""
PROGRAM = "eoc"
# The same file under a second name, which hosts start. A copy of it works as well, but takes its size again.
LINK, LINKED = PurePosixPath(f"bin/eoc-worker{SUFFIX}"), PurePosixPath(f"bin/{PROGRAM}{SUFFIX}")
DYNAMIC, STATIC = (
    ("eoc_ffi.dll", "eoc_ffi.lib") if WINDOWS else
    ("libeoc_ffi.dylib", "libeoc_ffi.a") if MACOS else ("libeoc_ffi.so", "libeoc_ffi.a")
)
IMPORT = "eoc_ffi.dll.lib"
EXAMPLES = {
    "document": ("order.docx", "saved.docx"), "workbook": ("region.xlsx", "saved.xlsx"),
    "presentation": ("order.pptx", "saved.pptx"),
}
TEXTS = {"document": ["R-18"], "workbook": ["25"], "presentation": ["R-18"]}
SYSTEM_LIBRARIES = ("advapi32", "bcrypt", "dbghelp", "kernel32", "ntdll", "userenv", "ws2_32")
C_RUNTIME = re.compile(r"(vcruntime|msvcp|msvcr|ucrtbase|concrt|api-ms-win-crt-)", re.I)
# Settings of the caller that would change the build.
FOREIGN = re.compile(r"CARGO_(PROFILE_|TARGET_|BUILD_(RUSTFLAGS|TARGET|RUSTC)|ENCODED_|INCREMENTAL$)|RUSTFLAGS$|RUSTC")


def run(*command, **options):
    print("+", *command, flush=True)
    return subprocess.run([str(part) for part in command], check=True, **options)


def read(*command, **options):
    return run(*command, stdout=subprocess.PIPE, encoding="utf-8", **options).stdout


def digest(path):
    return sha256(path.read_bytes()).hexdigest()


def host():
    version = read("rustc", "-vV", cwd=ROOT)
    channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text("utf-8"))["toolchain"]["channel"]
    if f"release: {channel}" not in version.splitlines():
        raise ValueError((channel, version))
    triple = re.search(r"^host: (.+)$", version, re.M)[1]
    return next(row for row in SPEC["target"] if row["triple"] == triple), version


def revision(commit):
    """Return the commit and its time. An exported tree names both, a checkout must match its commit."""
    if commit:
        return commit, os.environ["SOURCE_DATE_EPOCH"]
    if changed := read("git", "status", "--porcelain", cwd=ROOT):
        raise ValueError(changed)
    commit, stamp = read("git", "log", "-1", "--format=%H %ct", cwd=ROOT).split()
    return commit, stamp


def unpack_deb(data, folder):
    """Unpack a Debian package. Links become copies, because the linker only reads the files."""
    if data[:8] != b"!<arch>\n":
        raise ValueError("ar")
    position, links = 8, {}
    while position < len(data):
        name, size = data[position:position + 16].decode().strip(), int(data[position + 48:position + 58])
        body = data[position + 60:position + 60 + size]
        position += 60 + size + size % 2
        if not name.startswith("data.tar"):
            continue
        with tarfile.open(fileobj=io.BytesIO(body)) as archive:
            for item in archive:
                path = PurePosixPath("/", item.name)
                target = folder / path.relative_to("/")
                if ".." in path.parts:
                    raise ValueError(item.name)
                if item.issym():
                    # As on an installed system, no link leads above the root.
                    links[target] = folder / posixpath.normpath(path.parent / item.linkname).lstrip("/")
                elif item.isfile():
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes(archive.extractfile(item).read())
    return links


def sysroot(row, folder):
    """Fetch the C libraries that set the oldest supported system. Only the linker uses them."""
    links = {}
    for name, expected in row["files"].items():
        with urlopen(f"{row['source']}/{name}", timeout=90) as response:
            data = response.read()
        if sha256(data).hexdigest() != expected:
            raise ValueError((name, sha256(data).hexdigest()))
        links |= unpack_deb(data, folder)
    for link, source in links.items():
        while source in links:
            source = links[source]
        if source.is_file():
            link.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, link)
    libraries = folder / "usr/lib" / row["folder"]
    shutil.copyfile(folder / "lib" / row["folder"] / "libgcc_s.so.1", libraries / "libgcc_s.so")
    return [f"-Clink-arg={part}" for part in (f"--sysroot={folder}", f"-B{libraries}", f"-L{libraries}",
                                             f"-L{folder / 'lib' / row['folder']}")]


def build(target, stamp, work):
    """Build the programs and both C libraries with the recorded settings. Return the files and the settings."""
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    flags = [*target["rustflags"], f"--remap-path-prefix={home}=/cargo", f"--remap-path-prefix={ROOT}=/eoc"]
    recorded = [*target["rustflags"], "--remap-path-prefix=<CARGO_HOME>=/cargo", "--remap-path-prefix=<source>=/eoc"]
    if "sysroot" in target:
        # The path is a compiler flag, so it stays the same in every run.
        folder = ROOT / ".tools/sysroot"
        shutil.rmtree(folder, ignore_errors=True)
        flags += sysroot(target["sysroot"], folder)
        recorded += [f"<sysroot {name}>" for name in target["sysroot"]["files"]]
    extra = {**target.get("env", {}), "SOURCE_DATE_EPOCH": stamp, "CARGO_INCREMENTAL": "0"}
    env = {key: value for key, value in os.environ.items() if not FOREIGN.match(key)}
    env |= extra
    contained = target.get("self_contained_rustflags", [])
    common = ["--profile", "dist", "--frozen", "--target", target["triple"], "--message-format=json-render-diagnostics"]
    library = ["-p", "eoc-ffi", "--lib", "--crate-type"]
    arguments = target.get("library_args", [])
    # The Rust library of the crate would rule out link-time optimization of the C libraries.
    steps = [(["build", *common, "-p", "eoc-cli", "--bin", PROGRAM], contained)]
    if contained:
        steps += [(["rustc", *common, *library, "cdylib", "--", *arguments], contained),
                  (["rustc", *common, *library, "staticlib"], [])]
    else:
        steps += [(["rustc", *common, *library, "cdylib,staticlib", "--", *arguments], [])]
    built, kept = {}, work / "built"
    kept.mkdir()
    for command, more in steps:
        messages = read("cargo", *command, cwd=ROOT, env=env | {"CARGO_ENCODED_RUSTFLAGS": "\x1f".join([*flags, *more])})
        programs_built = release_programs(messages, (PROGRAM,)) if command[0] == "build" else {}
        found = {f"{name}{SUFFIX}": path for name, path in programs_built.items()}
        for line in messages.splitlines():
            record = json.loads(line)
            if record["reason"] != "compiler-artifact":
                continue
            if record["target"]["name"] == "eoc_ffi" or record.get("executable") in map(str, programs_built.values()):
                found |= {Path(name).name: Path(name) for name in record["filenames"]
                          if name.endswith((".pdb", ".dSYM", ".lib", ".dll", ".dylib", ".so", ".a"))}
        # The next step may replace these files.
        for name, path in found.items():
            (shutil.copytree if path.is_dir() else shutil.copyfile)(path, kept / name)
            built[name] = kept / name
    profiles = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))["profile"]
    settings = {
        "cargo": read("cargo", "--version", cwd=ROOT).strip(),
        "cargo_commands": [command for command, _ in steps],
        "rustflags": recorded, "self_contained_rustflags": contained, "environment": extra,
        "profile": profiles["release"] | profiles["dist"],
        "target_features": sorted(re.findall(r'target_feature="([^"]+)"', read(
            "rustc", "--print", "cfg", "--target", target["triple"], *target["rustflags"], cwd=ROOT))),
    }
    return built, settings


def place_stripped(built, folder):
    """Copy the programs and libraries without debug information, which goes to symbols."""
    symbols = folder / "symbols"
    symbols.mkdir()
    programs = [LINKED.name]
    placed = {name: folder / "bin" / name for name in programs}
    placed[DYNAMIC] = folder / ("bin" if WINDOWS else "lib") / DYNAMIC
    placed[STATIC] = folder / "lib" / STATIC
    if WINDOWS:
        placed[IMPORT] = folder / "lib" / IMPORT
    for name, path in placed.items():
        path.parent.mkdir(exist_ok=True)
        shutil.copyfile(built[name], path)
        path.chmod(0o755 if name in (*programs, DYNAMIC) else 0o644)
    shipped = [placed[name] for name in (*programs, DYNAMIC)]
    if WINDOWS:
        for path in shipped:
            name = path.stem.replace("-", "_") + ".pdb"
            shutil.copyfile(built[name], symbols / name)
        return shipped, placed[STATIC]
    for path in shipped:
        if MACOS:
            name = next(name for name in built if name.endswith(".dSYM") and
                        re.sub(r"(-[0-9a-f]{16})?(\.dylib)?\.dSYM$", "", name).replace("_", "-") ==
                        path.stem.replace("_", "-"))
            shutil.copytree(built[name], symbols / f"{path.name}.dSYM")
            run("strip", "-S", "-x", path)
            run("codesign", "--force", "--sign", "-", path)
        else:
            debug = symbols / f"{path.name}.debug"
            run("objcopy", "--only-keep-debug", "--compress-debug-sections=zlib", path, debug)
            debug.chmod(0o644)
            run("objcopy", "--strip-unneeded", f"--add-gnu-debuglink={debug}", path)
    run(*(("strip", "-S") if MACOS else ("objcopy", "--strip-debug")), placed[STATIC])
    return shipped, placed[STATIC]


def check_baseline(target, path):
    """Refuse a program that needs a newer system than the record promises. Return what it needs."""
    if target["triple"].endswith("-linux-gnu"):
        promised = target["system"].removeprefix("glibc ")
        needed = set(re.findall(r"\bGLIBC_(\d+(?:\.\d+)+)", read("readelf", "-W", "--version-info", path)))
        numbers = lambda text: [int(part) for part in text.split(".")]
        found = max(needed, key=numbers)
        if numbers(found) > numbers(promised):
            raise ValueError((path.name, found, promised))
        return f"glibc {found}"
    if MACOS:
        found = re.search(r"^\s*minos (\S+)$", read("otool", "-l", path), re.M)[1]
        if f"macOS {found}" != target["system"]:
            raise ValueError((path.name, found, target["system"]))
        return f"macOS {found}"
    if runtime := [name for name in check_imports(path) if C_RUNTIME.match(name)]:
        raise ValueError((path.name, runtime))
    return None


def check_paths(path):
    """A path of the build machine would make the file depend on it."""
    data = path.read_bytes()
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    for place in {ROOT, home, Path.home()}:
        for text in {str(place), place.as_posix()}:
            if text.encode() in data:
                raise ValueError((path.name, text))


def copy_sources(folder):
    """The Rust libraries ship as sources. Compiled ones only work with one exact compiler."""
    rust = folder / "rust"
    rust.mkdir()
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "LICENSE"):
        shutil.copyfile(ROOT / name, rust / name)
    skipped = shutil.ignore_patterns("__pycache__", "target")
    for crate in sorted((ROOT / "crates").iterdir()):
        # Tests need the samples of the repository, so their folders and targets stay there.
        shutil.copytree(crate, rust / "crates" / crate.name, copy_function=shutil.copyfile,
                        ignore=lambda path, names, at=crate: {*skipped(path, names), *(["tests"] if Path(path) == at else [])})
        manifest = rust / "crates" / crate.name / "Cargo.toml"
        text = re.sub(r"(?m)^\[\[test\]\]\n(?:(?!\[).*\n)*", "", manifest.read_text("utf-8"))
        manifest.write_text(text, "utf-8", newline="\n")


def copy_examples(folder):
    (folder / "include").mkdir()
    shutil.copyfile(ROOT / "crates/eoc-ffi/include/eoc.h", folder / "include/eoc.h")
    shutil.copytree(ROOT / "crates/eoc-ffi/examples/c", folder / "examples/c", copy_function=shutil.copyfile)
    (folder / "examples/files").mkdir()
    for sample, _ in EXAMPLES.values():
        shutil.copyfile(ROOT / "tests/fixtures/entries" / sample, folder / "examples/files" / sample)


def stripped_bytes(paths):
    """The space that the files take on disk. Two names count once only when they are one file."""
    counted = []
    for path in paths:
        if path.stat().st_nlink == 1 or not any(path.samefile(other) for other in counted):
            counted.append(path)
    return sum(path.stat().st_size for path in counted)


def assemble(target, compiler, commit, stamp, output, work):
    version = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))["workspace"]["package"]["version"]
    name = f"eoc-{version}-{target['triple']}"
    folder = work / name
    folder.mkdir()
    built, settings = build(target, stamp, work)
    shipped, static = place_stripped(built, folder)
    # Signing can replace a file, which would part it from a link made before.
    (folder / LINK).hardlink_to(folder / LINKED)
    system = {}
    for path in shipped:
        system[path.name] = {"imports": check_imports(path), "requires": check_baseline(target, path)}
    for path in (*shipped, static):
        check_paths(path)
    size = stripped_bytes([*shipped, folder / LINK])
    if size > SPEC["size_limit"]:
        raise ValueError(("size", size, SPEC["size_limit"]))
    copy_sources(folder)
    copy_examples(folder)
    shutil.copyfile(ROOT / "LICENSE", folder / "LICENSE")
    binaries = [part for path in (*shipped, folder / LINK, static) for part in ("--binary", path)]
    run(sys.executable, "-B", ROOT / "scripts/licenses.py", "write", folder / "licenses", "--target", target["triple"],
        *binaries, cwd=ROOT, env={**os.environ, "SOURCE_DATE_EPOCH": stamp})
    record = {
        "name": "ELY Office Core", "version": version, "commit": commit, "time": int(stamp), "target": target["triple"],
        "versions": SPEC["versions"], "system": target["system"], "runtime": target["runtime"],
        "static_library_runtime": target.get("static_library_runtime", target["runtime"]), "cpu": target["cpu"],
        "optional": target["optional"], "graphics": target["graphics"],
        "graphics_feature": target["graphics_feature"], "rustc": compiler.strip().splitlines(),
        **settings, "programs": system, "hard_links": {str(LINK): str(LINKED)},
        "stripped_bytes": size, "size_limit": SPEC["size_limit"],
    }
    (folder / "release.json").write_text(json.dumps(record, indent=1) + "\n", "utf-8", newline="\n")
    files = sorted(path for path in folder.rglob("*") if path.is_file())
    sums = "".join(f"{digest(path)}  {path.relative_to(folder).as_posix()}\n" for path in files)
    (folder / SUMS).write_text(sums, "utf-8", newline="\n")
    archive = pack(folder, int(stamp), output)
    (output / f"{archive.name}.sha256").write_text(f"{digest(archive)}  {archive.name}\n", "utf-8", newline="\n")
    print(json.dumps({"archive": archive.name, "bytes": archive.stat().st_size, "sha256": digest(archive),
                      "stripped": {path.name: path.stat().st_size for path in shipped}, "stripped_bytes": size,
                      "static": static.stat().st_size}), flush=True)
    return archive


def pack(folder, stamp, output):
    """Write an archive that depends only on the content and the time of the commit."""
    files = sorted(path for path in folder.rglob("*") if path.is_file())
    archive = output / f"{folder.name}.tar.gz"
    with archive.open("xb") as raw, gzip.GzipFile("", "wb", 9, raw, 0) as packed:
        with tarfile.open(fileobj=packed, mode="w", format=tarfile.PAX_FORMAT) as package:
            for path in files:
                if path == folder / LINK:
                    continue
                item = tarfile.TarInfo(path.relative_to(folder.parent).as_posix())
                item.size, item.mtime = path.stat().st_size, stamp
                item.mode = 0o755 if path.name in (LINKED.name, DYNAMIC) else 0o644
                with path.open("rb") as content:
                    package.addfile(item, content)
            # A link has to follow the file it names.
            item = tarfile.TarInfo(str(folder.name / LINK))
            item.type, item.linkname, item.mtime, item.mode = tarfile.LNKTYPE, str(folder.name / LINKED), stamp, 0o755
            package.addfile(item)
    return archive


def place_members(members, work):
    """Write (name, kind, executable, open) members below work, or nothing when one of them is refused.

    The only link that passes is the second name of the program. Its last value is the name that it links to."""
    planned, links = {}, {}
    for name, kind, executable, content in members:
        path = PurePosixPath(name)
        if path.is_absolute() or not path.parts or ".." in path.parts or re.search(r"[\\:\0]", name):
            raise ValueError(("name", name))
        if kind == "link" and path == path.parts[0] / LINK and PurePosixPath(content) == path.parts[0] / LINKED \
                and PurePosixPath(content) in planned:
            kind = "program link"
        if kind not in ("file", "folder", "program link"):
            raise ValueError(("kind", name))
        if kind != "folder":
            if path in planned or path in links:
                raise ValueError(("twice", name))
            (planned if kind == "file" else links)[path] = executable, content
    for path, (executable, content) in planned.items():
        target = work / path
        target.parent.mkdir(parents=True, exist_ok=True)
        with content() as source, target.open("xb") as output:
            shutil.copyfileobj(source, output)
        target.chmod(0o755 if executable else 0o644)
    for path, (_, content) in links.items():
        (work / path).hardlink_to(work / content)


def extract(archive, work):
    with tarfile.open(archive) as package:
        place_members([(item.name, "file" if item.isfile() else "folder" if item.isdir() else "link" if item.islnk() else "other",
                        item.mode & 0o100, item.linkname if item.islnk() else partial(package.extractfile, item))
                       for item in package], work)
    folder, = work.iterdir()
    listed = dict(reversed(line.split("  ", 1)) for line in (folder / SUMS).read_text("utf-8").splitlines())
    found = {path.relative_to(folder).as_posix(): digest(path) for path in folder.rglob("*")
             if path.is_file() and path.name != SUMS}
    if listed != found:
        raise ValueError(sorted({*listed.items()} ^ {*found.items()}))
    return folder


def visual_studio(work):
    """The environment of the x64 C tools."""
    locator = Path(os.environ["ProgramFiles(x86)"], "Microsoft Visual Studio/Installer/vswhere.exe")
    root = read(locator, "-latest", "-products", "*", "-property", "installationPath", "-utf8", "-requires",
                "Microsoft.VisualStudio.Component.VC.Tools.x86.x64").strip()
    script = work / "tools.bat"
    script.write_text(f'@call "{root}\\VC\\Auxiliary\\Build\\vcvars64.bat" >nul\n@set\n', "utf-8")
    listed = subprocess.check_output(["cmd", "/c", str(script)]).decode("mbcs")
    script.unlink()
    return dict(line.split("=", 1) for line in listed.splitlines() if "=" in line)


def compile_c(folder, source, headers, linked, work, env):
    """Compile one client against the static or the dynamic library of the archive."""
    program = work / f"{source.stem}-{linked}{SUFFIX}"
    shared = linked == "dynamic"
    if WINDOWS:
        compiler = shutil.which("cl", path=next(value for key, value in env.items() if key.upper() == "PATH"))
        libraries = [folder / "lib" / IMPORT] if shared else [
            folder / "lib" / STATIC, *(f"{name}.lib" for name in SYSTEM_LIBRARIES)]
        run(compiler, "/nologo", "/W4", "/WX", "/MD", "/utf-8", "/std:c11", *(["/DEOC_DYNAMIC"] if shared else []),
            *(f"/I{path}" for path in headers), source, f"/Fe:{program}", f"/Fo:{program}.obj", "/link", *libraries,
            cwd=work, env=env)
        if shared:
            shutil.copyfile(folder / "bin" / DYNAMIC, work / DYNAMIC)
        return program
    libraries = ["-L", folder / "lib", "-leoc_ffi", f"-Wl,-rpath,{folder / 'lib'}"] if shared else [
        folder / "lib" / STATIC, "-lm", "-ldl"]
    run("cc", "-std=c11", "-D_GNU_SOURCE", "-Wall", "-Wextra", "-Werror", "-pthread",
        *(["-DEOC_DYNAMIC"] if shared else []), *(f"-I{path}" for path in headers), source, "-o", program, *libraries,
        cwd=work, env=env)
    return program


def check_symbols(folder):
    """Every shipped program must match its separate debug information and hold none itself."""
    for path in [folder / LINKED, folder / ("bin" if WINDOWS else "lib") / DYNAMIC]:
        if WINDOWS:
            listed = read("llvm-readobj", "--coff-debug-directory", path)
            name, = re.findall(r"PDBFileName: (.+)", listed)
            if name != path.stem.replace("-", "_") + ".pdb" or not (folder / "symbols" / name).is_file():
                raise ValueError((path.name, name))
        elif MACOS:
            run("codesign", "--verify", path)
            separate = folder / "symbols" / f"{path.name}.dSYM"
            uuids = [re.findall(r"UUID: (\S+)", read("dwarfdump", "--uuid", item)) for item in (path, separate)]
            if not uuids[0] or uuids[0] != uuids[1]:
                raise ValueError((path.name, uuids))
        else:
            shown = [read("readelf", "-W", "-S", "-n", item) for item in (path, folder / f"symbols/{path.name}.debug")]
            builds = [re.findall(r"Build ID: (\w+)", text) for text in shown]
            # Rust keeps .debug_gdb_scripts, which holds no addresses.
            if re.search(r"\.debug_(info|line)\b", shown[0]) or ".debug_line" not in shown[1] or not builds[0] or builds[0] != builds[1]:
                raise ValueError((path.name, builds))


def reopen(folder, path, texts):
    eoc = folder / LINKED
    read(eoc, "validate", path, "--no-system-fonts")
    listed = read(eoc, "inspect", path, "--text")
    if not all(text in listed for text in texts):
        raise ValueError((path.name, texts))


def run_clients(folder, clients):
    """Compile and run the C examples and the frozen clients against both libraries in the folder."""
    env = visual_studio(clients) if WINDOWS else dict(os.environ)
    font = ROOT / "tests/fixtures/fonts/Latn/font.ttf"
    for linked in ("static", "dynamic"):
        headers = [folder / "include", folder / "examples/c"]
        printed = {}
        for example, (sample, saved) in EXAMPLES.items():
            program = compile_c(folder, folder / f"examples/c/{example}.c", headers, linked, clients, env)
            output = clients / f"{linked}-{saved}"
            more = [clients / f"{linked}.pam", font] if example == "presentation" else []
            printed[example] = read(program, folder / "examples/files" / sample, output, *more)
            reopen(folder, output, TEXTS[example])
        program = compile_c(folder, folder / "examples/c/worker.c", headers, linked, clients, env)
        printed["worker"] = read(program, folder / LINK, clients / f"{linked}-kept")
        tests = ROOT / "crates/eoc-ffi/tests/c"
        for frozen in SPEC["versions"]["c_abi_frozen"]:
            header = tests / f"v{frozen.replace('.', '_')}"
            printed[frozen] = read(compile_c(folder, tests / "old_client.c", [header], linked, clients, env))
        if printed != {"document": "changed 1\n", "workbook": "C2 =A2*B2 50\n", "presentation": "shapes 2 hit 1\n",
                       "worker": "revision 1 objects 2\n", **dict.fromkeys(SPEC["versions"]["c_abi_frozen"], "done\n")}:
            raise ValueError((linked, printed))


def check_clients():
    """Run the clients against a debug build that is laid out like the archive."""
    messages = read("cargo", "build", "--profile", "clients", "--frozen", "-p", "eoc-ffi", "-p", "eoc-cli",
                    "--lib", "--bins", "--message-format=json-render-diagnostics", cwd=ROOT)
    records = [record for record in map(json.loads, messages.splitlines()) if record["reason"] == "compiler-artifact"]
    built = {Path(name).name: Path(name) for record in records if record["target"]["name"] in (PROGRAM, "eoc_ffi")
             for name in record["filenames"]}
    (ROOT / ".tools").mkdir(exist_ok=True)
    with TemporaryDirectory(prefix=".clients-", dir=ROOT / ".tools") as name:
        folder, clients = Path(name).resolve() / "archive", Path(name).resolve() / "clients"
        for path in (folder / "bin", folder / "lib", clients):
            path.mkdir(parents=True)
        for file in (LINKED.name, *([DYNAMIC] if WINDOWS else [])):
            shutil.copy(built[file], folder / "bin" / file)
        (folder / LINK).hardlink_to(folder / LINKED)
        for file in (STATIC, IMPORT if WINDOWS else DYNAMIC):
            shutil.copy(built[file], folder / "lib" / file)
        copy_examples(folder)
        run_clients(folder, clients)
    print("clients passed", flush=True)


def verify(archive):
    """Use the archive as a developer would: compile and run its examples, then read back what they saved."""
    with TemporaryDirectory(prefix=".verify-", dir=archive.parent) as name:
        work = Path(name).resolve()
        (work / "archive").mkdir()
        folder = extract(archive, work / "archive")
        record = json.loads((folder / "release.json").read_text("utf-8"))
        target, _ = host()
        if record["target"] != target["triple"]:
            raise ValueError(record["target"])
        check_symbols(folder)
        if not (folder / LINK).samefile(folder / LINKED):
            raise ValueError(LINK.name)
        for path in [folder / LINKED, folder / ("bin" if WINDOWS else "lib") / DYNAMIC]:
            if check_imports(path) != record["programs"][path.name]["imports"]:
                raise ValueError(path.name)
            check_baseline(target, path)
        files, clients = folder / "examples/files", work / "clients"
        clients.mkdir()
        if read(folder / LINKED, "--version") != f"eoc {record['version']}\n":
            raise ValueError("version")
        run_clients(folder, clients)
        rust = {key: value for key, value in os.environ.items() if not FOREIGN.match(key)}
        messages = read("cargo", "build", "--frozen", "-p", "eoc", "--examples", "--message-format=json-render-diagnostics",
                        cwd=folder / "rust", env=rust)
        programs = {record["target"]["name"]: record["executable"] for record in map(json.loads, messages.splitlines())
                    if record["reason"] == "compiler-artifact" and "example" in record["target"]["kind"]}
        for example, (sample, saved) in EXAMPLES.items():
            output = clients / f"rust-{example}-files"
            # Cargo may keep its files on a drive that must not run programs.
            program = clients / f"rust-{example}{SUFFIX}"
            shutil.copy(programs[example], program)
            print(read(program, files / sample, output, ROOT / "tests/fixtures/fonts"), end="", flush=True)
            reopen(folder, output / saved, TEXTS[example])
        print(json.dumps({"verified": archive.name, "target": target["triple"]}), flush=True)


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser()
    commands = parser.add_subparsers(dest="command", required=True)
    make = commands.add_parser("build")
    make.add_argument("output", type=Path)
    make.add_argument("--commit")
    check = commands.add_parser("verify")
    check.add_argument("archive", type=Path)
    commands.add_parser("clients")
    options = parser.parse_args()
    if options.command == "clients":
        return check_clients()
    if options.command == "verify":
        return verify(options.archive.resolve(strict=True))
    commit, stamp = revision(options.commit)
    target, compiler = host()
    output = options.output.resolve()
    output.mkdir(parents=True)
    with TemporaryDirectory(prefix=".package-", dir=output) as work:
        archive = assemble(target, compiler, commit, stamp, output, Path(work).resolve())
    verify(archive)


if __name__ == "__main__":
    main()
