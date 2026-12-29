import unittest
from io import BytesIO
from xml.etree import ElementTree as ET
from zipfile import ZipFile

from format_matrix import MATRIX
from make_scenarios import samples


W = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}"
S = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
P = "{http://schemas.openxmlformats.org/presentationml/2006/main}"
CT = "{http://schemas.openxmlformats.org/package/2006/content-types}"
OFFICE = "https://learn.microsoft.com/en-us/openspecs/office_standards/ms-oi29500/"


class FormatDifferences(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.files = samples()

    def pair(self, fmt, app, key, iso, office, source, part, root):
        case = MATRIX["difference"][self._testMethodName.removeprefix("test_")]
        self.assertEqual(case["test_id"], self._testMethodName)
        self.assertEqual(case["application_result"], "unverified")
        self.assertEqual(case["application"], app + " LTSC 2024")
        self.assertEqual(case["compatibility_mode"], "15" if fmt == "DOCX" else "native")
        self.assertEqual((case["format"], case["profile"]), (fmt, "Transitional"))
        self.assertEqual(case["source"], OFFICE + source)
        spec = MATRIX["spec"]
        self.assertEqual(spec["office"]["version"], "MS-OI29500 25.0 (2026-08-18)")
        self.assertEqual(spec["office"]["clauses"][key], [office])
        self.assertEqual(spec["iso1_2016"]["clauses"][key], [iso])
        self.assertEqual(spec["iso4_2016"]["clauses"]["transitional"], ["2.1"])
        basis = ["iso1_2016." + key, "iso4_2016.transitional", "office." + key]
        if fmt == "DOCX":
            basis.append("word_mode.compatibilityMode")
            self.assertEqual(spec["word_mode"]["clauses"]["compatibilityMode"], ["2.3.5"])
        self.assertCountEqual(case["basis"], basis)
        control, repro = (
            self.enterContext(ZipFile(BytesIO(self.files[case[field]])))
            for field in ("control", "reproducer")
        )
        self.assertEqual(control.namelist(), repro.namelist())
        self.assertEqual(control.comment, repro.comment)
        self.assertEqual([p for p in control.namelist() if control.read(p) != repro.read(p)], [part])
        types = ET.fromstring(control.read("[Content_Types].xml"))
        main, = types.findall(f"{CT}Override[@PartName='/{part}']")
        self.assertEqual(main.attrib["ContentType"], MATRIX["input"][fmt]["main"])
        left, right = (
            ET.fromstring(z.read(part), ET.XMLParser(target=ET.TreeBuilder(insert_comments=True, insert_pis=True)))
            for z in (control, repro)
        )
        self.assertEqual((left.tag, right.tag), (root, root))
        return case, control, left, right

    def test_page_width(self):
        case, archive, left, right = self.pair(
            "DOCX", "Word", "width", "17.6.13", "2.1.220(b)",
            "e7017520-06b4-438f-97d2-3e49f247ca9f", "word/document.xml", W + "document",
        )
        self.assertEqual(case["attribute"], "w:pgSz/@w:w")
        self.assertEqual(case["standard_max_twips"], 2**32 - 1)
        self.assertEqual(case["application_max_twips"], 31680)
        settings = ET.fromstring(archive.read("word/settings.xml"))
        self.assertEqual(settings.tag, W + "settings")
        mode, = settings.findall(f"{W}compat/{W}compatSetting[@{W}name='compatibilityMode']")
        self.assertEqual(mode.get(W + "uri"), "http://schemas.microsoft.com/office/word")
        self.assertEqual(mode.get(W + "val"), case["compatibility_mode"])
        for offset, doc in enumerate((left, right)):
            page, = doc.findall(f"{W}body/{W}sectPr/{W}pgSz")
            self.assertEqual(page.attrib.pop(W + "w"), str(case["application_max_twips"] + offset))
        self.assertEqual(ET.tostring(left), ET.tostring(right))

    def test_sheet_name(self):
        case, _, left, right = self.pair(
            "XLSX", "Excel", "name", "18.2.19", "2.1.578(a)",
            "ebf12ea5-2bb4-4af5-ab26-563f22d3f895", "xl/workbook.xml", S + "workbook",
        )
        self.assertEqual(case["attribute"], "sheet/@name")
        self.assertEqual(case["standard_length_limit"], "unspecified")
        self.assertEqual(case["application_max_characters"], 31)
        for offset, book in enumerate((left, right)):
            sheet, = book.findall(f"{S}sheets/{S}sheet")
            self.assertEqual(sheet.attrib.pop("name"), "1" * (case["application_max_characters"] + offset))
        self.assertEqual(ET.tostring(left), ET.tostring(right))

    def test_slide_size(self):
        case, _, left, right = self.pair(
            "PPTX", "PowerPoint", "size", "19.2.1.39", "2.1.1110(d)",
            "de4053e1-e1ca-4cc2-a810-aa2da4cc43a0", "ppt/presentation.xml", P + "presentation",
        )
        self.assertEqual(case["element"], "p:sldSz")
        self.assertEqual(case["standard_min_occurs"], 0)
        self.assertEqual(case["application_default_emu"], [9144000, 6858000])
        size, = left.findall(P + "sldSz")
        cx, cy = case["application_default_emu"]
        self.assertEqual(size.attrib, {"cx": str(cx), "cy": str(cy)})
        self.assertEqual((len(size), size.text, size.tail), (0, None, None))
        self.assertIsNone(right.find(P + "sldSz"))
        left.remove(size)
        self.assertEqual(ET.tostring(left), ET.tostring(right))
