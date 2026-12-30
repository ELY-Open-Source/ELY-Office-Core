from hashlib import sha256
from io import BytesIO
import os
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory
import tomllib
import unicodedata
from urllib.request import urlopen
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = tomllib.loads((ROOT / "specs/spelling.toml").read_text("utf-8"))
SOURCE = MANIFEST["source"]
LISTS = {row["tag"]: row for row in MANIFEST["dictionary"]}
DEST = ROOT / SOURCE["root"]
NOTICE = ROOT / SOURCE["license"]
VARIANTS = {"en-US": "A", "en-GB": "B", "en-CA": "C", "en-AU": "D", "en-ZA": "B"}


def unpack(temp):
    with urlopen(SOURCE["archive"], timeout=90) as response:
        data = response.read()
    if sha256(data).hexdigest() != SOURCE["sha256"]:
        raise ValueError("ESDB archive SHA-256")
    root = temp / ("wordlist-" + SOURCE["version"])
    with ZipFile(BytesIO(data)) as archive:
        for item in archive.infolist():
            if not (temp / item.filename).resolve().is_relative_to(root):
                raise ValueError(item.filename)
            name = item.filename.split("/", 1)[1]
            if name in {"combine.py", "scowl", "Copyright"} or name.startswith(("libscowl/", "data/")):
                archive.extract(item, temp)
    notice = (root / "Copyright").read_bytes()
    if sha256(notice).hexdigest() != SOURCE["license_sha256"]:
        raise ValueError("ESDB Copyright SHA-256")
    return root, notice


def plain(word):
    if not word or word[0] in "'-" or word[-1] in "'-":
        return False
    previous = False
    for c in word:
        if c in "'-":
            if previous:
                return False
            previous = True
        elif c.isalpha() and unicodedata.name(c).startswith("LATIN "):
            previous = False
        else:
            return False
    return True


def generate(directory):
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("SCOWL_", "PYTHON", "DEBUG_SQL"))}
    for name in ("TEMP", "TMP", "TMPDIR", "SQLITE_TMPDIR"):
        env[name] = str(directory)
    env.update(PYTHONUTF8="1", PYTHONDONTWRITEBYTECODE="1")

    def run(*args):
        return subprocess.check_output([sys.executable, "-s", "-B", "-X", "utf8", *args],
                                       cwd=directory, env=env)

    run("combine.py", "create-db", "scowl.db")
    variants = {}
    for tag, spelling in VARIANTS.items():
        regions = ["--regions="] if tag == "en-ZA" else []
        raw = run("scowl", "word-list", "60", spelling, "1", *regions)
        data = raw.replace(b"\r\n", b"\n")
        if sha256(data).hexdigest() != LISTS[tag]["input_sha256"]:
            raise ValueError((tag, "input", sha256(data).hexdigest()))
        items = set(data.decode("utf-8").splitlines())
        selected = {word for word in items if plain(word)}
        if not selected:
            raise ValueError(tag)
        print(tag, "input", len(items), sha256(data).hexdigest(), "excluded", len(items - selected))
        if tag == "en-ZA":
            supplement = MANIFEST["supplement"]
            raw = (DEST / supplement["file"]).read_bytes()
            if sha256(raw).hexdigest() != supplement["sha256"]:
                raise ValueError((tag, "supplement", sha256(raw).hexdigest()))
            extra = raw.decode("utf-8").splitlines()
            if not extra or any(not plain(w) for w in extra) or extra != sorted(set(extra)):
                raise ValueError("en-ZA")
            selected.update(extra)
        variants[tag] = selected
    return variants


def pack(words):
    items = sorted(words)
    return b"".join((" ".join(items[i:i + 96]) + "\n").encode("utf-8")
                    for i in range(0, len(items), 96))


def main():
    with TemporaryDirectory(prefix=".esdb-", dir=ROOT) as tmp:
        src, notice = unpack(Path(tmp))
        variants = generate(src)
    shared = set.intersection(*variants.values())
    output = {"common": shared}
    for tag, entries in variants.items():
        canonical = "".join(word + "\n" for word in sorted(entries)).encode("utf-8")
        if sha256(canonical).hexdigest() != LISTS[tag]["words_sha256"]:
            raise ValueError((tag, "words", sha256(canonical).hexdigest()))
        print(tag, "words", len(entries), sha256(canonical).hexdigest())
        output[tag] = entries - shared
    files = {NOTICE: notice}
    for name, words in output.items():
        data = pack(words)
        spec = MANIFEST["common"] if name == "common" else LISTS[name]
        if len(words) != spec["count"] or sha256(data).hexdigest() != spec["sha256"]:
            raise ValueError((name, "payload", len(words), sha256(data).hexdigest()))
        print(name, "payload", len(words), len(data), sha256(data).hexdigest())
        files[DEST / spec["file"]] = data
    for path in files:
        if not path.resolve().is_relative_to(ROOT) or path.is_symlink():
            raise ValueError(path)
    for path, data in files.items():
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


if __name__ == "__main__":
    main()
