import sys
import tempfile
import unittest
from pathlib import Path
from xml.etree import ElementTree as ET
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bench"))
from gen import word
sys.path.pop(0)

W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
FLOAT = "{http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing}anchor"
EXTENT = "{http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing}extent"


class Page:
    """Reads the finished DOCX and counts pages from its own numbers, without the generator's model."""

    def __init__(self, path):
        with ZipFile(path) as archive:
            self.body = list(ET.fromstring(archive.read("word/document.xml"))[0])
            styles = ET.fromstring(archive.read("word/styles.xml"))
            self.notes = {}
            if "word/footnotes.xml" in archive.namelist():
                for note in ET.fromstring(archive.read("word/footnotes.xml")):
                    self.notes[note.get(W + "id")] = "".join(t.text for t in note.iter(W + "t"))
        defaults = styles.find(f"{W}docDefaults")
        self.size = int(defaults.find(f".//{W}sz").get(W + "val")) * 10
        self.line = int(defaults.find(f".//{W}spacing").get(W + "line"))
        heights = {s.get(W + "styleId"): s.find(f".//{W}spacing") for s in styles.iter(W + "style")}
        self.note_line = int(heights["FootnoteText"].get(W + "line"))
        self.note_rule = int(heights["NoteRule"].get(W + "line"))
        page, margin = self.body[-1].find(W + "pgSz"), self.body[-1].find(W + "pgMar")
        self.columns = (int(page.get(W + "w")) - int(margin.get(W + "left")) - int(margin.get(W + "right"))) // self.size
        self.room = int(page.get(W + "h")) - int(margin.get(W + "top")) - int(margin.get(W + "bottom"))

    def lay_out(self, extra=None):
        """`extra` maps a child index to text inserted as a paragraph before it."""
        pages, free, noted, turn = [], 0, False, True

        def fresh(at):
            nonlocal free, noted
            pages.append(at)
            free, noted = self.room, False

        for index, child in enumerate(self.body[:-1], 1):
            for text in (extra or {}).get(index, ()):
                for start in range(0, len(text), self.columns):
                    if free < self.line:
                        fresh([0, start])
                    free -= self.line
            if turn or child.find(f"{W}pPr/{W}pageBreakBefore") is not None:
                fresh([index, 0])
            turn = child.find(f"{W}pPr/{W}sectPr") is not None
            if child.tag == W + "tbl":
                for number, row in enumerate(child.iter(W + "tr")):
                    height = int(row.find(f"{W}trPr/{W}trHeight").get(W + "val"))
                    if free < height:
                        fresh([index, number])
                        free -= height if number else 0
                    free -= height
                continue
            text = "".join(t.text for t in child.iter() if t.tag in (W + "t", W + "delText"))
            floating = next(child.iter(FLOAT), None)
            picture = int(floating.find(EXTENT).get("cy")) // 635 if floating is not None else 0
            count = 1 if child.find(f".//{W}hyperlink") is not None else max(1, -(-len(text) // self.columns))
            for number in range(count):
                need = self.line + (picture if number == 0 else 0)
                note = number == 0 and child.find(f".//{W}footnoteReference") is not None
                cost = need + (self.note_line + (0 if noted else self.note_rule) if note else 0)
                if free < cost:
                    fresh([index, number * self.columns])
                    cost = need + (self.note_line + self.note_rule if note else 0)
                free -= cost
                noted = noted or note
        return pages


class BenchWord(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "a.docx"

    def test_ordinary_contract_matches_a_separate_page_count(self):
        result = word.d1(self.path, "D1/1")
        facts, page = result["facts"], Page(self.path)
        self.assertEqual((facts["pages"], facts["images"], facts["contents"]), (175, 20, 104))
        self.assertAlmostEqual(self.path.stat().st_size / 2 ** 20, 14, delta=0.5)
        self.assertEqual(page.lay_out(), facts["starts"])
        insert = result["traces"]["page_end.insert"][0]
        moved = page.lay_out({insert["at"]["block"]: [insert["text"]]})
        self.assertEqual(moved, insert["expect"]["starts"])
        self.assertNotEqual(moved, facts["starts"])
        # Key 0 is the inserted paragraph, which stands before the block it was inserted at.
        begins = [key or insert["at"]["block"] for key, _ in moved]
        fresh = [sum(begin <= key for begin in begins)
                 for key in self.headings(page)]
        self.assertEqual(result["traces"]["contents.pages"][1]["expect"]["pages"], fresh)

    def test_driver_positions_count_each_picture_as_an_object(self):
        result = word.d1(self.path, "D1/1")
        order = []
        for child in Page(self.path).body[:-1]:
            order.append("".join(t.text for t in child.iter(W + "t")))
            order += ["picture"] * len(list(child.iter(FLOAT)))
        kernel = result["kernel"]
        for name in ("input", "ready.hot", "select"):
            target = kernel[name]["target"]
            text = order[target["paragraph"]]
            if name == "input":
                self.assertEqual(target["byte"], len(text.encode()))
            elif name == "ready.hot":
                self.assertEqual((text, order.count(text)), (target["search"], 1))
        drag = kernel["drag"]["target"]
        starts = result["facts"]["starts"]
        for place, page in ((drag["paragraph"], kernel["select"]["expect"]["page"]), (drag["to_paragraph"], kernel["drag"]["expect"]["page"])):
            block = place + 1 - order[:place].count("picture")
            self.assertEqual(sum(key <= block for key, _ in starts), page)

    @staticmethod
    def headings(page):
        found = []
        for index, child in enumerate(page.body, 1):
            style = child.find(f"{W}pPr/{W}pStyle")
            if style is not None and style.get(W + "val").startswith("Heading"):
                found.append(index)
        return found

    def test_long_document_matches_a_separate_page_count(self):
        result = word.d2(self.path, "D2/1")
        facts, page = result["facts"], Page(self.path)
        self.assertEqual(facts["pages"], 1000)
        self.assertEqual(page.lay_out(), facts["starts"])
        self.assertTrue(all(facts[name] for name in ("notes", "images", "revisions", "tables")))
        self.assertGreater(facts["sections"], 1)
        for name in ("insert.first", "insert.middle"):
            insert, undo = result["traces"][name]
            expect = insert["expect"]
            self.assertEqual(page.lay_out({insert["at"]["block"]: [insert["text"]]}), expect["starts"])
            self.assertEqual(expect["moved"].keys(), {"row", "note", "float"})
            self.assertIsNotNone(expect["stable_from"])
            self.assertEqual(undo["expect"], {"pages": 1000, "starts": "original"})
        paste = result["traces"]["paste.pages"][0]
        self.assertEqual(page.lay_out({paste["at"]["block"]: paste["paragraphs"]}), paste["expect"]["starts"])

    def test_boundaries_cross_in_both_directions(self):
        for kind, before, after in (("grow", 99, 100), ("shrink", 100, 99), ("grow", 999, 1000), ("shrink", 1000, 999)):
            with self.subTest(kind=kind, pages=before):
                self.path.unlink(missing_ok=True)
                result = word.boundary(self.path, "1", kind, before)
                page, steps = Page(self.path), result["traces"][f"boundary.{kind}"]
                self.assertEqual(len(page.lay_out()), before)
                self.assertEqual(result["facts"]["starts"], page.lay_out())
                action = steps[0]
                if kind == "grow":
                    found = page.lay_out({action["at"]["block"]: [action["text"]]})
                else:
                    gone = range(action["at"]["block"] - 1, action["at"]["to_block"])
                    keys = [i for i in range(1, len(page.body)) if i - 1 not in gone]
                    page.body = [c for i, c in enumerate(page.body) if i not in gone]
                    found = [[keys[at - 1], offset] for at, offset in page.lay_out()]
                self.assertEqual(found, action["expect"]["starts"])
                self.assertEqual(len(found), after)
                self.assertEqual(steps[-1]["expect"]["pages"], before)

    def test_restart_locked_reference_contents_and_header_rules(self):
        made = {}
        for kind in ("restart", "references", "contents", "header"):
            self.path.unlink(missing_ok=True)
            made[kind] = word.boundary(self.path, "1", kind, 99)
        restart = made["restart"]
        first = restart["facts"]["numbers"].index(1, 1)
        self.assertEqual(restart["facts"]["numbers"], [*range(1, first + 1), *range(1, 100 - first)])
        numbers = restart["traces"]["boundary.restart"][0]["expect"]["numbers"]
        self.assertEqual(numbers, [*range(1, first + 2), *range(1, 100 - first)])
        free, locked = made["references"]["traces"]["boundary.references"][2]["expect"]["values"]
        self.assertEqual(free["value"], locked["value"] + 1)
        heading, contents = made["contents"]["traces"]["boundary.contents"][:2]
        self.assertEqual((heading["expect"]["pages"], contents["expect"]["pages"], contents["expect"]["entries"]), (99, 100, 34))
        header = made["header"]["traces"]["boundary.header"][0]
        self.assertGreater(header["expect"]["pages"], 99)


if __name__ == "__main__":
    unittest.main()
