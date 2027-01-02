from hashlib import sha1, sha256
from io import BytesIO
import json
from pathlib import Path
import re
import shutil
import sys
import tomllib
import tarfile
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import licenses
sys.path.pop(0)

MIT = (ROOT / "licenses/regex-1.13.2/LICENSE-MIT").read_bytes()
APACHE = (ROOT / "licenses/unicode-linebreak-0.1.5/LICENSE").read_bytes()
STAMP = "2026-12-30T00:00:00Z"


class Expressions(unittest.TestCase):
    def test_choice_prefers_one_permitted_alternative_and_keeps_every_conjunct(self):
        ranked = licenses.Inventory().permitted
        for text, expected in {
            "MIT/Apache-2.0": ("MIT",),
            "Apache-2.0 OR MIT": ("MIT",),
            "MIT OR Apache-2.0 OR LGPL-2.1-or-later": ("MIT",),
            "BSD-3-Clause OR Apache-2.0": ("BSD-3-Clause",),
            "(Apache-2.0 OR MIT) AND BSD-3-Clause": ("MIT", "BSD-3-Clause"),
            "GPL-3.0-only OR Apache-2.0 WITH LLVM-exception": ("Apache-2.0 WITH LLVM-exception",),
            "MIT OR GPL-3.0-only AND Zlib": ("MIT",),
            "GPL-3.0-only": None, "MPL-2.0": None, "LGPL-2.1-or-later": None, "AGPL-3.0-only OR MPL-2.0": None,
            "MIT AND GPL-2.0-only": None, "(MIT OR Zlib) AND MPL-2.0": None, "Proprietary": None,
        }.items():
            with self.subTest(text=text):
                self.assertEqual(licenses.choose(licenses.parse(text), ranked), expected)
        for text in ("", "MIT OR", "(MIT", "MIT)", "AND MIT", "MIT Zlib", "MIT WITH"):
            with self.subTest(text=text), self.assertRaises(ValueError):
                licenses.parse(text)
        self.assertEqual(licenses.render(licenses.parse("(MIT/Zlib) AND ISC")), "(MIT OR Zlib) AND ISC")


class Repository(unittest.TestCase):
    def test_every_locked_package_text_and_resource_passes(self):
        inventory = licenses.Inventory()
        self.assertEqual(licenses.audit(inventory), [])
        self.assertEqual(set(inventory.records), set(inventory.locked))

    def test_spelling_notice_covers_the_shipped_variants(self):
        inventory = licenses.Inventory()
        source = inventory.spelling["source"]
        sections = licenses.notice_sections((ROOT / source["license"]).read_text("utf-8"))
        self.assertEqual(list(sections), ["", "AU", "UKACD", "Affix file", "WordNet"])
        self.assertIn("COCA", sections[""])
        self.assertIn("Copyright 2000-2026 by Kevin Atkinson", sections[""])
        self.assertNotIn("Titze", sections[""])
        self.assertIn("Copyright 2016 by Benjamin Titze", sections["AU"])
        for row in inventory.spelling["dictionary"]:
            size, variant, level = re.search(r"word-list (\d+) ([A-D]) (\d)", row["command"]).groups()
            self.assertEqual((size, level), ("60", "1"))
            self.assertEqual("AU" in row["extra"], variant == "D", row["tag"])
        folder = ROOT / source["root"]
        added = set((folder / "south-africa.txt").read_text("utf-8").split())
        shared = set((folder / "common.txt").read_text("utf-8").split())
        african = shared | set((folder / "en-ZA.txt").read_text("utf-8").split())
        base = next(row for row in inventory.spelling["dictionary"] if row["tag"] == "en-ZA")["input_sha256"]
        british = shared | set((folder / "en-GB.txt").read_text("utf-8").split())
        words = "".join(f"{word}\n" for word in sorted(african - (added - british)))
        self.assertEqual(sha256(words.encode("utf-8")).hexdigest(), base)


class Changes(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = TemporaryDirectory(prefix=".licenses-", dir=ROOT / "tests")
        cls.addClassCleanup(cls.folder.cleanup)
        cls.root = Path(cls.folder.name)
        for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "LICENSE"):
            shutil.copyfile(ROOT / name, cls.root / name)
        policy = tomllib.loads((ROOT / "specs/licenses.toml").read_text("utf-8"))
        tables = policy["data"]
        folders = {Path(row["files"]).parent.as_posix() for row in tables} - {"specs"}
        folders = {name for name in folders if not name.startswith("tests/fixtures/")}
        for name in ("licenses", "specs", "tests/fixtures", "crates/eoc-doc/resources",
                     "crates/eoc/tests/robust/corpus", *sorted(folders)):
            shutil.copytree(ROOT / name, cls.root / name, ignore=shutil.ignore_patterns("__pycache__"),
                            dirs_exist_ok=True)
        for name in (row["file"] for row in policy["resource"]):
            if not (cls.root / name).exists():
                (cls.root / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(ROOT / name, cls.root / name)
        cls.locked = licenses.Inventory(cls.root).locked

    def registered(self, field, value):
        policy = tomllib.loads((ROOT / "specs/licenses.toml").read_text("utf-8"))
        found = [row["file"] for row in policy["resource"] if row[field] == value]
        self.assertTrue(found)
        return found

    def problems(self):
        return {(row["problem"], row["subject"]) for row in licenses.audit(licenses.Inventory(self.root))}

    def assert_change(self, name, change, *expected):
        path = self.root / name
        original = path.read_bytes() if path.is_file() else None
        data = change(original)
        try:
            if data is None:
                path.unlink()
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            self.assertEqual(self.problems(), set(expected))
        finally:
            if original is None:
                path.unlink()
                if path.parent.name == "added-1.0.0":
                    path.parent.rmdir()
            else:
                path.write_bytes(original)
        self.assertEqual(self.problems(), set())

    def record(self, key, **fields):
        def change(raw):
            records = json.loads(raw)
            if fields:
                records[key].update(fields)
            else:
                del records[key]
            return json.dumps(records).encode("utf-8")
        return change

    def test_missing_changed_and_extra_texts_fail(self):
        key = "regex-1.13.2"
        path = f"licenses/{key}/LICENSE-MIT"
        self.assert_change(path, lambda raw: None, ("missing_file", key), ("missing_text", key))
        self.assert_change(path, lambda raw: raw + b"\n", ("changed_file", key))
        self.assert_change(path, lambda raw: raw.replace(b"\n", b"\r\n"), ("changed_file", key))
        self.assert_change(path, lambda raw: APACHE, ("changed_file", key), ("concluded", key))
        self.assert_change(f"licenses/{key}/NOTICE", lambda raw: b"notice\n", ("unrecorded_file", key))
        self.assert_change("licenses/added-1.0.0/LICENSE", lambda raw: MIT, ("stale_folder", "added-1.0.0"))
        self.assert_change("LICENSE", lambda raw: APACHE, ("own_license", "LICENSE"),
                           *(("text_mismatch", name) for name in self.registered("text", "LICENSE")))
        nested = "regex-syntax-0.8.12"
        self.assert_change(f"licenses/{nested}/src/unicode_tables/LICENSE-UNICODE", lambda raw: None,
                           ("missing_file", nested))

    def test_non_permissive_and_unreviewed_records_fail(self):
        key, path = "regex-1.13.2", "specs/licenses.lock.json"
        for declared in ("GPL-3.0-only", "AGPL-3.0-or-later", "LGPL-2.1-only", "MPL-2.0", "MIT AND MPL-2.0"):
            with self.subTest(declared=declared):
                self.assert_change(path, self.record(key, declared=declared), ("not_permitted", key))
        self.assert_change(path, self.record(key, declared="Zlib"), ("missing_text", key))
        self.assert_change(path, self.record(key, concluded="Apache-2.0"), ("concluded", key))
        self.assert_change(path, self.record(key, others={"src/LICENSE": "unreviewed"}), ("unreviewed_file", key))
        self.assert_change(path, self.record(key), ("unrecorded", key))

    def test_lock_changes_need_a_new_record(self):
        added = (b'\n[[package]]\nname = "added"\nversion = "1.0.0"\n'
                 b'source = "registry+https://github.com/rust-lang/crates.io-index"\nchecksum = "00"\n')
        self.assert_change("Cargo.lock", lambda raw: raw + added, ("unrecorded", "added-1.0.0"))
        remote = added.replace(b"registry+https://github.com/rust-lang/crates.io-index", b"git+https://example.invalid/a")
        self.assert_change("Cargo.lock", lambda raw: raw + remote, ("source", "added-1.0.0"))
        key = "regex-1.13.2"
        checksum = self.locked[key]["checksum"].encode()
        self.assert_change("Cargo.lock", lambda raw: raw.replace(checksum, b"0" * 64), ("checksum", key))
        self.assert_change("Cargo.lock", lambda raw: raw.replace(b'name = "regex"\nversion = "1.13.2"',
                                                                 b'name = "regex"\nversion = "1.13.3"'),
                           ("unrecorded", "regex-1.13.3"), ("stale_record", key), ("stale_folder", key))

    def test_toolchain_word_lists_and_media_are_registered(self):
        page = "licenses/rust-std-1.100.1/COPYRIGHT-library.html"
        self.assert_change(page, lambda raw: None, ("missing_file", "rust-std-1.100.1"))
        self.assert_change(page, lambda raw: raw.replace(b"MPL-2.0", b"GPL-3.0").replace(b"foldhash-0.2.0", b"other-1.0.0"),
                           ("changed_file", "rust-std-1.100.1"))
        self.assert_change("specs/licenses.toml", lambda raw: raw.replace(b"fortanix-sgx-abi-0.6.1", b"none"),
                           ("not_permitted", "rust-std-1.100.1"))
        self.assert_change("rust-toolchain.toml", lambda raw: raw.replace(b"1.100.1", b"1.100.2"),
                           ("missing_file", "rust-std-1.100.2"), ("stale_folder", "rust-std-1.100.1"))
        notice = "licenses/esdb-92f7c7b/Copyright"
        self.assert_change(notice, lambda raw: raw.replace(b"=== AU\n", b"AU\n"),
                           ("changed_file", "spelling"), ("missing_text", "spelling"))
        lists = "crates/eoc-doc/resources/spelling"
        self.assert_change(f"{lists}/en-AU.txt", lambda raw: raw + b"extra\n", ("changed_file", "spelling"))
        self.assert_change(f"{lists}/en-NZ.txt", lambda raw: b"extra\n", ("unregistered_resource", "spelling"))
        for path in ("crates/eoc-doc/resources/table.txt", "tests/fixtures/added.TTF", "specs/added.icc"):
            with self.subTest(path=path):
                self.assert_change(path, lambda raw: b"data", ("unregistered_resource", path))
        for path in ("specs/added.csv", "bench/added.tsv", ".github/added.csv"):
            with self.subTest(path=path):
                self.assert_change(path, lambda raw: b"a\n", ("unregistered_data", path))
        self.assert_change("specs/functions.tsv", lambda raw: None, ("stale_policy", "specs/functions.tsv"))
        font = "tests/fixtures/fonts/Latn/font.ttf"
        self.assert_change(font, lambda raw: raw + b"\0", ("changed_file", font))
        notice = "tests/fixtures/fonts/Latn/OFL.txt"
        self.assertIn(font, self.registered("text", notice))
        self.assert_change(notice, lambda raw: MIT, *(("text_mismatch", name) for name in self.registered("text", notice)))
        self.assert_change("specs/licenses.toml", lambda raw: raw.replace(b'test_only = ["OFL-1.1"]', b"test_only = []"),
                           *(("not_permitted", name) for name in self.registered("license", "OFL-1.1")))


class Archives(unittest.TestCase):
    key = "regex-1.13.2"

    def classify(self, declared, files):
        inventory = licenses.Inventory()
        with TemporaryDirectory(prefix=".archive-", dir=ROOT / "tests") as folder:
            data = BytesIO()
            manifest = f'[package]\nname = "regex"\nversion = "1.13.2"\nlicense = "{declared}"\n'.encode()
            with tarfile.open(fileobj=data, mode="w:gz") as archive:
                for name, raw in {"Cargo.toml": manifest, "src/license.rs": b"", **files}.items():
                    item = tarfile.TarInfo(f"{self.key}/{name}")
                    item.size = len(raw)
                    archive.addfile(item, BytesIO(raw))
            (Path(folder) / f"{self.key}.crate").write_bytes(data.getvalue())
            with self.assertRaisesRegex(ValueError, "checksum"):
                licenses.read_archive(inventory, self.key, Path(folder))
            inventory.locked[self.key]["checksum"] = sha256(data.getvalue()).hexdigest()
            manifest, found = licenses.read_archive(inventory, self.key, Path(folder))
            return licenses.classify(inventory, self.key, manifest, found)

    def test_texts_are_sorted_by_licence_and_nested_notices_need_review(self):
        record, kept = self.classify("MIT OR Apache-2.0", {
            "LICENSE-MIT": MIT, "LICENSE": MIT, "LICENSE-APACHE": APACHE, "AUTHORS": b"A\n", "src/data/NOTICE": b"B\n",
        })
        self.assertEqual(record["concluded"], "MIT")
        self.assertEqual(record["others"], {
            "LICENSE": "duplicate", "LICENSE-APACHE": "alternative", "src/data/NOTICE": "unreviewed",
        })
        self.assertEqual(kept, {"LICENSE-MIT": MIT, "AUTHORS": b"A\n", "src/data/NOTICE": b"B\n"})
        record, kept = self.classify("MIT OR Apache-2.0", {"LICENSE": APACHE})
        self.assertEqual((record["concluded"], kept), ("Apache-2.0", {"LICENSE": APACHE}))
        record, _ = self.classify("MIT", {"LICENSE": MIT, "NOTICE": APACHE})
        self.assertEqual(record["others"], {"NOTICE": "unreviewed"})
        for declared, files in (("GPL-3.0-only", {"LICENSE": MIT}), ("MIT", {})):
            with self.subTest(declared=declared):
                self.assertIsNone(self.classify(declared, files)[0]["concluded"])


    def test_update_restores_archive_texts_and_leaves_other_files_for_review(self):
        with TemporaryDirectory(prefix=".update-", dir=ROOT / "tests") as folder:
            root = Path(folder)
            for name in ("Cargo.toml", "rust-toolchain.toml", "specs/licenses.toml", "specs/spelling.toml"):
                (root / name).parent.mkdir(exist_ok=True)
                shutil.copyfile(ROOT / name, root / name)
            data = BytesIO()
            with tarfile.open(fileobj=data, mode="w:gz") as archive:
                for name, raw in {"Cargo.toml": b'[package]\nlicense = "MIT OR Apache-2.0"\n',
                                  "LICENSE-MIT": MIT, "LICENSE-APACHE": APACHE}.items():
                    item = tarfile.TarInfo(f"added-1.0.0/{name}")
                    item.size = len(raw)
                    archive.addfile(item, BytesIO(raw))
            (root / "added-1.0.0.crate").write_bytes(data.getvalue())
            (root / "Cargo.lock").write_text(
                f'[[package]]\nname = "added"\nversion = "1.0.0"\nsource = "{licenses.REGISTRY}"\n'
                f'checksum = "{sha256(data.getvalue()).hexdigest()}"\n', "utf-8")
            texts = root / "licenses/added-1.0.0"
            texts.mkdir(parents=True)
            (texts / "LICENSE-APACHE").write_bytes(APACHE)
            (texts / "UPSTREAM").write_bytes(b"text")
            expected = ["licenses/added-1.0.0/LICENSE-APACHE", "licenses/added-1.0.0/LICENSE-MIT",
                        "specs/licenses.lock.json"]
            self.assertEqual(licenses.update(licenses.Inventory(root), root, True), expected)
            self.assertEqual({path.name for path in texts.iterdir()}, {"LICENSE-APACHE", "UPSTREAM"})
            self.assertEqual(licenses.update(licenses.Inventory(root), root, False), expected)
            self.assertEqual({path.name for path in texts.iterdir()}, {"LICENSE-MIT", "UPSTREAM"})
            inventory = licenses.Inventory(root)
            self.assertEqual(licenses.update(inventory, root, True), [])
            found = []
            licenses.audit_packages(inventory, lambda *problem: found.append(problem))
            self.assertIn(("unrecorded_file", "added-1.0.0", "UPSTREAM"), found)


class Documents(unittest.TestCase):
    def test_spdx_and_notices_follow_each_target(self):
        inventory = licenses.Inventory()
        names = {}
        for target in inventory.policy["targets"]:
            with self.subTest(target=target):
                document, keys = licenses.spdx(inventory, target, [], STAMP)
                names[target] = set(keys)
                self.assert_document(inventory, document)
                text = licenses.notices(inventory, keys)
                for key in keys:
                    for path in inventory.texts(key).values():
                        self.assertIn(path.read_text("utf-8").strip("\r\n"), text, key)
                self.assertIn((ROOT / inventory.spelling["source"]["license"]).read_text("utf-8").strip(), text)
                self.assertIn("Copyright notices for The Rust Standard Library", text)
                self.assertNotIn("<details>", text)
        windows, *unix = names.values()
        self.assertIn("windows-sys-0.61.2", windows)
        self.assertTrue(all("windows-sys-0.61.2" not in keys and "libc-0.2.191" in keys for keys in unix))
        for keys in names.values():
            self.assertLessEqual({"regex-1.13.2", "perennial-0.1.0", "msoffice-crypto-0.1.1"}, keys)
            self.assertFalse({key for key in keys if key.startswith("eoc")})

    def assert_document(self, inventory, document):
        entries = [*document["packages"], *document["files"]]
        ids = [entry["SPDXID"] for entry in entries]
        self.assertEqual(len(ids), len(set(ids)))
        for identity in ids:
            self.assertRegex(identity, r"^SPDXRef-[A-Za-z0-9.-]+$")
        known = {*ids, "SPDXRef-DOCUMENT"}
        for relation in document["relationships"]:
            self.assertLessEqual({relation["spdxElementId"], relation["relatedSpdxElement"]}, known)
        related = {relation[side] for relation in document["relationships"]
                   for side in ("spdxElementId", "relatedSpdxElement")}
        self.assertEqual(related, known)
        files = {file["SPDXID"] for file in document["files"]}
        contained = {relation["relatedSpdxElement"] for relation in document["relationships"]
                     if relation["relationshipType"] == "CONTAINS"}
        self.assertFalse(files & contained)
        external = {f"{p['name']}-{p['versionInfo']}": p for p in document["packages"] if "externalRefs" in p}
        for key, entry in external.items():
            self.assertEqual(entry["checksums"][0]["checksumValue"], inventory.locked[key]["checksum"])
            self.assertEqual(entry["licenseConcluded"], inventory.records[key]["concluded"])
        defined = {row["licenseId"]: row["extractedText"] for row in document["hasExtractedLicensingInfos"]}
        used = set(re.findall(r"LicenseRef-[\w-]+", json.dumps(entries)))
        self.assertEqual(used, set(defined))
        self.assertIn("COCA", defined["LicenseRef-ESDB"])
        self.assertIn("Benjamin Titze", defined["LicenseRef-ESDB-AU"])
        concluded = {file["fileName"].rsplit("/", 1)[1]: file["licenseConcluded"] for file in document["files"]}
        self.assertEqual(concluded["en-AU.txt"], "LicenseRef-ESDB AND LicenseRef-ESDB-AU")
        self.assertEqual(concluded["en-ZA.txt"], "LicenseRef-ESDB AND MIT")
        self.assertEqual(concluded["south-africa.txt"], "MIT")

    def test_release_programs_carry_hashes_and_system_libraries(self):
        inventory = licenses.Inventory()
        target = inventory.policy["targets"][2]
        with TemporaryDirectory(prefix=".program-", dir=ROOT / "tests") as folder:
            program = Path(folder) / "eoc-worker"
            program.write_bytes(b"program")
            with patch.object(licenses, "check_imports", return_value=["libc.so.6", "libgcc_s.so.1"]):
                document, _ = licenses.spdx(inventory, target, [program], STAMP)
            with patch.object(licenses, "check_imports", return_value=["libother.so.1"]), \
                    self.assertRaisesRegex(ValueError, "unregistered_system_library"):
                licenses.spdx(inventory, target, [program], STAMP)
        self.assert_document(inventory, document)
        entry, = (file for file in document["files"] if file["fileName"] == "./eoc-worker")
        self.assertEqual({row["algorithm"]: row["checksumValue"] for row in entry["checksums"]}, {
            "SHA1": sha1(b"program").hexdigest(), "SHA256": sha256(b"program").hexdigest(),
        })
        linked = {row["relatedSpdxElement"] for row in document["relationships"]
                  if row["spdxElementId"] == entry["SPDXID"] and row["relationshipType"] == "DYNAMIC_LINK"}
        self.assertEqual(linked, {"SPDXRef-Package-system-libc.so.6", "SPDXRef-Package-system-libgcc-s.so.1"})

    def test_a_windows_program_without_the_runtime_dll_states_that_it_contains_the_runtime(self):
        inventory = licenses.Inventory()
        target = inventory.policy["targets"][0]
        for imports, contained in ((["KERNEL32.dll"], True), (["KERNEL32.dll", "VCRUNTIME140.dll"], False)):
            with self.subTest(imports=imports), TemporaryDirectory(prefix=".program-", dir=ROOT / "tests") as folder:
                program, library = Path(folder) / "eoc.exe", Path(folder) / "eoc_ffi.lib"
                program.write_bytes(b"MZ")
                library.write_bytes(b"!<arch>\n")
                with patch.object(licenses, "check_imports", return_value=imports):
                    document, _ = licenses.spdx(inventory, target, [program, library], STAMP)
                self.assert_document(inventory, document)
                linked = {row["spdxElementId"] for row in document["relationships"]
                          if row["relatedSpdxElement"] == "SPDXRef-Package-Microsoft-C-runtime"}
                self.assertEqual(linked, {"SPDXRef-File-eoc.exe"} if contained else set())

    def test_dynamic_libraries_must_be_registered_for_the_target(self):
        inventory = licenses.Inventory()
        windows, mac, linux, arm = inventory.policy["targets"]
        self.assertEqual(licenses.system_provider(inventory, windows, "KERNEL32.dll"), "Microsoft Corporation")
        self.assertEqual(licenses.system_provider(inventory, mac, "/usr/lib/libSystem.B.dylib"), "Apple Inc.")
        self.assertEqual(licenses.system_provider(inventory, linux, "librt.so.1"), "GNU C Library")
        self.assertEqual(licenses.system_provider(inventory, arm, "libgcc_s.so.1"), "GNU Compiler Collection")
        for target, library in ((windows, "libc.so.6"), (linux, "libssl.so.3"), (mac, "/opt/lib/libz.dylib"),
                                (windows, "mso.dll")):
            with self.subTest(library=library), self.assertRaisesRegex(ValueError, "unregistered_system_library"):
                licenses.system_provider(inventory, target, library)


if __name__ == "__main__":
    unittest.main()
