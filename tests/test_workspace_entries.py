import unittest

from fixtures.entries import ENTRIES, files
from run_cli import action, table


class Entries(unittest.TestCase):
    def test_committed_sources_match_their_generators(self):
        for name, content in files().items():
            with self.subTest(name=name):
                self.assertEqual((ENTRIES / name).read_bytes(), content)

    def test_every_case_has_one_result_and_ordered_actions(self):
        actions, results = table("actions.tsv"), table("results.tsv")
        names = [row["case"] for row in results]
        self.assertEqual(len(names), len(set(names)))
        self.assertEqual({row["case"] for row in actions}, set(names))
        for result in results:
            with self.subTest(case=result["case"]):
                rows = [row for row in actions if row["case"] == result["case"]]
                self.assertEqual([int(row["id"]) for row in rows], list(range(1, len(rows) + 1)))
                self.assertEqual(len({(row["source"], row["expected_revision"]) for row in rows}), 1)
                self.assertIn(rows[0]["source"], files())
                outputs = [row["target"] for row in rows if "file" in action(row)]
                if result["code"] == "Ok":
                    self.assertEqual(result["action"], "-")
                    self.assertEqual(result["files"].split("|"), outputs)
                else:
                    self.assertIn(int(result["action"]), range(1, len(rows) + 1))
                    self.assertEqual((result["files"], result["revision"]), ("-", "0"))


if __name__ == "__main__":
    unittest.main()
