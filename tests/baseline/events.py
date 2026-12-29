import re
from collections import defaultdict

from . import LOK
from .source import UNO, git_lines


def locate(read, path, snippet):
    hits = [str(i) for i, text in enumerate(git_lines(read(path)), 1) if snippet in text]
    if len(hits) != 1:
        raise ValueError((path, snippet, hits))
    return path + ":" + hits[0]


def allowed(read, files):
    constants = {}
    for path, lines in files.items():
        if not path.startswith(LOK):
            continue
        module = path[len(LOK):].split("/")[0].removesuffix(".rs")
        for line, text in lines.items():
            match = re.fullmatch(r'pub const (\w+): &str = "(\.uno:[^"]+)";', text)
            if match:
                key = (module, match[1])
                if key in constants:
                    raise ValueError(key)
                constants[key] = (match[2], f"{path}:{line}")
    result = [["list", "uno", "fixed", "defined_at", "listed_at", "checked_at"]]
    path = LOK + "commands.rs"
    lines = git_lines(read(path))
    for group in ("VALUES", "QUERIES"):
        start = lines.index(f"pub const {group}: &[&str] = &[") + 1
        gate = locate(read, LOK + "worker/input.rs", f"commands::{group}.contains")
        for line in range(start, lines.index("];", start)):
            ref = f"{path}:{line + 1}"
            value = lines[line].strip().removesuffix(",")
            if value.startswith('"'):
                name, source = value.strip('"'), ref
            else:
                parts = value.split("::")
                name, source = constants[(parts[1] if len(parts) > 1 else "commands", parts[-1])]
            base, _, fixed = name.partition("?")
            if not re.fullmatch(UNO, base):
                raise ValueError((ref, name))
            result.append([group, base, fixed, source, ref, gate])
    return result


def dynamic(read, commands, lists):
    result = [["route", "uno", "parameters", "from", "formed_at", "used_at"]]
    worker = LOK + "worker/input.rs"
    values = locate(read, worker, "with_doc(id, |doc| doc.command_values(&command))")
    queries = {row[1] for row in lists[1:] if row[0] == "QUERIES"}
    sites = [
        ("sheet", ".uno:SheetReferences", "sheet", ".uno:SheetReferences"),
        ("sheet", "{NAMES}", "name", ".uno:DefinedNames"),
        ("sheet", "{CELL}", "address", ".uno:CellAt"),
        ("sheet/data", "{PIVOT_AT}", "cell", ".uno:ElyPivotAt"),
        ("sheet/data", "{NUMBER}", "code", ".uno:NumberFormatCode"),
        ("sheet/data", "{base}", "col|row", ".uno:AutoFilterValues"),
        ("sheet/data", "{base}", "col|row", ".uno:DataSelectValues"),
        ("sheet/formula", "{FUNCTION}", "name", ".uno:ElyFunction"),
        ("sheet/formula", "{EVALUATE}", "address|formula|advance", ".uno:ElyEvaluate"),
        ("sheet/range", "{RANGE}", "address", ".uno:RangeAt"),
        ("sheet/range", "{RANGE}", "address|rows|columns", ".uno:RangeAt"),
        ("sheet/structure", "{CHECK}", "verb|address|value", ".uno:StructureAt"),
        ("menu", "{STATES}", "commands", ".uno:CommandStates"),
    ]
    mismatch = queries ^ {row[-1] for row in sites}
    if mismatch:
        raise ValueError(sorted(mismatch))
    for module, prefix, keys, name in sites:
        path = LOK + module + ".rs"
        hits = []
        for line, text in enumerate(git_lines(read(path)), 1):
            if '"' + prefix + "?" in text and "{" in text:
                args = re.findall(r"[?&](\w+)=", text)
                if args == keys.split("|"):
                    hits.append(f"{path}:{line}")
        if len(hits) != 1:
            raise ValueError((path, prefix, keys, hits))
        source = "QUERIES"
        if prefix == "{base}":
            app, var = ("data", "FILTER") if name == ".uno:AutoFilterValues" else ("rules/aids", "LIST")
            source = locate(read, f"apps/ely-table/src/{app}.rs", "sheet::cell_query(sheet::" + var)
        result.append(["VALUES", name, keys, source, hits[0], values])
    history = LOK + "worker/history.rs"
    result.append(["internal", ".uno:CommandStates", "commands", "STATES",
                   locate(read, history, '"{}?commands={}'), locate(read, history, "crate::menu::STATES,")])
    slide = locate(read, LOK + "worker/slides.rs", ".uno:ElySlideHash?part={part}")
    result.append(["internal", ".uno:ElySlideHash", "part", "part", slide, slide])
    for row in commands[1:]:
        if row[5] == "History":
            result.append(["internal", row[1] + "Count", "", row[0],
                           "|".join(locate(read, p, 'format!("{}Count", command.uno)') for p in (history, worker)),
                           locate(read, worker, "let count = doc.command_values(command)")])
    menu = LOK + "menu.rs"
    for name, field in ((".uno:SpellCheckApplySuggestion", "ApplyRule:string"), (".uno:SpellCheckIgnoreAll", "")):
        result.append(["MENU", name, field, "command", locate(read, menu, 'item["command"].as_str()'),
                       locate(read, menu, name)])
    return result


def callbacks(read):
    kinds = LOK + "events/kinds.rs"
    events = LOK + "events.rs"
    parse = LOK + "events/parse.rs"
    lines = git_lines(read(kinds))
    definitions = {}
    for n, text in enumerate(lines, 1):
        item = re.fullmatch(r"pub\(super\) const (\w+): i32 = (\d+);", text)
        if item:
            definitions[item[1]] = (item[2], f"{kinds}:{n}")
    start = lines.index(f"pub(super) const KINDS: [i32; {len(definitions)}] = [") + 1
    selected = [line.strip().removesuffix(",") for line in lines[start:lines.index("];", start)]]
    if len(set(selected)) != len(selected) or set(selected) != definitions.keys():
        raise ValueError(selected)
    filter_at = locate(read, events, "!KINDS.contains(&kind)")
    routes = defaultdict(list)
    for n, text in enumerate(git_lines(read(events)), 1):
        pattern = re.match(r"^        ([A-Z_0-9]+(?: \| [A-Z_0-9]+)*)(?: if .+)? => ", text)
        if pattern:
            for name in pattern[1].split(" | "):
                if name in definitions:
                    routes[name].append(f"{events}:{n}")
    result = [["number", "kind", "defined_at", "listed_at", "filter_at", "handled_at"]]
    for line, name in enumerate(selected, start + 1):
        number, definition = definitions[name]
        if name.startswith("A11Y_"):
            routes[name].append(locate(read, events, "_ => a11y_update("))
            branch = {"67": "67 | 68 =>", "68": "67 | 68 =>", "69": "69 =>"}.get(number, "kind == 62")
            routes[name].append(locate(read, parse, branch))
        if not routes[name]:
            raise ValueError(name)
        result.append([number, name, definition, f"{kinds}:{line}", filter_at, "|".join(routes[name])])
    return result


def checks(read, commands):
    worker = LOK + "worker/input.rs"
    history = LOK + "worker/history.rs"
    lookup = locate(read, worker, "commands::find(&name)")
    args = locate(read, worker, "command.args_json(&values)")
    post = locate(read, worker, "doc.post_uno_notify(command.uno, args)")
    gate = {
        "Offered": locate(read, worker, "?.allows(command.uno)"),
        "History": locate(read, worker, "return super::history::history(") + "|" +
                   locate(read, history, "?.allows(command.uno)"),
    }
    rows = [["check", "lookup_at", "args_at", "enabled_at", "post_at", "confirmed_at"]]
    for n, line in enumerate(git_lines(read(worker)), 1):
        arm = re.match(r"^        (Check::\w+(?: \| Check::\w+)*) => ", line)
        if not arm:
            continue
        for check in re.findall(r"Check::(\w+)", arm[1]):
            sites = [post]
            confirmed = [f"{worker}:{n}"]
            if check == "History":
                sites.extend(f"{history}:{i}" for i, text in enumerate(git_lines(read(history)), 1)
                             if "doc.post_uno(command.uno, args)" in text)
                confirmed.extend(locate(read, history, text) for text in ("?.allows(other)", "match history_count("))
            rows.append([check, lookup, args, gate.get(check, ""), "|".join(sites), "|".join(confirmed)])
    if sorted(row[0] for row in rows[1:]) != sorted({row[5] for row in commands[1:]}):
        raise ValueError(rows)
    return rows


def extract(read, files, commands):
    lists = allowed(read, files)
    return {"lists.csv": lists, "dynamic.csv": dynamic(read, commands, lists), "callbacks.csv": callbacks(read)}
