import re
import unittest

from baseline import BASE, MAP, source
from replay import ROOT, baseline, cases


class HostObligations(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = (ROOT / "lok.tsv").read_bytes()
        cls.header, *rows = source.git_lines(cls.data.decode("utf-8"))
        cls.rows = [row.split("\t") for row in rows]
        cls.index = {row[0]: dict(zip(cls.header.split("\t"), row)) for row in cls.rows}
        cls.active = cases("active")
        cls.pending = {**cases("behaviors"), **cases("document"), **cases("sheets_slides")}

    def test_group_order_and_physical_source_lines(self):
        self.assertEqual(BASE, "b5ba82aaec06cf998e4731b5cd3c209e4f0bc005")
        requirements = baseline("requirements.csv", "id")
        line = (ROOT.parents[1] / "PRD.md").read_bytes().decode("utf-8").split("\n")[111]
        groups = re.findall(r"LOK-\d{2}(?:、LOK-\d{2})*", line)
        labels = ["lifecycle", "commands", "rendering", "input", "storage"]
        self.assertEqual(len(groups), len(labels))
        expected = [[key, group] for group, ids in zip(labels, groups) for key in ids.split("、")]
        self.assertEqual([row[:2] for row in self.rows], expected)
        self.assertEqual(len(self.rows), 12)
        self.assertEqual(set(self.index), {f"LOK-{n:02d}" for n in range(1, 13)})
        for key, row in self.index.items():
            with self.subTest(id=key):
                number = int(key[-2:])
                self.assertEqual(row["host"], f"PRD.md:{204 + number}")
                self.assertEqual(row["map"], f"docs/test-map.md:{30 + number}")
                self.assertEqual(row["host"], requirements[key]["host"])
                self.assertEqual(row["map"], requirements[key]["map"])
                self.assertIn("PRD.md:112", requirements[key]["core"].split("|"))

    def test_each_obligation_keeps_desktop_checks_pending(self):
        self.assertNotIn(b"\r", self.data)
        self.assertTrue(self.data.endswith(b"\n"))
        fields = "id group host map obligations partial_replay pending_replay gaps desktop_pending"
        self.assertEqual(self.header.split("\t"), fields.split())
        for row in self.rows:
            with self.subTest(id=row[0]):
                self.assertEqual(len(row), len(fields.split()))
                for field, value in zip(fields.split()[4:], row[4:]):
                    if field in ("partial_replay", "pending_replay") and value == "-":
                        continue
                    tokens = value.split("|")
                    self.assertEqual(len(set(tokens)), len(tokens))
                    for token in tokens:
                        self.assertRegex(token, r"^[a-z][a-z0-9._/-]+$")

    def test_only_matching_process_and_sdk_cases_count_as_partial(self):
        for key, row in self.index.items():
            with self.subTest(id=key):
                active = {name for name, case in self.active.items()
                          if key in case["requirements"].split("|")}
                self.assertEqual(set(row["partial_replay"].split("|")), active or {"-"})
                for name in active:
                    self.assertTrue(name.startswith(("process.", "sdk.")))
                    self.assertTrue(self.active[name]["failure"]["reject"])
                if key in ("LOK-11", "LOK-12"):
                    self.assertEqual(row["pending_replay"], "-")
                    continue
                for name in row["pending_replay"].split("|"):
                    self.assertTrue(name.startswith(("host.", "op.")))
                    self.assertIn(key, self.pending[name]["requirements"].split("|"))

    def linked(self, number, name):
        self.assertIn(name, self.index[f"LOK-{number:02d}"]["pending_replay"].split("|"))
        return self.pending[name]

    def test_package_isolation_and_close_scope(self):
        startup = self.linked(1, "host.start.negotiate")
        self.assertEqual(startup["observe"]["build"], startup["before"]["build"])
        self.assertFalse(startup["failure"]["observe"]["ready"])
        self.assertIn("installed_profile_access", self.index["LOK-01"]["gaps"].split("|"))
        close = self.linked(10, "host.start.close_one")
        self.assertEqual(set(close["observe"]["released"]), {"s1.document", "s1.view", "s1.tiles", "s1.files"})
        for branch in (close, close["failure"]):
            self.assertEqual(branch["observe"]["live_sessions"], ["s2"])

    def test_resident_workers_cover_memory_boundaries_and_do_not_replace_login_tests(self):
        policy = self.active["process.resident_policy"]
        gib = 1 << 30
        self.assertEqual(policy["input"]["memory_bytes"], [4 * gib - 1, 4 * gib, 8 * gib, 8 * gib + 1])
        last = policy["before"]["last_used"]
        self.assertEqual(policy["observe"]["ready"], [[], [last], [last], policy["before"]["installed"]])
        self.assertNotIn(policy["failure"]["input"]["uninstalled"], policy["before"]["installed"])
        adoption = self.active["process.resident_adoption"]
        self.assertTrue(adoption["input"]["hold_login"])
        self.assertEqual(adoption["observe"]["while_pending"], "on_demand")
        self.assertGreater(adoption["input"]["concurrent_opens"], adoption["observe"]["adoptions"])
        self.assertEqual(adoption["observe"]["replenishments"], 1)
        self.assertEqual(adoption["failure"]["input"]["mismatch"], ["protocol", "build"])
        retirement = self.active["process.resident_retirement"]
        self.assertTrue(retirement["observe"]["cancelled_refill"])
        self.assertEqual(retirement["observe"]["ready_after_logout"], [])
        self.assertEqual(retirement["input"]["events"], [
            "memory_pressure", "clear_pressure", "app_exit", "upgrade", "uninstall", "logout",
        ])
        for number in (1, 10):
            host = self.linked(number, "host.start.takeover")
            self.assertTrue(host["before"]["idle_endpoint"])
            self.assertIn("checker_eof", host["input"]["steps"])

    def test_instance_checks_preserve_generation_and_document_boundaries(self):
        cases = {k: v for k, v in self.active.items() if k.startswith("process.instance_")}
        self.assertEqual(set(cases), {f"process.instance_{name}" for name in (
            "queues", "recovery", "isolation", "batch"
        )})
        for row in cases.values():
            self.assertEqual(row["requirements"], "LOK-10")
            self.assertEqual(len(row["failure"]["input"]) if isinstance(row["failure"]["input"], list) else 1,
                             len(row["failure"]["reject"]) if isinstance(row["failure"]["reject"], list) else 1)
        queues = cases["process.instance_queues"]
        self.assertEqual(queues["observe"]["order"], [1, 2, 1])
        self.assertEqual(queues["observe"]["cancelled"], queues["input"]["queue_limit"] - 2)
        recovery = cases["process.instance_recovery"]
        self.assertEqual(recovery["before"], {"documents": 100, "instances": 2})
        for name in ("affected", "restored", "cancelled"):
            self.assertEqual(recovery["observe"][name], recovery["before"]["documents"])
        self.assertEqual(recovery["observe"]["workers_per_instance"], 1)
        self.assertEqual(recovery["failure"], {
            "input": ["expired_ticket", "unbound_session"],
            "reject": ["not_current", "InvalidHandle"], "keep": "confirmed_only",
        })
        isolation = cases["process.instance_isolation"]
        self.assertEqual(isolation["input"]["stop_during_restore"], isolation["observe"]["isolated"] * 2)
        self.assertEqual(isolation["failure"]["reject"], "Corrupt")
        batch = cases["process.instance_batch"]
        self.assertTrue(batch["observe"]["separate_pid"])
        self.assertEqual(batch["observe"]["batch_documents"], 1)
        self.assertEqual(batch["failure"]["reject"], ["ResourceLimit", "Unsupported", "ResourceLimit"])
        self.assertIn("host.start.close_one", self.index["LOK-10"]["pending_replay"].split("|"))

    def test_commands_state_and_dialogs(self):
        callbacks = baseline("callbacks.csv", "kind")
        for kind in ("STATE", "RESULT", "SELECTION", "GRAPHIC", "WINDOW", "JSDIALOG"):
            self.assertTrue(callbacks[kind]["handled_at"])
        for entry, state in (("menu", "enabled"), ("toolbar", "mixed"),
                             ("shortcut", "failed"), ("context_menu", "disabled")):
            case = self.linked(2, f"host.command.{entry}.{state}")
            self.assertEqual(case["input"]["entry"], entry)
            self.assertIn("EVENTS", case["wire"].split("|"))
            branch = case["failure"] if state == "failed" else case
            self.assertEqual(branch["observe"]["state"], state)
        registry = baseline("commands.csv", "id")
        for action in ("format.font", "format.size", "format.style", "edit.undo"):
            case = self.linked(5, "op." + action)
            self.assertEqual(len(case["input"]["args"]), int(registry[action]["value_count"]))
            self.assertEqual(case["observe"]["check"], registry[action]["check"])
        self.assertFalse(self.linked(5, "host.save.save_closing")["observe"]["dirty"])
        self.assertEqual(self.linked(8, "host.query.chart")["failure"]["observe"]["native_dialogs"], 0)
        self.assertIn("reply_parent", self.linked(8, "host.query.review")["observe"])
        self.assertIn("landscape", self.linked(8, "op.page.setup")["observe"])
        self.assertIn("dialog_ownership", self.index["LOK-08"]["gaps"].split("|"))

    def test_registration_and_script_authorization_do_not_prove_open_policy_or_platforms(self):
        policy = self.index["LOK-11"]
        self.assertEqual(set(policy["obligations"].split("|")), {
            "no_macro_execution", "no_automatic_external_refresh",
            "show_macro_status", "show_external_link_status",
        })
        self.assertTrue(self.pending["host.script.authorization"]["input"]["click_run"])
        self.assertEqual(policy["partial_replay"], "process.reject_run_macro")
        self.assertEqual(set(policy["gaps"].split("|")), {"open_with_macros_and_links", "post_open_status"})
        mapping = self.index["LOK-12"]
        self.assertIn(MAP, mapping["gaps"].split("|"))
        self.assertEqual(set(mapping["desktop_pending"].split("|")), {
            "trace_feature_to_interface", "windows-x86_64", "macos-arm64",
            "macos-x86_64", "linux-x86_64", "linux-arm64",
        })

    def test_local_paint_and_input_share_coordinates(self):
        self.assertTrue(baseline("callbacks.csv", "kind")["INVALIDATE_TILES"]["handled_at"])
        seams = self.linked(3, "host.paint.seams")
        failure = seams["failure"]
        self.assertEqual(failure["observe"]["visible_revision"], failure["input"]["edit_revision"])
        self.assertEqual(failure["observe"]["applied_old_tiles"], 0)
        self.assertEqual(failure["observe"]["untouched_tiles_repainted"], 0)
        self.assertGreater(len(set(self.linked(4, "host.paint.seams")["input"]["screens_dpi"])), 1)
        scroll = self.linked(4, "host.paint.frozen_rtl")
        self.assertEqual(scroll["observe"]["hit"], scroll["observe"]["cursor_cell"])
        x, y, width, height = scroll["observe"]["selection_px"]
        px, py = scroll["input"]["click_px"]
        self.assertTrue(x <= px < x + width and y <= py < y + height)
        pointer = self.linked(4, "host.input.pointer")
        selected = slice(*pointer["observe"]["range"])
        self.assertEqual(pointer["observe"]["selection"], pointer["before"]["text"][selected])

    def test_cpu_replay_keeps_the_document_and_desktop_probes_separate(self):
        case = self.active["sdk.cpu_tiles"]
        full = self.linked(3, "host.paint.seams")
        self.assertNotIn("source", case["before"])
        self.assertEqual(full["before"]["source"], "contract.docx")
        self.assertEqual(case["before"]["tile_twips"], full["input"]["tile_twips"])
        self.assertEqual(case["observe"]["tile_px"], full["input"]["tile_px"])
        self.assertEqual(case["input"]["system_percent"], [100, 125, 150, 200])
        x, y, w, h = case["before"]["ellipse_twips"]
        edge = case["before"]["tile_twips"]
        self.assertLess(x, edge)
        self.assertGreater(x + w, edge)
        self.assertLessEqual(y + h, edge)
        self.assertEqual(case["observe"]["mismatched_bytes"], 0)
        self.assertTrue(case["observe"]["ink_per_tile"])
        self.assertTrue(case["observe"]["hits_both_sides"])
        self.assertEqual(case["failure"]["reject"], "StaleFrame")
        self.assertIn("invalidation_region_trace", self.index["LOK-03"]["gaps"])

    def test_frozen_replay_uses_the_same_rtl_geometry_as_the_host_case(self):
        case = self.active["sdk.frozen_rtl"]
        full = self.linked(4, "host.paint.frozen_rtl")
        for key in ("cell_px", "viewport_px"):
            self.assertEqual(case["before"][key], full["before"][key])
        self.assertTrue(case["before"]["rtl"])
        self.assertEqual(case["before"]["frozen_cells"], [1, 1])
        self.assertEqual(full["before"]["freeze"], "B2")
        self.assertEqual(case["input"], full["input"])
        self.assertEqual(case["observe"]["selection_px"], full["observe"]["selection_px"])
        row, col = case["observe"]["hit_row_column"]
        self.assertEqual(chr(65 + col) + str(row + 1), full["observe"]["hit"])
        self.assertTrue(case["observe"]["ink_at_click"])
        self.assertEqual(case["failure"]["input"]["arriving_tile_scroll"],
                         full["failure"]["input"]["arriving_tile_scroll"])
        self.assertEqual(case["failure"]["reject"], "StaleFrame")
        self.assertIn("live_dpi_switch", self.index["LOK-04"]["gaps"])

    def test_payload_transfer_and_composition(self):
        formats = {"text": "text/plain", "html": "text/html", "rtf": "text/rtf", "png": "image/png", "range": "range"}
        for kind, payload in formats.items():
            case = self.linked(6, "host.clipboard.paste_" + kind)
            self.assertEqual(case["input"]["copy"], payload)
            self.assertEqual(case["input"]["paste"], payload)
            self.assertTrue(case["observe"]["pasted"])
            self.assertTrue(case["failure"]["observe"]["rejected"])
        ime = self.linked(7, "host.input.ime")
        self.assertGreater(len(ime["input"]["preedit"]), 1)
        self.assertEqual(ime["observe"]["committed_once"], ime["before"]["committed"] + ime["input"]["commit"])
        self.assertTrue(ime["failure"]["input"]["cancel"])
        self.assertTrue(ime["failure"]["observe"]["late_commit_discarded"])
        self.assertTrue(self.linked(7, "host.input.ime_focus")["failure"]["observe"]["discarded"])

    def test_failed_save_or_export_cannot_publish_success(self):
        for method in ("save_as", "save_owned", "save_closing"):
            case = self.linked(9, "host.save." + method)
            rejected = case["failure"]["observe"]
            self.assertTrue(rejected["rejected"])
            self.assertEqual(rejected["save_point"], case["before"]["save_point"])
        for kind in ("sheet", "pdf_review"):
            case = self.linked(9, "host.output." + kind)
            self.assertEqual(case["failure"]["observe"]["published"], [])
        self.assertEqual(set(self.index["LOK-09"]["gaps"].split("|")), {"unsupported_filters", "filter_error_codes"})
