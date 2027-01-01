"""Store the decks printed by the powerpoint test of the eoc crate: powerpoint_decks.py <directory> < output"""
import re
import sys
from pathlib import Path

folder = Path(sys.argv[1])
folder.mkdir(parents=True, exist_ok=True)
found = re.findall(r"^deck (\w+) ([0-9a-f]+)\r?$", sys.stdin.read(), re.M)
if not found:
    sys.exit("no deck in the test output")
for name, data in found:
    (folder / f"{name}.pptx").write_bytes(bytes.fromhex(data))
    print(name, len(data) // 2)
