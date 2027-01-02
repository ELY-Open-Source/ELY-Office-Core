import csv
from pathlib import Path
import re
import unittest

from test_baseline import read_table

ROOT = Path(__file__).resolve().parents[1]
CATEGORIES = {
    "math", "logic", "statistics", "information", "text", "date", "array", "matrix",
    "database", "engineering", "reference", "finance", "unsupported",
}
RESTRICTED = {"DDE", "WEBSERVICE", "TRANSLATE", "CUBEVALUE"}


def rows(path, header):
    with (ROOT / path).open(encoding="utf-8", newline="") as src:
        reader = csv.DictReader(src, delimiter="\t", quoting=csv.QUOTE_NONE, strict=True)
        if reader.fieldnames != header.split():
            raise ValueError(reader.fieldnames)
        for index, row in enumerate(reader, 2):
            if None in row or not all(row.values()) or reader.line_num != index:
                raise ValueError((path, index, row))
            yield row


class FunctionCatalog(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        records = list(rows(
            "specs/functions.tsv",
            "function aliases category namespace args arity coercion broadcast errors volatile "
            "excel openformula probe expected unit tolerance source",
        ))
        cls.catalog = {row["function"]: row for row in records}
        if len(cls.catalog) != len(records):
            raise ValueError("duplicate function")
        cls.baseline = read_table("functions")
        cls.links = list(rows(
            "tests/functions/baseline.tsv", "line function evidence scope coverage path case pending",
        ))

    def test_named_dispatch_and_required_families_have_probes(self):
        code = (ROOT / "crates/eoc-table/src/eval/call.rs").read_text(encoding="utf-8")
        arity = code.split("fn arity(", 1)[1].split("return Err(EvalError::Unsupported", 1)[0]
        names = set(re.findall(r'"([A-Z][A-Z0-9.]*)"', arity))
        for path in (ROOT / "crates/eoc-table/src/eval").rglob("*.rs"):
            names |= set(re.findall(r'Signature::new\(\s*"([^"]+)"', path.read_text(encoding="utf-8")))
        self.assertEqual({row["category"] for row in self.catalog.values()}, CATEGORIES)
        self.assertEqual(names, set(self.catalog) - RESTRICTED)
        self.assertEqual({key for key, row in self.catalog.items() if row["category"] == "unsupported"}, RESTRICTED)
        prd = (ROOT / "PRD.md").read_text(encoding="utf-8").split("\n")[276]
        required = set(re.findall(r"\b[A-Z][A-Z0-9.]+\b", prd))
        self.assertTrue(required)
        self.assertLessEqual(required | {"MUNIT", "MMULT", "MDETERM", "MINVERSE"}, names)
        self.assertLessEqual({row["function"] for row in self.baseline}, set(self.catalog))
        self.assertEqual(
            {key for key, row in self.catalog.items() if row["volatile"] == "true"},
            {"NOW", "TODAY", "RAND", "RANDARRAY", "RANDBETWEEN", "OFFSET", "INDIRECT", "CELL", "INFO"} & set(self.catalog),
        )

    def test_probes_bind_units_aliases_and_storage_names(self):
        for name, row in self.catalog.items():
            with self.subTest(name=name):
                self.assertTrue(row["probe"].startswith(f"={name}("))
                self.assertIn(row["volatile"], {"true", "false"})
                self.assertIn(row["tolerance"], {"exact", "relative", "seed"})
                if name in RESTRICTED:
                    self.assertEqual(row["expected"], "u:" + name)
                    self.assertEqual((row["excel"], row["openformula"]), ("-", "-"))
                    continue
                self.assertTrue(row["source"].startswith("https://support.microsoft.com/en-us/excel/"))
                self.assertNotEqual(row["unit"], "-")
                self.assertNotEqual(row["expected"][:2], "u:")
                self.assertRegex(row["arity"], r"^\d+(-\d+(/2)?)?$")
                self.assertIn(row["namespace"], {"builtin", "_xlfn.", "_xlfn._xlws."})
                prefix = "" if row["namespace"] == "builtin" else row["namespace"]
                self.assertEqual(row["excel"], prefix + name)
                self.assertEqual(row["openformula"] == "-", name == "LAMBDA")
                if row["aliases"] != "-":
                    alias = self.catalog[row["aliases"]]
                    self.assertEqual(alias["aliases"], name)
                    for field in ("args", "arity", "coercion", "broadcast", "errors", "expected"):
                        self.assertEqual(alias[field], row[field])
                if row["tolerance"] == "seed":
                    self.assertEqual((name, row["expected"]), ("RAND", "random"))

    def test_host_observations_retain_evidence_and_identify_real_tests(self):
        self.assertEqual(len(self.baseline), 190)
        self.assertEqual(len(self.links), len(self.baseline))
        self.assertEqual(len({r["function"] for r in self.baseline}), 66)
        pending = {"desktop", "steps", "metadata", "save", "workload", "external", "fixture", "click"}
        tests = {}
        for index, (link, original) in enumerate(zip(self.links, self.baseline, strict=True), 2):
            with self.subTest(line=index):
                self.assertEqual(int(link["line"]), index)
                for field in ("function", "evidence", "scope"):
                    self.assertEqual(link[field], original[field])
                self.assertIn(link["coverage"], {"eval", "restricted", "unsupported", "cache", "hint", "metadata"})
                self.assertEqual(link["function"] in RESTRICTED, link["coverage"] in {"unsupported", "cache"})
                if link["pending"] != "-":
                    self.assertLessEqual(set(link["pending"].split("|")), pending)
                path = (ROOT / link["path"]).resolve()
                self.assertTrue(path.is_relative_to(ROOT / "crates"))
                self.assertEqual(path.suffix, ".rs")
                if path not in tests:
                    code = path.read_text(encoding="utf-8")
                    tests[path] = set(re.findall(r"#\[test\]\s+fn\s+(\w+)\(", code))
                self.assertIn(link["case"], tests[path])
