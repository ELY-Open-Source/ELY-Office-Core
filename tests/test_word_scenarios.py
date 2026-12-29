import json
import unittest
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from struct import unpack
from xml.etree import ElementTree as ET
from zipfile import ZipFile
from zlib import crc32, decompress

from fixtures.office import LABELS
from fixtures.word import contract, headless
from make_scenarios import samples


W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
WP = "{http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing}"
A = "{http://schemas.openxmlformats.org/drawingml/2006/main}"
FIXTURES = Path(__file__).resolve().parent / "fixtures"


class WordScenarios(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.files = samples()
        cls.archive = ZipFile(BytesIO(cls.files["contract.docx"]))
        cls.addClassCleanup(cls.archive.close)
        cls.doc = ET.fromstring(cls.archive.read("word/document.xml"))
        cls.rels = ET.fromstring(cls.archive.read("word/_rels/document.xml.rels"))

    def test_deterministic_transitional_documents(self):
        for generate in (contract, headless):
            with self.subTest(document=generate.__name__):
                data = generate()
                self.assertEqual(data, generate())
                with ZipFile(BytesIO(data)) as archive:
                    self.assertIsNone(archive.testzip())
                    root, = ET.fromstring(archive.read("_rels/.rels"))
                    self.assertEqual(root.get("Type"), R + "/officeDocument")
                    self.assertEqual(ET.fromstring(archive.read(root.get("Target"))).tag, W + "document")

    def bookmarked_run(self, document, name):
        start, = document.findall(f".//{W}bookmarkStart[@{W}name='{name}']")
        parent, = [p for p in document.iter(W + "p") if start in p]
        offset = list(parent).index(start)
        run, end = parent[offset + 1:offset + 3]
        self.assertEqual(run.tag, W + "r")
        self.assertEqual(end.tag, W + "bookmarkEnd")
        self.assertEqual(end.get(W + "id"), start.attrib[W + "id"])
        return run

    def test_shared_headless_actions_and_stale_edit(self):
        case = json.loads((FIXTURES / "headless.json").read_text(encoding="utf-8"))
        self.assertEqual(case["entrypoints"], ["Rust", "C", "CLI"])
        source = self.files[case["source"]]
        self.assertEqual(sha256(source).hexdigest(), case["source_sha256"])
        with ZipFile(BytesIO(source)) as archive:
            doc = ET.fromstring(archive.read("word/document.xml"))
        edit, save, export = case["actions"]
        success = case["success"]
        self.assertEqual([a["id"] for a in case["actions"]], [1, 2, 3])
        self.assertEqual(success["current_revision"], case["expected_revision"])
        self.assertEqual(case["invariants"]["saved_revision"], case["expected_revision"])
        self.assertEqual(edit["edit"], "OrderNo")
        order = self.bookmarked_run(doc, edit["edit"])
        self.assertEqual(order.findtext(W + "t"), edit["from"])
        self.assertEqual((edit["from"], edit["to"]), ("R-17", "R-18"))
        self.assertEqual(success["copy"][edit["edit"]], edit["to"])
        self.assertEqual(success["pdf_selectable"], edit["to"])
        self.assertEqual(Path(save["save_copy"]).suffix, ".docx")
        self.assertEqual(Path(export["export_pdf"]).suffix, ".pdf")
        self.assertNotIn(save["save_copy"], self.files)
        self.assertNotIn(export["export_pdf"], self.files)
        self.assertEqual(success["warning_bookmark"], "FontProbe")
        probe = self.bookmarked_run(doc, success["warning_bookmark"])
        self.assertEqual(probe.findtext(W + "t"), LABELS["font_probe"])
        fonts = probe.find(f"{W}rPr/{W}rFonts")
        for slot in ("ascii", "hAnsi", "eastAsia", "cs"):
            self.assertEqual(fonts.get(W + slot), case["absent_font"])
        self.assertEqual(success["copy"]["FontProbe"]["font"], case["absent_font"])
        stale = case["stale"]
        self.assertNotEqual(stale["current_revision"], case["expected_revision"])
        self.assertEqual(stale["error"], "StaleRevision")
        self.assertEqual((stale["failed_action"], stale["bookmark"]), (edit["id"], edit["edit"]))
        self.assertEqual(stale["outputs"], [])

    def test_recovery_inputs_differ_only_at_order_number(self):
        case = json.loads((FIXTURES / "recovery.json").read_text(encoding="utf-8"))
        steps = case["steps"]
        save, = [s for s in steps if "begin_save" in s]
        self.assertEqual(steps[0]["open_saved"], save["expected_disk"])
        self.assertEqual([s["focus"] for s in steps if "focus" in s], [False, True])
        self.assertEqual([s["suspend"] for s in steps if "suspend" in s], [True, False])
        edits = [s for s in steps if "edit" in s]
        self.assertLess(steps.index(edits[0]), steps.index(save))
        self.assertLess(steps.index(save), steps.index(edits[1]))
        self.assertEqual(save["begin_save"], edits[0]["edit"])
        orders = {str(s["edit"]): s["to"] for s in edits}
        self.assertEqual(orders, {"42": "R-18", "43": "R-19"})
        orders.update({"41": "R-17", "external": "R-99"})
        normalized = []
        for key, expected in orders.items():
            with ZipFile(BytesIO(self.files[case["files"][key]])) as archive:
                parts = {name: archive.read(name) for name in archive.namelist()}
            doc = ET.fromstring(parts.pop("word/document.xml"))
            target = self.bookmarked_run(doc, case["bookmark"]).find(W + "t")
            self.assertEqual(target.text, expected)
            target.text = ""
            normalized.append((ET.tostring(doc), parts))
        for version in normalized[1:]:
            self.assertEqual(version, normalized[0])

    def test_recovery_cut_points_against_distinct_target_fingerprints(self):
        case = json.loads((FIXTURES / "recovery.json").read_text(encoding="utf-8"))
        fingerprints = {k: sha256(self.files[v]).digest() for k, v in case["files"].items()}
        self.assertEqual(len(set(fingerprints.values())), 4)
        points = {s["checkpoint"] for s in case["steps"] if "checkpoint" in s}
        self.assertEqual(points, {42, 43})
        saved = {fingerprints[str(n)]: n for n in (41, 42)}
        stops = set()
        for cut in case["cuts"]:
            with self.subTest(cut=cut):
                damaged = cut.get("damaged_checkpoint")
                stops.add((cut["stop"], damaged))
                target = None if cut["target"] is None else fingerprints[str(cut["target"])]
                if cut["stop"] == "lost_reply_target_unreadable":
                    self.assertIsNone(target)
                    self.assertEqual(cut["error"], "CommitUnknown")
                    self.assertTrue(cut["preserve_dirty"])
                    self.assertCountEqual(cut["retain_checkpoints"], points)
                elif cut["stop"] == "external_replace_before_lock":
                    self.assertEqual(target, fingerprints["external"])
                    self.assertEqual(cut["error"], "Conflict")
                    self.assertTrue(cut["preserve_target"])
                elif cut["stop"] == "before_replace":
                    self.assertEqual(target, fingerprints["41"])
                else:
                    self.assertEqual(cut["stop"], "after_replace_before_reply")
                    self.assertEqual(target, fingerprints["42"])
                confirmed = saved[target] if target in saved else 41
                self.assertEqual(cut["last_confirmed_save"], confirmed)
                valid = max(points - {damaged})
                self.assertEqual(cut["recover"], valid if valid > confirmed else None)
                self.assertEqual(cut["uncovered"], list(range(max(valid, confirmed) + 1, 44)))
        self.assertEqual(stops, {
            ("before_replace", None), ("before_replace", 43),
            ("after_replace_before_reply", None), ("after_replace_before_reply", 43),
            ("lost_reply_target_unreadable", None), ("external_replace_before_lock", None),
        })

    def part(self, kind, identifier=None):
        rel, = [r for r in self.rels if r.get("Type") == R + "/" + kind]
        if identifier is not None:
            self.assertEqual(rel.get("Id"), identifier)
        return self.archive.read("word/" + rel.attrib["Target"])

    def test_only_one_of_two_equal_amounts_is_the_edit_target(self):
        amount = self.bookmarked_run(self.doc, "Payment").find(W + "t")
        self.assertEqual(amount.text, "1250.00")
        amounts = [t for t in self.doc.iter(W + "t") if t.text == amount.text]
        self.assertEqual(len(amounts), 2)
        for text in amounts:
            para, = [p for p in self.doc.iter(W + "p") if text in p.iter()]
            key = "contract_target" if text is amount else "contract_control"
            self.assertIn(LABELS[key], para.itertext())

    def test_existing_revisions_remain_pending(self):
        settings = ET.fromstring(self.part("settings"))
        self.assertIsNotNone(settings.find(W + "trackRevisions"))
        deleted, = self.doc.iter(W + "del")
        inserted, = self.doc.iter(W + "ins")
        self.assertNotEqual(deleted.get(W + "id"), inserted.get(W + "id"))
        self.assertEqual(deleted.findtext(f"{W}r/{W}delText"), LABELS["contract_old"])
        self.assertEqual(inserted.findtext(f"{W}r/{W}t"), LABELS["contract_new"])

    def test_comment_and_footnote_resolve(self):
        comment, = ET.fromstring(self.part("comments"))
        for kind in ("commentRangeStart", "commentRangeEnd", "commentReference"):
            ref, = self.doc.iter(W + kind)
            self.assertEqual(ref.attrib[W + "id"], comment.attrib[W + "id"])
        self.assertEqual(comment.findtext(f".//{W}t"), LABELS["contract_comment"])
        footnote, = self.doc.iter(W + "footnoteReference")
        notes = ET.fromstring(self.part("footnotes"))
        note, = [n for n in notes if n.get(W + "id") == footnote.attrib[W + "id"]]
        self.assertEqual(note.findtext(f".//{W}t"), LABELS["contract_footnote"])

    def test_headers_and_table_exceeding_one_section_page(self):
        body = self.doc.find(W + "body")
        first, last = body.iter(W + "sectPr")
        self.assertIs(body.find(f"{W}p/{W}pPr/{W}sectPr"), first)
        self.assertIs(body[-1], last)
        for section in (first, last):
            rel = section.find(W + "headerReference").attrib[f"{{{R}}}id"]
            header = ET.fromstring(self.part("header", rel))
            self.assertEqual(header.findtext(f".//{W}t"), LABELS["contract_header"])
        size = last.find(W + "pgSz")
        margins = last.find(W + "pgMar")
        available = int(size.get(W + "h")) - int(margins.get(W + "top")) - int(margins.get(W + "bottom"))
        table, = body.findall(W + "tbl")
        rows = table.findall(W + "tr")
        self.assertIsNotNone(rows[0].find(f"{W}trPr/{W}tblHeader"))
        total = 0
        for row in rows:
            height = row.find(f"{W}trPr/{W}trHeight")
            self.assertEqual(height.get(W + "hRule"), "exact")
            total += int(height.get(W + "val"))
        self.assertGreater(total, available)

    def test_floating_mark_references_embedded_rgb_png(self):
        anchor, = self.doc.iter(WP + "anchor")
        self.assertEqual(anchor.find(WP + "positionV").get("relativeFrom"), "paragraph")
        self.assertIsNotNone(anchor.find(WP + "wrapSquare"))
        image = anchor.find(f".//{A}blip").attrib[f"{{{R}}}embed"]
        png = BytesIO(self.part("image", image))
        self.assertEqual(png.read(8), b"\x89PNG\r\n\x1a\n")
        chunks = {}
        for expected in (b"IHDR", b"IDAT", b"IEND"):
            length, = unpack(">I", png.read(4))
            self.assertEqual(png.read(4), expected)
            chunks[expected] = png.read(length)
            checksum, = unpack(">I", png.read(4))
            self.assertEqual(checksum, crc32(expected + chunks[expected]))
        self.assertEqual(unpack(">IIBBBBB", chunks[b"IHDR"]), (16, 16, 8, 2, 0, 0, 0))
        data = decompress(chunks[b"IDAT"])
        stride = 1 + 16 * 3
        self.assertEqual(len(data), 16 * stride)
        self.assertEqual(data[::stride], bytes(16))
        colors = set()
        for y in range(16):
            row = data[y * stride + 1:(y + 1) * stride]
            for x in (0, 8):
                color = row[3 * x:3 * x + 3]
                colors.add(color)
                self.assertEqual(row[3 * x:3 * (x + 8)], color * 8)
        self.assertEqual(len(colors), 4)
