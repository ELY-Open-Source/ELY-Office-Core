import json
import sys
import tempfile
import unittest
import zlib
from collections import Counter
from hashlib import sha256
from pathlib import Path
from random import Random
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bench"))
import make
from gen import plan
from gen.wire import Deflate, Rng
sys.path.pop(0)

MAIN = {"docx", "odt", "xlsx", "ods", "pptx", "odp"}
OPENS = {"new", "open", "fully_available"}
FIXED = "3c0f57c11c9d4fb014478aeebe72453b26d557564c9eb565c05e1833b5e64abe"


class BenchManifest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.data = make.frozen()
        cls.files = {row["path"]: row for row in cls.data["files"]}
        cls.kernel = [s for s in cls.data["scenarios"] if s["layer"] == "kernel"]
        cls.desktop = [s for s in cls.data["scenarios"] if s["layer"] == "desktop"]

    def test_sample_counts(self):
        rows = self.data["files"]
        groups = Counter(row["group"] for row in rows)
        for name in ("D1", "D2", "T1", "T2", "S1", "S2"):
            self.assertEqual(groups[name], 10, name)
        parts = {name: n for name, n in groups.items() if name.startswith("T3-")}
        self.assertEqual((len(parts), set(parts.values())), (10, {10}))
        self.assertEqual({r["format"] for r in rows if r["load"] == "E0"}, MAIN)
        self.assertEqual(sum(r["load"] == "E0" for r in rows), 6)
        for form in ("odt", "ods", "odp"):
            self.assertEqual((groups[f"O1-{form}"], groups[f"O1-{form}-extended"]), (10, 10))
            versions = Counter(r["format"] for r in rows if r["group"] == f"O1-{form}")
            self.assertEqual(set(versions), {f"{form}-{v}" for v in ("1.2", "1.3", "1.4")})
        self.assertEqual(len({r["sha256"] for r in rows}), len(rows))
        self.assertEqual(list(self.files), [f"out/{name}" for name in make.ITEMS])

    def test_generated_files_never_count_as_real_ones(self):
        self.assertTrue(all("stand-in" in r["group"] for r in self.data["files"] if r["load"] == "R1"))
        missing = [m for m in self.data["missing"] if m["load"] == "R1"]
        self.assertEqual(max(len(m.get("formats", ())) for m in missing), 23)
        self.assertEqual({m["status"] for m in self.data["missing"]}, {"unverified"})

    def test_multiple_document_sets(self):
        sets = self.data["sets"]
        self.assertEqual({k: len(v["files"]) for k, v in sets.items()}, {
            "doc-20": 20, "table-20": 20, "show-20": 20, "doc-100": 100, "table-100": 100, "show-100": 100, "mixed-60": 60})
        loads = {"doc": ("D2", "D1"), "table": ("T2", "T1"), "show": ("S2", "S1")}
        for name, item in sets.items():
            names = item["files"]
            self.assertEqual(len({self.files[f"out/{n}"]["sha256"] for n in names}), len(names))
            self.assertEqual(sorted(item["batch"]), sorted(names))
            self.assertLessEqual(set(item["front"]), set(names))
            found = Counter(self.files[f"out/{n}"]["load"] for n in names)
            app, _, size = name.partition("-")
            wanted = Counter()
            for large, regular in (loads.values() if app == "mixed" else [loads[app]]):
                wanted += Counter({large: 1, regular: 19})
            self.assertEqual(found, wanted + Counter({"R1": 80} if size == "100" else {}))

    def test_scenarios_name_their_inputs_limits_and_endpoints(self):
        scenarios = self.data["scenarios"]
        self.assertEqual(len({s["id"] for s in scenarios}), len(scenarios))
        self.assertEqual({s["endpoint"] for s in scenarios}, set(self.data["endpoints"]))
        groups = {r["group"] for r in self.data["files"]}
        for s in scenarios:
            with self.subTest(id=s["id"]):
                self.assertTrue({"app", "format", "load", "state", "metric", "rule", "against", "tolerance"} <= s.keys())
                self.assertGreater(s["timeout_ms"], 0)
        for s in self.kernel:
            with self.subTest(id=s["id"]):
                opens = s["operation"] in OPENS
                self.assertEqual(opens, s["state"] != "prepared")
                self.assertTrue(s["pass"] == "first" or not opens)
                self.assertEqual(s["metric"] == "memory", "interval_ms" in s)
                self.assertGreaterEqual(len(s["inputs"]), 1)
                for item in s["inputs"]:
                    paths = item.get("path", [])
                    self.assertEqual(not paths, s["operation"] == "new")
                    self.assertEqual(item.get("sha256", []), [self.files[p]["sha256"] for p in paths])
                    self.assertTrue(s["expect"] or item["expect"])
        for s in self.desktop:
            self.assertTrue(set(s.get("groups", ())) <= groups)
            self.assertTrue(s.get("set") in {None, *self.data["sets"]})

    def test_common_actions_budgets_and_first_opens(self):
        wanted = {"open.cold", "open.hot", "open.ready", "open.prelaunched", "input.single", "scroll", "zoom", "undo", "save",
                  "save_as", "reopen", "pdf", "print_preview", "print", "close", "batch.paste", "batch.replace", "batch.typing"}
        ids = {s["id"] for s in self.desktop}
        for name in ("D1", "D2", "T1", "T2", "T3", "S1", "S2", "O1-odt", "O1-ods", "O1-odp", "O1-odt-extended"):
            self.assertEqual([a for a in sorted(wanted) if f"desktop/{name}/{a}" not in ids], [], name)
        limits = {(s["id"], s["budget"]) for s in self.data["scenarios"] if "budget" in s}
        for layer, table in (("kernel", plan.KERNEL_BUDGET), ("desktop", plan.DESKTOP_BUDGET)):
            for (name, action), limit in table.items():
                self.assertIn((f"{layer}/{name}/{action}", limit), limits)
        first = [s for s in self.desktop if s["state"] in ("after_install", "after_restart")]
        self.assertEqual(Counter(s["app"] for s in first), {"doc": 2, "table": 2, "show": 2})
        for state in ("after_install", "after_restart"):
            rounds = [len(s["files"]) * s["rounds_per_file"] for s in first if s["state"] == state]
            self.assertEqual(sum(rounds), 90)

    def test_single_factor_comparisons_change_one_setting_of_an_existing_scenario(self):
        varied = {s["id"]: s for s in self.kernel if "vary" in s}
        wanted = {f"kernel/{name}/{action}.{label}" for (name, action), labels in plan.SINGLE.items() for label in labels}
        self.assertEqual(set(varied), wanted)
        self.assertEqual({s["vary"]["key"] for s in varied.values()}, {"parallelism", "block_size", "simd", "layout_cache"})
        known = {s["id"]: s for s in self.kernel}
        for name, s in varied.items():
            with self.subTest(id=name):
                base = known.get(name.rsplit(".", 1)[0])
                self.assertEqual(tuple(s["vary"].values()), plan.VARY[name.rsplit(".", 1)[1]])
                if s["operation"] == "scan_text":
                    self.assertIsNone(base)
                    task = varied[s["target"]["accelerates"]]
                    self.assertEqual((task["operation"], task["vary"]), ("split_text", s["vary"]))
                    pairs = zip(s["inputs"], task["inputs"], strict=True)
                    self.assertTrue(all(a["sha256"] == b["sha256"] for a, b in pairs))
                else:
                    same = {k: v for k, v in base.items() if k not in ("id", "budget", "first_screen")}
                    self.assertEqual({k: v for k, v in s.items() if k not in ("id", "vary")}, same)
        for (name, action), counts in plan.FIXED_THREADS.items():
            for n in counts:
                self.assertEqual(known[f"kernel/{name}/{action}.parallelism_{n}"]["settings"], {"parallelism": n})

    def test_regenerated_files_match_the_manifest(self):
        names = ["E0/blank.docx", "E0/blank.odp", "D1/02.docx", "D2/boundary-grow-99.docx", "T1/03.xlsx", "S1/04.pptx",
                 "T3/serial-05.xlsx", "T3/parallel-06.xlsx", "S1/triggers.pptx", "O1/D1-1.2-01.odt", "O1/T1-1.3-05.ods",
                 "O1/S1-1.4-extended-07.odp", "R1/stand-in/rtf-01.rtf", "R1/stand-in/csv-02.csv", "R1/stand-in/potx-03.potx"]
        with tempfile.TemporaryDirectory() as folder:
            for name in names:
                with self.subTest(name=name):
                    record, _ = make.make(name, Path(folder))
                    row = json.loads(make.dump(make.entry(name, record)))
                    self.assertEqual(row, self.files[f"out/{name}"])
                    if name.rsplit(".", 1)[1] not in ("rtf", "csv"):
                        with ZipFile(Path(folder, name)) as archive:
                            self.assertIsNone(archive.testzip())
                            self.assertEqual({i.date_time for i in archive.infolist()}, {(1980, 1, 1, 0, 0, 0)})
                    with self.assertRaises(FileExistsError):
                        make.make(name, Path(folder))

    def test_outputs_stay_out_of_the_repository(self):
        self.assertIn("/bench/out/", (ROOT / ".gitignore").read_text().splitlines())
        self.assertFalse([p for p in self.files if not p.startswith("out/")])

    def test_compression_is_valid_and_random_numbers_are_fixed(self):
        for seed in range(100):
            random = Random(seed)
            pool = [bytes(random.choices(b'<>"/ab1\xe4\x90', k=random.randrange(1, 900))) for _ in range(6)]
            parts = [random.choice(pool) for _ in range(random.randrange(200))]
            coder = Deflate()
            packed = b"".join(map(coder.feed, parts)) + coder.finish()
            reader = zlib.decompressobj(-15)
            self.assertEqual(reader.decompress(packed), b"".join(parts))
            self.assertTrue(reader.eof and not reader.unused_data)
        rng = Rng("T2", 1)
        drawn = [rng.below(1_000_000) for _ in range(1000)]
        self.assertEqual(sha256(repr(drawn).encode()).hexdigest(), FIXED)

    def test_unknown_trace_has_no_endpoint(self):
        self.assertEqual((plan.endpoint("open.ready"), plan.endpoint("save.edit")), ("whole_document", "save"))
        for name in ("print_preview", "sort_filter"):
            self.assertIn(plan.endpoint(name), self.data["endpoints"])
        with self.assertRaises(KeyError):
            plan.endpoint("unknown.name")


if __name__ == "__main__":
    unittest.main()
