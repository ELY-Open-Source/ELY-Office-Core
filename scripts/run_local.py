"""Cargo runner for Windows: run a program from a copy on the local disk, never from the build share."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time


def main():
    program = Path(os.path.realpath(sys.argv[1]))
    folder = Path(__file__).resolve().parents[1] / ".tools/run" / f"test-{os.getpid()}"
    temp = folder / "tmp"
    temp.mkdir(parents=True)
    try:
        local = folder / program.name
        shutil.copyfile(program, local)
        env = dict(os.environ, TMP=str(temp), TEMP=str(temp), TMPDIR=str(temp))
        return subprocess.run([str(local), *sys.argv[2:]], env=env).returncode
    finally:
        for _ in range(20):
            shutil.rmtree(folder, ignore_errors=True)
            if not folder.exists():
                break
            time.sleep(0.5)
        else:
            print(f"left behind: {folder}", file=sys.stderr)


if __name__ == "__main__":
    sys.exit(main())
