import ast
import json
import re


ROOT = "crates/ely-lok/src/commands"
HEADER = [
    "id", "uno", "group", "args", "value_count", "check", "edits",
    "on_shown_page", "numbers_effects", "source",
]
STRING = r'"(?:[^"\\\n]|\\.)*"'


def source(read, path):
    return re.sub(STRING + r"|//[^\n]*", lambda m: "" if m[0].startswith("//") else m[0], read(path))


def one(text, pattern):
    matches = list(re.finditer(pattern, text, re.DOTALL))
    if len(matches) != 1:
        raise ValueError((pattern, len(matches)))
    return matches[0]


def expression(text):
    replacements = {
        "::": ".", "&": "", "true": "True", "false": "False", "i32::MAX as i64": str(2**31 - 1),
    }
    tokens = STRING + r"|i32::MAX as i64|::|&(?=\[|[A-Z])|\b(?:true|false)\b|#"

    def translate(match):
        if match[0] == "#":
            raise ValueError(match[0])
        return replacements.get(match[0], match[0])

    return ast.parse(re.sub(tokens, translate, text.strip()), mode="eval").body


def variant(node, owner):
    if isinstance(node, ast.Attribute) and isinstance(node.value, ast.Name) and node.value.id == owner:
        return node.attr
    raise ValueError((owner, node.lineno))


def literals(text):
    values = ast.literal_eval(text)
    if not isinstance(values, list) or not all(isinstance(value, str) for value in values):
        raise ValueError(type(values))
    if len(set(values)) != len(values):
        raise ValueError(values)
    return set(values)


def argument_rules(main, edges):
    low, high = one(main, r"\(([\d_]+)\.\.=([\d_]+)\)\.contains\(&hundredths\)").groups()
    step = one(main, r"hundredths\.is_multiple_of\((\d+)\)")[1]
    points = {
        "type": "float", "unit": "pt", "min": int(low) / 100, "max": int(high) / 100,
        "step": int(step) / 100, "whole_digits": int(one(main, r"whole\.len\(\) > (\d+)")[1]),
        "fraction_digits": int(one(main, r"fraction\.len\(\) > (\d+)")[1]),
    }
    styles = one(edges, r"\bEDGE_STYLES:[^=]+=\s*&(\[[\d, _\n]+\])")[1]
    limits = {
        "tokens": list(one(edges, r'matches!\(value,\s*"(\w+)"\s*\|\s*"(\w+)"\)').groups()),
        "format": "style:width:color", "styles": ast.literal_eval(styles),
        "width": [int(one(edges, r"\((\d+)\.\.=EDGE_WIDTH_MAX\)")[1]),
                  int(one(edges, r"\bEDGE_WIDTH_MAX:[^=]+=\s*([\d_]+);")[1])],
        "unit": "1/100mm",
        "color": [int(v, 0) for v in one(
            edges, r"\((\d+)\.\.=(0x[\dA-F_]+)\)\.contains\(&color\)"
        ).groups()],
    }
    widths = one(main, r'if solid\s*\{\s*"(\d+)"\s*\}\s*else\s*\{\s*"(\d+)"\s*\}').groups()
    parts = one(main, r"let parts = (\[[^\]]+\]);")[1]
    lines = {solid: ast.literal_eval(parts.replace("width", json.dumps(width)))
             for solid, width in zip((True, False), widths)}
    return {
        "Points": points, "Line": lines, "Side": {"type": "string", **limits},
        "Edge": {
            "type": "[]any", **limits,
            "flags": one(main, r'json\.insert\("([^"]+)"\.into\(\), flags\)')[1],
            "flags_type": one(main, r'let flags = [^\n]+"type": "(\w+)"')[1],
            "bit_except": one(main, r'if \*value != "(\w+)"\s*\{\s*valid \|= bit;')[1],
        },
        "numbered": literals(one(main, r"\bNUMBERED:[^=]+=\s*&(\[[^\]]+\])")[1]),
        "except": one(main, r'NUMBERED\.contains\(\w+\)\s*&&\s*\*\w+\s*!=\s*"([^"]+)"')[1],
    }


def argument(node, rules, constants, helpers):
    if isinstance(node, ast.Name) and node.id in constants:
        node = constants[node.id]
    if not isinstance(node, ast.Call) or node.keywords:
        raise ValueError(node.lineno)
    name, *values = map(ast.literal_eval, node.args)
    if not isinstance(name, str) or not name:
        raise ValueError(name)
    if isinstance(node.func, ast.Name):
        if values or node.func.id not in helpers:
            raise ValueError(node.func.id)
        kind, values = "Int", helpers[node.func.id]
    else:
        kind = variant(node.func, "Arg")
    arg = {"kind": kind, "name": name}
    if kind == "Int":
        wire, low, high = values
        if not isinstance(wire, str) or type(low) is not int or type(high) is not int or low > high:
            raise ValueError((name, low, high))
        arg.update(type=wire, min=low, max=high)
        if name in rules["numbered"]:
            arg["addressed_except"] = rules["except"]
    elif kind == "Fixed":
        wire, value = values
        if not isinstance(wire, str) or not isinstance(value, str):
            raise ValueError((wire, value))
        arg.update(type=wire, value=value)
    elif kind == "Line":
        solid, = values
        if type(solid) is not bool:
            raise ValueError(solid)
        arg.update(type="[]any", item_type="long", solid=solid, value=rules["Line"][solid])
    elif kind == "Edge":
        bit, = values
        if type(bit) is not int:
            raise ValueError(bit)
        arg.update(rules[kind], bit=bit)
    elif values:
        raise ValueError((kind, values))
    elif kind in ("Text", "Read", "Font", "Loose"):
        arg.update(type="string", blank=kind == "Loose")
        if kind == "Read":
            arg["addressed"] = True
    elif kind in ("Points", "Side"):
        arg.update(rules[kind])
    elif kind == "Bool":
        arg.update(type="boolean", values=["true", "false"])
    else:
        raise ValueError(kind)
    return arg


def definitions(text):
    constants = {}
    for item in re.finditer(r"\bconst (\w+): (?:Arg|\[Arg; (\d+)\])\s*=\s*([^;]+);", text):
        name, count, body = item.groups()
        node = expression(body)
        if name in constants or count and (not isinstance(node, ast.List) or len(node.elts) != int(count)):
            raise ValueError((name, count))
        constants[name] = node
    helpers = {}
    for item in re.finditer(r"\bconst fn (\w+)\((\w+):[^)]+\)\s*-> Arg\s*\{([^{}]+)\}", text):
        name, parameter, body = item.groups()
        node = expression(body)
        if (not isinstance(node, ast.Call) or variant(node.func, "Arg") != "Int" or node.keywords
                or not isinstance(node.args[0], ast.Name) or node.args[0].id != parameter or name in helpers):
            raise ValueError(name)
        helpers[name] = list(map(ast.literal_eval, node.args[1:]))
    return constants, helpers


def borders(text, call):
    match = one(
        text, r'\bconst fn borders\((\w+):[^,]+,\s*(\w+): bool,\s*(\w+): bool\)\s*-> Command\s*\{'
        r'\s*command\(\s*\1,\s*"([^"]+)",\s*if (\w+)\s*\{\s*&(\[.*?\])\s*\}\s*'
        r'else if (\w+)\s*\{\s*&(\[.*?\])\s*\}\s*else\s*\{\s*&(\[.*?\])\s*\},\s*'
        r'Check::(\w+),?\s*\)\s*\}',
    )
    operation, first, second = map(ast.literal_eval, call.args)
    if type(first) is not bool or type(second) is not bool:
        raise ValueError(operation)
    switches = {match[2]: first, match[3]: second}
    body = match[9]
    if switches[match[5]]:
        body = match[6]
    elif switches[match[7]]:
        body = match[8]
    return operation, match[4], expression(body), match[10]


def group_rows(text, path, rules):
    table = one(text, r"\bconst ROWS:\s*&\[Command\]\s*=\s*&(\[.*?\])\s*;")
    offset = text.count("\n", 0, table.start(1))
    constants, helpers = definitions(text[:table.start()])
    entries = expression(table[1])
    if not isinstance(entries, ast.List) or not entries.elts:
        raise ValueError(path)
    for call in entries.elts:
        location = f"{path}:{offset + call.lineno}"
        if not isinstance(call, ast.Call) or not isinstance(call.func, ast.Name) or call.keywords:
            raise ValueError(location)
        if call.func.id == "command":
            identifier, target, args, check = call.args
            operation = ast.literal_eval(identifier)
            uno = ast.literal_eval(target)
            confirmation = variant(check, "Check")
        elif call.func.id == "borders":
            operation, uno, args, confirmation = borders(text, call)
        else:
            raise ValueError((location, call.func.id))
        if isinstance(args, ast.Name) and args.id in constants:
            args = constants[args.id]
        if not isinstance(args, ast.List) or not re.fullmatch(r"\.uno:[A-Za-z0-9_]+", uno):
            raise ValueError((location, uno))
        try:
            values = [argument(arg, rules, constants, helpers) for arg in args.elts]
        except ValueError as error:
            raise ValueError((location, operation)) from error
        yield operation, uno, values, confirmation, location


def extract(read):
    main = source(read, ROOT + ".rs")
    groups = expression(one(main, r"\bconst COMMANDS:[^=]+=\s*&(\[[^\]]+\])")[1])
    checks = one(main, r"\benum Check\s*\{([^{}]+)\}")[1]
    checks = {name.strip() for name in checks.split(",") if name.strip()}
    nonediting = literals(one(main, r"\bfn edits\([^{]+\{\s*!(\[[^\]]+\])\s*\.contains\(&id\)\s*\}")[1])
    shown = literals(one(main, r"\bON_SHOWN_PAGE:[^=]+=\s*&(\[[^\]]+\])")[1])
    effects = one(main, r'\bfn numbers_effects\([^{]+\{\s*id == "([^"]+)"\s*\}')[1]
    rules = argument_rules(main, source(read, ROOT + "/edges.rs"))
    rows = [HEADER.copy()]
    seen = set()
    for group in groups.elts:
        if not isinstance(group, ast.Attribute) or group.attr != "ROWS" or not isinstance(group.value, ast.Name):
            raise ValueError(group.lineno)
        name = group.value.id
        path = f"{ROOT}/{name}.rs"
        for op, uno, args, check, location in group_rows(source(read, path), path, rules):
            if not re.fullmatch(r"[a-z][a-z0-9_.]*", op) or op in seen or check not in checks:
                raise ValueError((location, op, check))
            seen.add(op)
            count = sum(arg["kind"] not in {"Fixed", "Line"} for arg in args)
            rows.append([
                op, uno, name, json.dumps(args, separators=(",", ":")), str(count), check,
                str(op not in nonediting).lower(), str(op in shown).lower(), str(op == effects).lower(),
                location,
            ])
    missing = (nonediting | shown | {effects}) - seen
    if missing:
        raise ValueError(sorted(missing))
    return {"commands.csv": rows}
