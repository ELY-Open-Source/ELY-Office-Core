from xml.sax.saxutils import escape

from fixtures.office import LABELS, package, relationships, rgb_png


NS = ('xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" '
      'xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" '
      'xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"')
COLOR_MAP = """<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1"
  accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5"
  accent6="accent6" hlink="hlink" folHlink="folHlink"/>"""
THEME_LINK = ("rId2", "theme", "../theme/theme1.xml")
LAYOUT_LINK = ("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")


def _theme():
    colors = {
        "dk1": "142F43", "lt1": "FFFFFF", "dk2": "1C435E", "lt2": "EDF4F7",
        "accent1": "00756B", "accent2": "D56442", "accent3": "204F84", "accent4": "765CBA",
        "accent5": "D1A629", "accent6": "638E2F", "hlink": "155CAD", "folHlink": "68478A",
    }
    scheme = "".join(f'<a:{key}><a:srgbClr val="{value}"/></a:{key}>' for key, value in colors.items())
    fonts = '<a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/>'
    fill = '<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>'
    lines = "".join(f'<a:ln w="{width}">{fill}</a:ln>' for width in (6350, 12700, 19050))
    return f"""<a:theme {NS} name="EOC"><a:themeElements>
      <a:clrScheme name="EOC">{scheme}</a:clrScheme>
      <a:fontScheme name="EOC"><a:majorFont>{fonts}</a:majorFont>
        <a:minorFont>{fonts}</a:minorFont></a:fontScheme>
      <a:fmtScheme name="EOC"><a:fillStyleLst>{fill * 3}</a:fillStyleLst>
        <a:lnStyleLst>{lines}</a:lnStyleLst>
        <a:effectStyleLst>{'<a:effectStyle><a:effectLst/></a:effectStyle>' * 3}</a:effectStyleLst>
        <a:bgFillStyleLst>{fill * 3}</a:bgFillStyleLst>
      </a:fmtScheme></a:themeElements></a:theme>"""


def _poster():
    pixels = bytearray()
    for y in range(90):
        for x in range(160):
            play = 69 <= x <= 98 - 2 * abs(y - 45)
            pixels.extend((255, 255, 255) if play else (14, 54 + x // 3, 82 + y // 2))
    return rgb_png(160, 90, pixels)


def _canvas(shapes):
    return f"""<p:cSld><p:spTree>
      <p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>
      <p:grpSpPr/>{shapes}</p:spTree></p:cSld>"""


def _shape(shape_id, placeholder, box, size, text):
    x, y, width, height = box
    return f"""<p:sp>
      <p:nvSpPr><p:cNvPr id="{shape_id}" name=""/><p:cNvSpPr/><p:nvPr>{placeholder}</p:nvPr></p:nvSpPr>
      <p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{width}" cy="{height}"/></a:xfrm>
        <a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr>
      <p:txBody><a:bodyPr anchor="ctr"/><a:lstStyle/><a:p>
        <a:r><a:rPr lang="zh-CN" sz="{size}"><a:solidFill><a:schemeClr val="dk1"/></a:solidFill></a:rPr>
        <a:t>{escape(text)}</a:t></a:r></a:p></p:txBody></p:sp>"""


def _title(text):
    return _shape(2, '<p:ph type="title"/>', (610000, 300000, 7250000, 980000), 3600, text)


def _note(text):
    return _shape(2, '<p:ph type="body" idx="1"/>', (400000, 4600000, 6000000, 3200000), 1600, text)


VIDEO = """<p:pic>
  <p:nvPicPr>
    <p:cNvPr id="4" name="clip.mp4"><a:hlinkClick r:id="" action="ppaction://media"/></p:cNvPr>
    <p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr>
    <p:nvPr><a:videoFile r:link="rId3"/>
      <p:extLst><p:ext uri="{DAA4B4D4-6D71-4841-9C94-3DE7FCFB9230}">
        <p14:media xmlns:p14="http://schemas.microsoft.com/office/powerpoint/2010/main" r:embed="rId4"/>
      </p:ext></p:extLst></p:nvPr>
  </p:nvPicPr>
  <p:blipFill><a:blip r:embed="rId5"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>
  <p:spPr><a:xfrm><a:off x="1968000" y="1600000"/><a:ext cx="8256000" cy="4644000"/></a:xfrm>
    <a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr>
</p:pic>"""


TIMING = """<p:timing><p:tnLst><p:par>
  <p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst>
    <p:seq concurrent="1" nextAc="seek">
      <p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst>
        <p:par><p:cTn id="3" fill="hold">
          <p:stCondLst><p:cond delay="indefinite"/></p:stCondLst>
          <p:childTnLst><p:par><p:cTn id="4" fill="hold">
            <p:stCondLst><p:cond delay="0"/></p:stCondLst>
            <p:childTnLst><p:par>
              <p:cTn id="5" presetID="10" presetClass="entr" presetSubtype="0"
                     fill="hold" grpId="0" nodeType="clickEffect">
                <p:stCondLst><p:cond delay="0"/></p:stCondLst>
                <p:childTnLst>
                  <p:set><p:cBhvr>
                    <p:cTn id="6" dur="1" fill="hold"/>
                    <p:tgtEl><p:spTgt spid="3"/></p:tgtEl>
                    <p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst>
                  </p:cBhvr><p:to><p:strVal val="visible"/></p:to></p:set>
                  <p:animEffect transition="in" filter="fade"><p:cBhvr>
                    <p:cTn id="7" dur="500" fill="hold"/>
                    <p:tgtEl><p:spTgt spid="3"/></p:tgtEl>
                  </p:cBhvr></p:animEffect>
                </p:childTnLst>
              </p:cTn>
            </p:par></p:childTnLst>
          </p:cTn></p:par></p:childTnLst>
        </p:cTn></p:par>
      </p:childTnLst></p:cTn>
      <p:prevCondLst><p:cond evt="onPrev" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:prevCondLst>
      <p:nextCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:nextCondLst>
    </p:seq>
    <p:video><p:cMediaNode numSld="1">
      <p:cTn id="8"><p:stCondLst><p:cond evt="onClick" delay="0">
        <p:tgtEl><p:spTgt spid="4"/></p:tgtEl>
      </p:cond></p:stCondLst></p:cTn>
      <p:tgtEl><p:spTgt spid="4"/></p:tgtEl>
    </p:cMediaNode></p:video>
  </p:childTnLst></p:cTn>
</p:par></p:tnLst>
<p:bldLst><p:bldP spid="3" grpId="0" build="allAtOnce"/></p:bldLst></p:timing>"""


def presentation(video: bytes, overlays: bytes) -> bytes:
    effect = _shape(3, "", (8650000, 300000, 3000000, 980000), 2600, LABELS["show_effect"])
    first = _canvas(_title(LABELS["show_first"]) + effect + VIDEO)
    second = _canvas(_title(LABELS["show_second"]))
    media = "http://schemas.microsoft.com/office/2007/relationships/media"
    parts = {
        "_rels/.rels": relationships(("rId1", "officeDocument", "ppt/presentation.xml")),
        "ppt/presentation.xml": f"""<p:presentation {NS}>
          <p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>
          <p:notesMasterIdLst><p:notesMasterId r:id="rId2"/></p:notesMasterIdLst>
          <p:sldIdLst><p:sldId id="256" r:id="rId3"/><p:sldId id="257" r:id="rId4"/></p:sldIdLst>
          <p:sldSz cx="12192000" cy="6858000" type="screen16x9"/>
          <p:notesSz cx="6858000" cy="9144000"/></p:presentation>""",
        "ppt/_rels/presentation.xml.rels": relationships(
            ("rId1", "slideMaster", "slideMasters/slideMaster1.xml"),
            ("rId2", "notesMaster", "notesMasters/notesMaster1.xml"),
            ("rId3", "slide", "slides/slide1.xml"),
            ("rId4", "slide", "slides/slide2.xml"),
            ("rId5", "presProps", "presProps.xml"),
            ("rId6", "theme", "theme/theme1.xml"),
        ),
        "ppt/presProps.xml": f"<p:presentationPr {NS}><p:showPr><p:present/></p:showPr></p:presentationPr>",
        "ppt/theme/theme1.xml": _theme(),
        "ppt/slideMasters/slideMaster1.xml": f"""<p:sldMaster {NS}>
          {_canvas(_title(""))}{COLOR_MAP}
          <p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>
          </p:sldMaster>""",
        "ppt/slideMasters/_rels/slideMaster1.xml.rels": relationships(LAYOUT_LINK, THEME_LINK),
        "ppt/slideLayouts/slideLayout1.xml": (
            f'<p:sldLayout {NS} type="titleOnly" preserve="1">{_canvas(_title(""))}</p:sldLayout>'
        ),
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels": relationships(
            ("rId1", "slideMaster", "../slideMasters/slideMaster1.xml"),
        ),
        "ppt/notesMasters/notesMaster1.xml": (
            f'<p:notesMaster {NS}>{_canvas(_note(""))}{COLOR_MAP}</p:notesMaster>'
        ),
        # PowerPoint refuses a deck whose slide and notes masters share one theme.
        "ppt/theme/theme2.xml": _theme(),
        "ppt/notesMasters/_rels/notesMaster1.xml.rels": relationships(("rId2", "theme", "../theme/theme2.xml")),
        "ppt/notesSlides/notesSlide1.xml": (
            f'<p:notes {NS}>{_canvas(_note(LABELS["show_note"]))}</p:notes>'
        ),
        "ppt/notesSlides/_rels/notesSlide1.xml.rels": relationships(
            ("rId1", "notesMaster", "../notesMasters/notesMaster1.xml"),
            ("rId2", "slide", "../slides/slide1.xml"),
        ),
        "ppt/slides/slide1.xml": f"<p:sld {NS}>{first}{TIMING}</p:sld>",
        "ppt/slides/slide2.xml": f"<p:sld {NS}>{second}</p:sld>",
        "ppt/slides/_rels/slide1.xml.rels": relationships(
            LAYOUT_LINK,
            ("rId2", "notesSlide", "../notesSlides/notesSlide1.xml"),
            ("rId3", "video", "../media/clip.mp4"),
            ("rId4", media, "../media/clip.mp4"),
            ("rId5", "image", "../media/poster.png"),
        ),
        "ppt/slides/_rels/slide2.xml.rels": relationships(LAYOUT_LINK),
        "ppt/media/clip.mp4": video,
        "ppt/media/poster.png": _poster(),
    }
    base = "application/vnd.openxmlformats-officedocument."
    kinds = {
        "ppt/presentation.xml": "presentation.main", "ppt/presProps.xml": "presProps",
        "ppt/slideMasters/slideMaster1.xml": "slideMaster", "ppt/slideLayouts/slideLayout1.xml": "slideLayout",
        "ppt/notesMasters/notesMaster1.xml": "notesMaster", "ppt/notesSlides/notesSlide1.xml": "notesSlide",
        "ppt/slides/slide1.xml": "slide", "ppt/slides/slide2.xml": "slide",
    }
    types = {part: f"{base}presentationml.{kind}+xml" for part, kind in kinds.items()}
    types["ppt/theme/theme1.xml"] = base + "theme+xml"
    types["ppt/theme/theme2.xml"] = base + "theme+xml"
    types["ppt/media/clip.mp4"] = "video/mp4"
    types["ppt/media/poster.png"] = "image/png"
    return package(parts, types, comment=overlays)


def slide_size(*, explicit, shapes=""):
    size = '<p:sldSz cx="9144000" cy="6858000"/>' if explicit else ""
    blank = _canvas("")
    parts = {
        "_rels/.rels": relationships(("rId1", "officeDocument", "ppt/presentation.xml")),
        "ppt/presentation.xml": f"""<p:presentation {NS}>
          <p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst>
          <p:sldIdLst><p:sldId id="256" r:id="rId2"/></p:sldIdLst>
          {size}<p:notesSz cx="6858000" cy="9144000"/></p:presentation>""",
        "ppt/_rels/presentation.xml.rels": relationships(
            ("rId1", "slideMaster", "slideMasters/slideMaster1.xml"),
            ("rId2", "slide", "slides/slide1.xml"),
            ("rId3", "theme", "theme/theme1.xml"),
        ),
        "ppt/theme/theme1.xml": _theme(),
        "ppt/slideMasters/slideMaster1.xml": f"""<p:sldMaster {NS}>
          {blank}{COLOR_MAP}
          <p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst>
        </p:sldMaster>""",
        "ppt/slideMasters/_rels/slideMaster1.xml.rels": relationships(LAYOUT_LINK, THEME_LINK),
        "ppt/slideLayouts/slideLayout1.xml": f'<p:sldLayout {NS} type="blank">{blank}</p:sldLayout>',
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels": relationships(
            ("rId1", "slideMaster", "../slideMasters/slideMaster1.xml"),
        ),
        "ppt/slides/slide1.xml": f"<p:sld {NS}>{_canvas(shapes)}</p:sld>",
        "ppt/slides/_rels/slide1.xml.rels": relationships(LAYOUT_LINK),
    }
    mime = "application/vnd.openxmlformats-officedocument."
    return package(parts, {
        "ppt/presentation.xml": mime + "presentationml.presentation.main+xml",
        "ppt/slideMasters/slideMaster1.xml": mime + "presentationml.slideMaster+xml",
        "ppt/slideLayouts/slideLayout1.xml": mime + "presentationml.slideLayout+xml",
        "ppt/slides/slide1.xml": mime + "presentationml.slide+xml",
        "ppt/theme/theme1.xml": mime + "theme+xml",
    })


def order() -> bytes:
    box = _shape(2, "", (914400, 914400, 7315200, 914400), 3200, "R-17")
    price = _shape(3, "", (914400, 2743200, 3657600, 914400), 2400, "1250")
    return slide_size(explicit=True, shapes=box + price)
