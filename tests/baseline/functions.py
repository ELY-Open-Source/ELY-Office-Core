import re
from functools import lru_cache

from .source import git_lines


_CLIENT = "crates/ely-lok/src/client/tests"
_FORMULA = f"{_CLIENT}/formula.rs"
_TASKS = "tasks/TASKS.md"
_COMPAT = "docs/compatibility.md"
_DECISIONS = "docs/decisions.md"
_XML = "tests/scripts/ooxml.py"
_LOAD = "tests/perf/loadfiles.py"
_PERF = "docs/perf/2026-12-04-AMD-Ryzen-9-9950X3D-16-Core-Processor-Windows-load-3.md"
_CALL = re.compile(r"\b([A-Z][A-Z0-9]+)\(")


def extract(read):
    rows = []

    @lru_cache(None)
    def lines(path):
        return git_lines(read(path))

    def line(location, marker=""):
        path, number = location.rsplit(":", 1)
        text = lines(path)[int(number) - 1]
        if not text.strip() or marker not in text:
            raise ValueError((location, marker))
        return text

    def record(evidence, scope, source, check="", names=None):
        text = line(source)
        if check:
            line(check)
        found = set(_CALL.findall(text)) if names is None else set(names.split())
        if not found:
            raise ValueError(source)
        for name in found:
            if not re.search(rf"\b{name}\b", text):
                raise ValueError((source, name))
            rows.append([name, evidence, scope, source, check])

    goals = re.findall(r"\b[A-Z]{2,}\b", line("PRD.md:285").split("\u3002", 1)[0])
    record("target", "host_prd", "PRD.md:285", names=" ".join(goals))
    record("input_hint", "cell", f"{_TASKS}:83", f"{_TASKS}:1825", "SUM SUMIF")
    record("input_hint", "formula_bar", f"{_TASKS}:1825", "apps/ely-table/src/bars/tests.rs:317", "SUMIF")
    record("recorded_calc", "macos_cell", f"{_TASKS}:83", f"{_FORMULA}:214",
           "SUM FILTER SORT UNIQUE SEQUENCE XLOOKUP")
    for n in (480, 484, 485):
        record("recorded_calc", "formula_bar", f"apps/ely-table/src/bars/tests.rs:{n}", f"{_TASKS}:1863")
    record("recorded_calc", "macos_cli", f"{_TASKS}:1865", names="SUM VLOOKUP SUMIFS")
    record("recorded_calc", "windows_cell", f"{_TASKS}:1691", names="SUM VLOOKUP SUMIFS")
    record("recorded_calc", "scalar", f"{_FORMULA}:460", f"{_COMPAT}:110")
    record("unsupported", "err_509", f"{_FORMULA}:464", f"{_COMPAT}:110")
    record("recorded_calc", "external_3d", f"{_COMPAT}:110", f"{_TASKS}:789",
           "SUM SUMSQ PRODUCT AVERAGE COUNT COUNTA")
    record("recorded_calc", "external_3d_sum", f"{_DECISIONS}:1393", f"{_CLIENT}/spanned.rs:94", "INDIRECT")
    record("restricted", "external_3d_err_502", f"{_CLIENT}/spanned.rs:126", f"{_DECISIONS}:1393")
    record("restricted", "xlsx_3d_before_refresh_err_540", f"{_CLIENT}/spanned.rs:34", f"{_DECISIONS}:1394")
    record("recorded_calc", "total_row_109", f"{_TASKS}:1852", f"{_CLIENT}/table_style.rs:75")
    record("xlsx_value", "total_row_109", f"{_TASKS}:1852", f"{_CLIENT}/table_style.rs:96")

    for n, oracle in ((101, 169), (103, 171), (104, 172)):
        case = f"{_CLIENT}/independent.rs:{n}"
        record("assert_xlsx", "sessions", case, f"{_XML}:{oracle}")
        record("recorded_calc_xlsx", "sessions", case, f"{_COMPAT}:74")
    for n in (10, 11):
        record("xlsx_preserved", "booleans", f"tests/scripts/ooxml_formula.py:{n}", f"{_TASKS}:522")
    for n in (64, 65):
        record("xlsx_preserved", "excel_spill", f"tests/office/make-excel.ps1:{n}", f"{_TASKS}:507")
    for n in (315, 318, 319):
        record("assert_preserved", "spill_metadata", f"{_XML}:{n}", f"{_CLIENT}/spill.rs:47")
    for n in (229, 236):
        record("cache_only", "xlsx", f"{_XML}:{n}", f"{_DECISIONS}:295")

    line(f"{_PERF}:29", "ElyTable")
    line(f"{_PERF}:33", "- none")
    line("tests/perf/load.py:376", "richfiles.saved")
    line("tests/perf/richfiles.py:251", "book_kept")
    line("tests/perf/richfiles.py:313", "written_formulas")
    line("tests/perf/richfiles.py:317", "got == value")
    line("tests/perf/richfiles.py:319", "number(got)")
    for n, cell, oracle, names in (
        (154, "A2", 301, "SUMIFS"),
        (155, "A3", 302, "COUNTIFS"),
        (155, "A4", 303, "VLOOKUP"),
        (156, "A5", 303, "INDEX MATCH MAX"),
        (156, "A6", 304, "AVERAGEIFS"),
        (157, "A7", 305, "SUMPRODUCT"),
        (157, "A8", 305, "TEXT SUM"),
        (158, "A9", 305, "IFERROR"),
        (158, "A10", 306, "ROUND STDEV"),
        (158, "A11", 306, "MEDIAN"),
        (159, "A12", 307, "LARGE"),
        (159, "A13", 308, "IF SUM"),
        (160, "A14", 308, "NOW RAND"),
        (160, "A15", 308, "SUM OFFSET"),
        (160, "A16", 308, "INDIRECT"),
        (161, "D1", 310, "SORT"),
        (161, "E1", 311, "UNIQUE"),
    ):
        source = f"{_LOAD}:{n}"
        scope = f"perf10_{cell}"
        check = f"tests/perf/richfiles.py:{oracle}"
        line(check, cell if cell.startswith("A") else cell[0] + "{n}")
        if cell == "A14":
            record("assert_smoke", scope, source, check, names)
        else:
            record("assert_xlsx", scope, source, check, names)
            record("recorded_calc_save", scope, source, f"{_PERF}:33", names)

    for n in (194, 195, 198, 202, 206, 208, 209):
        record("assert_calc", "family", f"{_FORMULA}:{n}", f"{_FORMULA}:214")
    for n in (529, 535, 537, 546, 547, 548, 550, 553, 554, 556, 558, 559, 560, 561,
              562, 563, 564, 565, 569, 575):
        record("assert_steps", "expression", f"{_FORMULA}:{n}", f"{_FORMULA}:587")
    for n, check in ((590, 598), (602, 604), (605, 606), (608, 613)):
        record("assert_steps", "expression", f"{_FORMULA}:{n}", f"{_FORMULA}:{check}")
    record("assert_link", "click", f"{_CLIENT}/links.rs:88", f"{_CLIENT}/links.rs:94")
    record("assert_cache", "ods_update_failed", f"{_CLIENT}/linked.rs:219", f"{_CLIENT}/linked.rs:247")
    record("unverified", "fixture", "tests/perf/sheets.py:99", names="MAXIFS")
    record("unverified", "dependent_values", f"{_LOAD}:152", names="MOD")
    record("unverified", "timezone", f"{_DECISIONS}:28", names="TODAY")
    record("unverified", "draft_text", "apps/ely-table/src/bars/draft.rs:181", names="PI")
    record("unverified", "step_reference", f"{_TASKS}:5047", names="CHOOSE")
    record("unverified", "failed_update", f"{_TASKS}:556", names="WEBSERVICE")
    return {"functions.csv": [["function", "evidence", "scope", "source", "check"], *sorted(rows)]}
