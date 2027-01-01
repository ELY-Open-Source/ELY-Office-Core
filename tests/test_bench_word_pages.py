import json
import sys
import tempfile
import unittest
from hashlib import sha256
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "bench"))
from gen import word
from gen.catalog import ITEMS
from gen.flow import paginate
sys.path.pop(0)

FROZEN = json.loads((ROOT / "bench/office/word_pages.json").read_text("utf-8"))
MANIFEST = {row["path"]: row for row in json.loads((ROOT / "bench/manifest.json").read_text("utf-8"))["files"]}


class WordPages(unittest.TestCase):
    """The page starts that Microsoft Word reported for the benchmark documents."""

    def test_answers_belong_to_the_frozen_files(self):
        for name, answer in FROZEN["files"].items():
            with self.subTest(name=name):
                self.assertEqual(answer["sha256"], MANIFEST[f"out/{name}"]["sha256"])

    def test_generated_page_starts_match_word(self):
        for name, answer in FROZEN["files"].items():
            with self.subTest(name=name):
                item = ITEMS[name]
                if item.load == "D1":
                    layout = paginate(word.contract(item.key)[0])
                    starts = [list(at) for at in layout.starts]
                else:
                    with tempfile.TemporaryDirectory() as folder:
                        path = Path(folder) / "file.docx"
                        starts = item.make(path)["facts"]["starts"]
                        self.assertEqual(sha256(path.read_bytes()).hexdigest(), answer["sha256"])
                self.assertEqual(starts, answer["starts"])


if __name__ == "__main__":
    unittest.main()
