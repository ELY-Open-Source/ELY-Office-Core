import csv
import unittest
from pathlib import Path

from baseline import ipc


ROOT = Path(__file__).resolve().parent / "baseline"
LOK = "crates/ely-lok/src/"
TAGS = """
BUILD_ID LOAD DOC_SIZE SAVE_AS CLOSE_DOC SHUTDOWN VERIFY POST_MOUSE
RUN_MACRO POST_KEY PAINT_TILE EVENTS POST_UNO POST_TEXT COPY PASTE CUT VALUES
PAGES GRAPHIC EXPORT_PDF SHEETS SHOW_SHEET VISIBLE_AREA SELECTION_TEXT SET_AUTHOR
COMPLETE_FUNCTION IMPORT EXPORT_TEXT PAINT_PART SLIDE_LAYERS EXPECT REVISION
SLIDE_LAYER TURN WAIT HELLO RELEASE READ_ONLY SLIDE_IDS SHOWN PAGE DELETE_READ
TIMED_WAITS SET_FONT_PICKS OK ERR
""".split()
LOCAL = {"is_sheet", "is_deck", "newer_than"}
PROBES = {"snapshot_probed", "snapshot_held"}
STORE = {"save_as", "export_plain", "save_owned", "save_closing", "snapshot"} | PROBES


def _load(name):
    with (ROOT / name).open(encoding="utf-8", newline="") as source:
        return list(csv.reader(source, strict=True))


class IpcBaseline(unittest.TestCase):
    def setUp(self):
        self.wire = _load("wire.csv")
        self.methods = _load("methods.csv")
        ipc._validate(self.wire, self.methods)

    def test_wire_numbers_roles_and_direction(self):
        ids = [*range(1, 9), *range(10, 47), 100, 101]
        self.assertEqual([(int(r[1]), r[2]) for r in self.wire[1:]], list(zip(ids, TAGS)))
        for version, _, tag, kind, direction, dev, condition, wire_at, *_ in self.wire[1:]:
            self.assertEqual((version, wire_at), ("18", LOK + "ipc.rs:66"))
            if tag in {"EVENTS", "WAIT"}:
                self.assertEqual(kind, "notification")
            elif tag in {"OK", "ERR"}:
                self.assertEqual(kind, "response")
            else:
                self.assertEqual(kind, "request")
            outbound = tag in {"OK", "ERR", "EVENTS"}
            self.assertEqual(direction, "worker_to_client" if outbound else "client_to_worker")
            restricted = tag in {"RUN_MACRO", "DELETE_READ", "TIMED_WAITS"}
            self.assertEqual(dev, "1" if restricted else "0")
            if restricted:
                self.assertIn("dev+debug_assertions", condition.split("|"))

    def test_callbacks_and_conditional_dispatch(self):
        wire = {r[2]: dict(zip(self.wire[0], r)) for r in self.wire[1:]}
        for tag, sent, received in (
            ("EVENTS", "worker/events.rs:21", "client/frames.rs:128"),
            ("WAIT", "client/wait.rs:52", "worker/waits.rs:20"),
            ("HELLO", "endpoint.rs:400", "endpoint.rs:271"),
            ("RELEASE", "client/idle.rs:49", "worker.rs:516"),
            ("SHUTDOWN", "client.rs:547", "worker.rs:178"),
        ):
            self.assertEqual(wire[tag]["sent_at"], LOK + sent)
            self.assertEqual(wire[tag]["received_at"], LOK + received)
        for tag, site in (
            ("EVENTS", "events.rs:360"), ("EVENTS", "client/frames.rs:130"),
            ("WAIT", "worker.rs:117"), ("WAIT", "worker/messages.rs:117"),
            ("WAIT", "worker/unipoll.rs:53"), ("HELLO", "endpoint.rs:281"),
            ("RELEASE", "endpoint.rs:311"), ("SAVE_AS", "worker/save.rs:125"),
            ("RUN_MACRO", "worker.rs:237"), ("DELETE_READ", "worker.rs:242"),
            ("TIMED_WAITS", "worker.rs:246"), ("SLIDE_LAYER", "client/doc.rs:302"),
        ):
            self.assertIn(LOK + site, wire[tag]["condition_at"].split("|"))
        self.assertEqual(wire["SAVE_AS"]["condition"], "snapshot_probe:dev+debug_assertions")
        self.assertIn("client:cfg_test", wire["TIMED_WAITS"]["condition"])
        self.assertEqual(wire["REVISION"]["condition"], "client:cfg_view")
        for tag in ("OK", "ERR"):
            self.assertIn(LOK + "client.rs:478", wire[tag]["condition_at"].split("|"))
            self.assertIn(LOK + "client.rs:557", wire[tag]["condition_at"].split("|"))

    def test_all_doc_methods_and_private_routes(self):
        direct = """
        sheets slide_ids visible_area selection_text complete_function show_sheet
        pages paint_tile paint_part export_text export_pdf
        """.split()
        expected = {name: name.upper() for name in direct}
        expected.update(dict.fromkeys(LOCAL, ""))
        expected.update(dict.fromkeys(STORE, "SAVE_AS"))
        expected.update(size="DOC_SIZE", size_at="DOC_SIZE", set_read_only="READ_ONLY",
                        slide_layers="SLIDE_LAYERS|SLIDE_LAYER")
        self.assertEqual({r[0]: r[2] for r in self.methods[1:]}, expected)
        for name, kind, _, helpers, _, route, condition, proof in self.methods[1:]:
            if name in LOCAL:
                self.assertEqual((kind, helpers, condition, proof), ("local", "", "", ""))
                continue
            self.assertEqual(kind, "test" if name in PROBES else "worker")
            self.assertIn(LOK + "client.rs:407", proof.split("|"))
            if name.startswith("snapshot"):
                self.assertEqual(helpers, "stoppable|store")
            elif name in STORE:
                self.assertEqual(helpers, "store")
            elif name == "slide_layers":
                self.assertEqual(helpers, "slide_layer")
                self.assertIn(LOK + "client/doc.rs:319", route.split("|"))
            else:
                self.assertEqual(helpers, "")
            if name in STORE:
                self.assertIn(LOK + "client/doc.rs:436", route.split("|"))

    def test_evidence_points_to_source_lines(self):
        for rows in (self.wire, self.methods):
            for row in rows[1:]:
                for key, value in zip(rows[0], row):
                    if key.endswith("_at") and value:
                        for ref in value.split("|"):
                            self.assertRegex(ref, r"^crates/ely-lok/src/[a-z_/]+\.rs:[1-9]\d*$")

    def test_missing_rows_and_conflicting_links_are_rejected(self):
        for rows in (self.wire, self.methods):
            saved = rows.pop()
            with self.assertRaises(ValueError):
                ipc._validate(self.wire, self.methods)
            rows.append(saved)
        for rows, name, field, value in (
            (self.wire, "BUILD_ID", "wire", "17"),
            (self.wire, "LOAD", "number", "1"),
            (self.wire, "LOAD", "tag", "BUILD_ID"),
            (self.wire, "LOAD", "received_at", ""),
            (self.wire, "RUN_MACRO", "dev_only", "0"),
            (self.wire, "EVENTS", "direction", "client_to_worker"),
            (self.methods, "is_deck", "method", "is_sheet"),
            (self.methods, "sheets", "tags", "DOC_SIZE"),
            (self.methods, "slide_layers", "tags", "SLIDE_LAYERS"),
            (self.methods, "snapshot_probed", "kind", "worker"),
        ):
            with self.subTest(name=name, field=field, value=value):
                key = rows[0].index("tag" if rows is self.wire else "method")
                row, = (r for r in rows[1:] if r[key] == name)
                column = rows[0].index(field)
                old, row[column] = row[column], value
                with self.assertRaises(ValueError):
                    ipc._validate(self.wire, self.methods)
                row[column] = old
