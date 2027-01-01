"""Which font files EOC draws each file with.

font_list.py list <eoc.exe> <folder> <out.tsv> [<glob>]   one line per file and font, for the files below L1, L2 and L3
font_list.py changed <before.tsv> <after.tsv>             lines that differ in the font itself, not in characters or pages

The fonts come from the PDF that EOC writes, which names family, weight and slant of each font. Where several files
have a font of that name, the widths and outline boxes of the characters in the PDF decide which one was used. `asked` holds the names that the
report gives for a replaced font. Characters and pages count all text in the font, also text that asked for it itself.
"""
import concurrent.futures, csv, fnmatch, hashlib, json, os, re, subprocess, sys, tempfile
from pathlib import Path

HEADS = ["file", "asked", "reason", "used", "style", "font file", "version", "listed", "digest", "characters", "pages"]
KINDS = {"excel": "xlsx", "word": "docx", "powerpoint": "pptx"}
WAIT = 300


def installed():
    """Every face in the fonts folder or the registry by family name: (weight, italic, path, index, version, listed)."""
    import winreg
    from fontTools.ttLib import TTCollection, TTFont, TTLibError
    folder, listed = Path(os.environ["SystemRoot"]) / "Fonts", set()
    for hive in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
        with winreg.OpenKey(hive, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts") as key:
            listed |= {folder / winreg.EnumValue(key, i)[1] for i in range(winreg.QueryInfoKey(key)[1])}
    low = {str(p).lower() for p in listed}
    files = {str(p).lower(): p for p in [*folder.iterdir(), *listed] if p.suffix.lower() in (".ttf", ".otf", ".ttc", ".otc")}
    found = {}
    for path in files.values():
        try:
            fonts = TTCollection(path, lazy=True).fonts if path.suffix.lower() in (".ttc", ".otc") else [TTFont(path, lazy=True)]
        except (TTLibError, OSError) as error:
            print("not read:", path.name, error, file=sys.stderr)
            continue
        for index, font in enumerate(fonts):
            weight, italic = (font["OS/2"].usWeightClass, bool(font["OS/2"].fsSelection & 1)) if "OS/2" in font else (400, False)
            face = (weight, italic, path, index, round(font["head"].fontRevision, 3), str(path).lower() in low, "fvar" in font)
            for name in {r.toUnicode().lower() for r in font["name"].names if r.nameID in (1, 16)}:
                found.setdefault(name, []).append(face)
    return found


def digest(path, known={}):
    if path not in known:
        known[path] = hashlib.sha256(path.read_bytes()).hexdigest()[:16]
    return known[path]


def shapes(path, index, known={}):
    """The advance and the outline box of a character in thousandths of an em."""
    from fontTools.pens.boundsPen import ControlBoundsPen
    from fontTools.ttLib import TTFont
    if (path, index) not in known:
        font = TTFont(path, lazy=True, fontNumber=index)
        known[path, index] = font.getBestCmap() or {}, font.getGlyphSet(), 1000 / font["head"].unitsPerEm, {}
    table, glyphs, scale, done = known[path, index]

    def shape(text):
        if text not in done:
            glyph = glyphs[table[ord(text)]] if len(text) == 1 and ord(text) in table else None
            if glyph:
                pen = ControlBoundsPen(glyphs)
                glyph.draw(pen)
                done[text] = [v * scale for v in (glyph.width, *(pen.bounds or (0, 0, 0, 0)))]
            else:
                done[text] = None
        return done[text]
    return shape


def choose(faces, weight, italic, drawn):
    """The files that fit name, weight, slant and then the characters. One of them unless nothing tells them apart."""
    if not faces:
        return []
    off = lambda f: (f[1] != italic, 0 if f[6] else abs(f[0] - weight))
    best = [f for f in faces if off(f) == min(map(off, faces))]
    if len({f[2] for f in best}) < 2:
        return best[:1]

    def error(face):
        shape = shapes(face[2], face[3])
        pairs = [(shape(c), d) for c, d in drawn.items() if shape(c)]
        return round(sum(abs(x - y) for a, b in pairs for x, y in zip(a, b)) / len(pairs), 1) if pairs else 0
    errors = [error(f) for f in best]
    return [f for f, e in zip(best, errors) if e == min(errors)]


def fonts_of(pdf):
    """Characters, pages and up to 40 shapes of every (family, weight, italic) in a PDF of EOC."""
    import pymupdf
    found = {}
    with pymupdf.open(pdf) as doc:
        known = {}
        for number, page in enumerate(doc, 1):
            for entry in page.get_fonts(full=True):
                xref, name = entry[0], entry[3]
                if name in known:
                    continue
                ref = lambda key, at=xref: doc.xref_get_key(at, key)[1]
                about = int(ref("FontDescriptor").split()[0])
                family = ref("FontFamily", about)
                codes = {int(a, 16): bytes.fromhex(b).decode("utf-16-be") for a, b in
                         re.findall(r"<(\w\w)> <(\w{4,})>", doc.xref_stream(int(ref("ToUnicode").split()[0])).decode("latin1"))}
                drawn = {}
                for code in sorted(codes)[:40]:
                    program = doc.xref_stream(int(ref(f"CharProcs/g{code}").split()[0])).decode("latin1")
                    width, _, *box = [float(v) for v in program.split(" d1")[0].split()]
                    drawn[codes[code]] = [width, *box]
                known[name] = (family, int(ref("FontWeight", about)), ref("ItalicAngle", about) != "0" or bool(int(ref("Flags", about)) & 64),
                               drawn)
            for block in page.get_text("dict")["blocks"]:
                for span in (s for l in block.get("lines", []) for s in l["spans"]):
                    if span["font"] not in known:
                        raise ValueError(f"page {number}: no font {span['font']}")
                    family, weight, italic, drawn = known[span["font"]]
                    row = found.setdefault((family, weight, italic), [0, set(), {}])
                    row[0] += sum(not c.isspace() for c in span["text"])
                    row[1].add(number)
                    row[2].update(drawn)
    return found


def ranges(pages):
    parts = []
    for page in sorted(pages):
        if parts and parts[-1][1] == page - 1:
            parts[-1][1] = page
        else:
            parts.append([page, page])
    return ",".join(str(a) if a == b else f"{a}-{b}" for a, b in parts)


def one(eoc, options, source, name, faces):
    """The lines of one file. A file without a PDF gets a line with EOC's own reason."""
    failed = lambda why: [[name, "", why, *[""] * (len(HEADS) - 3)]]
    with tempfile.TemporaryDirectory(dir=Path(".tools")) as box:
        pdf = Path(box) / "out.pdf"
        try:
            run = subprocess.run([eoc, "convert", str(source), "--to", "pdf", "--out", str(pdf), "--now", "2027-01-01T12:00:00", *options],
                                 capture_output=True, text=True, encoding="utf-8", errors="replace", timeout=WAIT)
        except subprocess.TimeoutExpired:
            return failed(f"no result after {WAIT} s")
        if run.returncode or not pdf.is_file():
            try:
                error = json.loads(run.stdout)["error"]
                return failed(" ".join(str(error[k]) for k in ("code", "reason") if error.get(k)))
            except (ValueError, KeyError, TypeError):
                return failed(f"exit {run.returncode}: {run.stderr.strip()[-200:]}".replace("\n", " ").replace("\t", " "))
        issues = json.loads(run.stdout)["result"]["report"]["font_issues"]
        rows = []
        for (family, weight, italic), (count, pages, drawn) in fonts_of(pdf).items():
            mine = [i for i in issues if i["used"] == family]
            files = choose(faces.get(family.lower(), []), weight, italic, drawn)
            join = lambda values: " | ".join(dict.fromkeys(str(v) for v in values))
            rows.append([name, join(sorted({i["requested"] or "(none)" for i in mine})), join(sorted({i["kind"] for i in mine})), family,
                         f"{weight}{' italic' if italic else ''}", join(f[2].name for f in files) or "(embedded or unknown)", join(f[4] for f in files),
                         join("yes" if f[5] else "no" for f in files), join(digest(f[2]) for f in files), str(count), ranges(pages)])
        return sorted(rows) or [[name, "", "no text", *[""] * (len(HEADS) - 3)]]


def make(eoc, folder, target, pattern="*"):
    eoc, folder = str(Path(eoc).resolve()), Path(folder)
    usage = subprocess.run([eoc, "convert", "--help"], capture_output=True, text=True, encoding="utf-8").stdout
    options = ["--allow-omissions"] if "--allow-omissions" in usage else []
    faces, jobs = installed(), []
    for app, kind in KINDS.items():
        for level in ("L1", "L2", "L3"):
            jobs += [(p, f"{app}/{level}/{p.name}") for p in sorted((folder / app / level).glob(f"*.{kind}")) if fnmatch.fnmatch(f"{app}/{level}/{p.name}", pattern)]
    with concurrent.futures.ThreadPoolExecutor(3) as pool:
        lines = [row for rows in pool.map(lambda job: one(eoc, options, *job, faces), jobs) for row in rows]
    with open(target, "w", encoding="utf8", newline="\n") as file:
        file.write("\n".join("\t".join(row) for row in [HEADS, *lines]) + "\n")
    refused = [row for row in lines if row[2] and not row[3] and row[2] != "no text"]
    print(f"{len(jobs)} files, {len(lines)} lines, {len(refused)} files without a PDF, options {options}")


def changed(before, after):
    def read(path):
        with open(path, encoding="utf8", newline="") as file:
            rows = list(csv.DictReader(file, delimiter="\t", quoting=csv.QUOTE_NONE))
        files = {}
        for row in rows:
            files.setdefault(row["file"], {})[row["used"], row["style"]] = row
        return files
    old, new = read(before), read(after)
    print("\t".join(["file", "font", "style", "before", "after"]))
    about = lambda row: f"{row['font file']} {row['version']} {row['digest']}" if row else "-"
    for name in sorted(old.keys() | new.keys()):
        a, b = old.get(name, {}), new.get(name, {})
        for key in sorted(a.keys() | b.keys()):
            x, y = a.get(key), b.get(key)
            if not key[0]:
                print("\t".join([name, "", "", x["reason"] if x else "has a PDF", y["reason"] if y else "has a PDF"]))
            elif about(x) != about(y):
                print("\t".join([name, *key, about(x), about(y)]))


if __name__ == "__main__":
    {"list": make, "changed": changed}[sys.argv[1]](*sys.argv[2:])
