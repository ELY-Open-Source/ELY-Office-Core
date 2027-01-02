"""excel_sheet_names.py <chars file...>: write the table of crates/eoc-table/src/formula/quotes/table.rs from Excel's answers."""
import sys
import unicodedata
from pathlib import Path

quoted = {"first": set(), "in": set()}
for path in sys.argv[1:]:
    for line in Path(path).read_text("utf8").splitlines():
        where, code, answer = line.split("\t")
        if answer == "quoted":
            quoted[where].add(int(code, 16))
# In a file Excel refuses a bare name that begins with a combining mark, although it shows one.
marks = {c for c in range(128, 0x110000) if unicodedata.category(chr(c)).startswith("M")}


def borders(codes):
    return [c for c in range(min(codes), max(codes) + 2) if (c in codes) != (c - 1 in codes)]


out = ["//! Made by bench/office/excel_sheet_names.py from the answers of Excel. Borders between characters that",
       "//! need no quotes and those that do, beginning with the latter.", ""]
for name, codes in (("FIRST", {c for c in quoted["first"] | marks}), ("INSIDE", quoted["in"])):
    numbers = borders(codes)
    out.append(f"pub(super) const {name}: [u32; {len(numbers)}] = [{', '.join(map(hex, numbers))}];")
Path("crates/eoc-table/src/formula/quotes/table.rs").write_text("\n".join(out) + "\n", "utf8", newline="\n")
