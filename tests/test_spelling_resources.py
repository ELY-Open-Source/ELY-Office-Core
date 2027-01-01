from hashlib import sha256
from pathlib import Path
import tomllib
import unittest

from replay import cases

ROOT = Path(__file__).resolve().parents[1]
INDEX = tomllib.loads((ROOT / "specs/spelling.toml").read_text("utf-8"))
SOURCE = INDEX["source"]
DATA = ROOT / SOURCE["root"]


def digest(words):
    raw = "".join(word + "\n" for word in sorted(words)).encode("utf-8")
    return sha256(raw).hexdigest()


class SpellingResources(unittest.TestCase):
    def words(self, row):
        payload = (DATA / row["file"]).read_bytes()
        self.assertEqual(sha256(payload).hexdigest(), row["sha256"])
        self.assertTrue(payload.endswith(b"\n"))
        lines = payload.decode("utf-8").splitlines()
        self.assertLessEqual(len(lines), 2000)
        for index, line in enumerate(lines):
            fields = line.split(" ")
            self.assertNotIn("", fields)
            self.assertLessEqual(len(fields), 96)
            if index < len(lines) - 1:
                self.assertEqual(len(fields), 96)
        entries = payload.decode("utf-8").split()
        self.assertEqual(entries, sorted(set(entries)))
        self.assertEqual(len(entries), row["count"])
        return set(entries)

    def test_deduplication_recovers_each_region_and_only_declared_resources(self):
        common = self.words(INDEX["common"])
        expected = {INDEX["common"]["file"], INDEX["supplement"]["file"]}
        regions = {}
        for row in INDEX["dictionary"]:
            tag = row["tag"]
            with self.subTest(tag=tag):
                variant = self.words(row)
                self.assertTrue(common.isdisjoint(variant))
                regions[tag] = common | variant
                self.assertEqual(len(regions[tag]), row["total"])
                self.assertEqual(digest(regions[tag]), row["words_sha256"])
                if tag != "en-ZA":
                    self.assertEqual(row["input_sha256"], row["words_sha256"])
                expected.add(row["file"])
        self.assertEqual(set.intersection(*regions.values()), common)
        self.assertEqual({p.name for p in DATA.iterdir()}, expected)
        self.assertIn("color", regions["en-US"])
        self.assertNotIn("colour", regions["en-US"])
        for tag in ("en-GB", "en-CA", "en-AU", "en-ZA"):
            self.assertNotIn("color", regions[tag])
            self.assertIn("colour", regions[tag])
        self.assertEqual({k for k, words in regions.items() if "organization" in words}, {"en-US", "en-CA"})
        self.assertEqual({k for k, words in regions.items() if "braai" in words}, {"en-ZA"})
        supplement = (DATA / INDEX["supplement"]["file"]).read_bytes()
        self.assertEqual(sha256(supplement).hexdigest(), INDEX["supplement"]["sha256"])
        self.assertLessEqual(set(supplement.decode("utf-8").splitlines()), regions["en-ZA"])

    def test_every_supplement_word_names_its_source_or_is_listed_without_one(self):
        supplement = INDEX["supplement"]
        added = (DATA / supplement["file"]).read_text("utf-8").split()
        british = self.words(INDEX["common"]) | self.words(next(r for r in INDEX["dictionary"] if r["tag"] == "en-GB"))
        self.assertEqual(set(supplement["esdb"]), set(added) & british)
        groups = [supplement["esdb"], supplement["unsourced"], *(row["words"] for row in supplement["source"])]
        self.assertEqual(sorted(word for group in groups for word in group), added)
        for row in supplement["source"]:
            self.assertRegex(row["url"], r"^https://[\w.-]+\.za/")
        self.assertEqual(supplement["unsourced"], ["Sowetan", "Sowetans", "bakkies", "boeries", "braaied"])

    def test_license_and_source_are_pinned_independently_of_the_code(self):
        self.assertEqual(SOURCE["engine_license"], "MIT")
        self.assertTrue((ROOT / SOURCE["engine"]).is_file())
        raw = (ROOT / SOURCE["license"]).read_bytes()
        self.assertEqual(sha256(raw).hexdigest(), SOURCE["license_sha256"])
        self.assertIn(b"Copyright 2000-2026 by Kevin Atkinson", raw)
        self.assertIn(b"Corpus of Contemporary American English (COCA)", raw)
        self.assertIn(b"Copyright 2016 by Benjamin Titze", raw)
        self.assertEqual(SOURCE["version"], "92f7c7b7943e0f51d29a267cb5f402d5ed78f28b")
        self.assertTrue(SOURCE["archive"].endswith("/" + SOURCE["version"]))
        self.assertEqual(INDEX["supplement"]["license"], "LICENSE")
        for row in INDEX["dictionary"]:
            expected = {"en-ZA": ["south-africa.txt"], "en-AU": ["AU"]}
            self.assertEqual(row["extra"], expected.get(row["tag"], []))

    def test_spell_regions_match_the_independent_replay(self):
        tags = {row["tag"]: row["regions"] for row in INDEX["dictionary"]}
        self.assertEqual(list(tags), ["en-US", "en-GB", "en-CA", "en-AU", "en-ZA"])
        self.assertEqual(len(INDEX["dictionary"]), len(tags))
        locales = [region for values in tags.values() for region in values]
        self.assertEqual(len(locales), 18)
        self.assertEqual(len(set(locales)), 18)
        self.assertEqual(tags, cases("active")["sdk.word_spelling"]["input"]["regions"])
