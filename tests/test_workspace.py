import json
import re
import subprocess
import sys
import tomllib
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
from release_imports import BINARIES, forbidden, parse_imports, release_programs
sys.path.pop(0)


PRODUCTS = {
    "eoc", "eoc-model", "eoc-io", "eoc-text", "eoc-doc", "eoc-table", "eoc-show",
    "eoc-render", "eoc-export", "eoc-ffi", *BINARIES,
}
LIBRARIES = {"lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"}


def crate(name, library=None, links=None):
    target = {"name": library or name.replace("-", "_"), "kind": ["lib"]}
    if name in BINARIES:
        target = {"name": BINARIES[name], "kind": ["bin"]}
    return {"name": name, "targets": [target], "links": links}


class Workspace(unittest.TestCase):
    def assert_product(self, package):
        name = package["name"]
        self.assertIn(name, PRODUCTS)
        self.assertEqual(package["license"], "MIT", name)
        self.assertIn(package["rust_version"], ("1.100", "1.100.0"), name)
        self.assertEqual(package["edition"], "2024", name)
        targets = package["targets"]
        for target in targets:
            if (LIBRARIES | {"bin", "custom-build"}).intersection(target["kind"]):
                source = target.get("src_path", "").replace("\\", "/")
                self.assertNotIn("/examples/eoc-test-host/", "/" + source, name)
                self.assertNotIn("/examples/eoc-bench/", "/" + source, name)
                self.assertNotIn("/examples/eoc-slides/", "/" + source, name)
                self.assertNotIn("/examples/eoc-word/", "/" + source, name)
                self.assertNotIn("/examples/eoc-sheet/", "/" + source, name)
                self.assertNotIn("/examples/eoc-resave/", "/" + source, name)
                self.assertNotIn("/examples/eoc-edits/", "/" + source, name)
        if name in BINARIES:
            binaries = [t["name"] for t in targets if "bin" in t["kind"]]
            self.assertIn(BINARIES[name], binaries, name)
        library_kinds = {"lib", "rlib", "dylib"}
        if name == "eoc-ffi":
            library_kinds.update(("cdylib", "staticlib"))
        libraries = [t["name"] for t in targets if library_kinds.intersection(t["kind"])]
        if name not in BINARIES or libraries:
            self.assertEqual(libraries, [name.replace("-", "_")], name)

    def assert_ffi(self, packages, members):
        ffi = next(packages[key] for key in members if packages[key]["name"] == "eoc-ffi")
        libraries = [t for t in ffi["targets"] if LIBRARIES.intersection(t["kind"])]
        self.assertEqual([set(t["kind"]) for t in libraries], [{"lib", "cdylib", "staticlib"}])
        normal = {d["name"] for d in ffi["dependencies"] if d["kind"] is None}
        self.assertEqual(normal, {"eoc", "eoc-worker", "getrandom", "zeroize"})
        self.assertFalse([d["name"] for d in ffi["dependencies"] if d["kind"] == "build"])
        for key in members:
            package = packages[key]
            self.assertNotIn("eoc-ffi", {d["name"] for d in package["dependencies"]}, package["name"])
            if package["name"] != "eoc-ffi":
                kinds = {kind for t in package["targets"] for kind in t["kind"]}
                self.assertFalse(kinds & {"cdylib", "staticlib"}, package["name"])

    def assert_release_name(self, name, path):
        if name != path[-1]:
            path += (name,)
        self.assertFalse(forbidden(name), path)
        self.assertNotEqual(name.replace("-", "_"), "eoc_test_host", path)
        if name.replace("-", "_") == "serde_json":
            self.assertIn(path[-2:], (("eoc-io", "serde_json"), ("eoc-cli", "serde_json")), path)

    def assert_crate_name(self, name, path, package):
        if package["name"] == "msoffice-crypto":
            self.assertEqual(path[-2:], ("eoc-io", "msoffice-crypto"), path)
            self.assertEqual(package.get("source"), "registry+https://github.com/rust-lang/crates.io-index")
            self.assertEqual(package.get("version"), "0.1.1")
            self.assertIsNone(package["links"])
            self.assertIn(name, ("msoffice-crypto", "msoffice_crypto"), path)
        else:
            self.assert_release_name(name, path)

    def assert_dependencies(self, members, packages, edges):
        for root in members:
            root_name = packages[root]["name"]
            pending = [(root, (root_name,))]
            seen = {root}
            while pending:
                parent, path = pending.pop()
                package = packages[parent]
                self.assert_crate_name(package["name"], path, package)
                if package["links"]:
                    self.assert_release_name(package["links"], path)
                for target in package["targets"]:
                    if LIBRARIES.intersection(target["kind"]):
                        self.assert_crate_name(target["name"], path, package)
                for dep in edges[parent]:
                    if {k["kind"] for k in dep["dep_kinds"]} == {"dev"}:
                        continue
                    child = dep["pkg"]
                    chain = path + (packages[child]["name"],)
                    self.assert_crate_name(dep["name"], chain, packages[child])
                    if packages[child]["name"] == "msoffice-crypto":
                        self.assertIn(parent, members, chain)
                        self.assertEqual(dep["name"], "msoffice_crypto", chain)
                        self.assertEqual({k["kind"] for k in dep["dep_kinds"]}, {None}, chain)
                    if packages[child]["name"] == "serde_json":
                        self.assertIn(parent, members, chain)
                        self.assertEqual(dep["name"], "serde_json", chain)
                        self.assertEqual({k["kind"] for k in dep["dep_kinds"]}, {None}, chain)
                    name = packages[child]["name"].replace("_", "-")
                    if name == "eoc" or name.startswith("eoc-"):
                        self.assertIn(child, members, chain)
                        self.assertNotEqual(root_name, "eoc-model", chain)
                    if child not in seen:
                        seen.add(child)
                        pending.append((child, chain))

    def test_show_metadata_uses_the_codec_only_in_io(self):
        packages = {"sdk": crate("eoc"), "io": crate("eoc-io"), "json": crate("serde_json")}
        normal = [{"kind": None}]
        codec = {"pkg": "json", "name": "serde_json", "dep_kinds": normal}
        edges = {
            "sdk": [{"pkg": "io", "name": "eoc_io", "dep_kinds": normal}],
            "io": [codec], "json": [],
        }
        members = {"sdk", "io"}
        self.assert_dependencies(members, packages, edges)
        with self.assertRaises(AssertionError):
            self.assert_dependencies(members, packages, {**edges, "sdk": [codec]})
        for change in [{"dep_kinds": [{"kind": "build"}]}, {"name": "alias"}]:
            with self.subTest(change=change), self.assertRaises(AssertionError):
                self.assert_dependencies(members, packages, {**edges, "io": [codec | change]})

    def test_command_line_reads_and_writes_json_without_lending_it_to_the_sdk(self):
        packages = {"cli": crate("eoc-cli"), "sdk": crate("eoc"), "json": crate("serde_json")}
        normal = [{"kind": None}]
        codec = {"pkg": "json", "name": "serde_json", "dep_kinds": normal}
        sdk = {"pkg": "sdk", "name": "eoc", "dep_kinds": normal}
        edges = {"cli": [sdk, codec], "sdk": [], "json": []}
        members = {"cli", "sdk"}
        self.assert_dependencies(members, packages, edges)
        with self.assertRaises(AssertionError):
            self.assert_dependencies(members, packages, {**edges, "sdk": [codec]})
        with self.assertRaises(AssertionError):
            self.assert_dependencies(members, packages, {**edges, "cli": [codec | {"name": "alias"}]})
        packages["cli"] = crate("eoc-worker")
        with self.assertRaises(AssertionError):
            self.assert_dependencies(members, packages, edges)

    def test_locked_workspace(self):
        version = subprocess.check_output(["cargo", "--version"], cwd=ROOT, encoding="utf-8")
        self.assertIn("huacnlee/cargo", version)
        data = json.loads(subprocess.check_output([
            "cargo", "metadata", "--locked", "--format-version", "1", "--all-features",
        ], cwd=ROOT))
        members = set(data["workspace_members"])
        packages = {p["id"]: p for p in data["packages"]}
        member_names = {packages[key]["name"] for key in members}
        self.assertIn("eoc-model", member_names)
        self.assertIn("eoc-io", member_names)
        self.assertIn("eoc-render", member_names)
        self.assertIn("eoc-text", member_names)
        self.assertIn("eoc-doc", member_names)
        self.assertIn("eoc-table", member_names)
        self.assertIn("eoc-show", member_names)
        self.assertIn("eoc-export", member_names)
        self.assertIn("eoc", member_names)
        self.assertIn("eoc-worker", member_names)
        self.assertIn("eoc-ffi", member_names)
        self.assertIn("eoc-cli", member_names)
        build = (ROOT / "crates/eoc-worker/build.rs").read_text(encoding="utf-8")
        for name in ("eoc-model", "eoc-io", "eoc-render", "eoc-text", "eoc-doc", "eoc-table", "eoc-show", "eoc-export", "eoc"):
            for source in ("Cargo.toml", "src"):
                self.assertIn(f'"../{name}/{source}"', build)
        for key in members:
            self.assert_product(packages[key])
        self.assert_ffi(packages, members)
        lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
        self.assertEqual(
            [p.get("checksum") for p in lock["package"] if p["name"] == "msoffice-crypto"],
            ["8827aab7b3fdfdee7b78325955651d4fc22c97ae0ba34724c442327b48912de1"],
        )
        for node in data["resolve"]["nodes"]:
            if packages[node["id"]]["name"] == "msoffice-crypto":
                self.assertEqual(set(node["features"]), {"default", "crypto-ops"})
        edges = {node["id"]: node["deps"] for node in data["resolve"]["nodes"]}
        self.assert_dependencies(members, packages, edges)

    def test_only_the_gpu_feature_reaches_a_graphics_api(self):
        def tree(package, *options):
            command = ["cargo", "tree", "--locked", "-p", package, "-e", "normal,build", "--prefix", "none", *options]
            output = subprocess.check_output(command, cwd=ROOT, encoding="utf-8")
            return {line.split()[0] for line in output.splitlines() if line.strip()}

        for package in ("eoc-worker", "eoc-cli", "eoc-ffi", "eoc", "eoc-export", "eoc-show", "eoc-render"):
            with self.subTest(package=package):
                self.assertFalse({"wgpu", "wgpu-core", "wgpu-hal", "naga", "windows"} & tree(package))
        self.assertIn("wgpu", tree("eoc", "--features", "gpu"))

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
            {"targets": [{"kind": ["lib"], "name": "eoc_model", "src_path": "examples/eoc-test-host/main.rs"}]},
        ):
            with self.subTest(change=change), self.assertRaises(AssertionError):
                self.assert_product({**model, **change})
        for name, binary in (("eoc-cli", "eoc"), ("eoc-worker", "eoc-worker")):
            program = {**model, "name": name, "targets": [{"kind": ["bin"], "name": binary}]}
            self.assert_product(program)
            with self.subTest(name=name), self.assertRaises(AssertionError):
                self.assert_product({**program, "targets": [{"kind": ["bin"], "name": "worker"}]})

    def test_only_the_c_interface_builds_native_libraries(self):
        def member(name, kinds, dependencies=()):
            return {
                "name": name, "targets": [{"name": name.replace("-", "_"), "kind": list(kinds)}],
                "dependencies": [{"name": dep, "kind": kind} for dep, kind in dependencies],
            }

        kinds = ("lib", "cdylib", "staticlib")
        needs = tuple((name, None) for name in ("eoc", "eoc-worker", "getrandom", "zeroize"))
        valid = {"ffi": member("eoc-ffi", kinds, needs + (("regex", "dev"),)), "sdk": member("eoc", ("lib",))}
        self.assert_ffi(valid, set(valid))
        for change in (
            {"ffi": member("eoc-ffi", ("lib", "cdylib"), needs)},
            {"ffi": member("eoc-ffi", kinds, needs + (("eoc-io", None),))},
            {"ffi": member("eoc-ffi", kinds, needs + (("cc", "build"),))},
            {"sdk": member("eoc", ("lib", "cdylib"))},
            {"sdk": member("eoc", ("lib",), (("eoc-ffi", None),))},
        ):
            with self.subTest(change=change), self.assertRaises(AssertionError):
                self.assert_ffi({**valid, **change}, set(valid))

    def test_renamed_transitive_and_conditional_dependencies(self):
        packages = {"sdk": crate("eoc"), "model": crate("eoc-model"), "middle": crate("helper")}
        members = {"sdk", "model"}
        dep = {"pkg": "other", "name": "alias", "dep_kinds": [
            {"kind": "dev", "target": None}, {"kind": "build", "target": "cfg(windows)"},
        ]}
        edges = {
            "sdk": [{"pkg": "model", "name": "eoc_model", "dep_kinds": [{"kind": None}]}],
            "model": [{"pkg": "middle", "name": "helper", "dep_kinds": [{"kind": None}]}],
            "middle": [dep], "other": [],
        }
        self.assert_dependencies(members, {**packages, "other": crate("library")}, edges)
        for name in (
            "gpui", "gpui_platform", "gpui_platform_windows", "gpui_shared_string",
            "gpui-macros", "ely-office", "ely-lok", "ely-doc", "eoc-model",
            "LibreOfficeKit-sys", "uno-service", "lok-rs", "MS_Office", "online-converter",
            "serde_json", "eoc-test-host",
        ):
            with self.subTest(name=name), self.assertRaisesRegex(AssertionError, name):
                self.assert_dependencies(members, {**packages, "other": crate(name, "api")}, edges)
        packages["other"] = crate("eoc-doc")
        with self.assertRaisesRegex(AssertionError, "eoc-doc"):
            self.assert_dependencies(members | {"other"}, packages, edges)
        dep["dep_kinds"] = [{"kind": "dev"}]
        self.assert_dependencies(members, {**packages, "other": crate("serde_json")}, edges)
        self.assert_dependencies(members | {"other"}, packages, edges)

    def test_model_cannot_import_sdk_by_alias(self):
        packages = {"api": crate("eoc"), "model": crate("eoc-model")}
        edges = {
            "api": [],
            "model": [{"pkg": "api", "name": "facade", "dep_kinds": [{"kind": None}]}],
        }
        with self.assertRaisesRegex(AssertionError, "eoc-model.*'eoc'"):
            self.assert_dependencies(set(packages), packages, edges)

    def test_document_encryption_is_only_a_registry_crate_in_io(self):
        codec = crate("msoffice-crypto") | {
            "source": "registry+https://github.com/rust-lang/crates.io-index", "version": "0.1.1",
        }
        edge = {"pkg": "codec", "name": "msoffice_crypto", "dep_kinds": [{"kind": None}]}
        packages = {"io": crate("eoc-io"), "codec": codec}
        edges = {"io": [edge], "codec": []}
        self.assert_dependencies({"io"}, packages, edges)
        for change in ({"source": None}, {"version": "0.1.0"}, {"links": "msoffice_crypto"},
                       {"targets": [{"name": "soffice", "kind": ["lib"]}]}):
            with self.subTest(change=change), self.assertRaises(AssertionError):
                self.assert_dependencies({"io"}, packages | {"codec": codec | change}, edges)
        for name in ("msoffice-crypto", "soffice", "libreoffice"):
            with self.subTest(alias=name), self.assertRaises(AssertionError):
                self.assert_dependencies({"io"}, packages, edges | {"io": [edge | {"name": name}]})
        with self.assertRaises(AssertionError):
            self.assert_dependencies({"io"}, packages | {"io": crate("eoc")}, edges)
        with self.assertRaises(AssertionError):
            self.assert_dependencies({"io"}, packages | {"codec": crate("helper")}, edges)
        self.assertTrue(forbidden("msoffice_crypto.dll"))
        self.assertTrue(forbidden("libmsoffice-crypto.so"))

    def test_release_library_names_and_native_links(self):
        edge = {"pkg": "dep", "name": "api", "dep_kinds": [{"kind": None, "target": None}]}
        edges = {"worker": [edge], "dep": []}
        packages = {"worker": crate("eoc-worker")}
        for label in (
            "libre_office_kit", "lok", "LOK_sys", "libuno_cppu", "libmergedlo", "soffice",
            "Microsoft.Office.Interop.Excel", "word_automation", "Excel_COM",
            "CloudConvert", "online_convert", "ElyOffice", "gpui_platform",
        ):
            for field in ("library", "links"):
                packages["dep"] = crate("helper", **{field: label})
                with self.subTest(label=label, field=field), self.assertRaisesRegex(
                    AssertionError, re.escape(label)
                ):
                    self.assert_dependencies({"worker"}, packages, edges)
        for name in ("loki", "blok", "arduino-uno", "office-open-xml", "excel-format",
                     "word-segmentation", "windows-sys", "convert-case", "online"):
            packages["dep"] = crate(name)
            packages["dep"]["targets"].append({"kind": ["test"], "name": "libreoffice"})
            self.assert_dependencies({"worker"}, packages, edges)

    def test_optional_alias_to_an_already_reachable_dependency(self):
        packages = {"worker": crate("eoc-worker"), "via": crate("adapter"), "dep": crate("helper")}
        via = {"pkg": "via", "name": "adapter", "dep_kinds": [{"kind": None}]}
        common = {"pkg": "dep", "name": "common", "dep_kinds": [{"kind": None}]}
        alias = {"pkg": "dep", "name": "uno_bridge", "dep_kinds": [{"kind": "dev"}]}
        edges = {"worker": [common, via], "via": [alias], "dep": []}
        self.assert_dependencies({"worker"}, packages, edges)
        # --all-features exposes activated optional dependencies as ordinary resolved edges.
        alias["dep_kinds"].append({"kind": None, "target": "cfg(windows)"})
        for name in ("uno_bridge", "LOK", "ely_lok", "office_automation", "cloud_convert"):
            alias["name"] = name
            with self.subTest(name=name), self.assertRaisesRegex(AssertionError, name):
                self.assert_dependencies({"worker"}, packages, edges)


class ReleaseImports(unittest.TestCase):
    def test_compiler_artifacts_supply_absolute_program_paths(self):
        def artifact(name, path, kind="bin", *, debug=False, test=False):
            return json.dumps({
                "reason": "compiler-artifact", "target": {"name": name, "kind": [kind]},
                "executable": path, "profile": {"debug_assertions": debug, "test": test},
            })

        worker = ROOT / "1" / "eoc-worker"
        cli = ROOT / "2" / "eoc"
        product = [artifact("eoc-worker", str(worker)), artifact("eoc", str(cli))]
        valid = "\n".join(product)
        both = {"eoc-worker": worker, "eoc": cli}
        library = artifact("eoc", None, "lib")
        messages = [library, valid, '{"reason":"build-finished","success":true}']
        self.assertEqual(release_programs("\n".join(messages)), both)
        self.assertEqual(release_programs(valid), both)
        # A package needs only the command line, which also serves as the worker.
        self.assertEqual(release_programs(product[1], ("eoc",)), {"eoc": cli})
        host = ROOT / "3" / "examples" / "eoc-test-host"
        example = artifact("eoc-test-host", str(host), "example")
        self.assertEqual(release_programs(valid + "\n" + example), both | {"eoc-test-host": host})
        self.assertEqual(release_programs(valid + "\n" + artifact("eoc-test-host", str(host))), both)
        for invalid in (
            *product, product[0] + "\n" + artifact("eoc", str(cli), debug=True),
            artifact("eoc-worker", str(worker), debug=True),
            artifact("eoc-worker", str(worker), test=True),
            valid + "\n" + artifact("eoc-test-host", str(host), "example", debug=True),
            example, valid + "\n" + example + "\n" + example,
            valid + "\n" + artifact("eoc-test-host", None, "example"),
            "", library, artifact("eoc-worker", str(worker), "example"), artifact("eoc-worker", None),
            artifact("eoc-worker", "eoc-worker"), valid + "\n" + valid, valid + "\n" + artifact("eoc", None),
        ):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                release_programs(invalid)

    def test_tool_output_includes_nested_paths_and_delayed_imports(self):
        linux = (
            "\nDynamic section at offset 0x2500 contains 3 entries:\n"
            "  Tag        Type                         Name/Value\n"
            " 0x0000000000000001 (NEEDED)             Shared library: [libc.so.6]\n"
            " 0x0000000000000001 (NEEDED)             Shared library: [libuno_cppuhelpergcc3.so.3]\n"
            " 0x0000000000000000 (NULL)               0x0\n"
        )
        darwin = (
            "/1/eoc-worker:\n"
            "\t/usr/lib/libSystem.B.dylib (compatibility version 1.0.0, current version 1356.0.0)\n"
            "\t@rpath/x y/liblok.1.dylib (compatibility version 1.0.0, current version 2.0.0, weak)\n"
        )
        windows = (
            "\nFile: Z:\\1\\eoc-worker.exe\nFormat: COFF-x86-64\nArch: x86_64\nAddressSize: 64bit\n"
            "Import {\n  Name: KERNEL32.dll\n  ImportLookupTableRVA: 0x1800\n  Symbol: Sleep (1)\n}\n"
            "DelayImport {\n  Name: MSO.DLL\n  Attributes: 0x1\n"
            "  Import {\n    Symbol: x (0)\n    Address: 0x140000001\n  }\n}\n"
        )
        for platform, output, expected in (
            ("linux", linux, ["libc.so.6", "libuno_cppuhelpergcc3.so.3"]),
            ("darwin", darwin, ["/usr/lib/libSystem.B.dylib", "@rpath/x y/liblok.1.dylib"]),
            ("win32", windows, ["KERNEL32.dll", "MSO.DLL"]),
        ):
            with self.subTest(platform=platform):
                names = parse_imports(platform, output)
                self.assertEqual(names, expected)
                self.assertEqual([name for name in names if forbidden(name)], expected[1:])
            for invalid in ("", "1", output + "1\n", output.replace(expected[1], "")):
                with self.subTest(platform=platform, invalid=invalid), self.assertRaises(ValueError):
                    parse_imports(platform, invalid)

    def test_native_names_preserve_unrelated_system_libraries(self):
        for name in (
            "libmergedlo.so", "liblibreofficekit.so.1", "@rpath/libuno_sal.3.dylib", "sofficeapp.dll",
            "libely_office.so", "libgpui.dylib", r"C:\1\Microsoft.Office.Interop.Word.dll", "WWLIB.DLL",
            "libCloudConvert.so.2", "LibreOffice.framework/Versions/A/LibreOffice", "cppuhelper3MSC.dll",
        ):
            with self.subTest(name=name):
                self.assertTrue(forbidden(name))
        for name in (
            "libloki.so.1", "/usr/lib/libSystem.B.dylib", "libgcc_s.so.1", "libc++.1.dylib",
            "OLEAUT32.dll", "ole32.dll", "MSVCRT.dll", "msodbcsql18.dll", "api-ms-win-core-synch-l1-2-0.dll",
            "/System/Library/Frameworks/CoreFoundation.framework/Versions/A/CoreFoundation",
        ):
            with self.subTest(name=name):
                self.assertFalse(forbidden(name))

    def test_tool_headers_without_imports_are_rejected(self):
        for platform, output in (
            ("linux", "Dynamic section at offset 0x10 contains 1 entry:\n"
                      "  Tag   Type   Name/Value\n 0x00000000 (NULL)   0x0\n"),
            ("darwin", "/1/eoc-worker:\n"),
            ("win32", "File: Z:\\1\\eoc-worker.exe\nFormat: COFF-x86-64\nArch: x86_64\nAddressSize: 64bit\n"),
        ):
            with self.subTest(platform=platform), self.assertRaises(ValueError):
                parse_imports(platform, output)
