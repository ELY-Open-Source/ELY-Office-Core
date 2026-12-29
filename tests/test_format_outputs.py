import codecs
import unittest
from pathlib import Path

from format_matrix import MATRIX, PRD
from replay import cases


class FormatOutputs(unittest.TestCase):
    outputs = MATRIX["output"]
    inputs = MATRIX["input"]
    behaviors = cases("behaviors")

    def test_prd_output_columns_by_application(self):
        rows = PRD[139:142]
        aliases = {
            "UTF-8 TXT": ["TXT"],
            "逐页 PNG/JPEG": ["PNG", "JPEG"],
            "备注页": ["notes"],
            "讲义": ["handouts"],
        }
        expected = []
        for app, line in zip(("doc", "table", "show"), rows, strict=True):
            for label in line.split("|")[-2].strip().split("、"):
                expected.extend((app, name) for name in aliases.get(label, [label]))
        actual = [(app, name) for name, row in self.outputs.items() for app in row["apps"]]
        self.assertEqual(len(expected), 14)
        self.assertCountEqual(actual, expected)

    def test_export_units_actions_and_acceptance_cases(self):
        units = {
            "PDF": ("pages", ["export"], ["A11", "A16", "A27", "A31"]),
            "TXT": ("text", ["export"], []),
            "CSV": ("selected_sheet", ["export"], ["T10", "T11", "A16"]),
            "TSV": ("selected_sheet", ["export"], ["T10", "T11", "A16"]),
            "PNG": ("page", ["export_each"], ["A16", "S11"]),
            "JPEG": ("page", ["export_each"], ["A16", "S11"]),
            "notes": ("notes_master", ["layout", "export"], ["S11", "A31", "A38"]),
            "handouts": ("handout_master", ["layout", "export"], ["S11", "A31", "A38"]),
        }
        self.assertEqual(self.outputs.keys(), units.keys())
        for name, (unit, actions, required) in units.items():
            with self.subTest(name=name):
                row = self.outputs[name]
                self.assertEqual(row["object"], unit)
                self.assertEqual(row["actions"], dict.fromkeys(actions, "editable"))
                self.assertLessEqual(set(required), set(row["tests"]))

    def test_text_encoding_and_sheet_separators(self):
        encoding = self.outputs["TXT"]["encoding"]
        self.assertEqual(encoding, "UTF-8")
        plain = self.behaviors["host.output.plain"]
        self.assertEqual(codecs.lookup(plain["input"]["encoding"]).name, encoding.lower())
        self.assertEqual(plain["observe"]["decoded_utf8"], plain["before"]["text"])
        for name, separator in (("CSV", ","), ("TSV", "\t")):
            self.assertEqual(self.outputs[name]["separator"], ord(separator))
            self.assertEqual(self.outputs[name]["separator"], self.inputs[name]["separator"])
        sheet = self.behaviors["host.output.sheet"]
        for field in ("input", "observe"):
            self.assertEqual(sheet[field]["separator"], self.outputs["TSV"]["separator"])
        selected = sheet["before"]["sheets"][sheet["input"]["show_index"]]
        self.assertEqual(sheet["observe"]["active"], selected)

    def test_output_replay_references(self):
        expected = {
            "host.output.plain": ("TXT", ".txt"),
            "host.output.sheet": ("TSV", ".tsv"),
            "host.output.pdf_review": ("PDF", ".pdf"),
            "host.output.pdf_final": ("PDF", ".pdf"),
            "host.output.handouts": ("handouts", ".pdf"),
        }
        actual = [(key, name) for name, row in self.outputs.items()
                  for key in row["tests"] if key.startswith("host.")]
        self.assertCountEqual(actual, [(key, name) for key, (name, _) in expected.items()])
        for key, (_, suffix) in expected.items():
            case = self.behaviors[key]
            self.assertEqual(Path(case["input"]["target"]).suffix, suffix)
            self.assertEqual(case["failure"]["observe"]["published"], [])
        for name, visible in (("pdf_review", True), ("pdf_final", False)):
            case = self.behaviors["host.output." + name]
            self.assertIs(case["input"]["comments"], visible)
            self.assertIs(case["input"]["changes"], visible)
        handouts = self.behaviors["host.output.handouts"]
        self.assertEqual(handouts["observe"]["handout_slides"], [handouts["before"]["slides"]])
        self.assertFalse(handouts["observe"]["notes_visible"])
