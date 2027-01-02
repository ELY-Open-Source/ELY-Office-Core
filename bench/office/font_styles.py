"""What Office draws for a bold or italic that a font lacks.

font_styles.py <file> <styles folder> <widths folder>   freezes the answers for the tests
The folders come from font_cases.py write <folder> 6 and 7, exported with font_export.ps1.
"""
import collections, json, re, sys
from pathlib import Path

import font_cases

NUMBER = rb"[-+]?\d*\.?\d+"
TOKEN = re.compile(rb"\((?:\\.|[^\\()])*\)|<[0-9A-Fa-f\s]*>|[\[\]]|/[^\s/\[\]<>()]+|" + NUMBER + rb"|[A-Za-z'\"*]+")
MARK = re.compile(r"#(\d{3})\.(\d\d)#")
UNIT = 72 / 600


def shown(stream):
    """Every shown text as font, size, stroke width or None, slant, and its place on the page."""
    state, stack, args = dict(font=None, size=0, mode=0, width=1.0, text=(1, 0, 0, 1, 0, 0), page=(1, 0, 0, 1, 0, 0)), [], []
    for token in (m[0] for m in TOKEN.finditer(stream)):
        if re.fullmatch(NUMBER, token):
            args.append(float(token))
            continue
        if token[:1] in b"/(<[]":
            args.append(token)
            continue
        if token == b"q":
            stack.append(dict(state))
        elif token == b"Q" and stack:
            state = stack.pop()
        elif token == b"Tf":
            state["font"], state["size"] = args[-2][1:].decode(), args[-1]
        elif token == b"Tr":
            state["mode"] = int(args[-1])
        elif token == b"w":
            state["width"] = args[-1]
        elif token == b"Tm":
            state["text"] = tuple(args[-6:])
        elif token == b"cm":
            a, b, c, d, e, f = args[-6:]
            A, B, C, D, E, F = state["page"]
            state["page"] = (a * A + b * C, a * B + b * D, c * A + d * C, c * B + d * D, e * A + f * C + E, e * B + f * D + F)
        elif token in (b"Tj", b"TJ"):
            (_, _, c, d, e, f), (A, B, C, D, E, F) = state["text"], state["page"]
            size = state["size"] * abs(d) or 1
            yield state["font"], size, state["width"] / size if state["mode"] == 2 else None, c / d, e * A + f * C + E, e * B + f * D + F
        args = []


def lines(page):
    """The characters after each mark, as (case, text number): (baseline, left edge, [(x, character)])."""
    found = collections.defaultdict(list)
    for block in page.get_text("rawdict")["blocks"]:
        for span in (s for line in block.get("lines", []) for s in line["spans"]):
            for c in span["chars"]:
                found[round(c["origin"][1])].append((c["origin"][0], c["origin"][1], c["c"]))
    for chars in found.values():
        chars.sort()
        mark = MARK.search("".join(c for *_, c in chars))
        if mark and len(chars) > mark.end():
            rest = chars[mark.end():]
            yield (int(mark[1]), int(mark[2])), (rest[0][1], rest[0][0], [(x, c) for x, _, c in rest])


def faces(wanted):
    """Weight, slant, units and advance of n for each face, by PostScript name, and the faces of each wanted family."""
    from fontTools.ttLib import TTCollection, TTFont
    by_name, families = {}, collections.defaultdict(set)
    for name, path, index, _ in font_cases.installed():
        font = TTCollection(str(path), lazy=True).fonts[index] if path.suffix.lower() == ".ttc" else TTFont(str(path), lazy=True)
        family = font["name"].getDebugName(1)
        if family not in wanted:
            continue
        os2, advance = font["OS/2"], font["hmtx"].metrics.get((font.getBestCmap() or {}).get(ord("n")), (0, 0))[0]
        face = (os2.usWeightClass, int(bool(os2.fsSelection & 1)))
        name = re.sub(r"[^A-Za-z0-9-]", "", name)
        by_name[name] = (*face, font["head"].unitsPerEm, advance)
        families[family].add((name, *face))
    return by_name, families


def styles(folder, by_name, families):
    cases = json.loads((folder / "cases.json").read_text("utf8"))
    for app in font_cases.APPS:
        for page in font_cases.named(folder / f"{app}.pdf"):
            marked, fonts = dict(lines(page)), {f[4]: re.sub(r"^[A-Z]{6}\+", "", f[3]) for f in page.get_fonts(full=True)}
            texts = list(shown(page.read_contents()))
            for (at, kind), (base, left, _) in marked.items():
                case = cases[at]
                own = {name: face for name, *face in families.get(case["name"], ())}
                drawn = {(fonts.get(font), stroke and round(1 / stroke), round(slant, 2)) for font, _, stroke, slant, x, y in texts
                         if abs(page.rect.height - y - base) < 2 and x > left - 1}
                drawn = {d for d in drawn if d[0] in own}
                if kind == 0 and len(drawn) == 1:
                    (font, stroke, slant), = drawn
                    installed = ",".join(f"{w}{'i' * i}" for w, i in sorted(map(tuple, own.values())))
                    yield app, case["name"], installed, "b" * ("bold" in case) + "i" * ("italic" in case) or "r", f"{own[font][0]}{'i' * own[font][1]}", stroke or "", slant or ""


def widths(folder, by_name, families):
    cases = json.loads((folder / "cases.json").read_text("utf8"))
    for app in font_cases.APPS:
        found = {}
        for page in font_cases.named(folder / f"{app}.pdf"):
            for (at, kind), (_, left, chars) in lines(page):
                count = len(cases[at]["texts"][0])
                if kind == 0 and len(chars) >= count:
                    # Word has a mark behind the text, the others end with the last letter.
                    letters = count if chars[count:count + 1] and chars[count][1] == "@" else count - 1
                    found[at] = letters, (chars[letters][0] - left) / UNIT
        for at, case in enumerate(cases):
            if "bold" not in case and at in found and at + 1 in found:
                name = next(name for name, _, italic in families[case["name"]] if not italic)
                _, _, units, advance = by_name[name]
                yield app, case["name"], units, advance, case["size"], found[at][0], *(round(found[i][1], 1) for i in (at, at + 1))


if __name__ == "__main__":
    target, *folders = map(Path, sys.argv[1:])
    known = faces({c["name"] for folder in folders for c in json.loads((folder / "cases.json").read_text("utf8"))})
    rows = [["# Microsoft 365 16.0.20625.20254 on Windows 11, from bench/office/font_styles.py. Strokes are parts of the type size."],
            ["app", "font", "faces", "style", "drawn", "stroke", "slant"], *sorted(styles(folders[0], *known)),
            ["# Width of several letters n in 1/600 inch, plain and bold, for fonts without a bold."],
            ["app", "font", "units", "advance", "size", "letters", "plain", "bold"], *widths(folders[1], *known)]
    target.write_text("".join("\t".join(map(str, row)) + "\n" for row in rows), encoding="utf8", newline="\n")
    print(len(rows) - 4, "answers")
