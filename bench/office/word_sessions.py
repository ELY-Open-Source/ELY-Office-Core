"""word_sessions.py <office lock script> <list> <out> [word_read.ps1 option ...]

Reads the listed files in short Word sessions. Each session holds the lock for about four minutes and closes Word by
itself. Results are saved per file and per section of pages, so the same command goes on after any stop."""
import subprocess
import sys
from pathlib import Path

READER = Path(__file__).with_name("word_read.ps1")
LIMIT = 600


def state(names, out):
    return sum((out / f"{name}.json").is_file() for name in names), len(list(out.glob("*.sections/*.json")))


def main():
    lock, listing, out, *options = sys.argv[1:]
    out = Path(out)
    names = [Path(line).name for line in Path(listing).read_text("utf8").splitlines() if line]
    if len(set(names)) != len(names):
        sys.exit("two listed files share one name: use a list and an output folder for each")
    while (before := state(names, out))[0] < len(names):
        code = subprocess.run([sys.executable, lock, "word", str(LIMIT), "pwsh", "-NoProfile", "-File", str(READER), "-List",
                               listing, "-Out", str(out), *options]).returncode
        after = state(names, out)
        print(f"{after[0]} of {len(names)} files, session exit {code}", flush=True)
        if code == 4:
            sys.exit(f"Word crashed: see {out / 'step.txt'}")
        if after == before:
            sys.exit("no progress in this session")


if __name__ == "__main__":
    main()
