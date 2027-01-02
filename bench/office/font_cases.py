"""Which font Office uses for one that is not installed.

font_cases.py write <folder> [0|1|2|3|4|5|6|7]   writes cases.json, fonts.docx, fonts.xlsx, fonts.pptx and jobs.json
font_cases.py read <folder>    reads the exported PDFs and writes answers.tsv
font_cases.py freeze <file> <folder>...  writes the answers of several folders for the tests
Between the two run font_export.ps1 through the Office lock.
"""
import io, json, os, re, sys, zipfile
from pathlib import Path
from xml.sax.saxutils import escape, quoteattr

TEXTS = {
    "latin": "Hamburg fonts 123", "greek": "Αθήνα λόγος", "cyrillic": "Москва слово", "hans": "汉语简体说话", "hant": "漢語繁體說話",
    "kana": "ひらがなカタカナ", "hangul": "한국어 글꼴", "arabic": "العربية", "hebrew": "עברית", "thai": "ภาษาไทย", "devanagari": "हिन्दी",
    "symbol": "→∑■☆①",
}
# Names that files from other systems and versions ask for.
NAMES = """Aptos|Aptos Narrow|Aptos Display|Aptos Mono|Aptos Serif|Helvetica|Helvetica Neue|Times|Courier|Geneva|Menlo|Monaco|Roboto|Open Sans|Lato|
Noto Sans|Noto Serif|Liberation Sans|Liberation Serif|DejaVu Sans|Gill Sans MT|Garamond|Century Gothic|Bookman Old Style|Tw Cen MT|Rockwell|
PingFang SC|Hiragino Sans GB|STSong|STKaiti|STHeiti|STFangsong|FangSong_GB2312|KaiTi_GB2312|仿宋_GB2312|楷体_GB2312|方正小标宋简体|华文中宋|思源黑体|
Source Han Sans SC|Noto Sans CJK SC|Noto Sans CJK JP|PingFang TC|DFKai-SB|MS Mincho|Meiryo|Yu Mincho|Hiragino Kaku Gothic ProN|Batang|Gulim|Dotum|
Mangal|Arial Unicode MS|Angsana New|Traditional Arabic|David""".replace("\n", "").split("|")
# Chinese families by their Chinese and English names, then those of Founder, Hanyi, WPS and macOS.
CHINESE = """宋体|SimSun|新宋体|NSimSun|黑体|SimHei|楷体|KaiTi|仿宋|FangSong|等线|DengXian|等线 Light|DengXian Light|微软雅黑|Microsoft YaHei|微软雅黑 Light|
仿宋_GB2312|楷体_GB2312|隶书|LiSu|幼圆|YouYuan|华文宋体|华文楷体|华文仿宋|华文细黑|华文行楷|华文新魏|方正姚体|方正舒体|方正仿宋_GBK|方正黑体_GBK|方正楷体_GBK|方正小标宋_GBK|
方正书宋_GBK|FZXiaoBiaoSong-B05S|汉仪书宋二KW|汉仪中黑KW|汉仪旗黑|文泉驿微米黑|思源宋体|苹方-简|冬青黑体简体中文|新細明體|PMingLiU|細明體|標楷體|微軟正黑體|Microsoft JhengHei|FangSong_GB2312|KaiTi_GB2312""".replace("\n", "").split("|")
# Japanese and Korean names, in their own letters and in English.
JAPANESE = "ＭＳ 明朝|MS Mincho|ＭＳ Ｐ明朝|MS PMincho|游明朝|Yu Mincho|メイリオ|Meiryo|小塚明朝|源ノ角ゴシック|ヒラギノ角ゴ|바탕|Batang|굴림|나눔고딕".split("|")
# English names without the other spelling in the file. Word gives both spellings of a font the same replacement if a file has both.
ALONE = "LiSu|PMingLiU|MS Mincho|MS PMincho|Yu Mincho|Meiryo|Batang|Gulim|STKaiti|STFangsong|STSong|STXingkai|FZShuTi|FZYaoTi|DFKai-SB".split("|")
FAMILIES = {"roman": 1, "swiss": 2, "modern": 3, "script": 4, "decorative": 5}
CHARSETS = [0x00, 0x02, 0x80, 0x81, 0x86, 0x88, 0xA1, 0xA2, 0xB1, 0xB2, 0xCC, 0xDE, 0xEE]
PANOSE = {
    "times": "02020603050405020304", "arial": "020B0604020202020204", "calibri": "020F0502020204030204", "courier": "02070309020205020404",
    "consolas": "020B0609020204030204", "script": "03010101010201010101", "simsun": "02010600030101010101", "zero": "00000000000000000000",
}


# Names that Word knows, with a description in the file that speaks against what Word takes without one.
CONTRARY = [(name, "roman") for name in "Aptos|Aptos Narrow|Aptos Display|Aptos Mono|Aptos Serif|Helvetica Neue|DejaVu Sans|MS Mincho|Batang|PMingLiU|Angsana New|思源黑体".split("|")] + [
    (name, "swiss") for name in "Liberation Serif|Courier|华文中宋|STSong|游明朝|굴림".split("|")]


# Families that lack styles here, some that have them all, and missing ones, each in four styles.
STYLED = """SimSun|SimHei|KaiTi|FangSong|DengXian|DengXian Light|Microsoft YaHei|STXihei|MS Gothic|Malgun Gothic|Noto Sans SC|Segoe UI Symbol|Cambria Math|Tahoma|
Calibri|Calibri Light|Segoe UI Light|Segoe UI Semibold|Garamond|Gabriola|Impact|Lucida Sans Unicode|Aptos|Aptos Display|Eoc Missing""".replace("\n", "").split("|")


# Fonts whose bold Office makes itself, in long lines and many sizes, to measure the width of its letters.
WIDENED = "SimSun|SimHei|KaiTi|DengXian Light|Calibri Light|Segoe UI Symbol|Lucida Sans Unicode|Impact".split("|")
SIZES = (8, 9, 10.5, 12, 14, 16, 18, 22, 26, 36)


def widened():
    found = []
    for name in WIDENED:
        for size in SIZES:
            texts = ["n" * int(340 / size / 0.62), ("Hamburgefonstiv" * 9)[:int(340 / size / 0.62)]]
            if name in WIDENED[:4]:
                texts.append(("\u4e2d\u6587\u5b57" * 20)[:int(340 / size)])
            found += [dict(name=name, size=size, texts=texts) | (dict(bold=True) if bold else {}) for bold in (0, 1)]
    return found


def chinese(variant):
    """Each name once, because a Word file has one description per name. Office writes all three variants."""
    if variant == 7:
        return widened()
    if variant == 6:
        return [dict(name=name) | (dict(bold=True) if b else {}) | (dict(italic=True) if i else {}) for name in STYLED for b, i in ((0, 0), (1, 0), (0, 1), (1, 1))]
    if variant == 5:
        return [dict(name=name, charset=0, family=family) for name, family in CONTRARY]
    found = []
    for name in (CHINESE, CHINESE, CHINESE, JAPANESE, ALONE)[variant]:
        charset = 0x88 if re.search("[細標軟]|Ming|Jheng", name) else 0x86
        found.append(dict(name=name) | (dict(charset=charset) if variant in (1, 2) else {}) | (dict(family="modern", pitch="fixed") if variant == 2 else {}))
    return found


def cases():
    found = [dict(name=name) for name in NAMES]
    found += [dict(name="Eoc Missing")]
    found += [dict(name=f"Eoc Family {f}", family=f) for f in FAMILIES]
    found += [dict(name=f"Eoc Fixed {f}", family=f, pitch="fixed") for f in ("roman", "swiss", "modern")]
    found += [dict(name=f"Eoc Charset {c:02X}", charset=c) for c in CHARSETS]
    found += [dict(name=f"Eoc Charset {c:02X} {f}", charset=c, family=f) for c in (0x80, 0x81, 0x86, 0x88) for f in ("roman", "swiss", "modern")]
    found += [dict(name=f"Eoc Panose {p}", panose=v) for p, v in PANOSE.items()]
    found += [dict(name=f"Eoc Both {p} {f}", panose=PANOSE[p], family=f) for p in ("times", "arial") for f in ("roman", "swiss")]
    return found


def pack(path, parts):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, text in parts.items():
            z.writestr(name, '<?xml version="1.0" encoding="UTF-8" standalone="yes"?>\n' + text)


PKG = "http://schemas.openxmlformats.org/package/2006"
DOC = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
APP = "application/vnd.openxmlformats-officedocument"


def types(**parts):
    rows = "".join(f'<Override PartName="/{p}" ContentType="{APP}.{t}+xml"/>' for p, t in parts.items())
    return (f'<Types xmlns="{PKG}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>'
            f'<Default Extension="xml" ContentType="application/xml"/>{rows}</Types>')


def rels(*targets):
    rows = "".join(f'<Relationship Id="rId{i}" Type="{DOC}/{t}" Target="{p}"/>' for i, (t, p) in enumerate(targets, 1))
    return f'<Relationships xmlns="{PKG}/relationships">{rows}</Relationships>'


def rows(found):
    """Every text of every case with the mark that finds it again in the PDF."""
    return [(f"#{i:03}.{j:02}#", case, text) for i, case in enumerate(found) for j, text in enumerate(case.get("texts", TEXTS.values()))]


def word(path, found):
    w = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
    fonts = ""
    for c in found:
        inner = f'<w:panose1 w:val="{c["panose"]}"/>' if "panose" in c else ""
        inner += f'<w:charset w:val="{c["charset"]:02X}"/>' if "charset" in c else ""
        inner += f'<w:family w:val="{c["family"]}"/>' if "family" in c else ""
        inner += f'<w:pitch w:val="{c["pitch"]}"/>' if "pitch" in c else ""
        fonts += f'<w:font w:name={quoteattr(c["name"])}>{inner}</w:font>' if inner else ""
    body = ""
    for mark, c, text in rows(found):
        n = quoteattr(c["name"])
        style = "<w:b/><w:bCs/>" * ("bold" in c) + "<w:i/><w:iCs/>" * ("italic" in c)
        style += f'<w:sz w:val="{round(c["size"] * 2)}"/>' if "size" in c else ""
        rtl = "<w:rtl/>" if re.search("[\u0590-\u06ff]", text) else ""
        # The PDF of Word shows the true end of a text only by what follows it.
        end = '<w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/></w:rPr><w:t>@</w:t></w:r>' if "texts" in c else ""
        cs = "<w:cs/>" if re.search("[\u0900-\u0e7f]", text) else ""
        body += ('<w:p><w:r><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/></w:rPr>'
                 f'<w:t>{mark}</w:t></w:r><w:r><w:rPr><w:rFonts w:ascii={n} w:hAnsi={n} w:eastAsia={n} w:cs={n}/>{style}{cs}{rtl}</w:rPr><w:t>{escape(text)}</w:t></w:r>{end}</w:p>')
    word_body(path, body, fonts)


def word_body(path, body, fonts="", switches=""):
    """A Word file of 10 points with this body, font table and further compatibility switches."""
    w = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'
    pack(path, {
        "[Content_Types].xml": types(**{"word/document.xml": "wordprocessingml.document.main", "word/fontTable.xml": "wordprocessingml.fontTable",
                                        "word/settings.xml": "wordprocessingml.settings", "word/styles.xml": "wordprocessingml.styles"}),
        "_rels/.rels": rels(("officeDocument", "word/document.xml")),
        "word/_rels/document.xml.rels": rels(("fontTable", "fontTable.xml"), ("settings", "settings.xml"), ("styles", "styles.xml")),
        "word/fontTable.xml": f"<w:fonts {w}>{fonts}</w:fonts>",
        "word/settings.xml": f'<w:settings {w}><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>{switches}</w:compat></w:settings>',
        "word/styles.xml": f'<w:styles {w}><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="20"/><w:lang w:val="en-US" w:eastAsia="zh-CN" w:bidi="ar-SA"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>',
        "word/document.xml": f'<w:document {w}><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720" w:header="360" w:footer="360" w:gutter="0"/></w:sectPr></w:body></w:document>',
    })


def excel(path, found):
    s = 'xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"'
    fonts = '<font><sz val="10"/><name val="Arial"/><family val="2"/></font>'
    for c in found:
        inner = f'<name val={quoteattr(c["name"])}/>'
        inner += f'<family val="{FAMILIES[c["family"]]}"/>' if "family" in c else ""
        inner += f'<charset val="{c["charset"]}"/>' if "charset" in c else ""
        style = "<b/>" * ("bold" in c) + "<i/>" * ("italic" in c)
        fonts += f'<font>{style}<sz val="{c.get("size", 10)}"/>{inner}</font>'
    xfs = "".join(f'<xf numFmtId="0" fontId="{i}" fillId="0" borderId="0" xfId="0" applyFont="1"/>' for i in range(len(found) + 1))
    data = ""
    for r, (mark, c, text) in enumerate(rows(found), 1):
        data += (f'<row r="{r}"><c r="A{r}" t="inlineStr"><is><t>{mark}</t></is></c>'
                 f'<c r="B{r}" s="{found.index(c) + 1}" t="inlineStr"><is><t>{escape(text)}</t></is></c></row>')
    pack(path, {
        "[Content_Types].xml": types(**{"xl/workbook.xml": "spreadsheetml.sheet.main", "xl/worksheets/sheet1.xml": "spreadsheetml.worksheet",
                                        "xl/styles.xml": "spreadsheetml.styles"}),
        "_rels/.rels": rels(("officeDocument", "xl/workbook.xml")),
        "xl/_rels/workbook.xml.rels": rels(("worksheet", "worksheets/sheet1.xml"), ("styles", "styles.xml")),
        "xl/workbook.xml": f'<workbook {s} xmlns:r="{DOC}"><sheets><sheet name="Fonts" sheetId="1" r:id="rId1"/></sheets></workbook>',
        "xl/styles.xml": f'<styleSheet {s}><fonts count="{len(found) + 1}">{fonts}</fonts><fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills><borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders><cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs><cellXfs count="{len(found) + 1}">{xfs}</cellXfs><cellStyles count="1"><cellStyle name="Normal" xfId="0" builtinId="0"/></cellStyles></styleSheet>',
        "xl/worksheets/sheet1.xml": f'<worksheet {s}><cols><col min="1" max="1" width="14" customWidth="1"/><col min="2" max="2" width="70" customWidth="1"/></cols><sheetData>{data}</sheetData></worksheet>',
    })


THEME = """<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="Eoc"><a:themeElements><a:clrScheme name="Eoc"><a:dk1><a:srgbClr val="000000"/></a:dk1><a:lt1><a:srgbClr val="FFFFFF"/></a:lt1><a:dk2><a:srgbClr val="222222"/></a:dk2><a:lt2><a:srgbClr val="EEEEEE"/></a:lt2><a:accent1><a:srgbClr val="4472C4"/></a:accent1><a:accent2><a:srgbClr val="ED7D31"/></a:accent2><a:accent3><a:srgbClr val="A5A5A5"/></a:accent3><a:accent4><a:srgbClr val="FFC000"/></a:accent4><a:accent5><a:srgbClr val="5B9BD5"/></a:accent5><a:accent6><a:srgbClr val="70AD47"/></a:accent6><a:hlink><a:srgbClr val="0563C1"/></a:hlink><a:folHlink><a:srgbClr val="954F72"/></a:folHlink></a:clrScheme><a:fontScheme name="Eoc"><a:majorFont><a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/></a:majorFont><a:minorFont><a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/></a:minorFont></a:fontScheme><a:fmtScheme name="Eoc"><a:fillStyleLst>FILLS</a:fillStyleLst><a:lnStyleLst>LINES</a:lnStyleLst><a:effectStyleLst>EFFECTS</a:effectStyleLst><a:bgFillStyleLst>FILLS</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"""
THEME = THEME.replace("FILLS", '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>' * 3).replace(
    "LINES", '<a:ln w="6350"><a:solidFill><a:schemeClr val="phClr"/></a:solidFill></a:ln>' * 3).replace("EFFECTS", "<a:effectStyle><a:effectLst/></a:effectStyle>" * 3)


def powerpoint(path, found):
    ns = f'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{DOC}" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"'
    group = '<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
    marked = rows(found)
    slides = []
    for case in found:
        body = ""
        for mark, c, text in marked:
            if c is not case:
                continue
            extra = f' panose="{c["panose"]}"' if "panose" in c else ""
            if "family" in c:
                extra += f' pitchFamily="{FAMILIES[c["family"]] * 16 + (1 if c.get("pitch") == "fixed" else 2)}"'
            if "charset" in c:
                value = c["charset"]
                extra += f' charset="{value - 256 if value > 127 else value}"'
            style = ' b="1"' * ("bold" in c) + ' i="1"' * ("italic" in c)
            tags = "".join(f'<a:{t} typeface={quoteattr(c["name"])}{extra}/>' for t in ("latin", "ea", "cs"))
            body += ('<a:p><a:r><a:rPr lang="en-US" altLang="zh-CN" sz="1400"><a:latin typeface="Arial"/></a:rPr>'
                     f'<a:t>{mark}</a:t></a:r><a:r><a:rPr lang="en-US" altLang="zh-CN" sz="{round(c.get("size", 14) * 100)}"{style}>{tags}</a:rPr><a:t>{escape(text)}</a:t></a:r></a:p>')
        slides.append(f'<p:sld {ns}><p:cSld><p:spTree>{group}<p:sp><p:nvSpPr><p:cNvPr id="2" name="Text"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>'
                      '<p:spPr><a:xfrm><a:off x="360000" y="360000"/><a:ext cx="8400000" cy="6000000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr>'
                      f'<p:txBody><a:bodyPr wrap="square"/><a:lstStyle/>{body}</p:txBody></p:sp></p:spTree></p:cSld></p:sld>')
    n = len(slides)
    parts = {"ppt/presentation.xml": "presentationml.presentation.main", "ppt/slideMasters/slideMaster1.xml": "presentationml.slideMaster",
             "ppt/slideLayouts/slideLayout1.xml": "presentationml.slideLayout", "ppt/theme/theme1.xml": "theme"}
    parts |= {f"ppt/slides/slide{i}.xml": "presentationml.slide" for i in range(1, n + 1)}
    ids = "".join(f'<p:sldId id="{255 + i}" r:id="rId{i + 1}"/>' for i in range(1, n + 1))
    colors = "".join(f' {k}="{v}"' for k, v in dict(bg1="lt1", tx1="dk1", bg2="lt2", tx2="dk2", accent1="accent1", accent2="accent2", accent3="accent3",
                                                    accent4="accent4", accent5="accent5", accent6="accent6", hlink="hlink", folHlink="folHlink").items())
    pack(path, {
        "[Content_Types].xml": types(**parts),
        "_rels/.rels": rels(("officeDocument", "ppt/presentation.xml")),
        "ppt/presentation.xml": f'<p:presentation {ns}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="9144000" cy="6858000" type="screen4x3"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>',
        "ppt/_rels/presentation.xml.rels": rels(("slideMaster", "slideMasters/slideMaster1.xml"), *(("slide", f"slides/slide{i}.xml") for i in range(1, n + 1)), ("theme", "theme/theme1.xml")),
        "ppt/slideMasters/slideMaster1.xml": f'<p:sldMaster {ns}><p:cSld><p:spTree>{group}</p:spTree></p:cSld><p:clrMap{colors}/><p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>',
        "ppt/slideMasters/_rels/slideMaster1.xml.rels": rels(("slideLayout", "../slideLayouts/slideLayout1.xml"), ("theme", "../theme/theme1.xml")),
        "ppt/slideLayouts/slideLayout1.xml": f'<p:sldLayout {ns} type="blank"><p:cSld name="Blank"><p:spTree>{group}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>',
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels": rels(("slideMaster", "../slideMasters/slideMaster1.xml")),
        "ppt/theme/theme1.xml": THEME,
        **{f"ppt/slides/slide{i}.xml": slide for i, slide in enumerate(slides, 1)},
        **{f"ppt/slides/_rels/slide{i}.xml.rels": rels(("slideLayout", "../slideLayouts/slideLayout1.xml")) for i in range(1, n + 1)},
    })


APPS = {"word": (word, "docx"), "excel": (excel, "xlsx"), "powerpoint": (powerpoint, "pptx")}


def write(folder, kind=""):
    folder.mkdir(parents=True, exist_ok=True)
    found = chinese(int(kind)) if kind else cases()
    (folder / "cases.json").write_text(json.dumps(found, ensure_ascii=False, indent=1), encoding="utf8")
    for app, (make, kind) in APPS.items():
        make(folder / f"{app}.{kind}", found)
    print(len(found), "cases,", len(found) * len(TEXTS), "texts")


def named(path):
    """The PDF with every font called after the program inside. Office names a linked font after the one it stands in for."""
    import pymupdf
    from fontTools.ttLib import TTFont
    pdf = pymupdf.open(path)
    seen = {f[0] for page in pdf for f in page.get_fonts()}
    for xref in seen:
        data = pdf.extract_font(xref)[3]
        if not data:
            continue
        names = TTFont(io.BytesIO(data), lazy=True, fontNumber=0)["name"]
        name = "/" + re.sub(r"[^A-Za-z0-9-]", "", names.getDebugName(6))
        pdf.xref_set_key(xref, "BaseFont", name)
        kind, inner = pdf.xref_get_key(xref, "DescendantFonts")
        if kind == "xref":
            inner = pdf.xref_object(int(inner.split()[0]))
        for part in re.findall(r"(\d+) 0 R", inner if kind != "null" else ""):
            pdf.xref_set_key(int(part), "BaseFont", name)
    return pymupdf.open(stream=pdf.tobytes())


def installed():
    """Every registered outline font as (PostScript name, path, index, characters)."""
    import winreg
    from fontTools.ttLib import TTCollection, TTFont, TTLibError
    folder, found = Path(os.environ["SystemRoot"]) / "Fonts", []
    for hive in (winreg.HKEY_LOCAL_MACHINE, winreg.HKEY_CURRENT_USER):
        with winreg.OpenKey(hive, r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts") as key:
            files = {winreg.EnumValue(key, i)[1] for i in range(winreg.QueryInfoKey(key)[1])}
        for file in sorted(folder / f for f in files if not f.lower().endswith(".fon")):
            fonts = TTCollection(file, lazy=True).fonts if file.suffix.lower() == ".ttc" else [TTFont(file, lazy=True)]
            for i, font in enumerate(fonts):
                try:
                    chars = set(font.getBestCmap() or ())
                except TTLibError as error:
                    # The font keeps its name but is never recognised in a picture.
                    chars = set()
                    print("its character table is broken:", file.name, error)
                found.append((font["name"].getDebugName(6), file, i, chars))
    return found


def ink(image):
    """The dark part of a picture in a fixed size, so that two pictures can be compared."""
    import numpy
    from PIL import Image
    dark = 255 - numpy.asarray(image.convert("L"), dtype=float)
    rows, cols = numpy.where(dark > 60)
    if not len(rows):
        return None
    box = Image.fromarray(dark[rows.min():rows.max() + 1, cols.min():cols.max() + 1].astype("uint8"))
    small = numpy.asarray(box.resize((48, 48), Image.Resampling.BOX), dtype=float)
    return (small - small.mean()) / small.std() if small.std() else None


def recognise(picture, text, fonts):
    """The three fonts that draw these full-width characters most like the picture, with the mean correlation."""
    from PIL import Image, ImageDraw, ImageFont
    cell = picture.height / 1.08
    # The picture may begin a little beside the place of its text, and its characters a little apart.
    starts = [[round(shift * cell + i * cell * step) for i in range(len(text))] for shift in (-0.06, -0.03, 0, 0.03, 0.06) for step in (0.98, 1, 1.02)]
    grids = [[ink(picture.crop((x, 0, round(x + cell), picture.height))) for x in row] for row in starts]
    scores = []
    for name, path, index, chars in fonts:
        if not all(ord(c) in chars for c in text):
            continue
        font = ImageFont.truetype(str(path), 80, index=index)
        try:
            font.set_variation_by_axes([400 if a["name"] in (b"Weight", "Weight") else a["default"] for a in font.get_variation_axes()])
        except OSError:
            pass
        # The picture sets its characters one em apart.
        if any(abs(font.getlength(c) - 80) > 1.6 for c in text):
            continue
        drawn = []
        for c in text:
            sheet = Image.new("L", (200, 200), 255)
            ImageDraw.Draw(sheet).text((40, 40), c, font=font, fill=0)
            drawn.append(ink(sheet))
        if any(d is None for d in drawn):
            continue
        fits = [sum(float((want * d).mean()) for want, d in zip(row, drawn) if want is not None) for row in grids]
        scores.append((round(max(fits) / len(text), 3), name))
    return sorted(scores, reverse=True)[:3]


def read(folder):
    import pymupdf
    from PIL import Image
    found = json.loads((folder / "cases.json").read_text(encoding="utf8"))
    (folder / "answers.tsv").unlink(missing_ok=True)
    names, lines, pictures, fonts = list(TEXTS), ["app\tcase\tfont\tattributes\ttext\tused"], {}, None
    for app in APPS:
        if not (folder / f"{app}.pdf").exists():
            print("no answer from", app)
            continue
        answers, pdf = {}, named(folder / f"{app}.pdf")
        for page in pdf:
            # Text of no opacity lies over a picture of a font that could not be embedded.
            hidden = {(round(t["chars"][0][2][0]), round(t["chars"][0][2][1])) for t in page.get_texttrace() if t["opacity"] == 0 or t["type"] == 3}
            spans = [s for b in page.get_text("dict")["blocks"] for l in b.get("lines", []) for s in l["spans"] if s["text"].strip()]
            marks = [(s["origin"][1], m) for s in spans for m in re.findall(r"#(\d{3})\.(\d\d)#", s["text"])]
            for s in spans:
                rest = re.sub(r"#\d{3}\.\d\d#", "", s["text"]).strip()
                if not rest or not marks:
                    continue
                y, mark = min(marks, key=lambda m: abs(m[0] - s["origin"][1]))
                font = re.sub(r"^[A-Z]{6}\+", "", s["font"])
                if (round(s["origin"][0]), round(s["origin"][1])) in hidden:
                    left, base = s["origin"]
                    right = min([t["origin"][0] for t in spans if abs(t["origin"][1] - base) < 3 and t["origin"][0] > left + 1], default=page.rect.x1)
                    clip = pymupdf.Rect(left, base - s["size"] * 0.92, right, base + s["size"] * 0.16)
                    shot = page.get_pixmap(dpi=400, clip=clip)
                    if shot.digest not in pictures:
                        fonts = fonts or installed()
                        pictures[shot.digest] = recognise(Image.frombytes("RGB", (shot.width, shot.height), shot.samples), rest, fonts)
                        print("picture", app, mark, rest, pictures[shot.digest])
                    best = pictures[shot.digest]
                    clear = best and best[0][0] >= 0.5 and (len(best) < 2 or best[0][0] - best[1][0] >= 0.03)
                    font = f"picture of {best[0][1]}" if clear else "picture of an unknown font"
                used = answers.setdefault((int(mark[0]), int(mark[1])), {})
                used[font] = used.get(font, 0) + len(rest.replace(" ", ""))
        for (i, j), used in sorted(answers.items()):
            case = found[i]
            extra = " ".join(f"{k}={v}" for k, v in case.items() if k != "name")
            text = ", ".join(f"{f}:{n}" for f, n in sorted(used.items(), key=lambda x: -x[1]))
            lines.append(f"{app}\t{i}\t{case['name']}\t{extra}\t{names[j]}\t{text}")
        print(app, len(answers), "of", len(found) * len(TEXTS), "texts found")
    (folder / "answers.tsv").write_text("\n".join(lines) + "\n", encoding="utf8")


def freeze(target, *folders):
    """One row per application and request, with the family and the number of characters of each text.

    A requested font that is installed is named by its English family and the code pages of its OS/2 table."""
    import csv
    from fontTools.ttLib import TTCollection, TTFont
    plain, families, asked = (lambda name: re.sub(r"[^A-Za-z0-9-]", "", name)), {}, {}
    for name, path, index, _ in installed():
        font = TTCollection(path, lazy=True).fonts[index] if path.suffix.lower() == ".ttc" else TTFont(path, lazy=True)
        family = font["name"].getDebugName(16) or font["name"].getDebugName(1)
        families[plain(name)] = family
        for record in font["name"].names:
            if record.nameID in (1, 16) and "OS/2" in font:
                asked.setdefault(record.toUnicode().lower(), (family, f"{getattr(font['OS/2'], 'ulCodePageRange1', 0):x}"))
    heads = ["app", "font", "charset", "family", "panose", "installed", "pages"]
    lines = {}
    for folder in map(Path, folders):
        table, found = {}, json.loads((folder / "cases.json").read_text(encoding="utf8"))
        with open(folder / "answers.tsv", encoding="utf8", newline="") as file:
            for row in csv.DictReader(file, delimiter="\t", quoting=csv.QUOTE_NONE):
                used = [u.removeprefix("picture of ").rsplit(":", 1) for u in row["used"].split(", ")]
                table.setdefault((row["app"], int(row["case"])), {})[row["text"]] = ",".join(f"{families[plain(f)]}:{n}" for f, n in used)
        for (app, i), used in sorted(table.items()):
            case = found[i]
            cells = [str(case.get(k, "")) for k in ("charset", "family", "panose")]
            # A later folder replaces the same request of an earlier one.
            lines[app, case["name"], *cells] = [*asked.get(case["name"].lower(), ("", "")), *(used[t] for t in TEXTS)]
    top = ["# Microsoft 365 16.0.20625.20254 on Windows 11, from bench/office/font_cases.py", "\t".join([*heads, *TEXTS])]
    Path(target).write_text("\n".join([*top, *("\t".join([*key, *row]) for key, row in lines.items())]) + "\n", encoding="utf8", newline="\n")
    print(len(lines), "rows")


if __name__ == "__main__":
    {"write": write, "read": read, "freeze": freeze}[sys.argv[1]](Path(sys.argv[2]), *sys.argv[3:])
