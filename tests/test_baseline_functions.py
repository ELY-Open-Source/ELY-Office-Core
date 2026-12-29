import csv
import io
import unittest
from pathlib import Path

from baseline import functions


class BaselineFunctions(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = Path(functions.__file__).with_name("functions.csv").read_bytes()
        reader = csv.reader(io.StringIO(cls.raw.decode("utf-8")), strict=True)
        cls.header = next(reader)
        cls.rows = [tuple(row) for row in reader]

    def names(self, *kinds):
        return {name for name, kind, *_ in self.rows if kind in kinds}

    def test_inventory_and_sources(self):
        self.assertEqual(self.header, ["function", "evidence", "scope", "source", "check"])
        self.assertNotIn(b"\r", self.raw)
        self.assertTrue(self.raw.endswith(b"\n"))
        self.assertEqual(self.rows, sorted(set(self.rows)))
        self.assertEqual(len(self.rows), 190)
        self.assertEqual(len({row[0] for row in self.rows}), 66)
        for name, kind, scope, source, check in self.rows:
            self.assertRegex(name, r"^[A-Z][A-Z0-9]+$")
            self.assertRegex(scope, r"^[a-z][A-Za-z0-9_]+$")
            for location in (source, check) if check else (source,):
                self.assertRegex(location, r"^(?:[\w-]+/)*[\w-]+\.(?:md|py|rs|ps1):[1-9]\d*$")
            if kind == "target":
                self.assertEqual((scope, source, check), ("host_prd", "PRD.md:285", ""))
            elif kind != "unverified" and scope not in ("macos_cli", "windows_cell"):
                self.assertTrue(check, (name, kind, scope))

    def test_calculation_and_saved_formula_have_distinct_evidence(self):
        self.assertEqual(self.names("recorded_calc_xlsx"), {"DATE", "SUM", "TEXT"})
        self.assertEqual(self.names("recorded_calc_save"), set(
            "AVERAGEIFS COUNTIFS IF IFERROR INDEX INDIRECT LARGE MATCH MAX MEDIAN OFFSET "
            "ROUND SORT STDEV SUM SUMIFS SUMPRODUCT TEXT UNIQUE VLOOKUP".split()
        ))
        self.assertEqual(self.names("recorded_calc"), set(
            "AVERAGE COUNT COUNTA FILTER INDIRECT LET PRODUCT SEQUENCE SORT SUBTOTAL SUM "
            "SUMIFS SUMSQ UNIQUE VLOOKUP XLOOKUP".split()
        ))
        observed = {}
        assertions = {}
        for name, kind, scope, source, check in self.rows:
            if kind == "recorded_calc_save":
                self.assertTrue(check.startswith("docs/perf/"))
                self.assertRegex(scope, r"^perf10_(?:A[0-9]+|[DE]1)$")
                observed[name, scope, source] = "tests/perf/richfiles.py"
            elif kind == "recorded_calc_xlsx":
                self.assertEqual((scope, check), ("sessions", "docs/compatibility.md:74"))
                observed[name, scope, source] = "tests/scripts/ooxml.py"
            elif kind == "assert_xlsx":
                assertions[name, scope, source] = check.split(":")[0]
        self.assertEqual(observed, assertions)

    def test_assertions_do_not_promote_unverified_function_calls(self):
        self.assertEqual(self.names("assert_calc"), set(
            "AND CONCAT COUNTIF DATE DATEDIF EDATE FILTER IF INDEX LEFT MATCH NOT ROWS "
            "SEQUENCE SORT SUM SUMIFS TEXT UNIQUE XLOOKUP".split()
        ))
        self.assertEqual(self.names("assert_steps"), set(
            "AVERAGE COUNTIF FILTER IF IFERROR IFNA IFS INDEX ISBLANK ISREF LEN LET LOG10 MAX "
            "NA OFFSET PERMUT RAND ROUND ROW SORT SORTBY SUM SUMPRODUCT SWITCH XLOOKUP".split()
        ))
        self.assertEqual(self.names("assert_smoke"), {"NOW", "RAND"})
        self.assertEqual(self.names("assert_preserved"), {"IF", "SORT", "SUM", "TRANSPOSE", "UNIQUE"})
        self.assertEqual(self.names("assert_link"), {"HYPERLINK"})
        self.assertEqual(self.names("assert_cache"), {"DDE"})
        self.assertEqual(self.names("xlsx_value"), {"SUBTOTAL"})
        self.assertEqual(self.names("xlsx_preserved"), {"FILTER", "IF", "SORT", "TAKE", "UNIQUE", "VLOOKUP"})
        self.assertEqual(self.names("unverified"), {"CHOOSE", "MAXIFS", "MOD", "PI", "TODAY", "WEBSERVICE"})

    def test_targets_completion_and_limits_are_not_calculation(self):
        self.assertEqual(self.names("target"), set(
            "SUM AVERAGE COUNT SUMIF SUMIFS COUNTIF COUNTIFS IF IFS IFERROR ROUND INDEX "
            "MATCH VLOOKUP XLOOKUP FILTER SORT UNIQUE".split()
        ))
        self.assertEqual(self.names("input_hint"), {"SUM", "SUMIF"})
        recorded = self.names("recorded_calc", "recorded_calc_xlsx", "recorded_calc_save")
        self.assertEqual(self.names("target") - recorded, {"SUMIF", "COUNTIF", "IFS"})
        self.assertEqual(self.names("cache_only"), {"CUBEVALUE", "TRANSLATE"})
        self.assertEqual(self.names("unsupported"), {"LAMBDA"})
        limits = {(name, scope) for name, kind, scope, *_ in self.rows if kind == "restricted"}
        self.assertEqual(limits, {("INDEX", "external_3d_err_502"), ("INDIRECT", "xlsx_3d_before_refresh_err_540")})
        self.assertTrue({name for name, scope in limits} <= recorded)
        self.assertEqual({kind for name, kind, *_ in self.rows if name == "SUMIF"}, {"input_hint", "target"})
