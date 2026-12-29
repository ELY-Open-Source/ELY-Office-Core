import json
import unittest

from replay import cases, commands


class DocumentReplayData(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = cases("document")
        cls.commands = {
            key: row for key, row in commands().items()
            if row["group"] in {"text", "layout", "refs", "tools"}
        }

    def test_document_state_and_addressed_edits(self):
        self.assertEqual(self.cases.keys(), self.commands.keys())
        for key, case in self.cases.items():
            with self.subTest(case=key):
                self.assertEqual(case["observe"]["check"], self.commands[key]["check"])
                self.assertTrue(any(
                    case["before"].get(name) != value
                    for name, value in case["observe"].items() if name != "check"
                ))
                wire = case["wire"].split("|")
                addressed = any("addressed_except" in arg for arg in json.loads(self.commands[key]["args"]))
                self.assertEqual("EXPECT" in wire, addressed)
                if addressed:
                    self.assertIn("REVISION", wire)
                    stale = case["failure"]["reject"]["expected_revision"]
                    self.assertLess(stale, case["before"]["revision"])

    def test_structured_inputs_address_real_fixture_values(self):
        table = self.cases["op.text.table"]
        cells, after, header = table["input"]["args"]
        self.assertEqual([r.split("\x1f") for r in cells.split("\x1e")], table["observe"]["T1"])
        self.assertIn(after, table["before"]["paragraphs"])
        self.assertEqual(header, "true" if table["observe"]["heading_rows"] else "false")
        fmt = self.cases["op.text.format"]
        find, fields = fmt["input"]["args"]
        target = fmt["before"]["paragraphs"].index(find)
        bold, _, _, _, _, rgb, style = fields.split("\t")
        self.assertEqual(int(rgb, 16), fmt["observe"]["rgb"][target])
        self.assertEqual(bold == "on", fmt["observe"]["bold"][target])
        self.assertEqual(style, fmt["observe"]["style"][target])
        levels = self.cases["op.list.levels"]["input"]["args"][0].split(";")
        self.assertEqual(len(levels), 10)
        for depth, level in enumerate(levels, 1):
            self.assertEqual(level, "4|" + "".join(f"%{n}%." for n in range(1, depth + 1)))
        for action in ("reply", "edit", "delete", "delete_thread", "resolve"):
            case = self.cases["op.comment." + action]
            target = case["input"]["args"][0]
            before = {c["id"]: c for c in case["before"]["comments"]}
            self.assertIn(target, before)
            self.assertEqual(before[target]["parent"] is not None, action == "delete")
        spell = self.cases["op.spell.apply"]
        rule = spell["before"][spell["input"]["args"][0].removeprefix("$")]
        self.assertIn(rule["word"], spell["before"]["text"])
        self.assertIn(rule["suggestion"], spell["observe"]["text"])

    def test_changed_contracts_and_fixed_border_variants(self):
        for key, spec in self.commands.items():
            if not key.startswith("delta."):
                continue
            previous = "op." + spec["id"]
            if previous not in self.commands:
                continue
            with self.subTest(case=key):
                earlier, later = self.cases[previous], self.cases[key]
                if self.commands[previous]["edits"] != spec["edits"]:
                    self.assertEqual(later["before"]["read_only"], spec["edits"] == "false")
                    self.assertNotEqual(earlier["before"]["read_only"], later["before"]["read_only"])
                else:
                    self.assertNotEqual(earlier["observe"]["check"], later["observe"]["check"])
        for key in ("op.table.borders_all", "op.table.borders_none"):
            lines = json.loads(self.commands[key]["args"])
            result = self.cases[key]["observe"]
            self.assertEqual(
                [int(line["value"][-1]) for line in lines],
                result["outer_widths"] + result["inner_widths"],
            )
            self.assertEqual({line["solid"] for line in lines}, {result["solid"]})
