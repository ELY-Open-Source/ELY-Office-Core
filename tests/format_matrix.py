import tomllib
from pathlib import Path

from baseline.source import git_lines


ROOT = Path(__file__).resolve().parents[1]
PRD = git_lines((ROOT / "PRD.md").read_bytes().decode("utf-8"))
with (ROOT / "specs" / "coverage.toml").open("rb") as source:
    MATRIX = tomllib.load(source)
