import json
import os
import re
import subprocess
import sys
from pathlib import Path


BINARIES = {"eoc-cli": "eoc", "eoc-worker": "eoc-worker"}
HOST = {
    "gpui", "ely-gpui-component", "ely-ui", "ely-platform",
    "ely-office", "ely-lok", "ely-doc", "ely-table", "ely-show", "ely-agent",
    "ely-mail", "ely-mark", "ely-pdf", "ely-tree", "ely-files", "ely-ipc",
    "ely-login", "ely-mail-engine", "ely-mail-fake", "ely-pdf-engine",
    "ely-pdf-worker", "ely-start", "elyoffice",
}
EXTERNAL = re.compile(
    r"(?:^|-)(?:"
    r"libre-?office(?:-?kit(?:gtk)?)?|(?:lib)?(?:soffice(?:app)?|mergedlo|unoconv|unoserver)|"
    r"(?:lib)?(?:lok|uno)-?(?:sys|rs|ffi|bindings?|bridge|service|server|client|runtime|sdk|wrapper)|"
    r"(?:lib)?uno-(?:cppu[a-z0-9]*|sal|(?:sal|purpenv)helper[a-z0-9]*)|"
    r"(?:microsoft|ms)-?office|(?:(?:microsoft|ms)-?)?(?:office|word|excel|powerpoint)"
    r"-?(?:com|automation|interop)|(?:cloud|online)-?convert(?:er)?|online-conversion|convertapi|zamzar"
    r")(?:-|$)"
)
TOOLS = {
    "linux": ("readelf", "-W", "-d"),
    "darwin": ("otool", "-L"),
    "win32": ("llvm-readobj", "--coff-imports"),
}


def forbidden(name):
    leaf = name.replace("\\", "/").rsplit("/", 1)[-1].casefold()
    if leaf in {
        "mso.dll", "wwlib.dll", "winword.exe", "powerpnt.exe", "excel.exe",
        "cppu3.dll", "cppuhelper3msc.dll", "sal3.dll", "salhelper3msc.dll",
    }:
        return True
    stem = re.sub(r"(?:\.so(?:\.\d+)*|(?:\.\d+)*\.dylib|\.dll|\.exe)$", "", leaf)
    names = {stem}
    if stem != leaf:
        names.add(stem.removeprefix("lib"))
    for value in names:
        key = re.sub(r"[-_. ]+", "-", value)
        if key in HOST or key.startswith("gpui-") or key in {"lok", "uno", "liblok", "libuno"}:
            return True
        if EXTERNAL.search(key):
            return True
    return False


def elf_imports(lines):
    header = re.fullmatch(r"Dynamic section at offset 0x[0-9a-f]+ contains (\d+) entr(?:y|ies):", lines[0])
    if not header or int(header[1]) != len(lines) - 2:
        raise ValueError(lines[:2])
    if lines[1].split() != ["Tag", "Type", "Name/Value"]:
        raise ValueError(lines[:2])
    for line in lines[2:]:
        row = re.fullmatch(r"\s*(0x[0-9a-f]+)\s+\(([^)]+)\)\s+(.+)", line)
        if not row or (int(row[1], 16) == 1) != (row[2] == "NEEDED"):
            raise ValueError(line)
        if row[2] == "NEEDED":
            library = re.fullmatch(r"Shared library: \[([^\]]+)\]", row[3])
            if not library:
                raise ValueError(line)
            yield library[1]


def macho_imports(lines):
    if not lines[0].endswith(":"):
        raise ValueError(lines[0])
    for line in lines[1:]:
        library = re.fullmatch(
            r"\s+(.+) \(compatibility version [\d.]+, current version [\d.]+(?:, [\w -]+)*\)", line
        )
        if not library:
            raise ValueError(line)
        yield library[1]


def coff_imports(lines):
    header = (r"File: .+", r"Format: COFF-\S+", r"Arch: \S+", r"AddressSize: \d+bit")
    if len(lines) < 4 or any(not re.fullmatch(fmt, line) for fmt, line in zip(header, lines)):
        raise ValueError(lines[:4])
    block = re.compile(
        r"(?:Delay)?Import \{\n  Name: ([^\n]+)\n"
        r"(?:  (?:ImportLookupTableRVA|ImportAddressTableRVA|Symbol|Attributes|ModuleHandle|"
        r"ImportAddressTable|ImportNameTable|BoundDelayImportTable|UnloadDelayImportTable): [^\n]+\n"
        r"|  Import \{\n    Symbol: [^\n]+\n    Address: [^\n]+\n  \}\n)*"
        r"\}\n"
    )
    body = "\n".join(lines[4:]) + "\n"
    index = 0
    while index < len(body):
        match = block.match(body, index)
        if not match:
            raise ValueError(body[index:index + 160])
        yield match[1]
        index = match.end()


def parse_imports(platform, output):
    lines = output.strip().splitlines()
    if not lines:
        raise ValueError((platform, output))
    parse = {"linux": elf_imports, "darwin": macho_imports, "win32": coff_imports}[platform]
    names = list(parse(lines))
    if not names or any(not name or name != name.strip() or name.endswith(("/", "\\")) for name in names):
        raise ValueError((platform, names))
    return names


def check_imports(executable):
    if not executable.is_absolute() or not executable.is_file():
        raise ValueError(executable)
    command = [*TOOLS[sys.platform], str(executable)]
    print("+", *command, flush=True)
    output = subprocess.check_output(command, encoding="utf-8", env={**os.environ, "LC_ALL": "C"})
    names = parse_imports(sys.platform, output)
    print(json.dumps({"executable": str(executable), "imports": names}), flush=True)
    violations = [name for name in names if forbidden(name)]
    if violations:
        raise ValueError((executable, violations))
    return names


def release_programs(output, wanted=tuple(BINARIES.values())):
    programs = {}
    for line in output.splitlines():
        record = json.loads(line)
        if record["reason"] != "compiler-artifact":
            continue
        target = record["target"]
        name = target["name"]
        product = "bin" in target["kind"] and name in wanted
        test_host = "example" in target["kind"] and name == "eoc-test-host"
        if not (product or test_host):
            continue
        profile = record.get("profile", {})
        if profile.get("test") is not False or profile.get("debug_assertions") is not False:
            raise ValueError((name, profile))
        path = record["executable"]
        if not path or not Path(path).is_absolute() or name in programs:
            raise ValueError((name, path))
        programs[name] = Path(path)
    missing = set(wanted) - programs.keys()
    if missing:
        raise ValueError((sorted(missing), programs))
    return programs


if __name__ == "__main__":
    _, path = sys.argv
    check_imports(Path(path))
