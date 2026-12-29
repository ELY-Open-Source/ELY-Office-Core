import os
import re
import subprocess
from collections import defaultdict
from functools import lru_cache
from pathlib import PurePosixPath

from . import HERE, LOK


RUST = ("apps", "crates/ely-lok", "crates/ely-office")
REQUIREMENT = r"(LOK|DOC|TABLE|SHOW)-(\d\d(?:/\d\d)*)"
UNO = r"\.uno:[A-Za-z0-9_]+"


def git(host, *args):
    result = subprocess.run(
        ["git", "--no-optional-locks", "--no-replace-objects", "-C", str(host), *args],
        env={**os.environ, "GIT_NO_LAZY_FETCH": "1"},
        check=True, stdout=subprocess.PIPE,
    )
    return result.stdout.decode("utf-8")


def git_lines(text):
    return text.removesuffix("\n").split("\n") if text else []


def reader(host, revision):
    if not re.fullmatch("[0-9a-f]{40}", revision):
        raise ValueError(revision)

    @lru_cache(maxsize=None)
    def read(path):
        if not (path in {"PRD.md", "tasks/TASKS.md", "tests/office/make-excel.ps1"} or
                (path.startswith("docs/") and path.endswith(".md")) or
                (path.startswith(("tests/scripts/", "tests/perf/")) and path.endswith(".py")) or
                (path.startswith(tuple(p + "/" for p in RUST)) and path.endswith(".rs"))):
            raise ValueError(path)
        if ".." in PurePosixPath(path).parts or "\\" in path or ":" in path:
            raise ValueError(path)
        return git(host, "cat-file", "blob", revision + ":" + path)
    return read


def requirements(read):
    core = defaultdict(list)
    prd = (HERE.parents[1] / "PRD.md").read_bytes().decode("utf-8")
    for line, text in enumerate(git_lines(prd), 1):
        for app, parts in re.findall(REQUIREMENT, text):
            for number in parts.split("/"):
                core[app + "-" + number].append("PRD.md:" + str(line))
    items = {}
    for path in ("PRD.md", "docs/test-map.md"):
        found = {}
        for line, text in enumerate(git_lines(read(path)), 1):
            if not re.match(r"^\| " + REQUIREMENT + r" \|", text):
                continue
            columns = [c.strip() for c in text.split("|")]
            key = columns[1]
            if key in found:
                raise ValueError((path, line, key))
            found[key] = (f"{path}:{line}", columns)
        if path == "PRD.md":
            items = {key: row[0] for key, row in found.items()}
        elif items.keys() != found.keys() or items.keys() != core.keys():
            raise ValueError((items.keys() ^ found.keys(), items.keys() ^ core.keys()))
    rows = [["id", "host", "core", "map", "tasks", "flagged", "tests"]]
    for key, where in items.items():
        mapped, columns = found[key]
        work, tests = columns[3:5]
        tasks = dict.fromkeys(re.findall(r"(?:C|R)\d+\.\d+", work))
        names = re.findall(r"`([^`]+)`", tests)
        if (not tasks and work != "无") or (not names and tests != "—"):
            raise ValueError((mapped, key, work, tests))
        rows.append([key, where, "|".join(core[key]), mapped, "|".join(tasks),
                     str("!" in work).lower(), "|".join(names)])
    return rows


def rust_index(host, revision):
    paths = [":(glob)" + p + "/**/*.rs" for p in RUST]
    terms = UNO + r"|^#\[cfg\(test\)\]|^#\[path = |^(pub(\([^)]+\))? )?mod [a-zA-Z0-9_]+(;| \{)|^}"
    raw = git(host, "grep", "--no-color", "--no-textconv", "-n", "-I", "-E", "-e", terms,
              revision, "--", *paths)
    files = defaultdict(dict)
    for entry in git_lines(raw):
        commit, path, number, text = entry.split(":", 3)
        if commit != revision:
            raise ValueError(commit)
        files[path][int(number)] = text
    return files


def test_modules(files):
    separate = {}
    inline = defaultdict(list)
    for path, lines in files.items():
        for line, text in lines.items():
            if text != "#[cfg(test)]":
                continue
            ref = f"{path}:{line}"
            at = line + 1
            override = re.fullmatch(r'#\[path = "([^"]+)"\]', lines.get(at, ""))
            if override:
                at += 1
            module = re.fullmatch(r"(?:pub(?:\([^)]+\))? )?mod (\w+)(;| \{)", lines.get(at, ""))
            if not module:
                continue
            name, suffix = module.groups()
            if suffix == " {":
                end = next(i for i in lines if i > at and lines[i].startswith("}"))
                inline[path].append((at, end, ref))
            else:
                source = PurePosixPath(path)
                root = source.parent if source.stem in {"mod", "lib", "main"} else source.with_suffix("")
                target = (source.parent / override[1]).with_suffix("") if override else root / name
                separate[str(target)] = ref
    return separate, inline


def code_routes(path, text, name):
    if path.endswith("/menu.rs") and name != ".uno:CommandStates":
        yield "MENU"
    if path.startswith(LOK):
        if "doc.command_values(" in text or name in {".uno:ElyModified", ".uno:ElyEditSteps"}:
            yield "worker_read"
        if "doc.post_uno(" in text:
            yield "worker_post"
            if name in {".uno:Copy", ".uno:Cut", ".uno:Paste"}:
                yield "clipboard"
        if path == LOK + "worker/history.rs":
            yield "history"
        if path == LOK + "events/parse.rs":
            yield "RESULT"
        if path == LOK + "view/states.rs":
            yield "STATE"
    elif ("state(" in text or "state:" in text or "index(" in text or path.endswith((
            "/props/sheet.rs", "/props/levels.rs", "/props/page.rs", "/props/paragraph.rs",
            "/props/bar.rs", "/props/groups.rs", "/numbering.rs", "/undo.rs", "/ely-show/src/bar.rs"))):
        yield "STATE"


def names(files, commands, lists):
    separate, inline = test_modules(files)
    occurrences = defaultdict(lambda: defaultdict(list))
    for path, lines in files.items():
        source = PurePosixPath(path)
        gate = next((separate[str(p)] for p in (source.with_suffix(""), *source.parents)
                     if str(p) in separate), None)
        for line, text in lines.items():
            for name in re.findall(UNO, text):
                ref = f"{path}:{line}"
                inside = gate or next((g for start, end, g in inline[path] if start < line < end), None)
                if text.lstrip().startswith("//"):
                    occurrences[name]["comments"].append(ref)
                elif inside:
                    occurrences[name]["tests"].append(ref)
                    occurrences[name]["gates"].append(inside)
                else:
                    occurrences[name]["code"].append(ref)
                    occurrences[name]["routes"].extend(code_routes(path, text, name))
    for op, name, *_ in commands[1:]:
        if name not in occurrences:
            raise ValueError((op, name))
        occurrences[name]["operations"].append(op)
    for group, name, *_ in lists[1:]:
        if name not in occurrences:
            raise ValueError((group, name))
        occurrences[name]["routes"].append(group)
    fields = ["operations", "code", "tests", "gates", "comments", "routes"]
    result = [["uno", *fields]]
    for name, found in sorted(occurrences.items()):
        if found["operations"]:
            found["routes"].append("POST_UNO")
        if not found["code"]:
            found["routes"].append("test_only" if found["tests"] else "comment_only")
        if not found["routes"]:
            raise ValueError((name, found["code"]))
        found["routes"] = sorted(set(found["routes"]))
        result.append([name, *("|".join(found[key]) for key in fields)])
    return result
