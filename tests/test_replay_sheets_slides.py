import json
import unittest
from collections import Counter
from io import BytesIO
from struct import unpack
from zipfile import ZipFile

from fixtures.presentation import presentation
from fixtures.show_input import overlays, video
from replay import cases, commands


GROUPS = {"sheet": 46, "calc": 10, "data": 42, "analysis": 6, "page": 8, "show": 38, "draw": 42}


class SheetAndSlideCases(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cases = cases("sheets_slides")

    def case(self, key):
        row = self.cases["op." + key]
        return row["before"], row["input"]["args"], row["observe"], row["failure"]["reject"]

    def test_routes_and_read_guards(self):
        registry = {key: row for key, row in commands().items() if row["group"] in GROUPS}
        self.assertEqual(self.cases.keys(), registry.keys())
        self.assertEqual(Counter(row["group"] for row in registry.values()), GROUPS)
        for case, command in registry.items():
            with self.subTest(case=case):
                row = self.cases[case]
                tags = row["wire"].split("|")
                prefix = "SHOW-" if command["group"] in ("draw", "show") else "TABLE-"
                self.assertTrue(any(key.startswith(prefix) for key in row["requirements"].split("|")))
                addressed = any(arg.get("addressed") or "addressed_except" in arg
                                for arg in json.loads(command["args"]))
                self.assertEqual("EXPECT" in tags, addressed)
                self.assertEqual("SHOWN" in tags, command["on_shown_page"] == "true")
                self.assertEqual("PAGE" in tags, addressed or "SHOWN" in tags)
                reject = row["failure"]["reject"]
                before = row["before"]
                for key, value in row["failure"]["keep"].items():
                    self.assertEqual(value, before[key])
                if "expected_revision" in reject:
                    self.assertNotEqual(reject["expected_revision"], before["revision"])
                if command["numbers_effects"] == "true":
                    self.assertNotEqual(reject["expected_effect_order"], before["effect_order"])

    def test_sheet_indices_and_batch_write_barrier(self):
        before, (name, pos), observe, reject = self.case("sheet.insert")
        tabs = before["sheets"].copy()
        tabs.insert(pos - 1, name)
        self.assertEqual(tabs, observe["sheets"])
        self.assertIn(reject["args"][0], before["sheets"])
        before, (index,), observe, _ = self.case("sheet.hide")
        self.assertEqual(observe["hidden"], [before["sheets"][index]])
        before, args, observe, reject = self.case("macro.apply")
        batch = json.loads(args[0])
        self.assertEqual(batch["snapshot"], before["snapshot"])
        self.assertEqual(observe["undo_steps"], 1)
        cells = batch["snapshot"]["cells"]
        self.assertEqual(len(cells), batch["snapshot"]["columns"] * batch["snapshot"]["rows"])
        protected = {i for i, cell in enumerate(cells) if "formula" in cell}
        invalid = json.loads(reject["args"][0])["writes"]
        self.assertEqual(invalid[:-1], batch["writes"])
        self.assertFalse(protected.intersection(write["index"] for write in batch["writes"]))
        self.assertIn(invalid[-1]["index"], protected)
        self.assertEqual(observe["cells"]["B1"], cells[1]["formula"])

    def test_sorted_filtered_and_aggregated_rows(self):
        before, args, observe, _ = self.case("data.sort")
        rows = before["rows"]
        header, field, ascending = args[:3]
        self.assertTrue(header)
        expected = sorted(rows[1:], key=lambda row: row[field - 1], reverse=not ascending)
        self.assertEqual([rows[0], *expected], observe["rows"])
        before, args, observe, reject = self.case("data.filter")
        rule = json.loads(args[0])["conditions"][0]
        self.assertEqual(rule["op"], "equals")
        hidden = [i for i, row in enumerate(before["rows"][1:], 2) if row[rule["field"]] != rule["value"]]
        self.assertEqual(hidden, observe["hidden_rows"])
        bad = json.loads(reject["args"][0])["conditions"][0]
        self.assertGreaterEqual(bad["field"], len(before["rows"][0]))
        before, args, observe, _ = self.case("data.dedupe")
        self.assertEqual(args[3:7], [0, 0, len(before["rows"][0]) - 1, len(before["rows"]) - 1])
        self.assertEqual(list(dict.fromkeys(map(tuple, before["rows"]))), list(map(tuple, observe["rows"])))
        for key in ("pivot.make", "pivot.refresh"):
            before, args, observe, _ = self.case(key)
            pivot = json.loads(args[0]) if args else before["pivot"]
            header, *rows = before["source_rows"]
            self.assertEqual(header, [pivot["rows"][0], pivot["data"][0]["field"]])
            self.assertEqual(pivot["data"][0]["function"], "sum")
            sums = Counter()
            for group, value in rows:
                sums[group] += value
            self.assertEqual(sums, observe["group_sums"])
            self.assertEqual(sum(sums.values()), observe["total"])
            if key == "pivot.refresh":
                self.assertNotEqual(sums, before["group_sums"])

    def test_slide_order_and_numbered_targets(self):
        for verb, index in (("up", 1), ("down", 3), ("first", 0), ("last", 4)):
            before, _, observe, _ = self.case("slide." + verb)
            ids = before["ids"].copy()
            ids.remove(before["active"])
            ids.insert(index, before["active"])
            self.assertEqual(ids, observe["ids"])
            self.assertEqual(before["active"], observe["active"])
        before, args, observe, _ = self.case("slide.clear")
        affected = {int(n) for n in args[0].split(";")}
        self.assertEqual(before["ids"], observe["ids"])
        self.assertEqual([[] if i in affected else items for i, items in enumerate(before["index_objects"])],
                         observe["index_objects"])
        for op in ("remark.edit", "remark.delete"):
            before, args, _, reject = self.case(op)
            ids = {r["id"] for r in before["remarks"]}
            self.assertIn(args[0], ids)
            self.assertNotIn(reject["args"][0], ids)
        for op, field in (("slide.master", "masters"), ("slide.theme", "themes")):
            before, args, _, reject = self.case(op)
            self.assertIn(args[0], before[field])
            self.assertNotIn(reject["args"][0], before[field])
        before, args, observe, _ = self.case("chart.change")
        self.assertEqual(args[0], before["selected_chart"])
        self.assertEqual(json.loads(args[-1]), observe["chart"])
        _, args, observe, reject = self.case("show.chart")
        data = json.loads(args[0])["data"]
        self.assertEqual(data, observe["selected_chart"]["data"])
        self.assertTrue(all(len(s["values"]) == len(data["categories"]) for s in data["series"]))
        bad = json.loads(reject["args"][0])["data"]
        self.assertNotEqual(len(bad["categories"]), len(bad["series"][0]["values"]))

    def test_image_and_clip_references(self):
        with ZipFile(BytesIO(presentation(video(), overlays()))) as package:
            for key, index in (("slide.image", 1), ("media.insert", 0), ("image.replace", 0)):
                before, args, _, _ = self.case(key)
                self.assertTrue(args[index].startswith("$"))
                part = before[args[index][1:]]
                self.assertEqual(part["package"], "show.pptx")
                blob = package.read(part["part"])
                if key == "media.insert":
                    self.assertEqual(blob, video())
                else:
                    self.assertEqual(blob[:8], b"\x89PNG\r\n\x1a\n")
                    self.assertEqual(unpack(">II", blob[16:24]), tuple(part["size_px"]))

    def test_object_coordinates_and_distances(self):
        for op, axes in (("x", [0]), ("move", [0, 1]), ("y", [1]), ("width", [2]), ("height", [3])):
            before, args, observe, _ = self.case("object." + op)
            rectangle = before["rect_mm100"].copy()
            for axis, twips in zip(axes, args):
                rectangle[axis] = round(twips * 127 / 72)
            for expected, actual in zip(rectangle, observe["rect_mm100"]):
                self.assertAlmostEqual(expected, actual, delta=observe["tolerance_mm100"])
        for op, axis in (("across", "x_mm100"), ("down", "y_mm100")):
            before, _, observe, _ = self.case("object.spread_" + op)
            first, middle, last = observe[axis]
            self.assertEqual([first, last], before[axis][::2])
            width = before["extent_mm100"]
            self.assertEqual(middle - first - width[0], last - middle - width[1])
            self.assertNotEqual(middle, before[axis][1])
        for key, test in (("union", any), ("intersect", all), ("subtract", lambda hit: hit == [True, False])):
            before, _, observe, _ = self.case("object." + key)
            expected = []
            for px, py in before["probes_mm100"]:
                inside = [x < px < x + w and y < py < y + h for x, y, w, h in before["rectangles_mm100"]]
                expected.append(test(inside))
            self.assertEqual(expected, observe["inside"])
