import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


class LayoutThresholds(unittest.TestCase):
    def test_every_limit_is_at_least_as_strict_as_the_requirement(self):
        limits = tomllib.loads((ROOT / "specs/layout-thresholds.toml").read_text("utf-8"))
        text = (ROOT / "PRD.md").read_text("utf-8")
        start = text.index("**版式指标**")
        text = text[start:text.index("### 13.4", start)]
        for words in ("144 DPI、sRGB", "SSIM 低于 0.995", "页界匹配分数 ≥ 95%、自动折行匹配分数 ≥ 98%", "自动折行匹配分数 ≥ 98%，可比放映轨迹通过率 ≥ 99%",
                      "关键锚点偏差 ≤ 0.5 pt", "边缘容差为 0.5 pt"):
            self.assertIn(words, text)
        self.assertEqual(limits["picture"]["dpi"], 144)
        self.assertGreaterEqual(limits["picture"]["review_below_ssim"], 0.995)
        for name, value in limits["geometry"].items():
            if name.endswith("_pt"):
                self.assertLessEqual(value, 0.5, name)
        self.assertGreaterEqual(limits["docx"]["page_boundary_score"], 0.95)
        self.assertGreaterEqual(limits["docx"]["line_break_score"], 0.98)
        self.assertGreaterEqual(limits["pptx"]["line_break_score"], 0.98)
        self.assertGreaterEqual(limits["pptx"]["show_trace_pass_rate"], 0.99)
        self.assertEqual(limits["pptx"]["required_show_steps"], 1)


if __name__ == "__main__":
    unittest.main()
