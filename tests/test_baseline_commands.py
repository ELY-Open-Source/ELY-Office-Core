import csv
import io
import json
import unittest
from collections import Counter
from pathlib import Path

from baseline import commands


class Registry(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw = Path(commands.__file__).with_name("commands.csv").read_bytes()
        reader = csv.DictReader(io.StringIO(cls.raw.decode("utf-8")), strict=True)
        cls.header = reader.fieldnames
        cls.rows = list(reader)
        cls.by_id = {row["id"]: row for row in cls.rows}

    def args(self, operation):
        return json.loads(self.by_id[operation]["args"])

    def test_complete_registration_and_locations(self):
        self.assertEqual(self.header, commands.HEADER)
        self.assertNotIn(b"\r", self.raw)
        self.assertEqual(self.raw.count(b"\n"), 351)
        self.assertEqual(len(self.rows), 350)
        self.assertEqual(len(self.by_id), 350)
        self.assertEqual(len({r["source"] for r in self.rows}), 350)
        self.assertEqual(len({r["uno"] for r in self.rows}), 300)
        self.assertEqual(Counter(r["group"] for r in self.rows), {
            "text": 64, "layout": 54, "refs": 30, "tools": 10, "sheet": 46, "calc": 10,
            "data": 42, "analysis": 6, "page": 8, "show": 38, "draw": 42,
        })
        self.assertEqual(Counter(r["check"] for r in self.rows), {
            "Undoable": 246, "Finished": 46, "Result": 40, "Reports": 7, "Changed": 5,
            "History": 2, "Offered": 2, "Listed": 1, "Cropping": 1,
        })
        for row in self.rows:
            with self.subTest(operation=row["id"]):
                self.assertEqual(list(row), commands.HEADER)
                self.assertRegex(row["uno"], r"^\.uno:[A-Za-z0-9_]+$")
                path, line = row["source"].split(":")
                self.assertEqual(path, f"crates/ely-lok/src/commands/{row['group']}.rs")
                self.assertGreater(int(line), 0)
                for flag in ("edits", "on_shown_page", "numbers_effects"):
                    self.assertIn(row[flag], {"false", "true"})
                args = self.args(row["id"])
                self.assertEqual(len({a["name"] for a in args}), len(args))
                count = sum(a["kind"] not in {"Fixed", "Line"} for a in args)
                self.assertEqual(row["value_count"], str(count))

    def test_read_state_is_distinct_from_modification_and_confirmation(self):
        self.assertEqual({r["id"] for r in self.rows if r["edits"] == "false"}, {
            "edit.select_all", "find.run", "track.hide", "track.shown", "track.colours",
            "view.formatting_marks", "spell.online", "format.brush_down",
        })
        self.assertEqual({r["id"] for r in self.rows if r["on_shown_page"] == "true"},
                         {"object.edit", "object.select", "animation.change"})
        self.assertEqual([r["id"] for r in self.rows if r["numbers_effects"] == "true"],
                         ["animation.change"])
        self.assertTrue(self.args("macro.apply")[0]["addressed"])
        self.assertNotIn("addressed_except", self.args("paragraph.tab")[0])
        self.assertEqual(self.args("paragraph.untab")[0]["addressed_except"], "-1")
        self.assertEqual(self.by_id["object.select"]["edits"], "true")
        self.assertEqual(self.by_id["object.select"]["check"], "Finished")

    def test_overloads_and_shared_parameters(self):
        variants = ["find.run", "find.replace", "text.replace", "text.replace_breaks"]
        self.assertEqual([r["id"] for r in self.rows if r["uno"] == ".uno:ExecuteSearch"], variants)
        self.assertEqual([self.by_id[x]["value_count"] for x in variants], ["6", "7", "8", "8"])
        self.assertEqual([self.args(x)[2]["min"] for x in variants], [0, 2, 3, 3])
        self.assertEqual([self.args(x)[5]["max"] for x in variants], [2, 2, 1, 2])
        self.assertEqual(self.args("paste.formats")[0]["value"], "T")
        self.assertEqual(self.args("paste.transpose")[0]["value"], "SVDFNT")
        self.assertEqual(self.args("slide.height")[0]["value"], "0")
        self.assertEqual(self.args("sheet.delete")[0]["max"], 10_000)
        self.assertEqual(self.args("select.row")[1]["max"], 0x3000)
        self.assertEqual(self.args("cell.draft")[1]["max"], 2**31 - 1)
        self.assertEqual(self.args("data.sort")[1]["max"], 16_384)
        self.assertEqual(self.args("data.dedupe")[3]["max"], 1_048_575)
        points, = self.args("format.size")
        self.assertEqual((points["min"], points["max"], points["step"]), (1, 999, 0.05))

    def test_fixed_and_variable_borders(self):
        for suffix, widths in (("all", [18] * 6), ("outer", [18] * 4 + [0, 0]), ("none", [0] * 6)):
            operation = "cells.borders_" + suffix
            self.assertEqual(self.by_id[operation]["value_count"], "0")
            self.assertEqual([int(a["value"][2]) for a in self.args(operation)], widths)
        edges = self.args("cells.border")
        self.assertEqual([a["bit"] for a in edges], [4, 8, 1, 2, 16, 32])
        self.assertEqual(edges[0]["bit_except"], "keep")
        self.assertEqual(edges[0]["width"], [1, 200])
        self.assertEqual(edges[0]["color"], [0, 0xFFFFFF])
        self.assertEqual(edges[0]["styles"], [0, 1, 2, 3, 14, 16, 17])
        self.assertEqual(self.args("paragraph.border")[0]["type"], "string")


class Extraction(unittest.TestCase):
    def group(self, body, prefix=""):
        text = prefix + "\nconst ROWS: &[Command] = &[\n" + body + "\n];"
        clean = commands.source(lambda _: text, "x.rs")
        return list(commands.group_rows(clean, "x.rs", {"numbered": set()}))

    def test_one_name_can_have_two_distinct_registrations(self):
        rows = self.group(
            'command("x.1", ".uno:X", &A, Check::Answered),\n'
            '// command("x.0", ".uno:Y", &[], Check::Result),\n'
            'command("x.2", ".uno:X", &[Arg::Fixed("Z", "string", "//")], Check::Result),',
            'const A: [Arg; 1] = [Arg::Int("Y", "long", -1, 0x1_00)];',
        )
        self.assertEqual([(r[0], r[1], r[3], r[4]) for r in rows], [
            ("x.1", ".uno:X", "Answered", "x.rs:3"), ("x.2", ".uno:X", "Result", "x.rs:5"),
        ])
        self.assertEqual(rows[0][2][0]["max"], 256)
        self.assertEqual(rows[1][2][0]["value"], "//")

    def test_unrecognized_rows_and_malformed_arguments_stop_extraction(self):
        valid = 'command("x", ".uno:X", &[], Check::Result),'
        for invalid in (
            "other()", 'command("y", "Y", &[], Check::Result)',
            'command("y", ".uno:Y", &MISSING, Check::Result)',
            'command("y", ".uno:Y", &[Arg::Missing("Y")], Check::Result)',
            'command("y", ".uno:Y", &[Arg::Int("Y", "long", 3, 2)], Check::Result)',
            'command("y", ".uno:Y", &[], Other::Result)',
            '#[cfg(test)]\ncommand("y", ".uno:Y", &[], Check::Result)',
        ):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                self.group(valid + "\n" + invalid)
        with self.assertRaises(ValueError):
            self.group(valid, 'const B: [Arg; 2] = [Arg::Bool("Y")];')
        with self.assertRaises(ValueError):
            commands.extract(lambda _: "")
