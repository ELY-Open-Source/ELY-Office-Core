import csv
import hashlib
import re
import unittest
from collections import Counter, defaultdict
from unittest.mock import patch

import audit_baseline
from baseline import BASE, HERE, OBSERVED, events, history, source


def read_table(name):
    with (HERE / (name + ".csv")).open(encoding="utf-8", newline="") as f:
        rows = list(csv.DictReader(f, strict=True))
    if not rows or any(None in row or None in row.values() for row in rows):
        raise ValueError(name)
    return rows


def by_key(name, key):
    rows = read_table(name)
    indexed = {row[key]: row for row in rows}
    if len(indexed) != len(rows) or "" in indexed:
        raise ValueError((name, key))
    return indexed


def split(cell):
    return cell.split("|") if cell else []


class Inventory(unittest.TestCase):
    def test_committed_base_and_observation_are_separate(self):
        baseline = hashlib.sha256()
        observed = hashlib.sha256()
        for file in sorted(HERE.glob("*.csv")):
            raw = file.read_bytes()
            self.assertNotIn(b"\r", raw)
            self.assertTrue(raw.endswith(b"\n"))
            delta = file.name.startswith(("delta_", "observed_", "revisions"))
            digest = observed if delta else baseline
            digest.update(file.name.encode() + b"\0" + raw)
        self.assertEqual(baseline.hexdigest(), "c115ecc59532ae8ec49bebc952acc658fbe8a55cee5345214b3091825d60fdbd")
        self.assertEqual(observed.hexdigest(), "40b123f759295d437f20ab20e3233b384634b5a50dc420f06ecc2a148ab3912e")

    def test_requirements_map_both_documents_and_preserve_gaps(self):
        items = by_key("requirements", "id")
        ranges = {"LOK": (205, 12), "DOC": (232, 16), "TABLE": (267, 17), "SHOW": (305, 14)}
        expected = {f"{app}-{i + 1:02d}": start + i for app, (start, size) in ranges.items() for i in range(size)}
        self.assertEqual(list(expected), list(items))
        for number, (key, row) in enumerate(items.items(), 31):
            self.assertEqual(row["host"], f"PRD.md:{expected[key]}")
            self.assertEqual(row["map"], f"docs/test-map.md:{number}")
            self.assertRegex(row["core"], r"^PRD.md:\d+(?:\|PRD.md:\d+)*$")
            if key.startswith("LOK"):
                self.assertIn("PRD.md:112", split(row["core"]))
        self.assertEqual(split(items["TABLE-17"]["core"]), ["PRD.md:185", "PRD.md:271"])
        self.assertEqual([key for key, row in items.items() if not row["tasks"]], ["TABLE-17"])
        self.assertEqual(sum(not row["tests"] for row in items.values()), 18)
        self.assertEqual([key for key, row in items.items() if row["flagged"] == "true"], ["DOC-02", "DOC-03", "DOC-04"])

    def test_names_join_commands_and_lists_without_summing_intersections(self):
        names = by_key("names", "uno")
        self.assertEqual(len(names), 374)
        registered = defaultdict(list)
        for row in read_table("commands"):
            registered[row["uno"]].append(row["id"])
        self.assertEqual({k: split(r["operations"]) for k, r in names.items() if r["operations"]}, registered)
        paths = defaultdict(set)
        for key, row in names.items():
            self.assertRegex(key, "^" + source.UNO + "$")
            self.assertTrue(row["routes"])
            for route in split(row["routes"]):
                paths[route].add(key)
        self.assertEqual(paths["POST_UNO"], registered.keys())
        self.assertEqual(len(names.keys() - registered.keys()), 74)
        lists = read_table("lists")
        for kind, count in (("VALUES", 45), ("QUERIES", 12)):
            members = [row["uno"] for row in lists if row["list"] == kind]
            self.assertEqual(len(members), count)
            self.assertEqual(paths[kind], set(members))
        self.assertEqual(paths["VALUES"] & paths["QUERIES"], {".uno:DefinedNames", ".uno:NumberFormatCode"})
        self.assertFalse(paths["QUERIES"] & paths["POST_UNO"])
        self.assertEqual(paths["VALUES"] & paths["POST_UNO"], {
            ".uno:CharFontName", ".uno:StyleApply", ".uno:Undo", ".uno:Redo", ".uno:SlideNotes", ".uno:Validation",
        })
        self.assertEqual(paths["clipboard"], {".uno:Copy", ".uno:Paste", ".uno:Cut"})
        self.assertTrue(paths["clipboard"] <= paths["MENU"] & paths["worker_post"])
        self.assertEqual((len(paths["MENU"]), len(paths["MENU"] & paths["POST_UNO"])), (56, 47))
        self.assertEqual((len(paths["STATE"]), len(paths["STATE"] & paths["POST_UNO"])), (54, 46))
        self.assertEqual(paths["RESULT"], {".uno:ExecuteSearch"})
        self.assertEqual(paths["history"] & paths["POST_UNO"], {".uno:Undo", ".uno:Redo"})
        self.assertEqual([row["uno"] for row in lists if row["fixed"]], [".uno:SheetGeometryData"])
        self.assertEqual(paths["test_only"], {".uno:Save"})
        self.assertEqual(paths["comment_only"], {".uno:X"})

    def test_occurrences_have_gates_and_source_lines(self):
        names = read_table("names")
        lines = set()
        kinds = Counter()
        for row in names:
            self.assertEqual(len(split(row["tests"])), len(split(row["gates"])))
            self.assertEqual(not row["code"], row["routes"] in {"comment_only", "test_only"})
            for column in ("code", "tests", "comments", "gates"):
                for site in split(row[column]):
                    self.assertRegex(site, r"^(?:apps|crates/ely-(?:lok|office))/[\w/-]+\.rs:[1-9]\d*$")
                    kinds[column] += 1
                    if column != "gates":
                        lines.add(site)
        self.assertEqual(len(lines), 1000)
        self.assertEqual(kinds, {"code": 611, "tests": 357, "gates": 357, "comments": 48})

    def test_dynamic_parameters_and_history_names(self):
        routes = read_table("dynamic")
        self.assertEqual(Counter(row["route"] for row in routes), {"VALUES": 13, "internal": 4, "MENU": 2})
        self.assertEqual({row["uno"] for row in routes if row["route"] == "VALUES"},
                         {row["uno"] for row in read_table("lists") if row["list"] == "QUERIES"})
        self.assertEqual({row["parameters"] for row in routes if row["uno"] == ".uno:RangeAt"},
                         {"address", "address|rows|columns"})
        self.assertEqual({row["parameters"] for row in routes if row["uno"] == ".uno:ElyEvaluate"},
                         {"address|formula|advance"})
        self.assertEqual({r["uno"] for r in routes} - by_key("names", "uno").keys(), {".uno:UndoCount", ".uno:RedoCount"})
        commands = by_key("commands", "id")
        for row in routes:
            if row["uno"].endswith("Count"):
                origin = commands[row["from"]]
                self.assertEqual(origin["check"], "History")
                self.assertEqual(origin["uno"] + "Count", row["uno"])
                self.assertEqual(len(split(row["formed_at"])), 2)
            self.assertTrue(row["formed_at"] and row["used_at"])

    def test_command_routes_and_disabled_states(self):
        checks = by_key("checks", "check")
        commands = read_table("commands")
        self.assertEqual(checks.keys(), {r["check"] for r in commands})
        self.assertEqual({kind for kind, r in checks.items() if r["enabled_at"]}, {"Offered", "History"})
        self.assertEqual({r["id"] for r in commands if r["check"] == "Offered"}, {"note.show", "note.hide"})
        self.assertEqual(len(split(checks["History"]["post_at"])), 3)
        self.assertEqual(checks["Offered"]["confirmed_at"], checks["Undoable"]["confirmed_at"])
        self.assertNotEqual(checks["Result"]["confirmed_at"], checks["Finished"]["confirmed_at"])
        for row in checks.values():
            self.assertTrue(row["lookup_at"] and row["args_at"] and row["post_at"] and row["confirmed_at"])

    def test_callback_numbers_are_independent_of_wire_numbers(self):
        callbacks = by_key("callbacks", "kind")
        self.assertEqual(len(callbacks), 36)
        self.assertEqual(len(by_key("callbacks", "number")), 36)
        self.assertEqual({k: callbacks[k]["number"] for k in ("INVALIDATE_TILES", "STATE", "RESULT", "MENU", "JSDIALOG")},
                         {"INVALIDATE_TILES": "0", "STATE": "8", "RESULT": "16", "MENU": "23", "JSDIALOG": "46"})
        self.assertEqual(by_key("wire", "tag")["EVENTS"]["number"], "13")
        self.assertEqual(len(split(callbacks["JSDIALOG"]["handled_at"])), 2)
        self.assertEqual(callbacks["COMMENT"]["handled_at"], callbacks["REDLINES"]["handled_at"])
        self.assertEqual(callbacks["HEADER"]["handled_at"], callbacks["GEOMETRY"]["handled_at"])
        self.assertEqual({int(r["number"]) for k, r in callbacks.items() if k.startswith("A11Y_")}, {62, 63, 64, 67, 68, 69})
        for name, row in callbacks.items():
            self.assertTrue(row["filter_at"] and row["listed_at"] and row["defined_at"] and row["handled_at"])
            self.assertEqual("events/parse.rs:" in row["handled_at"], name.startswith("A11Y_"))

    def test_patch_index_has_no_synthetic_numbers_or_build_features(self):
        entries = by_key("patches", "id")
        delta = by_key("delta_patches", "id")
        self.assertEqual({int(n) for n in entries}, set(range(1, 277)) - {94, 95, 96, 97, 100, 101, 148, 231})
        self.assertEqual({int(n) for n in delta}, set(range(277, 290)))
        self.assertEqual(Counter(r["kind"] for r in entries.values()),
                         {"behavior": 178, "format": 43, "runtime": 34, "diagnostic": 8, "build": 5})
        self.assertEqual({n for n, r in entries.items() if r["kind"] == "build"}, {"0042", "0061", "0093", "0104", "0137"})
        self.assertEqual(entries["0039"]["kind"], "runtime")
        self.assertEqual(entries["0092"]["requirements"], "TABLE-17")
        requirements = by_key("requirements", "id")
        for key, row in {**entries, **delta}.items():
            self.assertEqual(list(row), history.PATCH_COLUMNS)
            self.assertRegex(row["file"], "^" + key + r"-[\w-]+\.patch$")
            self.assertRegex(row["introduced"], "^[0-9a-f]{40}$")
            self.assertRegex(row["blob"], "^[0-9a-f]{40}$")
            self.assertEqual(row["mode"], "100755" if key == "0108" else "100644")
            self.assertTrue(set(split(row["requirements"])) <= requirements.keys())
            if row["kind"] == "build":
                self.assertFalse(row["requirements"] or row["core"])
                self.assertTrue(row["document"])
            else:
                self.assertTrue(row["requirements"] or re.fullmatch(r"PRD\.md:\d+", row["core"]))

    def test_each_branch_and_merge_keeps_its_own_evidence(self):
        revisions = by_key("revisions", "commit")
        self.assertEqual(Counter(r["lane"] for r in revisions.values()), {"merge": 6, "main": 6, "side": 6})
        requirements = by_key("requirements", "id")
        parent = BASE
        side = set()
        changes = defaultdict(list)
        for sha, row in revisions.items():
            self.assertRegex(sha, r"^[0-9a-f]{40}$")
            parents = split(row["parents"])
            if row["lane"] == "side":
                side.add(sha)
            else:
                self.assertEqual(parents[0], parent)
                parent = sha
                if row["lane"] == "merge":
                    side.remove(parents[1])
            for change in split(row["patches"]):
                kind, key = change.split(":")
                changes[key].append((kind, sha))
            self.assertFalse(row["map"])
            self.assertTrue(set(split(row["requirements"])) <= requirements.keys())
            if row["requirements"]:
                self.assertTrue(row["test_paths"])
            else:
                self.assertEqual(row["other_paths"], "M:tasks/TASKS.md")
        self.assertFalse(side)
        self.assertEqual(parent, OBSERVED)
        self.assertEqual(sum(bool(row["requirements"]) for row in revisions.values()), 17)
        added = by_key("delta_patches", "id")
        self.assertEqual(changes.keys(), added.keys())
        for key, path in changes.items():
            self.assertEqual(path[0], ("A", added[key]["introduced"]))
        self.assertEqual({key for key, path in changes.items() if len(path) > 1}, {"0277", "0287"})

    def test_registry_deltas_rebuild_the_observed_join(self):
        ops = by_key("commands", "id")
        names = by_key("names", "uno")
        ops_delta = by_key("delta_commands", "id")
        name_delta = by_key("delta_names", "uno")
        self.assertEqual(Counter(r["change"] for r in ops_delta.values()), {"A": 26, "M": 8})
        self.assertEqual(Counter(r["change"] for r in name_delta.values()), {"A": 39, "M": 10})
        for before, delta in ((ops, ops_delta), (names, name_delta)):
            for key, row in delta.items():
                self.assertEqual(row["change"] == "M", key in before)
                before[key] = row
        self.assertEqual((len(ops), len(names)), (376, 413))
        self.assertEqual(sum(r["check"] == "Answered" for r in ops.values()), 8)
        self.assertEqual({r["check"] for r in ops.values()}, by_key("observed_checks", "check").keys())
        self.assertEqual(ops["track.goto"]["edits"], "false")
        self.assertEqual(ops["format.clear"]["check"], "Changed")
        self.assertEqual(ops["list.bullets"]["check"], "Undoable")
        self.assertEqual(len({r["uno"] for r in ops.values()}), 325)
        self.assertEqual({(key, row["uno"]) for key, row in ops.items()},
                         {(op, key) for key, row in names.items() for op in split(row["operations"])})


class SourceAudit(unittest.TestCase):
    def test_host_offsets_count_only_lf(self):
        document = "a\vb\nc\vd\n\nx\ry\f\u2028z\ntail"
        self.assertEqual(source.git_lines(""), [])
        self.assertEqual(source.git_lines("first\n\n"), ["first", ""])
        self.assertEqual(source.git_lines(document), ["a\vb", "c\vd", "", "x\ry\f\u2028z", "tail"])
        self.assertEqual(events.locate(lambda _: document, "example.rs", "d"), "example.rs:2")
        self.assertEqual(events.locate(lambda _: document, "example.rs", "z"), "example.rs:4")
        self.assertEqual(events.locate(lambda _: document, "example.rs", "tail"), "example.rs:5")

    def test_evidence_after_vertical_tabs_uses_git_line_numbers(self):
        links = Counter()
        for row in read_table("functions"):
            for ref in (row["source"], row["check"]):
                if ref.startswith("tasks/TASKS.md:"):
                    n = int(ref.rsplit(":", 1)[1])
                    if n > 1663:
                        links[n] += 1
        self.assertEqual(links, {1691: 3, 1825: 3, 1852: 2, 1863: 3, 1865: 3, 5047: 1})
        patches = by_key("patches", "id")
        for key, line in (("0200", 1770), ("0234", 2769), ("0238", 3029), ("0239", 2776), ("0253", 3991)):
            self.assertEqual(patches[key]["document"], f"tasks/TASKS.md:{line}")

    def test_reader_never_opens_a_patch_or_an_unpinned_reference(self):
        with patch.object(source, "git") as git:
            with self.assertRaises(ValueError):
                source.reader(".", "HEAD")
            read = source.reader(".", BASE)
            for path in ("patches/libreoffice/0001.patch", "docs/../file.md", "apps/../../z.rs", "docs/x:y.md"):
                with self.assertRaises(ValueError):
                    read(path)
            git.assert_not_called()

    def test_inline_and_explicit_path_test_gates(self):
        files = {
            "src/lib.rs": {
                1: "#[cfg(test)]", 2: '#[path = "checks/example.rs"]', 3: "mod check;",
                4: "#[cfg(test)]", 5: "mod tests {", 6: '    ".uno:Save"', 7: "}",
                8: 'self.state(".uno:ModifiedStatus");', 9: "/// .uno:X",
            },
            "src/checks/example.rs": {1: '".uno:Save"'},
        }
        rows = source.names(files, [[]], [[]])
        by_name = {row[0]: dict(zip(rows[0], row)) for row in rows[1:]}
        self.assertEqual(by_name[".uno:Save"]["gates"], "src/lib.rs:4|src/lib.rs:1")
        self.assertEqual(by_name[".uno:Save"]["routes"], "test_only")
        self.assertEqual(by_name[".uno:ModifiedStatus"]["code"], "src/lib.rs:8")
        self.assertEqual(by_name[".uno:X"]["routes"], "comment_only")
        files["src/lib.rs"][10] = '".uno:Unknown"'
        with self.assertRaises(ValueError):
            source.names(files, [[]], [[]])

    def test_gate_or_route_mismatch_is_an_error(self):
        with self.assertRaises(ValueError):
            events.locate(lambda _: "call()\ncall()\n", "x.rs", "call()")
        with self.assertRaises(ValueError):
            events.locate(lambda _: "call()\n", "x.rs", "missing()")
        with (HERE / "lists.csv").open(encoding="utf-8", newline="") as f:
            entries = [row for row in csv.reader(f, strict=True) if row[1] != ".uno:RangeAt"]
        with self.assertRaisesRegex(ValueError, r"\.uno:RangeAt"):
            events.dynamic(lambda _: "with_doc(id, |doc| doc.command_values(&command))", [], entries)

    def test_recheck_detects_a_substitution_omission_and_extra_entry(self):
        for replacement in (["a", "x"], ["a"], ["a", "b", "c"]):
            with self.assertRaises(ValueError):
                audit_baseline.compare("names.csv", ["a", "b"], replacement)

    def test_registration_moved_changed_and_removed_are_different(self):
        first = [["id", "uno", "source"], ["x", "X", "a:1"], ["y", "Y", "a:2"], ["z", "Z", "a:3"]]
        last = [first[0], ["x", "X", "a:2"], ["y", "Y2", "a:4"], ["q", "Q", "a:5"]]
        delta = history.changed(first, last, "commands.csv")
        self.assertEqual([r[:2] for r in delta[1:]], [["M", "y"], ["A", "q"], ["D", "z"]])
