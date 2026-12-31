from gen.wire import escape

REL = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
PACKAGE = "http://schemas.openxmlformats.org/package/2006/"
MIME = "application/vnd.openxmlformats-officedocument."
DRAW = "http://schemas.openxmlformats.org/drawingml/2006"
HEAD = '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n'
EXTENSIONS = {"rels": "application/vnd.openxmlformats-package.relationships+xml", "xml": "application/xml",
              "png": "image/png", "jpg": "image/jpeg", "mp4": "video/mp4", "m4a": "audio/mp4", "vtt": "text/vtt",
              "xlsx": MIME + "spreadsheetml.sheet"}


def rels(rows):
    out = [HEAD, f'<Relationships xmlns="{PACKAGE}relationships">']
    for identifier, kind, target, *mode in rows:
        kind = kind if "://" in kind else f"{REL}/{kind}"
        extra = f' TargetMode="{mode[0]}"' if mode else ""
        out.append(f'<Relationship Id="{identifier}" Type="{kind}" Target="{escape(target)}"{extra}/>')
    return "".join(out) + "</Relationships>"


def types(names, overrides):
    used = sorted({name.rsplit(".", 1)[1] for name in names} | {"rels", "xml"})
    rows = "".join(f'<Default Extension="{e}" ContentType="{EXTENSIONS[e]}"/>' for e in used)
    rows += "".join(f'<Override PartName="/{name}" ContentType="{kind if "/" in kind else MIME + kind + "+xml"}"/>'
                    for name, kind in sorted(overrides.items()))
    return f'{HEAD}<Types xmlns="{PACKAGE}content-types">{rows}</Types>'


def save(archive, main, overrides, parts, links, stored=()):
    """`links` maps a source part name to its relationships. `parts` values may be generators."""
    links = {"": [("rId1", "officeDocument", main)], **links}
    names = [*parts, *stored]
    archive.add("[Content_Types].xml", types(names, overrides))
    for source, rows in links.items():
        folder, _, name = source.rpartition("/")
        archive.add(f"{folder}/_rels/{name}.rels" if folder else f"_rels/{name}.rels", rels(rows))
    for name, content in parts.items():
        archive.add(name, content)
    for name, content in dict(stored).items():
        archive.add(name, content, stored=True)


def theme(name="EOC", colors=None):
    colors = colors or {
        "dk1": "142F43", "lt1": "FFFFFF", "dk2": "1C435E", "lt2": "EDF4F7", "accent1": "00756B",
        "accent2": "D56442", "accent3": "204F84", "accent4": "765CBA", "accent5": "D1A629", "accent6": "638E2F",
        "hlink": "155CAD", "folHlink": "68478A",
    }
    scheme = "".join(f'<a:{key}><a:srgbClr val="{value}"/></a:{key}>' for key, value in colors.items())
    fonts = '<a:latin typeface="Arial"/><a:ea typeface="SimSun"/><a:cs typeface=""/>'
    fill = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    lines = "".join(f'<a:ln w="{width}">{fill}</a:ln>' for width in (6350, 12700, 19050))
    return f"""{HEAD}<a:theme xmlns:a="{DRAW}/main" name="{name}"><a:themeElements>
<a:clrScheme name="{name}">{scheme}</a:clrScheme>
<a:fontScheme name="{name}"><a:majorFont>{fonts}</a:majorFont><a:minorFont>{fonts}</a:minorFont></a:fontScheme>
<a:fmtScheme name="{name}"><a:fillStyleLst>{fill * 3}</a:fillStyleLst><a:lnStyleLst>{lines}</a:lnStyleLst>
<a:effectStyleLst>{'<a:effectStyle><a:effectLst/></a:effectStyle>' * 3}</a:effectStyleLst>
<a:bgFillStyleLst>{fill * 3}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"""
