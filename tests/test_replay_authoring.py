import json
import re
import unittest
from collections import defaultdict
from io import BytesIO
from xml.etree import ElementTree as ET
from zipfile import ZipFile

from baseline import HERE
from baseline.source import REQUIREMENT
from fixtures.office import LABELS
from fixtures.presentation import presentation
from fixtures.show_input import overlays, video
from replay import baseline, cases, commands


class AuthoringBoundary(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.prd = (HERE.parents[1] / "PRD.md").read_text(encoding="utf-8").split("\n")
        cls.requirements = baseline("requirements.csv", "id")
        cls.replacements = {
            key: row
            for table in ("behaviors", "document", "sheets_slides")
            for key, row in cases(table).items()
            if key.startswith(("host.", "op."))
        }
        cls.authoring = cases("authoring")

    def test_product_ids_trace_to_host_requirements_or_registered_command(self):
        links = defaultdict(set)
        for key, item in self.requirements.items():
            for source in item["core"].split("|"):
                links[source].add(key)
        covered = {
            name for row in self.replacements.values() for name in row["requirements"].split("|")
        }
        products = {}
        for number, line in enumerate(self.prd[175:372], 176):
            match = re.match(r"^\| ((?:ED|D|T|S)\d\d) \|", line)
            if not match:
                continue
            product = match[1]
            self.assertNotIn(product, products)
            origin = line.split("|")[-2].strip()
            products[product] = origin
            with self.subTest(product=product):
                if product == "T13":
                    self.assertEqual(origin, "comment.insert")
                    self.assertIn("op." + origin, self.replacements)
                    continue
                expected = {
                    f"{family}-{part}"
                    for family, refs in re.findall(REQUIREMENT, origin)
                    for part in refs.split("/")
                }
                self.assertTrue(expected)
                self.assertEqual(expected, links[f"PRD.md:{number}"])
                self.assertLessEqual(expected, covered)
        expected_ids = {
            f"{prefix}{n:02d}"
            for prefix, count in (("ED", 8), ("D", 11), ("T", 13), ("S", 12))
            for n in range(1, count + 1)
        }
        self.assertEqual(products.keys(), expected_ids)
        self.assertEqual(links["PRD.md:199"], {"DOC-10", "TABLE-11", "SHOW-07"})
        shared = (("formula.insert", "DOC-10"), ("chart.insert", "TABLE-11"), ("show.chart", "SHOW-07"))
        for action, key in shared:
            self.assertIn(key, self.replacements["op." + action]["requirements"].split("|"))

    def test_shared_command_origin_is_not_three_application_results(self):
        entry = commands()["op.comment.insert"]
        sites = baseline("names.csv", "uno")[entry["uno"]]["code"].split("|")
        self.assertEqual(
            {path.split("/")[1] for path in sites if path.startswith("apps/")},
            {"ely-doc", "ely-table", "ely-show"},
        )
        insertion = self.replacements["op.comment.insert"]
        self.assertEqual(insertion["before"]["app"], "doc")
        self.assertEqual(insertion["observe"]["comments"][0]["anchor"], insertion["before"]["selection"])
        note = self.replacements["op.note.show"]
        self.assertEqual(note["before"]["app"], "table")
        self.assertIn("cell", note["before"])
        remark = self.replacements["op.remark.edit"]["before"]
        self.assertEqual(remark["ids"][remark["remarks"][0]["part"]], remark["active"])

    def test_replacement_and_sdk_and_desktop_require_distinct_cases(self):
        source = self.requirements["SHOW-09"]
        self.assertEqual(source["host"], "PRD.md:313")
        self.assertIn("two_fields_sent_before_a_read_both_land", source["tests"].split("|"))
        for operation in ("animation.add", "animation.change", "slide.transition"):
            self.assertIn("op." + operation, self.replacements)
            row = self.replacements["op." + operation]
            self.assertEqual(row["line"], "102")
            self.assertIn("SHOW-09", row["requirements"].split("|"))
            self.assertIn("POST_UNO", row["wire"].split("|"))
        add = self.replacements["op.animation.add"]
        preset = json.loads(add["input"]["args"][0])["preset"]
        self.assertEqual(preset, add["observe"]["effects"][0]["preset"])
        required = {
            f"authoring.{surface}.{feature}"
            for surface in ("sdk", "desktop")
            for feature in ("path", "easing", "trigger")
        }
        self.assertEqual(self.authoring.keys(), required)
        self.assertTrue(self.authoring.keys().isdisjoint(self.replacements))
        self.assertTrue(self.authoring.keys().isdisjoint(cases("active")))
        for key, row in self.authoring.items():
            with self.subTest(case=key):
                self.assertEqual((row["line"], row["requirements"]), ("114", "SHOW-09"))
                self.assertEqual((row["wire"], row["methods"]), ("-", "-"))
                self.assertEqual(row["before"]["product"], "S06")
                self.assertEqual(row["before"]["article"], 339 if key.endswith(".trigger") else 338)
                self.assertEqual(set(row["failure"]), {"input", "observe"})
                failure = row["failure"]
                self.assertTrue(failure["input"])
                self.assertNotEqual(row["input"], failure["input"])
                self.assertNotEqual(row["observe"], failure["observe"])
                for field in ("title_effects", "main_click_target", "revision"):
                    self.assertEqual(failure["observe"][field], row["before"][field])
                self.assertEqual(failure["observe"]["created"], [])

    def test_sdk_and_desktop_inputs_match_the_deck_and_share_the_saved_timing(self):
        with ZipFile(BytesIO(presentation(video(), overlays()))) as source:
            deck = ET.fromstring(source.read("ppt/presentation.xml"))
            slide = ET.fromstring(source.read("ppt/slides/slide1.xml"))
        slide_id = int(deck.find(".//{*}sldId").get("id"))
        title, = [s for s in slide.findall(".//{*}sp") if s.find(".//{*}ph[@type='title']") is not None]
        title_id = int(title.find(".//{*}cNvPr").get("id"))
        bounds = [
            int(title.find(".//{*}" + tag).get(attr))
            for tag, attr in (("off", "x"), ("off", "y"), ("ext", "cx"), ("ext", "cy"))
        ]
        main = int(slide.find(".//{*}animEffect//{*}spTgt").get("spid"))
        self.assertNotEqual(title_id, main)
        for feature in ("path", "easing", "trigger"):
            with self.subTest(feature=feature):
                sdk = self.authoring["authoring.sdk." + feature]
                desktop = self.authoring["authoring.desktop." + feature]
                source = self.replacements["host.show.layers"]["before"]["source"]
                self.assertEqual(sdk["before"]["source"], source)
                for row in (sdk, desktop):
                    before = row["before"]
                    targets = before["slide"], before["title"], before["main_click_target"]
                    self.assertEqual(targets, (slide_id, title_id, main))
                    self.assertEqual(before["title_emu"], bounds)
                change = "add_motion" if feature == "path" else "set_motion"
                self.assertEqual(set(sdk["input"]), {change, "save_as", "reopen"})
                effect = sdk["input"][change]
                self.assertEqual(effect["target"], title_id)
                if change == "set_motion":
                    setup = sdk["before"]["prepare"]["add_motion"]
                    self.assertEqual(sdk["before"]["title_effects"], [setup])
                    self.assertNotEqual(effect, setup)
                self.assertNotEqual(effect, sdk["failure"]["input"][change])
                self.assertEqual(sdk["observe"]["undo_steps"], 1)
                self.assertEqual(sdk["input"]["save_as"], sdk["input"]["reopen"])
                self.assertEqual(sdk["input"]["save_as"], desktop["before"]["source"])
                self.assertEqual(sdk["observe"]["title_effects"], [effect])
                self.assertEqual(sdk["observe"]["reopened_title_effects"], [effect])
                self.assertEqual(desktop["before"]["title_effects"], [effect])
                actions, seen = desktop["input"], desktop["observe"]
                self.assertEqual(
                    set(actions), {"display", "preview", "slideshow", "save_as", "reopen", "export_pdf"}
                )
                self.assertEqual(actions["display"], slide_id)
                self.assertEqual(seen["display_title_emu"], bounds)
                self.assertEqual(actions["preview"], actions["slideshow"])
                self.assertEqual(seen["preview"], seen["slideshow"])
                self.assertEqual(seen["preview_history_delta"], 0)
                self.assertEqual(actions["save_as"], actions["reopen"])
                self.assertEqual(desktop["failure"]["input"], {"save_as": actions["save_as"], "writable": False})
                self.assertEqual(seen["reopened_title_effects"], [effect])
                self.assertEqual(seen["reopened_main_click_target"], main)
                self.assertEqual(actions["export_pdf"]["slides"], [slide_id])
                self.assertEqual(seen["pdf"], {"pages": 1, "title_text": LABELS["show_first"]})
                trace = seen["slideshow"]
                self.assertEqual(actions["slideshow"]["sample_ms"], [0, 250, 500, 750, 1000])
                self.assertEqual(effect["duration_ms"], 1000)
                self.assertEqual(effect["line_delta_emu"], [609600, 0])
                self.assertEqual(trace["title_y_emu"], bounds[1])
                linear = [bounds[0] + step * 152400 for step in range(5)]
                if feature == "easing":
                    self.assertEqual((effect["accel_pct"], effect["decel_pct"]), (50, 50))
                    linear[1] = {"gt": linear[0], "lt": linear[1]}
                    linear[3] = {"gt": linear[3], "lt": linear[4]}
                self.assertEqual(trace["title_x_emu"], linear)
                if feature == "trigger":
                    self.assertEqual(effect["start"], "object_click")
                    self.assertEqual(effect["trigger"], actions["slideshow"]["click"])
                    self.assertEqual(effect["trigger"], title_id)
                    self.assertEqual(trace["main_clicks"], 0)
                    self.assertEqual(trace["visible_at_1000_ms"], [title_id])
                    self.assertEqual(trace["main_clicks_at_1600_ms"], 1)
                    self.assertEqual(trace["visible_at_1600_ms"], [title_id, main])
                else:
                    self.assertEqual(effect["start"], "with_previous")
                    self.assertEqual(trace["main_clicks"], 1)
