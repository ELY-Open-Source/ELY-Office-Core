import json
import os
import unittest
from collections import defaultdict
from decimal import Decimal
from pathlib import Path
from tempfile import TemporaryDirectory

from replay import NEEDS, TABLES, baseline, cases, commands, unverified
from run_replay import check_fresh, sources


class ReplayCatalog(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tables = {name: cases(name) for name in TABLES}
        cls.operations = {**cls.tables["document"], **cls.tables["sheets_slides"]}
        cls.commands = commands()

    def test_ids_correspond_to_the_pinned_requirements_tags_and_methods(self):
        requirements = baseline("requirements.csv", "id")
        wire = baseline("wire.csv", "tag")
        tags = {name for name, row in wire.items() if row["dev_only"] == "0"}
        probes = {name for name, row in wire.items() if row["dev_only"] == "1"}
        refused = set()
        methods = baseline("methods.csv", "method")
        covered, ids = set(), set()
        for name, group in self.tables.items():
            for key, row in group.items():
                with self.subTest(case=key):
                    self.assertNotIn(key, ids)
                    ids.add(key)
                    self.assertRegex(key, r"^[a-z0-9_]+(?:\.[a-z0-9_]+)+$")
                    restricted = key.startswith("process.reject_")
                    if restricted:
                        self.assertEqual((name, row["line"]), ("active", "110"))
                    elif name == "authoring":
                        self.assertEqual((row["line"], row["wire"], row["methods"]), ("114", "-", "-"))
                    else:
                        self.assertIn(int(row["line"]), range(97, 109))
                    for field in ("requirements", "wire", "methods"):
                        refs = row[field].split("|")
                        self.assertEqual(len(set(refs)), len(refs))
                    refs = set(row["requirements"].split("|"))
                    self.assertLessEqual(refs, requirements.keys())
                    if name not in ("active", "authoring") and not key.startswith("delta."):
                        covered.update(refs)
                    used = set(row["wire"].split("|"))
                    if restricted:
                        tag = row["wire"]
                        self.assertIn(tag, probes)
                        self.assertEqual(key, "process.reject_" + tag.lower())
                        self.assertEqual(row["input"]["tag"], int(wire[tag]["number"]))
                        self.assertEqual(row["input"]["wire"], int(wire[tag]["wire"]))
                        self.assertEqual(row["methods"], "-")
                        refused.add(tag)
                    elif name != "authoring":
                        self.assertLessEqual(used, tags)
                    if row["methods"] != "-":
                        for method in row["methods"].split("|"):
                            if methods[method]["tags"]:
                                self.assertLessEqual(set(methods[method]["tags"].split("|")), used)
        self.assertEqual(refused, probes)
        self.assertEqual(covered, requirements.keys())

    def test_active_cases_cannot_stand_in_for_host_operations(self):
        for key, row in self.tables["active"].items():
            with self.subTest(case=key):
                self.assertIn(key.partition(".")[0], ("process", "sdk"))
                self.assertTrue(row["failure"]["reject"])
                self.assertTrue({"input", "keep"}.intersection(row["failure"]))
        self.assertEqual(self.operations.keys(), self.commands.keys())
        variants = defaultdict(set)
        for key, spec in self.commands.items():
            with self.subTest(case=key):
                row = self.operations[key]
                self.assertEqual(row["line"], "102")
                self.assertIn("LOK-02", row["requirements"].split("|"))
                self.assertIn("POST_UNO", row["wire"].split("|"))
                self.assertEqual(set(row["input"]), {"args"})
                failure = row["failure"]
                self.assertEqual(set(failure), {"reject", "keep"})
                for field in failure.values():
                    self.assertIsInstance(field, dict)
                    self.assertTrue(field)
                self.assertNotEqual(row["observe"], failure["keep"])
                rejected = {**row["before"], **failure["reject"]}
                for field, value in failure["keep"].items():
                    self.assertEqual(rejected[field], value)
                if "args" in failure["reject"]:
                    self.assertNotEqual(json.dumps(failure["reject"]["args"]), json.dumps(row["input"]["args"]))
                variants[spec["uno"]].add(json.dumps(
                    [row["before"], row["input"], row["observe"]], sort_keys=True
                ))
        self.assertEqual(sum(map(len, variants.values())), len(self.commands))

    def test_parameter_order_range_and_implicit_values(self):
        for key, spec in self.commands.items():
            with self.subTest(case=key):
                row = self.operations[key]
                values = row["input"]["args"]
                self.assertIsInstance(values, list)
                self.assertEqual(len(values), int(spec["value_count"]))
                inputs = [a for a in json.loads(spec["args"]) if a["kind"] not in {"Fixed", "Line"}]
                self.assertEqual(len(values), len(inputs))
                for arg, value in zip(inputs, values):
                    kind = arg["kind"]
                    if kind in {"Int", "Points"}:
                        self.assertIn(type(value), (int,) if kind == "Int" else (int, float))
                        self.assertLessEqual(arg["min"], value)
                        self.assertLessEqual(value, arg["max"])
                        if kind == "Points":
                            self.assertEqual(Decimal(str(value)) % Decimal(str(arg["step"])), 0)
                    elif kind == "Bool":
                        self.assertIs(type(value), bool)
                    elif kind in {"Side", "Edge"}:
                        if value not in arg["tokens"]:
                            style, width, color = map(int, value.split(":"))
                            self.assertIn(style, arg["styles"])
                            self.assertTrue(arg["width"][0] <= width <= arg["width"][1])
                            self.assertTrue(arg["color"][0] <= color <= arg["color"][1])
                    else:
                        self.assertIn(kind, {"Text", "Loose", "Font", "Read"})
                        self.assertIsInstance(value, str)
                        if not arg["blank"]:
                            self.assertTrue(value.strip())
                        if value.startswith("$") and value[1:].isalpha():
                            self.assertIn(value[1:], row["before"])

    def test_every_open_case_names_one_need_and_one_reason(self):
        ids = [key for name in TABLES for key in self.tables[name]]
        ledger = unverified()
        self.assertEqual(list(ledger), [key for key in ids if key in ledger])
        self.assertTrue(ledger.keys().isdisjoint(self.tables["active"]))
        for key, (need, reason) in ledger.items():
            with self.subTest(case=key):
                self.assertIn(need, NEEDS)
                self.assertRegex(reason, r"^[A-Za-z].+\.$")
        self.assertEqual({need for need, _ in ledger.values()}, set(NEEDS))

    def test_a_program_older_than_a_source_is_refused(self):
        for group in sources():
            self.assertTrue(all(path.is_file() for path in group))
        with TemporaryDirectory() as folder:
            program, source = Path(folder, "host"), Path(folder, "main.rs")
            for path, seconds in ((program, 20), (source, 10)):
                path.write_bytes(b"1")
                os.utime(path, (seconds, seconds))
            check_fresh(program, [source])
            os.utime(source, (30, 30))
            with self.assertRaises(ValueError):
                check_fresh(program, [source])
