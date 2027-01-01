import io
import json
import re
import subprocess
import sys
import tarfile
import tomllib
import unittest
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts"))
import licenses
import package
sys.path.pop(0)

SPEC = tomllib.loads((ROOT / "specs/release.toml").read_text("utf-8"))
MANIFEST = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))
SEMVER = re.compile(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(-[0-9A-Za-z.-]+)?")


def constant(path, pattern):
    return re.search(pattern, (ROOT / path).read_text("utf-8"))[1]


class Versions(unittest.TestCase):
    def test_every_crate_has_the_version_of_the_product(self):
        self.assertRegex(MANIFEST["workspace"]["package"]["version"], rf"^{SEMVER.pattern}$")
        for path in sorted((ROOT / "crates").glob("*/Cargo.toml")):
            crate = tomllib.loads(path.read_text("utf-8"))["package"]
            self.assertEqual(crate["version"], {"workspace": True}, path)

    def test_interfaces_have_their_own_versions(self):
        versions = dict(SPEC["versions"])
        value = int(constant("crates/eoc-ffi/include/eoc.h", r"#define EOC_ABI_VERSION (0x\w+)u"), 16)
        self.assertEqual(versions.pop("c_abi"), f"{value >> 16}.{value & 0xffff}")
        self.assertEqual(int(constant("crates/eoc-ffi/src/abi.rs", r"EOC_ABI_VERSION: u32 = (0x[\w]+);")
                             .replace("_", ""), 16), value)
        frozen = versions.pop("c_abi_frozen")
        headers = sorted((ROOT / "crates/eoc-ffi/tests/c").glob("v*/eoc.h"))
        self.assertEqual([path.parent.name for path in headers], [f"v{name.replace('.', '_')}" for name in frozen])
        for path, name in zip(headers, frozen):
            old = int(re.search(r"#define EOC_ABI_VERSION (0x\w+)u", path.read_text("utf-8"))[1], 16)
            self.assertEqual(f"{old >> 16}.{old & 0xffff}", name)
            self.assertEqual(old >> 16, value >> 16)
            self.assertLess(old, value)
        protocol = constant("crates/eoc-worker/src/lib.rs", r"PROTOCOL_VERSION: u16 = (\d+);")
        self.assertEqual(versions.pop("worker_protocol"), int(protocol))
        recovery = constant("crates/eoc/src/recovery.rs", r"FORMAT_VERSION: u16 = (\d+);")
        self.assertEqual(versions.pop("recovery_format"), int(recovery))
        self.assertEqual(versions, {})


class Targets(unittest.TestCase):
    def test_every_target_states_its_system_and_stays_on_the_baseline(self):
        rows = {row["triple"]: row for row in SPEC["target"]}
        self.assertEqual(list(rows), licenses.Inventory().policy["targets"])
        self.assertNotIn("x86_64-apple-darwin", rows)
        kernels = "".join(path.read_text("utf-8") for path in (ROOT / "crates/eoc-render/src/simd").glob("*.rs"))
        used = {name for names in re.findall(r'target_feature\(enable = "([^"]+)"\)', kernels) for name in names.split(",")}
        self.assertEqual(used, {"sse2", "avx2", "avx512f", "avx512bw", "neon"})
        backends = set(MANIFEST["workspace"]["dependencies"]["wgpu"]["features"])
        for name in ("eoc-cli", "eoc-worker", "eoc-ffi"):
            crate = tomllib.loads((ROOT / f"crates/{name}/Cargo.toml").read_text("utf-8"))
            self.assertNotIn("gpu", json.dumps(crate), name)
        for triple, row in rows.items():
            with self.subTest(triple=triple):
                self.assertIn(f"-Ctarget-cpu={row['cpu']}", row["rustflags"])
                self.assertNotIn("native", json.dumps(row))
                self.assertFalse([flag for flag in row["rustflags"] if "target-feature" in flag])
                self.assertEqual(row["optional"], sorted(used - {"sse2", "neon"}) if triple.startswith("x86_64") else [])
                windows = triple.endswith("-windows-msvc")
                self.assertTrue(row["system"])
                # A clean Windows runs the programs. Elsewhere the C library belongs to the system.
                self.assertEqual(bool(row["runtime"]), not windows)
                self.assertEqual(row.get("self_contained_rustflags"), ["-Ctarget-feature=+crt-static"] if windows else None)
                self.assertEqual("VCRUNTIME140.dll" in row.get("static_library_runtime", []), windows)
                self.assertEqual(row["graphics"], ["cpu"])
                self.assertLessEqual(set(row["graphics_feature"]), backends)
        for path in [ROOT / "Cargo.toml", *(ROOT / "crates").glob("*/Cargo.toml"), *(ROOT / "crates").glob("*/build.rs")]:
            self.assertNotIn("target-cpu", path.read_text("utf-8"), path)
        self.assertFalse((ROOT / ".cargo").exists())

    def test_both_workflows_build_the_same_targets_with_the_same_tools(self):
        folder = ROOT / ".github/workflows"
        texts = {name: (folder / name).read_text("utf-8") for name in ("rust.yml", "release.yml")}
        matrix = {name: re.findall(r"os: (\S+)\n\s+target: (\S+)\n\s+sha256: (\w{64})", text) for name, text in texts.items()}
        self.assertEqual(matrix["rust.yml"], matrix["release.yml"])
        self.assertEqual([row[1] for row in matrix["release.yml"]], [row["triple"] for row in SPEC["target"]])
        for name, text in texts.items():
            actions = re.findall(r"uses: (\S+)", text)
            self.assertTrue(actions)
            for action in actions:
                self.assertRegex(action, r"^actions/[\w-]+@[0-9a-f]{40}$", name)
        release = texts["release.yml"]
        self.assertEqual(re.findall(r"(\w[\w-]*): (?:read|write)\b", release), ["contents"])
        self.assertNotIn("secrets.", release)
        self.assertNotRegex(release, r"gh release|cargo publish|upload-release|action-gh-release")


class Profile(unittest.TestCase):
    def test_panics_unwind_and_symbols_are_separated_by_the_package_script(self):
        self.assertEqual(set(MANIFEST["profile"]), {"release", "dist", "clients"})
        release, dist = MANIFEST["profile"]["release"], MANIFEST["profile"]["dist"]
        self.assertEqual(release, {"panic": "unwind", "incremental": False})
        # Without an override of its own, dist unwinds as release does.
        self.assertEqual(dist["inherits"], "release")
        self.assertFalse({"panic", "incremental"} & set(dist))
        self.assertFalse(dist["strip"])
        self.assertTrue(dist["debug"])

    def test_settings_of_the_caller_do_not_reach_the_build(self):
        for name in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_RUSTFLAGS", "CARGO_PROFILE_RELEASE_LTO",
                     "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER", "RUSTC_WRAPPER", "CARGO_INCREMENTAL"):
            self.assertTrue(package.FOREIGN.match(name), name)
        for name in ("CARGO_HOME", "PATH", "CARGO_BUILD_JOBS", "CARGO_NET_OFFLINE", "CARGO_BUILD_GC_MAX_SIZE"):
            self.assertFalse(package.FOREIGN.match(name), name)


class Baseline(unittest.TestCase):
    def test_a_windows_program_that_needs_a_c_runtime_dll_is_refused(self):
        target = next(row for row in SPEC["target"] if row["triple"] == "x86_64-pc-windows-msvc")
        own = ["KERNEL32.dll", "ntdll.dll", "bcryptprimitives.dll", "api-ms-win-core-synch-l1-2-0.dll"]
        with patch.object(package, "MACOS", False), patch.object(package, "check_imports", lambda _: own):
            self.assertIsNone(package.check_baseline(target, Path("eoc.exe")))
        for name in ("VCRUNTIME140.dll", "vcruntime140_1.dll", "MSVCP140.dll", "ucrtbase.dll", "api-ms-win-crt-heap-l1-1-0.dll"):
            with patch.object(package, "MACOS", False), patch.object(package, "check_imports", lambda _: [*own, name]), \
                    self.subTest(name=name), self.assertRaises(ValueError):
                package.check_baseline(target, Path("eoc.exe"))

    def test_a_program_that_needs_a_newer_c_library_is_refused(self):
        target = next(row for row in SPEC["target"] if row["triple"] == "x86_64-unknown-linux-gnu")
        listed = "  0x0010:   Name: GLIBC_2.2.5  Flags: none  Version: 3\n  0x0020:   Name: GLIBC_{}  Flags: none  Version: 2\n"
        with patch.object(package, "read", lambda *_: listed.format("2.28")):
            self.assertEqual(package.check_baseline(target, Path("eoc")), "glibc 2.28")
        for version in ("2.29", "2.100", "3.0"):
            with patch.object(package, "read", lambda *_: listed.format(version)), self.assertRaises(ValueError):
                package.check_baseline(target, Path("eoc"))


class Archive(unittest.TestCase):
    def setUp(self):
        folder = TemporaryDirectory(prefix=".release-", dir=ROOT / "tests")
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def tree(self, place, *, listed=b"program"):
        root = self.folder / place / "eoc-1"
        (root / "bin").mkdir(parents=True)
        (root / package.LINKED).write_bytes(b"program")
        (root / package.LINK).hardlink_to(root / package.LINKED)
        sums = [f"{sha256(listed).hexdigest()}  {name}\n" for name in (package.LINKED, package.LINK)]
        (root / package.SUMS).write_text("".join(sums), "utf-8", newline="\n")
        return root

    def pack(self, root, stamp, place):
        output = self.folder / place
        output.mkdir()
        return package.pack(root, stamp, output)

    def extract(self, archive, place):
        work = self.folder / place
        work.mkdir()
        return package.extract(archive, work)

    def test_the_same_files_give_the_same_archive_with_one_program_under_two_names(self):
        first = self.pack(self.tree("a"), 1_800_000_000, "b")
        second = self.pack(self.tree("c"), 1_800_000_000, "d")
        self.assertEqual(first.read_bytes(), second.read_bytes())
        root = self.extract(first, "e")
        self.assertEqual((root / package.LINK).read_bytes(), b"program")
        self.assertTrue((root / package.LINK).samefile(root / package.LINKED))
        with tarfile.open(first) as archive:
            self.assertEqual([item.name for item in archive if item.islnk()], [f"eoc-1/{package.LINK}"])

    def test_the_program_counts_once_only_when_both_names_are_one_file(self):
        root = self.tree("a")
        names = [root / package.LINKED, root / package.LINK]
        self.assertEqual(package.stripped_bytes(names), len(b"program"))
        names[1].unlink()
        names[1].write_bytes(b"program")
        self.assertEqual(package.stripped_bytes(names), 2 * len(b"program"))

    def test_changed_missing_and_unlisted_files_are_refused(self):
        with self.assertRaises(ValueError):
            self.extract(self.pack(self.tree("a", listed=b"other"), 1_800_000_000, "b"), "c")
        root = self.tree("d")
        (root / "added").write_bytes(b"")
        with self.assertRaises(ValueError):
            self.extract(self.pack(root, 1_800_000_000, "e"), "f")
        root = self.tree("g")
        (root / package.LINKED).write_bytes(b"changed")
        with self.assertRaises(ValueError):
            self.extract(self.pack(root, 1_800_000_000, "h"), "i")

    def crafted(self, name, kind=tarfile.REGTYPE, *, target="eoc-1/good", good="eoc-1/good", twice=False):
        """An archive with one good file followed by one crafted member."""
        path = self.folder / "crafted.tar.gz"
        path.unlink(missing_ok=True)
        with tarfile.open(path, "w:gz") as archive:
            for name, kind in [(good, tarfile.REGTYPE), *[(name, kind)] * (2 if twice else 1)]:
                item = tarfile.TarInfo(name)
                item.type, item.linkname = kind, target if kind in (tarfile.SYMTYPE, tarfile.LNKTYPE) else ""
                archive.addfile(item)
        return path

    def assert_refused(self, reason, archive):
        work = self.folder / "refused"
        work.mkdir(exist_ok=True)
        with self.assertRaisesRegex(ValueError, reason):
            package.extract(archive, work)
        self.assertEqual(list(work.iterdir()), [])
        self.assertFalse((self.folder / "outside").exists())

    def test_names_that_leave_the_folder_are_refused_before_anything_is_written(self):
        for name in ("../outside", "eoc-1/../../outside", "eoc-1/..", "/outside", "//host/outside", ".",
                     "C:/outside", "C:outside", "..\\outside", "eoc-1\\file", "eoc-1/file:stream"):
            with self.subTest(name=name):
                self.assert_refused("name", self.crafted(name))

    def test_links_and_special_files_are_refused_before_anything_is_written(self):
        for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.FIFOTYPE):
            with self.subTest(kind=kind):
                self.assert_refused("kind", self.crafted("eoc-1/item", kind))

    def test_only_the_second_name_of_the_program_may_be_a_link(self):
        link, program = f"eoc-1/{package.LINK}", f"eoc-1/{package.LINKED}"
        for name, kind, target, good in (
            (link, tarfile.SYMTYPE, program, program), (link, tarfile.LNKTYPE, "eoc-1/good", "eoc-1/good"),
            (link, tarfile.LNKTYPE, program, "eoc-1/good"), (link, tarfile.LNKTYPE, f"/{program}", program),
            (link, tarfile.LNKTYPE, f"eoc-1/../{program}", program), ("eoc-1/bin/other", tarfile.LNKTYPE, program, program),
            (f"eoc-2/{package.LINK}", tarfile.LNKTYPE, program, program),
        ):
            with self.subTest(name=name, target=target, good=good):
                self.assert_refused("kind", self.crafted(name, kind, target=target, good=good))
        self.assert_refused("twice", self.crafted(link, tarfile.LNKTYPE, target=program, good=program, twice=True))

    def test_a_file_listed_twice_is_refused_and_folders_are_accepted(self):
        self.assert_refused("twice", self.crafted("eoc-1/item", twice=True))
        # The folder passes, and the missing list of digests is what stops this archive.
        work = self.folder / "folder"
        work.mkdir()
        with self.assertRaises(FileNotFoundError):
            package.extract(self.crafted("eoc-1/empty/", tarfile.DIRTYPE), work)
        self.assertEqual([path.name for path in (work / "eoc-1").iterdir()], ["good"])

    def test_the_shipped_sources_form_a_workspace_without_tests(self):
        package.copy_sources(self.folder)
        rust = self.folder / "rust"
        self.assertEqual({path.name for path in (rust / "crates").iterdir()}, {path.name for path in (ROOT / "crates").iterdir()})
        data = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--offline", "--no-deps", "--format-version", "1"], cwd=rust,
        ))
        kinds = {kind for crate in data["packages"] for target in crate["targets"] for kind in target["kind"]}
        self.assertIn("example", kinds)
        self.assertNotIn("test", kinds)

    def debian(self, name, link=""):
        body = io.BytesIO()
        with tarfile.open(fileobj=body, mode="w:xz") as archive:
            item = tarfile.TarInfo(name)
            item.size = 0 if link else 2
            item.type, item.linkname = (tarfile.SYMTYPE, link) if link else (tarfile.REGTYPE, "")
            archive.addfile(item, None if link else io.BytesIO(b"ok"))
        data = body.getvalue()
        return b"!<arch>\n" + f"{'data.tar.xz':<16}{0:<12}{0:<6}{0:<6}{100644:<8}{len(data):<10}`\n".encode() + data

    def test_debian_packages_stay_inside_their_folder(self):
        folder = self.folder / "root"
        self.assertEqual(package.unpack_deb(self.debian("./lib/a"), folder), {})
        self.assertEqual((folder / "lib/a").read_bytes(), b"ok")
        self.assertEqual(package.unpack_deb(self.debian("./usr/lib/b", "/lib/a"), folder),
                         {folder / "usr/lib/b": folder / "lib/a"})
        self.assertEqual(package.unpack_deb(self.debian("./usr/b", "../../../a"), folder),
                         {folder / "usr/b": folder / "a"})
        for data in (self.debian("./../a"), b"no archive"):
            with self.assertRaises(ValueError):
                package.unpack_deb(data, folder)
        self.assertFalse((self.folder / "a").exists())


if __name__ == "__main__":
    unittest.main()
