"""Writes the built-in table styles of PowerPoint in short form.

powerpoint_table_styles.py <copy.pptx> reads the definitions that PowerPoint wrote into the copy made by
powerpoint_table_styles.ps1 and writes crates/eoc-io/src/slides/design/table_styles.txt.

One `@` line for each style: its id and the number of its accent, 0 without one. The styles of a group share the
parts that follow. `ground` is the fill behind the whole table and the entry of the theme's effects that
the table casts. A part has its name and then:
  b i             bold, italic
  text=color      color of the text
  fill=paint      fill of its cells
  lrtbhv=paint    lines: left, right, top, bottom of the part, then between its rows and between its columns
A paint is `-` for none, a color, `#n:color` for entry n of the theme's list. A line also has its width in EMU, with
`d` for a double one: `12700:dk1`. A color is a slot of the theme, `accent` for the accent of the style or `accent+1`
for the next one, followed by its changes in thousandths of a percent: `accent/tint20000`.
"""
import re
import sys
import zipfile
import xml.etree.ElementTree as ET
from pathlib import Path

OUT = Path(__file__).resolve().parents[2] / "crates/eoc-io/src/slides/design/table_styles.txt"
A = "{http://schemas.openxmlformats.org/drawingml/2006/main}"
SIDES = {"left": "l", "right": "r", "top": "t", "bottom": "b", "insideH": "h", "insideV": "v"}


def only(node, allowed):
    """An attribute or child that the short form cannot hold must not disappear unseen."""
    extra = set(node.attrib) - set(allowed)
    if extra:
        raise ValueError(f"{node.tag}: {extra}")


def color(node, accent):
    [value] = node
    if value.tag != A + "schemeClr":
        raise ValueError(value.tag)
    only(value, ["val"])
    name = value.get("val")
    if found := re.fullmatch(r"accent(\d)", name):
        step = int(found[1]) - accent
        if step not in (0, 1):
            raise ValueError(name)
        name = "accent" + ("+1" if step else "")
    changes = []
    for change in value:
        only(change, ["val"])
        changes.append("/" + change.tag.removeprefix(A) + change.get("val"))
    return name + "".join(changes)


def paint(node, accent):
    kind = node.tag.removeprefix(A)
    if kind == "noFill":
        return "-"
    if kind == "solidFill":
        return color(node, accent)
    if kind in ("fillRef", "lnRef"):
        only(node, ["idx"])
        return f"#{node.get('idx')}:{color(node, accent)}"
    raise ValueError(kind)


def line(node, accent):
    [inner] = node
    if inner.tag == A + "lnRef":
        return paint(inner, accent)
    only(inner, ["w", "cmpd"])
    [fill] = inner
    shown = paint(fill, accent)
    if shown == "-":
        return shown
    double = {"sng": "", "dbl": "d"}[inner.get("cmpd", "sng")]
    return f"{inner.get('w')}{double}:{shown}"


def part(node, accent):
    words = [node.tag.removeprefix(A)]
    only(node, [])
    text, look = node.find(A + "tcTxStyle"), node.find(A + "tcStyle")
    if text is not None:
        only(text, ["b", "i"])
        words += [key for key in "bi" if text.get(key) == "on"]
        for item in text:
            if item.tag == A + "fontRef":
                if item.get("idx") != "minor":
                    raise ValueError(item.get("idx"))
            else:
                words.append("text=" + color([item], accent))
    for item in look:
        kind = item.tag.removeprefix(A)
        if kind == "tcBdr":
            lines = {}
            for side in item:
                lines.setdefault(line(side, accent), []).append(SIDES[side.tag.removeprefix(A)])
            words += ["".join(sides) + "=" + value for value, sides in lines.items()]
        else:
            words.append("fill=" + paint(item[0] if kind == "fill" else item, accent))
    return " ".join(words)


def main():
    with zipfile.ZipFile(sys.argv[1]) as deck:
        root = ET.fromstring(deck.read("ppt/tableStyles.xml"))
    groups = {}
    for style in root:
        text = ET.tostring(style, encoding="unicode")
        accents = [int(n) for n in re.findall(r'"accent(\d)"', text)]
        accent = min(accents, default=0)
        parts = []
        for node in style:
            if node.tag == A + "tblBg":
                fill, effect = node
                if (fill.tag, effect.tag) != (A + "fillRef", A + "effectRef"):
                    raise ValueError(f"{fill.tag} {effect.tag}")
                parts.append(f"ground fill={paint(fill, accent)} effect={effect.get('idx')}")
            elif (words := part(node, accent)) != node.tag.removeprefix(A):
                parts.append(words)
        groups.setdefault("\n".join(parts), []).append(f"@{style.get('styleId').strip('{}')} {accent}")
    body = "\n".join("\n".join(ids) + "\n" + parts for parts, ids in groups.items())
    OUT.write_text(body + "\n", encoding="utf-8", newline="\n")
    print(sum(map(len, groups.values())), "styles in", len(groups), "groups")


if __name__ == "__main__":
    main()
