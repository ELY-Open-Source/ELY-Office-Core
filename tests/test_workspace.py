import json
import subprocess
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
BINARIES = {"eoc-cli": "eoc", "eoc-worker": "eoc-worker"}
PRODUCTS = {
    "eoc", "eoc-model", "eoc-io", "eoc-text", "eoc-doc", "eoc-table", "eoc-show",
    "eoc-render", "eoc-export", "eoc-ffi", *BINARIES,
}
HOST = {
    "gpui", "ely-gpui-component", "ely-ui", "ely-platform",
    "ely-office", "ely-lok", "ely-doc", "ely-table", "ely-show", "ely-agent",
    "ely-mail", "ely-mark", "ely-pdf", "ely-tree", "ely-files", "ely-ipc",
    "ely-login", "ely-mail-engine", "ely-mail-fake", "ely-pdf-engine",
    "ely-pdf-worker", "ely-start",
}


class Workspace(unittest.TestCase):
    def assert_product(self, package):
        name = package["name"]
        self.assertIn(name, PRODUCTS)
        self.assertEqual(package["license"], "MIT", name)
        self.assertIn(package["rust_version"], ("1.100", "1.100.0"), name)
        self.assertEqual(package["edition"], "2024", name)
        targets = package["targets"]
        if name in BINARIES:
            binaries = [t["name"] for t in targets if "bin" in t["kind"]]
            self.assertIn(BINARIES[name], binaries, name)
        library_kinds = {"lib", "rlib", "dylib"}
        if name == "eoc-ffi":
            library_kinds.update(("cdylib", "staticlib"))
        libraries = [t["name"] for t in targets if library_kinds.intersection(t["kind"])]
        if name not in BINARIES or libraries:
            self.assertEqual(libraries, [name.replace("-", "_")], name)

    def assert_dependencies(self, members, names, edges):
        for root in members:
            pending = [(root, (names[root],))]
            seen = {root}
            while pending:
                parent, path = pending.pop()
                for dep in edges[parent]:
                    if {k["kind"] for k in dep["dep_kinds"]} == {"dev"}:
                        continue
                    child = dep["pkg"]
                    name = names[child].replace("_", "-")
                    chain = path + (names[child],)
                    self.assertNotIn(name, HOST, chain)
                    self.assertFalse(name.startswith("gpui-"), chain)
                    if name == "eoc" or name.startswith("eoc-"):
                        self.assertIn(child, members, chain)
                        self.assertNotEqual(names[root], "eoc-model", chain)
                    if child not in seen:
                        seen.add(child)
                        pending.append((child, chain))

    def test_locked_workspace(self):
        version = subprocess.check_output(["cargo", "--version"], cwd=ROOT, encoding="utf-8")
        self.assertIn("huacnlee/cargo", version)
        data = json.loads(subprocess.check_output([
            "cargo", "metadata", "--locked", "--format-version", "1", "--all-features",
        ], cwd=ROOT))
        members = set(data["workspace_members"])
        packages = {p["id"]: p for p in data["packages"]}
        names = {key: p["name"] for key, p in packages.items()}
        member_names = {names[key] for key in members}
        self.assertIn("eoc-model", member_names)
        self.assertIn("eoc", member_names)
        for key in members:
            self.assert_product(packages[key])
        edges = {node["id"]: node["deps"] for node in data["resolve"]["nodes"]}
        self.assert_dependencies(members, names, edges)

    def test_product_names_and_manifest_fields(self):
        model = {
            "name": "eoc-model", "edition": "2024", "license": "MIT", "rust_version": "1.100",
            "targets": [{"kind": ["lib"], "name": "eoc_model"}],
        }
        self.assert_product(model)
        for change in (
            {"name": "eoc_model"}, {"name": "eoc-extra"}, {"rust_version": None},
            {"license": "GPL-3.0-only"}, {"edition": "2021"},
            {"targets": [{"kind": ["lib"], "name": "model"}]},
            {"targets": [{"kind": ["example"], "name": "eoc_model"}]},
            {"targets": [{"kind": ["staticlib"], "name": "eoc_model"}]},
        ):
            with self.subTest(change=change), self.assertRaises(AssertionError):
                self.assert_product({**model, **change})
        for name, binary in (("eoc-cli", "eoc"), ("eoc-worker", "eoc-worker")):
            program = {**model, "name": name, "targets": [{"kind": ["bin"], "name": binary}]}
            self.assert_product(program)
            with self.subTest(name=name), self.assertRaises(AssertionError):
                self.assert_product({**program, "targets": [{"kind": ["bin"], "name": "worker"}]})

    def test_renamed_transitive_and_conditional_dependencies(self):
        names = {"sdk": "eoc", "model": "eoc-model", "middle": "helper"}
        members = {"sdk", "model"}
        dep = {"pkg": "other", "name": "alias", "dep_kinds": [
            {"kind": "dev", "target": None}, {"kind": "build", "target": "cfg(windows)"},
        ]}
        edges = {
            "sdk": [{"pkg": "model", "dep_kinds": [{"kind": None}]}],
            "model": [{"pkg": "middle", "dep_kinds": [{"kind": None}]}],
            "middle": [dep], "other": [],
        }
        self.assert_dependencies(members, {**names, "other": "library"}, edges)
        for name in (
            "gpui", "gpui_platform", "gpui_platform_windows", "gpui_shared_string",
            "gpui-macros", "ely-office", "ely-lok", "ely-doc", "eoc-model",
        ):
            with self.subTest(name=name), self.assertRaisesRegex(AssertionError, name):
                self.assert_dependencies(members, {**names, "other": name}, edges)
        with self.assertRaisesRegex(AssertionError, "eoc-doc"):
            self.assert_dependencies(members | {"other"}, {**names, "other": "eoc-doc"}, edges)
        dep["dep_kinds"] = [{"kind": "dev"}]
        self.assert_dependencies(members | {"other"}, {**names, "other": "eoc-doc"}, edges)

    def test_model_cannot_import_sdk_by_alias(self):
        names = {"api": "eoc", "model": "eoc-model"}
        edges = {
            "api": [],
            "model": [{"pkg": "api", "name": "facade", "dep_kinds": [{"kind": None}]}],
        }
        with self.assertRaisesRegex(AssertionError, "eoc-model.*'eoc'"):
            self.assert_dependencies(set(names), names, edges)
