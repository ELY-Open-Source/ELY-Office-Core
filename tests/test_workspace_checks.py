import re
import tomllib
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
WORKFLOWS = sorted((ROOT / ".github" / "workflows").glob("*.yml"))


class Checks(unittest.TestCase):
    def test_checking_and_release_compilers_are_pinned_apart(self):
        release = tomllib.loads((ROOT / "rust-toolchain.toml").read_text(encoding="utf-8"))["toolchain"]
        checks = tomllib.loads((ROOT / "specs" / "checks.toml").read_text(encoding="utf-8"))
        checking = checks["toolchain"]
        self.assertRegex(release["channel"], r"^\d+\.\d+\.\d+$")
        self.assertRegex(checking["channel"], r"^nightly-\d{4}-\d\d-\d\d$")
        self.assertRegex(checking["commit"], r"^[0-9a-f]{40}$")
        for tool in ("miri", "address", "thread"):
            with self.subTest(tool=tool):
                self.assertTrue(checks[tool]["covers"] and checks[tool]["excludes"] and checks[tool]["hosts"])

    def test_workflows_only_read_and_run_pinned_actions(self):
        names = [path.name for path in WORKFLOWS]
        self.assertIn("rust.yml", names)
        self.assertIn("robust.yml", names)
        for path in WORKFLOWS:
            text = path.read_text(encoding="utf-8")
            with self.subTest(workflow=path.name):
                self.assertEqual(re.findall(r"permissions:\n((?:  .*\n)+)", text), ["  contents: read\n"])
                self.assertEqual(text.count("permissions:"), 1)
                actions = re.findall(r"uses: (\S+)", text)
                self.assertTrue(actions)
                for action in actions:
                    self.assertRegex(action, r"^[\w-]+/[\w-]+@[0-9a-f]{40}$")
                self.assertEqual(text.count("persist-credentials: false"), text.count("actions/checkout@"))

    def test_scheduled_run_covers_every_tool_and_replays_come_with_each_commit(self):
        nightly = (ROOT / ".github" / "workflows" / "robust.yml").read_text(encoding="utf-8")
        commit = (ROOT / ".github" / "workflows" / "rust.yml").read_text(encoding="utf-8")
        self.assertIn("schedule:", nightly)
        self.assertNotIn("pull_request", nightly)
        for tool in ("miri", "address", "thread"):
            self.assertIn(f"tool: {tool},", nightly)
        for action in ("regress", "generate", "paths", "fuzz"):
            self.assertIn(f"robust.py {action}", nightly)
        self.assertEqual(commit.count("robust.py regress"), 2)
