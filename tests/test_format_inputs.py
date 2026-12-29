import re
import unittest

from format_matrix import MATRIX, PRD


OFFICE = {
    "doc": ("DOCX", "DOTX", "wordprocessing", "document", "word"),
    "table": ("XLSX", "XLTX", "spreadsheet", "sheet", "excel"),
    "show": ("PPTX", "POTX", "presentation", "presentation", "powerpoint"),
}
ODF = {"doc": ("ODT", "text"), "table": ("ODS", "spreadsheet"), "show": ("ODP", "presentation")}
ODF_VERSIONS = {"ODF12": "1.2", "ODF13": "1.3", "ODF14": "1.4", "ODF14Extended": "1.4"}


def values(rows, field):
    return {name: row[field] for name, row in rows.items() if field in row}


class FormatInputs(unittest.TestCase):
    apps = MATRIX["application"]
    inputs = MATRIX["input"]
    profiles = MATRIX["profile"]

    def test_prd_input_columns_by_application(self):
        rows = PRD[139:143]
        names = []
        categories = {"文字处理": "doc", "电子表格": "table", "演示文稿": "show", "含宏格式": None}
        for (label, app), line in zip(categories.items(), rows, strict=True):
            _, category, native, imported, _, _ = line.split("|")
            with self.subTest(category=label):
                self.assertEqual(category.strip(), label)
                primary = re.findall("[A-Z]+", native)
                other = re.findall("[A-Z]+", imported)
                names.extend(primary + other)
                if app is None:
                    self.assertEqual(primary, [])
                    self.assertCountEqual(other, [n for n, r in self.inputs.items() if r["mode"] == "macro"])
                else:
                    modes = {n: r["mode"] for n, r in self.inputs.items() if r["app"] == app}
                    self.assertCountEqual(primary, [n for n, m in modes.items() if m == "native"])
                    self.assertCountEqual(other, [n for n, m in modes.items() if m not in {"native", "macro"}])
        self.assertEqual(len(names), 23)
        self.assertCountEqual(self.inputs, names)

    def test_defaults_and_conditional_fields(self):
        self.assertEqual(self.apps.keys(), OFFICE.keys())
        for app, (default, *_) in OFFICE.items():
            self.assertEqual(self.apps[app]["default"], default)
            self.assertIsInstance(self.apps[app]["native"], list)
            self.assertCountEqual(self.apps[app]["native"], [default, ODF[app][0]])
        self.assertEqual(values(self.inputs, "new_profile"), {name: "ODF14" for name, _ in ODF.values()})
        self.assertEqual(values(self.inputs, "clean_copy"), {name[:3] + "M": name for name, *_ in OFFICE.values()})
        formula = "urn:oasis:names:tc:opendocument:xmlns:of:1.2"
        self.assertEqual(values(self.inputs, "formula_namespace"), {"ODS": formula, "OTS": formula})
        separators = values(self.inputs, "separator")
        self.assertEqual(separators, {"CSV": ord(","), "TSV": ord("\t")})
        for code in separators.values():
            self.assertIs(type(code), int)

    def test_input_extension_markers(self):
        word = "w:compatSetting/compatibilityMode"
        sheet = [
            "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments",
            "http://schemas.microsoft.com/office/spreadsheetml/2017/dynamicarray",
        ]
        media = "http://schemas.microsoft.com/office/powerpoint/2010/main"
        expected = {
            "DOCX": [word], "DOTX": [word], "DOCM": [word, "wordVbaData"],
            "XLSX": sheet, "XLTX": sheet, "XLSM": [*sheet, "xlMacrosheet", "xlIntlMacrosheet"],
            "PPTX": [media, "ElyShow\n"], "ODP": ["ElyShow\n"],
            "POTX": [media], "PPSX": [media], "PPTM": [media],
        }
        markers = values(self.inputs, "extensions")
        self.assertEqual(markers.keys(), expected.keys())
        for name, entries in expected.items():
            self.assertIsInstance(markers[name], list)
            self.assertCountEqual(markers[name], entries, name)

    def test_profile_identity(self):
        self.assertEqual(self.profiles.keys(), {
            *ODF_VERSIONS, "Strict", "Transitional", "MacroEnabled", "CFB", "RTF", "Plain", "CSV", "TSV",
        })
        transitional = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument"
        self.assertEqual(values(self.profiles, "root_relation"), {
            "Strict": "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument",
            "Transitional": transitional, "MacroEnabled": transitional,
        })
        self.assertEqual(values(self.profiles, "office_version"), ODF_VERSIONS)
        self.assertEqual(values(self.profiles, "extensions"), {
            "ODF14Extended": ["urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0"],
            "MacroEnabled": ["http://schemas.microsoft.com/office/2006/relationships/vbaProject"],
        })

    def check_input(self, name, app, mode, profiles, main):
        with self.subTest(format=name):
            row = self.inputs[name]
            self.assertEqual((row["app"], row["mode"], row["main"]), (app, mode, main))
            self.assertIsInstance(row["profiles"], list)
            self.assertCountEqual(row["profiles"], profiles)

    def test_ooxml_and_macro_parts(self):
        for app, (name, template, family, kind, vendor) in OFFICE.items():
            prefix = f"application/vnd.openxmlformats-officedocument.{family}ml."
            parts = [(name, "native", kind), (template, "template", "template")]
            if app == "show":
                parts.append(("PPSX", "slideshow", "slideshow"))
            for part, mode, subtype in parts:
                self.check_input(part, app, mode, ["Strict", "Transitional"], f"{prefix}{subtype}.main+xml")
            macro = f"application/vnd.ms-{vendor}.{kind}.macroEnabled.main+xml"
            self.check_input(name[:3] + "M", app, "macro", ["MacroEnabled"], macro)

    def test_odf_documents_and_templates(self):
        for app, (name, kind) in ODF.items():
            mime = f"application/vnd.oasis.opendocument.{kind}"
            self.check_input(name, app, "native", ODF_VERSIONS, mime)
            self.check_input("OT" + name[-1], app, "template", ODF_VERSIONS, mime + "-template")

    def test_binary_streams_and_text_imports(self):
        for app, stream in {"doc": "WordDocument", "table": "Workbook", "show": "PowerPoint Document"}.items():
            self.check_input(OFFICE[app][0][:3], app, "import", ["CFB"], stream)
        self.check_input("RTF", "doc", "import", ["RTF"], r"{\rtf1")
        self.check_input("TXT", "doc", "import", ["Plain"], "text/plain")
        self.check_input("CSV", "table", "import", ["CSV"], "text/csv")
        self.check_input("TSV", "table", "import", ["TSV"], "text/tab-separated-values")
