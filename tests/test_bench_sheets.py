import re
import sys
import tempfile
import unittest
from hashlib import sha256
from pathlib import Path
from unittest.mock import patch
from xml.etree import ElementTree as ET
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bench"))
from gen import heavy, million, ordinary, pivot
sys.path.pop(0)

S = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
T = "{urn:oasis:names:tc:opendocument:xmlns:table:1.0}"
OFFICE = "{urn:oasis:names:tc:opendocument:xmlns:office:1.0}"


def digest(values):
    return sha256("\n".join(map(str, values)).encode()).hexdigest()


def number(text):
    return int(text) if re.fullmatch(r"-?\d+", text) else float(text)


class Book:
    """Stored values and formulas by sheet and reference, read with nothing from the generator."""

    def __init__(self, path):
        self.values, self.formulas, self.groups = {}, {}, {}
        with ZipFile(path) as archive:
            strings = [t.text for t in ET.fromstring(archive.read("xl/sharedStrings.xml")).iter(S + "t")]
            book = ET.fromstring(archive.read("xl/workbook.xml"))
            self.calculation = book.find(S + "calcPr").attrib
            self.parts = archive.namelist()
            for index, sheet in enumerate(book.find(S + "sheets"), 1):
                values = self.values[sheet.get("name")] = {}
                formulas = self.formulas[sheet.get("name")] = {}
                for cell in ET.fromstring(archive.read(f"xl/worksheets/sheet{index}.xml")).iter(S + "c"):
                    ref, code, value = cell.get("r"), cell.find(S + "f"), cell.find(S + "v")
                    if code is not None:
                        formulas[ref] = code.text or f"shared {code.get('si')}"
                        if code.get("ref"):
                            self.groups[f"{sheet.get('name')}!{ref}"] = code.get("ref")
                    if value is not None:
                        kind = cell.get("t")
                        values[ref] = (strings[int(value.text)] if kind == "s" else value.text if kind in ("str", "e")
                                       else number(value.text))

    def column(self, sheet, letter, first, last):
        cells = self.values[sheet]
        return [cells.get(f"{letter}{r}") for r in range(first, last + 1)]

    def at(self, ref):
        sheet, cell = ref.split("!")
        return self.values[sheet].get(cell)


class BenchSheets(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.path = Path(folder.name) / "a.xlsx"

    def test_million_row_totals_equal_the_requirement(self):
        found = million.totals(1_000_000)
        self.assertEqual((found["active"], found["amount"], found["groups"][0], found["total"]),
                         (857_143, 3_286_973_387, 5_121_718, 2_817_412_002))
        self.assertEqual(million.price(500_000), 603)
        # Record 500,000 has quantity 1, so one more cent raises its row, its group and both totals by one.
        self.assertEqual((1 + 500_000 % 10, bool(500_000 % 7), 500_000 % 100), (1, True, 0))
        self.assertEqual(2 * found["total"], 5_634_824_004)

    def check_rows(self, book, rows):
        last = rows + 1
        a, b, c, d, e, f, g, h = (book.column("Data", letter, 2, last) for letter in "ABCDEFGH")
        self.assertEqual(sorted(a), list(range(1, rows + 1)))
        for i, *row in zip(a, b, c, d, e, f):
            self.assertEqual(row, [f"K{i % 100:02d}", 1 + i % 10, 100 + i % 997, i % 5, 0 if i % 7 == 0 else 1])
        self.assertEqual(book.formulas["Data"]["G2"], "C2*D2-E2")
        self.assertEqual(book.formulas["Data"]["H2"], "IF(F2=1,G2*Params!$A$1,0)")
        self.assertEqual((book.groups["Data!G2"], book.groups["Data!H2"]), (f"G2:G{last}", f"H2:H{last}"))
        self.assertEqual(len(book.formulas["Data"]), 2 * rows)
        amounts = [x * y - z for x, y, z in zip(c, d, e)]
        counted = [x if y else 0 for x, y in zip(amounts, f)]
        groups = {}
        for key, value in zip(b, counted):
            groups[key] = groups.get(key, 0) + value
        return a, d, g, h, amounts, counted, [groups[f"K{n:02d}"] for n in range(100)]

    def test_eight_columns_summary_and_every_operation(self):
        rows = 10_000
        result = million.t2(self.path, "1", rows=rows)
        book = Book(self.path)
        ids, prices, g, h, amounts, counted, groups = self.check_rows(book, rows)
        self.assertEqual((g, h), (amounts, counted))
        self.assertEqual(book.column("Summary", "B", 2, 101), groups)
        self.assertEqual(book.formulas["Summary"]["B2"], "SUMIFS(Data!$H$2:$H$10001,Data!$B$2:$B$10001,A2)")
        self.assertEqual(book.formulas["Summary"]["D102"], "COUNTIF(Data!F2:F10001,1)")
        self.assertEqual([book.at(f"Summary!{c}102") for c in "BCD"], [sum(groups), sum(counted), sum(i % 7 > 0 for i in ids)])
        self.assertEqual((book.at("Params!A1"), book.at("Sparse!XFD1048576")), (1, 42))
        traces = result["traces"]
        edit = traces["calculate.edit"][0]
        at = ids.index(5000)
        self.assertEqual((edit["at"], edit["value"]), (f"Data!D{at + 2}", prices[at] + 1))
        quantity = 1 + 5000 % 10
        self.assertEqual(edit["expect"]["groups"], [groups[0] + quantity, *groups[1:]])
        self.assertEqual(edit["expect"]["detail"]["G"], amounts[at] + quantity)
        double = traces["calculate.parameter"][0]["expect"]
        self.assertEqual((double["groups"], double["data_total"], double["amount"]),
                         ([2 * v for v in groups], 2 * sum(groups), sum(amounts)))
        moved = traces["calculate.regroup"][0]["expect"]
        self.assertEqual(moved["groups"], [groups[0] - amounts[at], groups[1] + amounts[at], *groups[2:]])
        table = list(zip(book.column("Data", "B", 2, rows + 1), prices, ids))
        for column, reverse in ((2, False), (1, True), (0, False)):
            table.sort(key=lambda row: row[column], reverse=reverse)
        ranked = [row[2] for row in table]
        sort, select, clear = traces["sort_filter"]
        self.assertEqual((sort["expect"]["order_sha256"], sort["expect"]["last"]), (digest(ranked), ranked[-5:]))
        kept = [i for i in ranked if i % 7]
        self.assertEqual((select["expect"]["visible"], select["expect"]["order_sha256"]), (len(kept), digest(kept)))
        self.assertEqual(clear["expect"]["visible"], rows)

    def test_cache_chain_and_mode_variants_differ_only_where_named(self):
        books = {}
        for variant in million.VARIANTS:
            self.path.unlink(missing_ok=True)
            million.t2(self.path, "1", variant, rows=1000)
            books[variant] = Book(self.path)
        base = books["base"]
        for name, book in books.items():
            self.assertEqual(book.formulas, base.formulas, name)
            self.assertEqual("xl/calcChain.xml" in book.parts, name != "no_chain")
        self.assertEqual(books["no_chain"].values, base.values)
        self.assertEqual(books["manual"].values, base.values)
        self.assertEqual(books["manual"].calculation["calcMode"], "manual")
        self.assertEqual(books["stale"].calculation["fullCalcOnLoad"], "1")
        for sheet, codes in base.formulas.items():
            for ref in codes:
                self.assertNotIn(ref, books["no_cache"].values[sheet])
                self.assertNotEqual(books["stale"].values[sheet][ref], base.values[sheet][ref])

    def test_ordinary_workbook_counts_and_results(self):
        result = ordinary.t1(self.path, "T1/1")
        book, facts, traces = Book(self.path), result["facts"], result["traces"]
        self.assertEqual(sum(map(len, book.values.values())), 100_000)
        self.assertEqual((sum(map(len, book.formulas.values())), len(book.values)), (10_000, 5))
        dependents = [c for codes in book.formulas.values() for c in codes.values() if "Params!" in c]
        self.assertEqual((len(dependents), sum(p.startswith("xl/charts/") for p in book.parts)), (1000, 2))
        factor, offset, shown = (book.column("Model", c, 2, 1001) for c in "BCD")
        self.assertEqual(shown, [3 * x + y for x, y in zip(factor, offset)])
        after = [7 * x + y for x, y in zip(factor, offset)]
        change, chart = traces["chart.refresh"][:2]
        self.assertEqual((change["expect"]["sum"]["value"], chart["expect"]["values"]), (sum(after), after[:12]))
        orders = list(zip(*(book.column("Orders", c, 2, 9001) for c in "ABEFGH")))
        self.assertTrue(all(count * price - cut == amount for _, _, count, price, cut, amount in orders))
        ranked = sorted(sorted(orders), key=lambda o: o[2], reverse=True)
        self.assertEqual(traces["sort"][0]["expect"]["order_sha256"], digest(o[0] for o in ranked))
        self.assertEqual(traces["filter"][0]["expect"]["visible"], sum(o[1] == "华东" for o in orders))
        self.assertEqual(traces["fill"][0]["expect"]["sum"]["value"], sum(o[2] + o[4] for o in orders))
        self.path.unlink()
        self.assertEqual(ordinary.t1(self.path, "T1/1", open_document=True)["facts"], facts)
        with ZipFile(self.path) as archive:
            root = ET.fromstring(archive.read("content.xml"))
        tables = root.findall(f".//{T}table")
        cells = [c for table in tables for c in table.iter(T + "table-cell") if c.get(OFFICE + "value-type")]
        self.assertEqual((len(tables), len(cells)), (5, 100_000))
        self.assertEqual(sum(c.get(T + "formula") is not None for c in cells), 10_000)

    def test_lookup_finds_first_last_and_missing_keys(self):
        for engine in ("xlookup", "match"):
            with self.subTest(engine=engine), patch.multiple(heavy, KEYS=2000, QUERIES=1000):
                self.path.unlink(missing_ok=True)
                result = heavy.lookup(self.path, "1", engine)
                book, traces = Book(self.path), result["traces"]
                keys, values = (book.column("Keys", c, 2, 2001) for c in "AB")
                asked = book.column("Query", "A", 2, 1001)
                self.assertEqual(len(set(keys)), 2000)
                answers = [values[keys.index(k)] for k in asked]
                self.assertEqual(book.column("Query", "B", 2, 1001), answers)
                self.assertEqual((book.at("Query!D1"), result["facts"]["results_sha256"]), (sum(answers), digest(answers)))
                table = list(zip(*(book.column("Edge", c, 2, 201) for c in "AB")))
                for r in range(2, 202):
                    hits = [v for k, v in table if k == book.at(f"Edge!D{r}")]
                    self.assertEqual((book.at(f"Edge!E{r}"), book.at(f"Edge!F{r}")),
                                     (hits[0], hits[-1]) if hits else ("#N/A", "#N/A"))
                change = traces["lookup.value"][0]
                values[int(change["at"][6:]) - 2] = change["value"]
                self.assertEqual(change["expect"]["total"], sum(values[keys.index(k)] for k in asked))
                gone = traces["lookup.key"][0]
                key = book.at(gone["at"])
                self.assertEqual(list(gone["expect"]["cells"]), [f"Query!B{r}" for r, k in enumerate(asked, 2) if k == key])

    def test_chains_spread_exactly_downstream(self):
        with patch.object(heavy, "CHAIN", 5000):
            result = heavy.serial_chain(self.path, "1")
        book = Book(self.path)
        steps = book.column("Chain", "B", 2, 5001)

        def run(start):
            out = [start]
            for value in steps:
                out.append(out[-1] + value)
            return out

        self.assertEqual(book.column("Chain", "A", 1, 5001), run(book.at("Chain!A1")))
        for name in ("head", "middle", "end"):
            change = result["traces"][f"chain.{name}"][0]
            before = run(book.at("Chain!A1"))
            letter, r = change["at"][6], int(change["at"][7:])
            kept, start = list(steps), book.at("Chain!A1")
            if letter == "A":
                start = change["value"]
            else:
                steps[r - 2] = change["value"]
            after = run(start)
            steps[:] = kept
            self.assertEqual(change["expect"]["cells"], {"Chain!A5001": after[-1]})
            self.assertEqual(change["expect"]["work"]["changed"], sum(x != y for x, y in zip(before[1:], after[1:])))
        self.path.unlink()
        facts = heavy.parallel_chains(self.path, "1")["facts"]
        book = Book(self.path)
        self.assertEqual((facts["formulas"], len(book.formulas["Chains"])), (100_000, 100_000))
        foot = [v for ref, v in book.values["Chains"].items() if re.fullmatch(r"[A-Z]+101", ref)]
        heads = [v for ref, v in book.values["Chains"].items() if re.fullmatch(r"[A-Z]+1", ref)]
        self.assertEqual((foot, facts["sum"]["value"]), ([h + 100 for h in heads], sum(foot)))

    def test_references_change_target(self):
        result = heavy.references(self.path, "1")
        book, traces = Book(self.path), result["traces"]
        a, b = (sum(book.column("Data", c, 1, 1000)) for c in "AB")
        self.assertEqual([book.at(f"Links!{c}2") for c in "ABC"], [a, a, a])
        for name, cells in (("name", (b, a, a)), ("indirect", (a, b, a)), ("offset", (a, a, b))):
            self.assertEqual(tuple(traces[f"references.{name}"][0]["expect"]["cells"].values()), cells)

    def test_loops_converge_or_stop_at_the_limit(self):
        result = heavy.loops(self.path, "1")
        goal, traces = Book(self.path).at("Loop!B1"), result["traces"]
        value, rounds = 0.0, 0
        while True:
            following = (value + goal) / 2
            rounds += 1
            done = abs(following - value) < 0.001
            value = following
            if done:
                break
        expect = traces["loop.converges"][1]["expect"]
        self.assertEqual((expect["iterations"], expect["cells"]["Loop!A1"]), (rounds, value))
        self.assertEqual(traces["loop.limit"][1]["expect"], {"cells": {"Loop!A3": 100}, "iterations": 100, "converged": False})

    def test_shared_conditional_sums(self):
        for whole in (False, True):
            with self.subTest(whole=whole), patch.object(heavy, "SCAN", 3000):
                self.path.unlink(missing_ok=True)
                result = heavy.scan(self.path, "1", whole)
                book = Book(self.path)
                rows = list(zip(*(book.column("Data", c, 2, 3001) for c in "ABC")))

                def sums(rows):
                    by_text = [sum(v for g, _, v in rows if g == f"G{n:03d}") for n in range(500)]
                    return by_text + [sum(v for _, level, v in rows if level >= n) for n in range(500)]

                base = sums(rows)
                self.assertEqual(book.column("Sums", "B", 2, 1001), base)
                self.assertEqual(book.formulas["Sums"]["B2"].count("$A:$A"), int(whole))
                change = result["traces"]["scan.condition"][0]
                at = int(change["at"][6:]) - 2
                edited = [*rows[:at], (change["value"], *rows[at][1:]), *rows[at + 1:]]
                differ = {f"Sums!B{n + 2}": y for n, (x, y) in enumerate(zip(base, sums(edited))) if x != y}
                self.assertEqual(change["expect"]["cells"], differ)
                outside = result["traces"]["scan.outside"]
                self.assertTrue(all(s["at"].endswith("3002") for s in outside))
                if whole:
                    grown = sums([*rows, tuple(s["value"] for s in outside)])
                    changed = {f"Sums!B{n + 2}": y for n, (x, y) in enumerate(zip(base, grown)) if x != y}
                    expect = outside[-1]["expect"]
                    self.assertEqual(expect["work"]["changed"], len(changed))
                    self.assertEqual(expect["cells"], {ref: grown[int(ref[6:]) - 2] for ref in expect["cells"]})
                else:
                    self.assertEqual(outside[-1]["expect"]["work"]["evaluated"], 0)

    def test_spilled_arrays_resize_and_block(self):
        with patch.object(heavy, "SPILL", 200_000):
            result = heavy.arrays(self.path, "1")
        book, traces = Book(self.path), result["traces"]
        rows = list(zip(*(book.column("Data", c, 2, 200_001) for c in "ABCD")))
        kept = [r for r in rows if r[3] <= 100_000]
        self.assertEqual(len(kept), 100_000)
        self.assertEqual(book.groups["Kept!A1"], "A1:D100000")
        self.assertEqual([book.column("Kept", c, 1, 100_000) for c in "AC"], [[r[0] for r in kept], [r[2] for r in kept]])
        self.assertEqual(book.column("Sorted", "C", 1, 200_000), list(range(200_000, 0, -1)))
        unique = book.column("Unique", "A", 1, result["facts"]["unique"])
        self.assertEqual((set(unique), len(set(unique))), ({r[1] for r in rows}, len(unique)))
        self.assertEqual([book.at(f"Check!{c}2") for c in "AB"], [len(kept), sum(r[2] for r in kept)])
        for name in ("grow", "shrink"):
            change = traces[f"array.{name}"][0]
            found = [r for r in rows if r[3] <= change["value"]]
            self.assertEqual(change["expect"]["spill"]["sha256"], digest(r[0] for r in found))
            self.assertEqual(change["expect"]["cells"], {"Check!A2": len(found), "Check!B2": sum(r[2] for r in found)})
        self.assertEqual(traces["array.block"][0]["expect"]["cells"]["Kept!A1"], "#SPILL!")
        with ZipFile(self.path) as archive:
            for sheet in (3, 4, 5):
                self.assertNotIn(b' t="s"', archive.read(f"xl/worksheets/sheet{sheet}.xml"))

    def test_pivot_totals_after_build_refresh_and_extension(self):
        with patch.object(pivot, "RECORDS", 20_000):
            result = pivot.t3_pivot(self.path, "1")
        book, traces = Book(self.path), result["traces"]
        records = [list(r) for r in zip(*(book.column("Data", c, 2, 20_001) for c in "ABCDE"))]

        def total(records, field=None, name=None):
            found = [r for r in records if field is None or r[field] == name]
            return sum(r[3] for r in found), sum(r[4] for r in found)

        self.assertEqual((len({r[1] for r in records}), len({r[2] for r in records})), (1000, 12))
        rows = {book.at(f"Pivot!A{r}"): r for r in range(6, 1017)}
        self.assertEqual((book.at("Pivot!Z1016"), book.at("Pivot!AA1016")), total(records))
        for field, names in ((0, {r[0] for r in records}), (1, {r[1] for r in records[:25]})):
            for name in names:
                shown = tuple(book.at(f"Pivot!{c}{rows[name]}") for c in ("Z", "AA"))
                self.assertEqual(shown, total(records, field, name))
        months = [total(records, 2, f"M{m:02d}") for m in range(1, 13)]
        self.assertEqual(result["facts"]["grand"], [v for pair in months for v in pair] + list(total(records)))
        change, refresh = traces["pivot.refresh"]
        at = int(change["at"][6:]) - 2
        self.assertEqual(change["value"], records[at][4] + 1000)
        self.assertEqual(refresh["expect"]["grand"][-1], total(records)[1] + 1000)
        self.assertEqual(len(refresh["expect"]["changed"]), 6)
        extend = traces["pivot.extend"]
        self.assertEqual(tuple(extend[2]["expect"]["grand"][-2:]), total(records + extend[0]["rows"]))


if __name__ == "__main__":
    unittest.main()
