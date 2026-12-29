import io
import unittest
import xml.etree.ElementTree as ET
from itertools import product
from zipfile import ZipFile

from fixtures.presentation import presentation
from fixtures.show_input import overlays, video
from fixtures.workbook import ROWS
from replay import baseline, cases


class HostBehaviorCases(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = cases("behaviors")
        cls.rows = cls.cases.values()

    def test_complete_inputs_and_rejection_observations(self):
        self.assertEqual({int(row["line"]) for row in self.rows}, set(range(97, 109)))
        for row in self.rows:
            with self.subTest(case=row["id"]):
                self.assertRegex(row["id"], r"^host\.[a-z0-9._]+$")
                self.assertEqual(set(row["failure"]), {"input", "observe"})
                for branch in (row, row["failure"]):
                    for field in ("input", "observe"):
                        self.assertIsInstance(branch[field], dict)
                        self.assertTrue(branch[field])
                self.assertNotEqual(row["input"], row["failure"]["input"])
                self.assertNotEqual(row["observe"], row["failure"]["observe"])

    def test_methods_and_tags_match_the_pinned_baseline(self):
        tags = baseline("wire.csv", "tag")
        methods = baseline("methods.csv", "method")
        used, called, probes = set(), set(), set()
        for row in self.rows:
            with self.subTest(case=row["id"]):
                wire = set(row["wire"].split("|"))
                used.update(wire)
                for name in row["methods"].split("|"):
                    if name == "-":
                        continue
                    called.add(name)
                    method = methods[name]
                    if method["kind"] == "test":
                        probes.add(name)
                        self.assertTrue(row["before"]["cfg_test"])
                        self.assertTrue(row["before"]["debug_assertions"])
                        self.assertEqual(row["before"]["worker_mode"], "dev")
        self.assertEqual(used, {name for name, tag in tags.items() if tag["dev_only"] == "0"})
        self.assertEqual(called, methods.keys())
        self.assertEqual(probes, {"snapshot_probed", "snapshot_held"})

    def test_slide_replay_uses_source_ids_and_media_geometry(self):
        with ZipFile(io.BytesIO(presentation(video(), overlays()))) as deck:
            listing = ET.fromstring(deck.read("ppt/presentation.xml"))
            slide = ET.fromstring(deck.read("ppt/slides/slide1.xml"))
        ids = [int(node.get("id")) for node in listing.findall(".//{*}sldId")]
        navigation = self.cases["host.navigation.slides"]
        self.assertEqual(navigation["before"]["slide_ids"], ids)
        self.assertEqual(navigation["observe"]["orders"][-1], ids)
        self.assertEqual(self.cases["host.output.handouts"]["observe"]["handout_slides"], [ids])
        layers = self.cases["host.show.layers"]
        animation = slide.find(".//{*}animEffect")
        self.assertEqual(layers["before"]["duration_ms"], int(animation.find(".//{*}cTn").get("dur")))
        self.assertEqual(layers["before"]["animation_object"], int(animation.find(".//{*}spTgt").get("spid")))
        picture = slide.find(".//{*}pic")
        self.assertEqual(layers["before"]["media_object"], int(picture.find(".//{*}cNvPr").get("id")))
        offset = picture.find(".//{*}xfrm/{*}off")
        size = picture.find(".//{*}xfrm/{*}ext")
        self.assertEqual(layers["observe"]["media_bounds_emu"], [
            int(offset.get("x")), int(offset.get("y")), int(size.get("cx")), int(size.get("cy"))
        ])
        preflight = self.cases["host.query.preflight"]
        target = [ids[0], layers["before"]["media_object"]]
        self.assertEqual(preflight["observe"]["jump_target"], target)
        self.assertEqual(preflight["before"]["unavailable_media"], target[1:])
        self.assertTrue(preflight["failure"]["observe"]["stale"])
        self.assertFalse(preflight["failure"]["observe"]["jumped"])
        disconnected = self.cases["host.show.presenter"]["failure"]["observe"]
        self.assertTrue(disconnected["paused"])
        self.assertEqual(disconnected["private_pixels_on_audience"], 0)

    def test_rtl_hit_test_and_late_tile_contract(self):
        grid = self.cases["host.paint.frozen_rtl"]
        width, height = grid["before"]["cell_px"]
        viewport, _ = grid["before"]["viewport_px"]
        x, y = grid["input"]["click_px"]
        dx, dy = grid["input"]["scroll_cells"]
        index = (viewport - x - 1) // width
        row = y // height
        self.assertEqual(grid["observe"]["hit"], chr(ord("A") + index + dx) + str(row + dy + 1))
        self.assertEqual(grid["observe"]["selection_px"], [
            viewport - (index + 1) * width, row * height, width, height
        ])
        late = self.cases["host.paint.seams"]["failure"]
        self.assertEqual(late["observe"]["visible_revision"], max(late["input"]["deliver_order"]))
        self.assertEqual(late["observe"]["applied_old_tiles"], 0)

    def test_each_command_surface_checks_all_states(self):
        registry = baseline("commands.csv", "id")
        surfaces = {"menu", "toolbar", "shortcut", "context_menu"}
        states = {"enabled", "disabled", "mixed", "read_only", "failed"}
        matrix = set()
        for row in self.rows:
            if row["line"] != "102":
                continue
            entry = row["input"]["entry"]
            failure = row["failure"]
            self.assertEqual(failure["input"]["entry"], entry)
            self.assertEqual(failure["input"]["action"], row["input"]["action"])
            action = row["input"]["action"]
            if entry == "context_menu":
                self.assertEqual(action, "cut")
                self.assertLessEqual({"COPY", "CUT"}, set(row["wire"].split("|")))
            else:
                self.assertEqual(action, "format.highlight" if entry == "toolbar" else "format.bold")
                self.assertIn(action, registry)
                self.assertIn("POST_UNO", row["wire"].split("|"))
            if entry == "shortcut":
                for request in (row["input"], failure["input"]):
                    self.assertEqual((request["binding"], request["modifier"], request["key"]),
                                     ("FormatBold", "secondary", "b"))
            state = row["observe"]["state"]
            if failure["observe"].get("state") == "failed":
                self.assertEqual(state, "enabled")
                self.assertTrue(failure["observe"]["reason"])
                state = "failed"
            if state == "mixed":
                self.assertEqual(failure["observe"]["applied_state_updates"], 0)
            else:
                self.assertEqual(failure["observe"]["history_delta"], 0)
                self.assertEqual(failure["observe"]["text"], row["before"]["text"])
            matrix.add((entry, state))
        self.assertEqual(matrix, set(product(surfaces, states)))

    def test_save_modes_keep_distinct_buffer_history_and_ownership(self):
        rows = {r["methods"]: r for r in self.rows if r["line"] == "105"}
        self.assertEqual(set(rows), {"save_as", "save_owned", "save_closing"})
        base = rows["save_as"]["before"]
        self.assertEqual((base["disk"]["A.xlsx"], base["committed"], base["draft"]), (1, 2, "3"))
        for name, row in rows.items():
            with self.subTest(method=name):
                self.assertEqual(row["before"], base)
                self.assertEqual(row["input"]["method"], name)
                saved = row["observe"]
                take = name != "save_as"
                close = name == "save_closing"
                self.assertEqual(saved["disk"], {"A.xlsx": 1, "B.xlsx": 3 if close else 2})
                self.assertEqual(saved["focus"], "sheet_grid" if close else "cell_editor")
                self.assertEqual(saved["draft"], None if close else "3")
                self.assertEqual(saved["dirty"], not close)
                self.assertEqual(saved["undo"], ["u11", "u12"] if close else ["u11"])
                self.assertEqual(saved["owner"], "B.xlsx" if take else "A.xlsx")
                self.assertEqual(saved["original_owned"], not take)
                point = saved["save_point"]
                self.assertEqual(point["path"], saved["owner"])
                self.assertEqual(point["value"], saved["disk"][saved["owner"]])
                self.assertEqual(point["revision"], {"save_as": 10, "save_owned": 11, "save_closing": 12}[name])
                failed = row["failure"]["observe"]
                self.assertTrue(failed["rejected"])
                for key in ("focus", "draft", "committed", "dirty", "undo", "redo", "owner",
                            "original_owned", "revision", "save_point"):
                    self.assertEqual(failed[key], base[key])
                self.assertEqual(failed["disk"], {"A.xlsx": 1, "B.xlsx": 99 if name == "save_owned" else None})

    def test_ime_and_clipboard_cases_keep_uncommitted_state_separate(self):
        ime = self.cases["host.input.ime"]
        start = ime["before"]["committed"]
        self.assertEqual(ime["input"]["preedit"], ["形式", "形势"])
        self.assertEqual(ime["observe"]["committed_once"], start + ime["input"]["commit"])
        self.assertEqual(ime["observe"]["after_undo"], start)
        self.assertEqual(ime["failure"]["observe"]["committed"], start)
        self.assertEqual(self.cases["host.clipboard.cut_write"]["failure"]["observe"]["text"], "R-17")
        stale = self.cases["host.clipboard.cut_revision"]["failure"]["observe"]
        self.assertEqual(stale["cells"], {"A1": 1, "B1": 2, "C2": 3})
        self.assertEqual(stale["deletes"], 0)
        formats = set()
        for name, row in self.cases.items():
            if name.startswith("host.clipboard.paste_"):
                formats.add(row["input"]["paste"])
                self.assertNotEqual(row["before"]["source"], row["before"]["target"])
                self.assertEqual(row["observe"]["undo_steps"], 1)
                self.assertEqual(row["observe"]["target_after_undo"], row["before"]["target_before"])
                self.assertEqual(row["failure"]["observe"]["target_undo_depth"], 0)
        self.assertEqual(formats, {"text/plain", "text/html", "text/rtf", "image/png", "range"})

    def test_structured_observations_match_workbook_values(self):
        chart = self.cases["host.query.chart"]["observe"]
        self.assertEqual(chart["categories"], [group for group, *_ in ROWS])
        self.assertEqual(chart["data"], [amount for *_, amount in ROWS])
        formula = self.cases["host.query.formula"]
        self.assertEqual(formula["observe"]["value"], ROWS[0][2] * formula["input"]["set"]["Data!B2"])
        totals = {}
        for group, _, _, amount in ROWS:
            totals[group] = totals.get(group, 0) + amount
        export = self.cases["host.output.sheet"]
        self.assertEqual(export["input"]["show_index"], export["before"]["sheets"].index("Pivot"))
        self.assertEqual(export["observe"]["rows_excluding_header"], [[k, v] for k, v in totals.items()])
        for row in self.rows:
            if row["line"] == "104":
                self.assertEqual(row["observe"]["pixel_reads"], 0)

    def test_template_ownership_and_merge_output_range(self):
        template = self.cases["host.start.template"]
        self.assertNotEqual(template["before"]["source"], template["input"]["target"])
        self.assertIsNone(template["observe"]["owner_on_open"])
        self.assertFalse(template["observe"]["source_changed"])
        failure = template["failure"]
        self.assertEqual(failure["input"]["target"], template["before"]["source"])
        self.assertFalse(failure["observe"]["source_changed"])
        self.assertEqual(failure["observe"]["written"], [])
        merge = self.cases["host.output.mail_merge"]
        projection = [[group, amount] for group, _, _, amount in ROWS]
        first, last = merge["input"]["records"]
        self.assertEqual(merge["observe"]["preview"], projection[merge["input"]["preview"] - 1])
        self.assertEqual(merge["observe"]["documents"], projection[first - 1:last])
        self.assertEqual(merge["observe"]["distinct_paths"], last - first + 1)
        for result in (merge["observe"], merge["failure"]["observe"]):
            self.assertEqual(result["mail_sent"], 0)
            self.assertFalse(result["source_changed"])

    def test_cancelled_outputs_leave_no_partial_publication(self):
        for row in self.rows:
            if row["line"] != "106":
                continue
            with self.subTest(case=row["id"]):
                before = row["before"]
                rejected = row["failure"]["observe"]
                self.assertEqual(rejected["published"], [])
                for key in ("owner", "save_point", "dirty", "revision"):
                    self.assertEqual(rejected[key], before[key])
                if "disk" in before:
                    self.assertEqual(rejected["disk"], before["disk"])
                else:
                    self.assertFalse(rejected["source_changed"])
                if row["methods"].startswith("snapshot"):
                    self.assertEqual(rejected["error"], "Interrupted")
                    self.assertEqual(rejected["undo_depth"], before["undo_depth"])

    def test_script_batches_preserve_formulas_and_concurrent_edits(self):
        for name in ("host.script.atomic", "host.script.formula"):
            row = self.cases[name]
            before, failure = row["before"], row["failure"]
            self.assertEqual(row["observe"]["after_one_undo"], "before")
            self.assertEqual(row["observe"]["undo_depth"], before["undo_depth"] + 1)
            self.assertEqual(failure["observe"]["B1"], before["B1"]["expression"])
            self.assertIsNone(failure["observe"]["C1"])
            self.assertEqual(failure["observe"]["widths"], before["widths"])
            self.assertEqual(failure["observe"]["bold"], before["bold"])
        stale = self.cases["host.script.atomic"]["failure"]
        edit = stale["input"]["interleaved_edit"]
        self.assertEqual(stale["observe"][edit["cell"]], edit["value"])
        self.assertEqual(stale["observe"]["extra_undo_steps"], 0)
        denied = self.cases["host.script.authorization"]["failure"]["observe"]
        self.assertEqual((denied["host_processes"], denied["snapshots_sent"]), (0, 0))
