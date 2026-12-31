"""E0 blank files and small everyday files. The latter stand in for R1 during development and never count as R1."""
from gen import docx, odp, ods, odt, pptx, xlsx
from gen.deck import Shape, Slide
from gen.flow import COLUMNS, Block, Writer, paginate, serial
from gen.images import png
from gen.kernel import cell, put, run
from gen.odf import meta, root, save
from gen.steps import common, step
from gen.wire import Rng, Zip

WORD = {"DOCX": "document.main", "DOTX": "template.main"}
SHEET = {"XLSX": "sheet.main", "XLTX": "template.main"}
SHOW = {"PPTX": "presentation.main", "POTX": "template.main", "PPSX": "slideshow.main"}
OPEN = {"ODT": "text", "OTT": "text-template", "ODS": "spreadsheet", "OTS": "spreadsheet-template", "ODP": "presentation",
        "OTP": "presentation-template"}
PLAIN = ("RTF", "TXT", "CSV", "TSV")
NEW = {"DOCX": "DOCX", "DOTX": "DOCX", "ODT": "ODT", "OTT": "ODT", "RTF": "DOCX", "TXT": "DOCX", "XLSX": "XLSX",
       "XLTX": "XLSX", "ODS": "ODS", "OTS": "ODS", "CSV": "XLSX", "TSV": "XLSX", "PPTX": "PPTX", "POTX": "PPTX",
       "PPSX": "PPTX", "ODP": "ODP", "OTP": "ODP"}


def _workbook(path, form, rows, version, extended):
    """`rows` hold a label, a count and a price. Column D multiplies them and the last row adds column D."""
    total = len(rows) + 2
    if form in SHEET:
        cells = xlsx.Cells()
        lines = []
        if rows:
            lines = [xlsx.row(1, *(cells.text(f"{c}1", t, 1) for c, t in zip("ABCD", HEADS)))]
            lines += [xlsx.row(r, cells.text(f"A{r}", a), cells.number(f"B{r}", b), cells.number(f"C{r}", c),
                               cells.formula(f"D{r}", f"B{r}*C{r}", b * c)) for r, (a, b, c) in enumerate(rows, 2)]
            lines.append(xlsx.row(total, cells.formula(f"D{total}", f"SUM(D2:D{total - 1})", sum(b * c for _, b, c in rows))))
        with Zip(path) as archive:
            xlsx.write(archive, {"Sheet1": xlsx.worksheet(lines)}, cells, kind=SHEET[form])
        return
    text, number, row = ods.text, ods.number, ods.row
    lines = [row("<table:table-cell/>")]
    if rows:
        lines = [row(*(text(t, "Head") for t in HEADS))]
        lines += [row(text(a), number(b), number(c), number(b * c, code=f"B{r}*C{r}")) for r, (a, b, c) in enumerate(rows, 2)]
        cells = '<table:table-cell table:number-columns-repeated="3"/>'
        amount = sum(b * c for _, b, c in rows)
        lines.append(row(cells, f'<table:table-cell table:formula="of:=SUM([.D2:.D{total - 1}])" office:value-type="float" '
                                f'office:value="{amount}"><text:p>{amount}</text:p></table:table-cell>'))
    content = (f"{root('document-content', version, extended)}{ods.AUTOMATIC}<office:body><office:spreadsheet>"
               f"{''.join(ods.table('Sheet1', 4, lines))}</office:spreadsheet></office:body></office:document-content>")
    with Zip(path) as archive:
        save(archive, OPEN[form], version, extended, {
            "content.xml": content, "styles.xml": ods.styles(version, extended), "meta.xml": meta(version, extended)})


HEADS = ("项目", "数量", "单价", "金额")


def _write(path, form, content, version="1.4", extended=False):
    if form in WORD:
        with Zip(path) as archive:
            docx.write(archive, content, [{}], [], WORD[form])
    elif form in ("ODT", "OTT"):
        with Zip(path) as archive:
            odt.write(archive, content, [{}], [], version, extended, OPEN[form])
    elif form in SHOW:
        with Zip(path) as archive:
            pptx.write(archive, content, kind=SHOW[form])
    elif form in ("ODP", "OTP"):
        with Zip(path) as archive:
            odp.write(archive, content, version, extended, OPEN[form])
    else:
        _workbook(path, form, content, version, extended)


def _spot(form):
    if form in ("XLSX", "ODS"):
        return "Sheet1!A1"
    return {"slide": 1, "object": "标题", "from": 0, "to": 0} if form in ("PPTX", "ODP") else {"block": 1, "from": 0, "to": 0}


def blank(path, form):
    content = {"DOCX": [Block("text", key=1)], "ODT": [Block("text", key=1)], "XLSX": [], "ODS": [],
               "PPTX": [Slide(0, [Shape("标题", "text", (0, 0, 0, 0), role="title")])],
               "ODP": [Slide(0, [Shape("标题", "text", (0, 0, 0, 0), role="title")])]}[form]
    _write(path, form, content)
    at = _spot(form)
    first = step("type", {"text": "首"}, at=at, keys="首", events=1)
    changed = [first, step("save", {"changed": {"at": at, "before": "", "after": "首"}})]
    if form in ("XLSX", "ODS"):
        shown = {"cell": cell("Sheet1!A1"), "probe": [put("Sheet1!A1", "首")], "read": [cell("Sheet1!A1")]}
        seen = {"values": ["首"]}
    elif form in ("DOCX", "ODT"):
        shown, seen = {"paragraph": 0, "byte": 0, "text": "首"}, {"page": 1, "byte": 3}
    else:
        shown, seen = {"slide": 0, "object": 0, "byte": 0, "text": "首"}, {"width": 1920, "height": 1080}
    # The application chooses the page of a new presentation, so its height is not fixed here.
    kernel = {"new": run("new", shown, {k: v for k, v in seen.items() if k != "height"}, state="process_cold"), "open.cold": run("open", shown, seen, state="process_cold"),
              "open.hot": run("open", shown, seen, state="hot"), "close": run("close", shown, {"closed": True}),
              "idle.memory": run("open", shown, seen, state="process_cold", metric="memory", settle_ms=30_000)}
    if form in ("XLSX", "ODS"):
        edits = {**shown, "edits": shown["probe"]}
        kernel |= {"input": run("type", edits, seen), "undo": run("undo", edits, {"values": [None]}), "redo": run("redo", edits, seen),
                   "save": run("save", edits, {"reopened_matches": True})}
    else:
        kernel |= {name: run(name if name != "input" else "type", shown, {**seen, **({"byte": 0} if name == "undo" and "byte" in seen else {})})
                   for name in ("input", "undo")}
        kernel["redo"] = run("redo", shown, {k: v for k, v in seen.items() if k != "byte"})
        kernel["save"] = run("save", shown, {"reopened_matches": True})
    return {"kernel": kernel, "facts": {"empty": True, "format": form}, "traces": {
        "new": [step("create", {"empty": True}, format=form, process="new"), first],
        "open.cold": [step("open", {"empty": True}, process="new"), first],
        "open.hot": [step("open", {"empty": True}, process="idle"), first],
        "input.single": [first], "undo": [first, step("undo", {"text": ""}), step("redo", {"text": "首"})],
        "save": changed, "close": [*changed, step("close", {"locked": False})],
        "idle.memory": [step("open", process="new"), step("wait", ms=30_000), step("read_memory")],
        "app.start": [step("start_app", {"window": "usable"}, process="new")],
        "app.idle": [step("start_app", process="new"), step("wait", ms=600_000), step("read_cpu")],
    }}


def _text_file(path, form, lines):
    if form == "RTF":
        body = "".join("".join(c if c.isascii() else f"\\u{ord(c) - 65536 if ord(c) > 32767 else ord(c)}?" for c in line) + "\\par\n"
                       for line in lines)
        data = ("{\\rtf1\\ansi\\ansicpg1252\\deff0\\uc1{\\fonttbl{\\f0\\fnil SimSun;}}\\f0\\fs21\n" + body + "}").encode("ascii")
    else:
        data = "\n".join(lines).encode() + b"\n"
    with open(path, "xb") as file:
        file.write(data)


def everyday(path, key, form, version="1.4", extended=False):
    rng = Rng(key)
    out = Writer(rng)
    pages, facts = None, {}
    if form in WORD or form in ("ODT", "OTT"):
        out.add("title", "日常文件")
        for _ in range(rng.between(8, 40)):
            out.mixed() if rng.below(3) == 0 else out.body()
        out.table(rng.between(4, 12))
        _write(path, form, out.blocks, version, extended)
        pages, (first, last) = out.layout.page, (out.blocks[0], out.blocks[-1])
        ends = [({"block": b.key, "from": 0, "to": len(b.text)}, b.text) for b in (first, last)]
        facts = {"pages": pages, "blocks": len(out.blocks), "starts": [list(s) for s in paginate(out.blocks).starts]}
    elif form in ("RTF", "TXT"):
        lines = [serial(n + 1) + out.words(rng.between(8, COLUMNS - 6)) for n in range(rng.between(10, 60))]
        _text_file(path, form, lines)
        ends = [({"block": n, "from": 0, "to": len(lines[n - 1])}, lines[n - 1]) for n in (1, len(lines))]
        facts = {"blocks": len(lines)}
    elif form in SHOW or form in ("ODP", "OTP"):
        slides = [Slide(n % 3, [Shape("标题", "text", (0, 0, 0, 0), f"日常演示 {n + 1}", role="title"),
                                Shape("正文", "text", (20, 60, 200, 60), out.words(rng.between(10, 60))),
                                Shape("徽标", "picture", (250, 100, 40, 40), data=png(Rng(key, n), 64))], f"备注 {n + 1}")
                  for n in range(rng.between(3, 8))]
        _write(path, form, slides, version, extended)
        pages = len(slides)
        ends = [({"slide": n, "object": "标题"}, f"日常演示 {n}") for n in (1, pages)]
        facts = {"slides": pages}
    else:
        rows = [(f"{n + 1:03d}-{out.words(4)}", rng.between(1, 99), rng.between(1, 9999)) for n in range(rng.between(15, 40))]
        if form in PLAIN:
            mark = "," if form == "CSV" else "\t"
            _text_file(path, form, [mark.join(HEADS[:3]), *(mark.join(map(str, r)) for r in rows)])
        else:
            _write(path, form, rows, version, extended)
            pages = 1
            facts = {"total": {f"Sheet1!D{len(rows) + 2}": sum(b * c for _, b, c in rows)}}
        facts |= {"rows": len(rows)}
        ends = [("Sheet1!A2", rows[0][0]), (f"Sheet1!A{len(rows) + 1}", rows[-1][0])]
    view = {"first": ends[0][0], "last": ends[1][0]}
    probe = {"at": ends[0][0], "before": ends[0][1], "after": "首屏已编辑"}
    batch = {name: [] for name in ("paste", "replace", "typing")}
    shared = common(probe, {"at": ends[1][0], "text": ends[1][1]}, pages, None, batch, view)
    wanted = ["open.cold", "open.hot", "open.ready", "pdf"] + (["save", "reopen"] if NEW[form] == form else [])
    traces = {name: shared[name] for name in wanted}
    if pages is None:
        del traces["pdf"]
    if NEW[form] != form:
        traces["convert"] = [step("open", process="idle"), step("save_as", {"source": "unchanged", "text": ends[1][1]},
                                                                format=NEW[form]),
                             step("open", process="idle"), step("read", {"text": ends[1][1]}, at=ends[1][0])]
    return {"facts": {**facts, "format": form}, "traces": traces, "kernel": {}}
