"""The fixed list of generated files: which builder and seed makes each one, and the group it is counted in."""
from dataclasses import dataclass

from gen import heavy, million, ordinary, shows, small, word

COUNT, SPARE = 10, 9
BOUNDARIES = (("grow", 99), ("shrink", 100), ("grow", 999), ("shrink", 1000), ("restart", 99), ("references", 99),
              ("contents", 99), ("header", 99))
STANDARD = ("1.2",) * 4 + ("1.3",) * 3 + ("1.4",) * 3
BLANK = ("DOCX", "ODT", "XLSX", "ODS", "PPTX", "ODP")
SMALL = {form: 80 if form in ("DOCX", "XLSX", "PPTX") else 10 for form in small.NEW}
APPS = {"docx": "doc", "dotx": "doc", "odt": "doc", "ott": "doc", "rtf": "doc", "txt": "doc", "xlsx": "table", "xltx": "table",
        "ods": "table", "ots": "table", "csv": "table", "tsv": "table"}


@dataclass(frozen=True)
class Item:
    path: str
    load: str
    group: str
    key: str
    build: object
    args: tuple = ()
    options: tuple = ()
    format: str = ""

    @property
    def app(self):
        return APPS.get(self.path.rsplit(".", 1)[1], "show")

    def make(self, path):
        return self.build(path, *([self.key] if self.key else []), *self.args, **dict(self.options))


def _item(path, load, group, key, build, *args, **options):
    form = options.pop("form", "") or path.rsplit(".", 1)[1]
    return Item(path, load, group, key, build, args, tuple(options.items()), form)


def _all():
    for form in BLANK:
        yield _item(f"E0/blank.{form.lower()}", "E0", f"E0-{form}", "", small.blank, form)
    for load, form, build in (("D1", "docx", word.d1), ("T1", "xlsx", ordinary.t1), ("S1", "pptx", shows.s1)):
        for n in range(1, COUNT + SPARE + 1):
            yield _item(f"{load}/{n:02d}.{form}", load, load if n <= COUNT else f"{load}-spare", f"{load}/{n}", build)
    for n in range(1, COUNT + 1):
        yield _item(f"D2/{n:02d}.docx", "D2", "D2", f"D2/{n}", word.d2)
    for kind, pages in BOUNDARIES:
        yield _item(f"D2/boundary-{kind}-{pages}.docx", "D2", f"D2-{kind}-{pages}", f"D2/{kind}/{pages}", word.boundary, kind, pages)
    yield _item("D1/pages-100.docx", "D1", "PERF-03", "PERF-03", word.d1, pages=100, photo=(1200, 900))
    for n in range(1, COUNT + 1):
        yield _item(f"T2/{n:02d}.xlsx", "T2", "T2", f"T2/{n}", million.t2)
    for variant in million.VARIANTS:
        if variant != "base":
            yield _item(f"T2/{variant}.xlsx", "T2", f"T2-{variant}", "T2/1", million.t2, variant)
    for name, build in heavy.BUILDERS.items():
        for n in range(1, COUNT + 1):
            yield _item(f"T3/{name}-{n:02d}.xlsx", "T3", f"T3-{name}", f"T3/{name}/{n}", build)
    for n in range(1, COUNT + 1):
        yield _item(f"S2/{n:02d}.pptx", "S2", "S2", f"S2/{n}", shows.s2)
    for n in range(1, COUNT + 1):
        yield _item(f"S2/linked-{n:02d}.pptx", "S2", "S2-linked", f"S2/{n}", shows.s2, True)
    for name, build in (("triggers", shows.triggers), ("media", shows.media_samples), ("sync", shows.sync), ("ladder", shows.motion)):
        load = "S1" if name == "triggers" else "S2"
        yield _item(f"{load}/{name}.pptx", load, f"{load}-{name}", f"{load}/{name}", build)
    for load, form, build in (("D1", "odt", word.d1), ("T1", "ods", ordinary.t1), ("S1", "odp", shows.s1)):
        for n, version in enumerate(STANDARD, 1):
            yield _item(f"O1/{load}-{version}-{n:02d}.{form}", "O1", f"O1-{form}", f"{load}/{n}", build, open_document=True,
                        version=version, form=f"{form}-{version}")
        for n in range(1, COUNT + 1):
            yield _item(f"O1/{load}-1.4-extended-{n:02d}.{form}", "O1", f"O1-{form}-extended", f"{load}/{n}", build,
                        open_document=True, extended=True, form=f"{form}-1.4-extended")
    for form, count in SMALL.items():
        for n in range(1, count + 1):
            yield _item(f"R1/stand-in/{form.lower()}-{n:02d}.{form.lower()}", "R1", f"R1-stand-in-{form}", f"R1/{form}/{n}",
                        small.everyday, form)


ITEMS = {item.path: item for item in _all()}


def group(name):
    return [item for item in ITEMS.values() if item.group == name]
