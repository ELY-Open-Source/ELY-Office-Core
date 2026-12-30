import unittest
from io import BytesIO
from pathlib import Path
from xml.etree import ElementTree as ET
from zipfile import ZipFile

from fixtures.office import LABELS
from fixtures.workbook import analysis


S = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
C = "{http://schemas.openxmlformats.org/drawingml/2006/chart}"
REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
RID = f"{{{REL}}}id"


def read_parts(blob):
    with ZipFile(BytesIO(blob)) as archive:
        return {path: ET.fromstring(archive.read(path)) for path in archive.namelist()}


def cells(sheet):
    return {cell.attrib["r"]: cell for cell in sheet.iter(S + "c")}


def text(cell):
    return cell.findtext(f"{S}is/{S}t")


def value(cell):
    return int(cell.findtext(S + "v"))


class AnalysisInputs(unittest.TestCase):
    def setUp(self):
        self.parts = read_parts(analysis())
        self.book = self.parts["xl/workbook.xml"]
        self.data = cells(self.parts["xl/worksheets/sheet1.xml"])
        self.summary = cells(self.parts["xl/worksheets/sheet2.xml"])

    def test_host_sample_matches_source_and_cached_values(self):
        fixture = Path(__file__).parent / "fixtures" / "analysis.xlsx"
        with ZipFile(fixture) as sample, ZipFile(BytesIO(analysis())) as source:
            self.assertEqual(sample.namelist(), source.namelist())
            for part in source.namelist():
                self.assertEqual(sample.read(part), source.read(part), part)

    def test_workbook_references(self):
        targets = {r.attrib["Id"]: r.attrib["Target"] for r in self.parts["xl/_rels/workbook.xml.rels"]}
        sheets = self.book.find(S + "sheets")
        self.assertEqual([(s.get("name"), targets[s.attrib[RID]]) for s in sheets], [
            ("Data", "worksheets/sheet1.xml"),
            ("Summary", "worksheets/sheet2.xml"),
            ("Pivot", "worksheets/sheet3.xml"),
        ])
        external, = self.book.find(S + "externalReferences")
        cache, = self.book.find(S + "pivotCaches")
        self.assertEqual(targets[external.attrib[RID]], "externalLinks/externalLink1.xml")
        self.assertEqual(targets[cache.attrib[RID]], "pivotCache/pivotCacheDefinition1.xml")
        for path, kind, target in [
            ("worksheets/_rels/sheet2", "drawing", "../drawings/drawing1.xml"),
            ("drawings/_rels/drawing1", "chart", "../charts/chart1.xml"),
            ("worksheets/_rels/sheet3", "pivotTable", "../pivotTables/pivotTable1.xml"),
            ("pivotTables/_rels/pivotTable1", "pivotCacheDefinition", "../pivotCache/pivotCacheDefinition1.xml"),
            ("pivotCache/_rels/pivotCacheDefinition1", "pivotCacheRecords", "pivotCacheRecords1.xml"),
        ]:
            rel, = self.parts[f"xl/{path}.xml.rels"]
            self.assertEqual((rel.get("Type"), rel.get("Target")), (f"{REL}/{kind}", target))

    def test_formulas_caches_and_quantity_change(self):
        self.assertEqual(self.book.find(S + "calcPr").get("calcMode"), "auto")
        self.assertEqual(
            [text(self.data[c + "1"]) for c in "ABCD"],
            [LABELS[k] for k in ("group_label", "qty_label", "price_label", "amount_label")],
        )
        rows = [
            (text(self.data[f"A{n}"]), value(self.data[f"B{n}"]), value(self.data[f"C{n}"]))
            for n in range(2, 5)
        ]
        self.assertEqual(rows, [("A", 2, 12500), ("B", 3, 4000), ("A", 1, 8000)])
        for n, (_, qty, price) in enumerate(rows, 2):
            cell = self.data[f"D{n}"]
            self.assertEqual(cell.findtext(S + "f"), f"B{n}*C{n}")
            self.assertEqual(value(cell), qty * price)
        self.assertEqual(text(self.summary["A1"]), LABELS["total_label"])
        self.assertEqual(self.summary["B1"].findtext(S + "f"), "SUM(Data!D2:D4)")
        self.assertEqual(value(self.summary["B1"]), sum(q * p for _, q, p in rows))
        for quantity, first, total, group_a in [(2, 25000, 45000, 33000), (3, 37500, 57500, 45500)]:
            with self.subTest(quantity=quantity):
                modified = [(rows[0][0], quantity, rows[0][2]), *rows[1:]]
                self.assertEqual(quantity * rows[0][2], first)
                self.assertEqual(sum(q * p for _, q, p in modified), total)
                self.assertEqual(sum(q * p for g, q, p in modified if g == "A"), group_a)
                self.assertEqual(sum(q * p for g, q, p in modified if g == "B"), 12000)

    def test_chart_series_refer_to_data_and_match_saved_values(self):
        series, = self.parts["xl/charts/chart1.xml"].iter(C + "ser")
        for kind, column, read in [("str", "A", text), ("num", "D", value)]:
            ref = series.find(f".//{C}{kind}Ref")
            self.assertEqual(ref.findtext(C + "f"), f"Data!${column}$2:${column}$4")
            cache = ref.find(C + kind + "Cache")
            self.assertEqual(cache.find(C + "ptCount").get("val"), "3")
            self.assertEqual(
                [(p.get("idx"), p.findtext(C + "v")) for p in cache.findall(C + "pt")],
                [(str(n - 2), str(read(self.data[f"{column}{n}"]))) for n in range(2, 5)],
            )

    def test_pivot_source_records_and_manual_refresh(self):
        table = self.parts["xl/pivotTables/pivotTable1.xml"]
        cache = self.parts["xl/pivotCache/pivotCacheDefinition1.xml"]
        records = self.parts["xl/pivotCache/pivotCacheRecords1.xml"]
        pivot = cells(self.parts["xl/worksheets/sheet3.xml"])
        self.assertEqual(table.get("cacheId"), self.book.find(f".//{S}pivotCache").attrib["cacheId"])
        self.assertEqual(table.find(S + "location").get("ref"), "A1:B3")
        self.assertEqual(table.find(f"{S}rowFields/{S}field").get("x"), "0")
        field = table.find(f"{S}dataFields/{S}dataField")
        self.assertEqual((field.get("fld"), field.get("subtotal")), ("3", "sum"))
        self.assertEqual((cache.get("refreshOnLoad"), cache.get("enableRefresh")), ("0", "1"))
        self.assertEqual(cache.find(S + "cacheSource").get("type"), "worksheet")
        self.assertEqual(cache.find(f".//{S}worksheetSource").attrib, {"sheet": "Data", "ref": "A1:D4"})
        fields = cache.find(S + "cacheFields")
        self.assertEqual([f.get("name") for f in fields], [text(self.data[c + "1"]) for c in "ABCD"])
        groups = [g.attrib["v"] for g in fields[0].find(S + "sharedItems")]
        self.assertEqual(groups, ["A", "B"])
        self.assertEqual((cache.get("recordCount"), records.get("count"), len(records)), ("3", "3", 3))
        for n, record in enumerate(records, 2):
            self.assertEqual([item.tag for item in record], [S + "x"] + [S + "n"] * 3)
            self.assertEqual(groups[int(record[0].attrib["v"])], text(self.data[f"A{n}"]))
            self.assertEqual([int(x.attrib["v"]) for x in record[1:]],
                             [value(self.data[f"{c}{n}"]) for c in "BCD"])
        self.assertEqual([(text(pivot[f"A{i}"]), value(pivot[f"B{i}"])) for i in (2, 3)],
                         [("A", 33000), ("B", 12000)])

    def test_missing_local_source_has_no_automatic_refresh(self):
        props = self.book.find(S + "workbookPr")
        self.assertEqual((props.get("updateLinks"), props.get("refreshAllConnections")), ("never", "0"))
        self.assertEqual(text(self.summary["A2"]), LABELS["rate_label"])
        self.assertEqual(self.summary["B2"].findtext(S + "f"), "[1]Rates!$A$1")
        link = self.parts["xl/externalLinks/externalLink1.xml"].find(S + "externalBook")
        self.assertEqual(link.find(f"{S}sheetNames/{S}sheetName").get("val"), "Rates")
        rel, = self.parts["xl/externalLinks/_rels/externalLink1.xml.rels"]
        self.assertEqual(rel.attrib, {
            "Id": link.attrib[RID], "Type": REL + "/externalLinkPath",
            "Target": "rates.xlsx", "TargetMode": "External",
        })
        self.assertEqual(value(self.summary["B2"]), 7)
        rate = link.find(f"{S}sheetDataSet/{S}sheetData[@sheetId='0']/{S}row[@r='1']/{S}cell[@r='A1']")
        self.assertEqual((rate.get("t"), value(rate)), ("n", 7))

    def test_uncached_variant_only_removes_external_values(self):
        for cached in (True, False):
            self.assertEqual(analysis(cached=cached), analysis(cached=cached))
        self.summary["B2"].remove(self.summary["B2"].find(S + "v"))
        book = self.parts["xl/externalLinks/externalLink1.xml"].find(S + "externalBook")
        book.remove(book.find(S + "sheetDataSet"))
        uncached = read_parts(analysis(cached=False))
        self.assertEqual(uncached.keys(), self.parts.keys())
        for name, root in self.parts.items():
            with self.subTest(part=name):
                self.assertEqual(ET.tostring(root), ET.tostring(uncached[name]))
