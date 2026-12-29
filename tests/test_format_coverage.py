import re
import unittest
from itertools import product
from urllib.parse import urlsplit

from baseline import BASE
from format_matrix import MATRIX, PRD
from replay import cases


LEVELS = {"editable", "preserve", "read_only", "reject"}
SHARED = {"chart", "math", "drawing", "media", "embedded_workbook"}


class FormatCoverage(unittest.TestCase):
    inputs = MATRIX["input"]
    rules = MATRIX["case"]
    native = {f for app in MATRIX["application"].values() for f in app["native"]}

    def test_requirements_and_test_ids_are_not_execution_results(self):
        self.assertEqual(MATRIX["scope"], "requirements")
        self.assertEqual(MATRIX["product_evidence"], "unverified")
        self.assertEqual(set(MATRIX), {
            "scope", "product_evidence", "application", "profile", "input", "output", "case", "spec", "difference",
        })
        self.assertEqual(MATRIX["difference"].keys(), {"page_width", "sheet_name", "slide_size"})
        acceptance = {m[1] for line in PRD if (m := re.match(r"\| ([A-Z]+\d+) \|", line))}
        replay = {key for name in ("behaviors", "document", "sheets_slides") for key in cases(name)}
        for group in ("case", "output"):
            for key, row in MATRIX[group].items():
                with self.subTest(group=group, key=key):
                    ids = row["tests"]
                    self.assertTrue(ids)
                    self.assertEqual(len(ids), len(set(ids)))
                    self.assertLessEqual(set(ids), acceptance | replay)
                    self.assertTrue(row["lines"])
                    self.assertEqual(row["lines"], sorted(set(row["lines"])))
                    for i in row["lines"]:
                        self.assertIn(i, range(1, len(PRD) + 1))
                        self.assertTrue(PRD[i - 1].strip())
                    self.assertTrue(row["actions"])
                    self.assertLessEqual(set(row["actions"].values()), LEVELS)

    def test_sources_reference_declared_editions_and_clauses(self):
        declared = {f"{name}.{key}" for name, row in MATRIX["spec"].items() for key in row["clauses"]}
        for spec, entry in MATRIX["spec"].items():
            with self.subTest(spec=spec):
                url = urlsplit(entry["url"])
                self.assertEqual(url.scheme, "https")
                self.assertTrue(url.hostname and url.path)
                self.assertIsNone(url.username)
                if spec in {"elyshow", "zip_comment"}:
                    self.assertEqual(entry["version"], f"ElyShow 1 @ {BASE}")
                    self.assertIn(f"/blob/{BASE}/", url.path)
                elif spec == "tsv":
                    self.assertEqual(entry["sha256"], "a7f4e7c51afe2c3cec71f3e327577368bf1a0835c46e5ae92b2834263641b5ff")
                else:
                    self.assertRegex(entry["version"], r"(?:\d+[.]\d+|\b\d{4}\b)")
                if "sha256" in entry:
                    self.assertRegex(entry["sha256"], r"^[0-9a-f]{64}$")
                self.assertTrue(entry["clauses"])
                for clauses in entry["clauses"].values():
                    self.assertIsInstance(clauses, list)
                    self.assertTrue(clauses and all(c.strip() for c in clauses))
                    self.assertEqual(len(clauses), len(set(clauses)))
        used = set()
        for group in ("profile", "input", "case", "output", "difference"):
            for key, row in MATRIX[group].items():
                with self.subTest(group=group, key=key):
                    if group == "case" and "basis" not in row:
                        continue
                    refs = row["basis"]
                    self.assertTrue(refs)
                    self.assertEqual(len(refs), len(set(refs)))
                    self.assertEqual(set(refs) - declared, set())
                    used.update(refs)
        self.assertEqual(used, declared)

    def test_ooxml_and_odf_sections_apply_to_the_correct_family(self):
        profiles = MATRIX["profile"]
        for profile, section in (("Strict", "iso1.strict"), ("Transitional", "iso4.transitional")):
            self.assertLessEqual(
                {section, "ecma2.opc", "ecma3.markup", "iso2.opc", "iso3.markup"},
                set(profiles[profile]["basis"]),
            )
        for name, row in self.inputs.items():
            family = {"doc": "word", "table": "sheet", "show": "show"}[row["app"]]
            with self.subTest(format=name):
                basis = set(row["basis"])
                if {"Strict", "MacroEnabled"}.intersection(row["profiles"]):
                    extensions = {
                        "word": {"word_mode.compatibilityMode"},
                        "sheet": {"xlsx.threaded", "xlsx.dynamic"},
                        "show": {"pptx.media"},
                    }
                    self.assertLessEqual(extensions[family], basis)
                if "Strict" in row["profiles"]:
                    self.assertLessEqual({f"ecma1.{family}", f"ecma4.{family}"}, basis)
                elif "MacroEnabled" in row["profiles"]:
                    self.assertLessEqual({f"macro.{family}", f"ecma1.{family}"}, basis)
                elif "ODF12" in row["profiles"]:
                    for version in row["profiles"]:
                        key = version.removesuffix("Extended").lower()
                        self.assertLessEqual(
                            {f"{key}_package.container", f"{key}_package.manifest",
                             f"{key}.document", f"{key}.version"},
                            set(profiles[version]["basis"]),
                        )
                        self.assertIn(f"{key}.{family}", basis)
                        if family == "sheet":
                            self.assertIn(f"{key}_formula.expression", basis)
                elif "CFB" in row["profiles"]:
                    self.assertIn(f"{name.lower()}.streams", basis)

    def test_no_ambiguous_object_actions(self):
        seen = set()
        levels = set()
        for name, row in self.rules.items():
            with self.subTest(case=name):
                self.assertTrue(row["formats"] and row["objects"])
                self.assertLessEqual(set(row["formats"]), self.inputs.keys())
                for fmt, obj, action in product(row["formats"], row["objects"], row["actions"]):
                    self.assertRegex(obj, r"^[a-z][a-z_]*$")
                    self.assertRegex(action, r"^[a-z][a-z_]*$")
                    key = (fmt, obj, action)
                    self.assertNotIn(key, seen)
                    seen.add(key)
                    levels.add(row["actions"][action])
        self.assertEqual(levels, LEVELS)
        self.assertEqual({fmt for fmt, obj, action in seen if obj == "document" and action == "read"},
                         self.inputs.keys())

    def test_document_modes_and_original_protection(self):
        for fmt, source in self.inputs.items():
            with self.subTest(fmt=fmt):
                mode = source["mode"]
                row = self.rules[mode]
                self.assertIn(fmt, row["formats"])
                self.assertEqual(row["objects"], ["document"])
                actions = row["actions"]
                if mode == "native":
                    self.assertEqual(set(actions), {"create", "read", "edit", "save", "save_as", "reopen"})
                    self.assertEqual(set(actions.values()), {"editable"})
                    self.assertTrue({"E0", "A01", "A23"}.issubset(row["tests"]))
                else:
                    self.assertEqual(actions["save"], "reject")
                    self.assertNotIn("create", actions)
                    if mode == "macro":
                        self.assertEqual(actions["read"], "read_only")
                        self.assertEqual(actions["edit"], "reject")
                        self.assertEqual(actions["save_as"], "reject")
                        continue
                    self.assertEqual(row["target"], "new_native")
                    for action in ("edit", "save_as", "reopen_copy"):
                        self.assertEqual(actions[action], "editable")
                    if mode == "slideshow":
                        self.assertEqual(actions["present"], "read_only")
                        self.assertEqual(actions["enter_edit"], "editable")
                    else:
                        self.assertEqual(actions["read"], "editable")
        templates = self.rules["template"]
        self.assertIs(templates["opens_without_path"], True)
        self.assertEqual(templates["actions"]["instantiate"], "editable")
        baseline = cases("behaviors")["host.start.template"]
        self.assertIsNone(baseline["observe"]["owner_on_open"])
        self.assertIs(baseline["failure"]["observe"]["rejected"], True)

    def test_macro_copy_requires_confirmation_and_complete_cleanup(self):
        macros = {name for name, row in self.inputs.items() if row["mode"] == "macro"}
        for name in ("macro", "macro_objects", "clean", "recursive"):
            self.assertCountEqual(self.rules[name]["formats"], macros)
        macro = self.rules["macro"]
        self.assertEqual(macro["target"], "new_confirmed_clean_copy")
        self.assertEqual(macro["actions"]["clean_copy"], "editable")
        for action in ("unconfirmed_copy", "incomplete_copy"):
            self.assertEqual(macro["actions"][action], "reject")
        clean = self.rules["clean"]
        self.assertCountEqual(clean["objects"], [
            "macro_project", "declaration", "macro_relationship", "trigger", "affected_signature",
        ])
        self.assertEqual(clean["actions"]["retain_in_clean_copy"], "reject")
        self.assertEqual(clean["actions"]["remove_in_confirmed_copy"], "editable")
        recursive = self.rules["recursive"]
        self.assertCountEqual(recursive["objects"], ["nested_document", "opaque_embedding"])
        self.assertEqual(recursive["actions"]["clean_without_proof"], "reject")
        active = self.rules["active_content"]
        self.assertCountEqual(active["formats"], self.inputs.keys() - {"TXT", "CSV", "TSV"})
        self.assertCountEqual(active["objects"], ["vba", "basic", "dde", "activex", "embedded_program", "script"])
        self.assertEqual(active["actions"]["execute"], "reject")
        self.assertEqual(self.rules["untrusted_cell"]["actions"]["evaluate_implicitly"], "reject")

    def test_imported_object_coverage_by_application(self):
        doc = {name for name, row in self.inputs.items() if row["app"] == "doc"} - {"DOCM"}
        table = {name for name, row in self.inputs.items() if row["app"] == "table"} - {"XLSM"}
        show = {name for name, row in self.inputs.items() if row["app"] == "show"} - {"PPTM"}
        delimited = {"CSV", "TSV"}
        rich = (doc | table | show) - delimited - {"TXT"}
        for group, formats in {
            "word": doc - {"TXT"}, "text": doc, "slides": show,
            "workbook": table - delimited, "threaded_comment": table - delimited,
            "delimited": delimited, "untrusted_cell": delimited,
            "rich_import": rich - self.native,
            "imported_unknown": rich - self.native | {"DOCM", "XLSM", "PPTM"},
        }.items():
            with self.subTest(group=group):
                self.assertCountEqual(self.rules[group]["formats"], formats)

    def test_shared_objects_and_application_specific_edits(self):
        for group, obj, edit in [
            ("chart", "chart", "update_cache"), ("embedded", "embedded_workbook", "sync_chart"),
            ("equation", "math", "edit_tree"), ("drawing", "drawing", "edit"), ("media", "media", "replace"),
        ]:
            rule = self.rules[group]
            with self.subTest(group=group):
                self.assertCountEqual(rule["formats"], self.native)
                self.assertIn(obj, rule["objects"])
                for action in ("read", edit, "save", "reopen"):
                    self.assertEqual(rule["actions"][action], "editable")
                section = "math" if group == "equation" else group
                self.assertCountEqual(rule["basis"], [
                    f"{spec}.{section}" for spec in ("ecma1", "odf12", "odf13", "odf14")
                ])
        for group in ("rich_import", "macro_objects"):
            self.assertCountEqual(self.rules[group]["objects"], SHARED)
            self.assertEqual(self.rules[group]["actions"]["overwrite_source"], "reject")
        self.assertEqual(self.rules["macro_objects"]["actions"]["edit"], "reject")
        self.assertEqual(self.rules["rich_import"]["actions"]["encode_native"], "editable")
        for group, app, core in (
            ("word", "doc", {"paragraph", "run", "section", "revision"}),
            ("workbook", "table", {"worksheet", "cell", "formula", "dynamic_array", "pivot_table"}),
            ("slides", "show", {"slide", "master", "layout", "animation", "transition"}),
        ):
            rule = self.rules[group]
            self.assertLessEqual(core, set(rule["objects"]))
            self.assertTrue(set(MATRIX["application"][app]["native"]).issubset(rule["formats"]))
            self.assertEqual({self.inputs[name]["app"] for name in rule["formats"]}, {app})
            self.assertEqual(rule["actions"]["edit"], "editable")
        self.assertEqual(self.rules["text"]["actions"]["edit"], "editable")
        self.assertEqual(self.rules["delimited"]["actions"]["import"], "editable")

    def test_roundtrip_preserves_input_version_and_conformance(self):
        for key, profile, objects in (
            ("ooxml_conformance", "Strict", ["conformance_class"]),
            ("odf_version", "ODF12", ["office_version", "extended_profile"]),
        ):
            with self.subTest(key=key):
                rule = self.rules[key]
                formats = {fmt for fmt in self.native if profile in self.inputs[fmt]["profiles"]}
                self.assertCountEqual(rule["formats"], formats)
                self.assertCountEqual(rule["objects"], objects)
                self.assertEqual(rule["actions"], {"roundtrip": "preserve", "implicit_change": "reject"})
                self.assertIn("A23", rule["tests"])

    def test_preservation_and_refusal_apply_before_writing(self):
        for name in ("unknown", "missing_preview", "unsafe_state"):
            self.assertCountEqual(self.rules[name]["formats"], self.native)
        for name in ("unknown", "missing_preview", "odf_extension", "alternate_content",
                     "slide_preservation", "zip_tail"):
            self.assertEqual(self.rules[name]["actions"]["roundtrip"], "preserve")
        self.assertEqual(self.rules["unknown"]["actions"]["overwrite_lost_anchor"], "reject")
        self.assertEqual(self.rules["missing_preview"]["actions"]["locate"], "read_only")
        self.assertEqual(self.rules["alternate_content"]["actions"]["overwrite_inconsistent"], "reject")
        self.assertEqual(self.rules["unsafe_state"]["actions"]["overwrite"], "reject")
        self.assertEqual(self.rules["threaded_comment"]["actions"]["flatten_to_note"], "reject")
        self.assertEqual(self.rules["imported_unknown"]["actions"]["silently_flatten"], "reject")
        self.assertEqual(self.rules["invalid"]["actions"], dict.fromkeys(
            ("open", "substitute_blank", "save"), "reject"
        ))
        self.assertCountEqual(self.rules["invalid"]["formats"], self.inputs)
        conversion = self.rules["conversion"]
        self.assertCountEqual(conversion["formats"], self.inputs.keys() - set(self.rules["macro"]["formats"]))
        self.assertEqual(conversion["target"], "new_path")
        self.assertEqual(conversion["actions"]["unconfirmed_copy"], "reject")
        self.assertEqual(conversion["actions"]["overwrite"], "reject")
        for name in ("slide_extension", "zip_tail"):
            rule = self.rules[name]
            self.assertCountEqual(rule["formats"], ["PPTX", "ODP"])
            self.assertIn("A38", rule["tests"])
