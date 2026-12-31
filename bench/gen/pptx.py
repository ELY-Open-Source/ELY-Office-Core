from io import BytesIO
from uuid import UUID

from gen.deck import EMU_MM, SLIDE
from gen.ooxml import DRAW, HEAD, REL, save, theme
from gen.wire import Zip, escape
from gen.xlsx import Cells, chart, row, worksheet, write as write_book

P = "http://schemas.openxmlformats.org/presentationml/2006/main"
P14 = "http://schemas.microsoft.com/office/powerpoint/2010/main"
P17 = "http://schemas.microsoft.com/office/powerpoint/2017/3/main"
MC = "http://schemas.openxmlformats.org/markup-compatibility/2006"
NS = f'xmlns:p="{P}" xmlns:a="{DRAW}/main" xmlns:r="{REL}"'
MEDIA = "http://schemas.microsoft.com/office/2007/relationships/media"
TRACK = "http://schemas.microsoft.com/office/2017/04/relationships/track"
SHOW = "presentationml."
TRANSITIONS = {"fade": "<p:fade/>", "push": '<p:push dir="u"/>', "wipe": '<p:wipe dir="l"/>'}
TURN_MS = 500
COLOR_MAP = ('<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" '
             'accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>')
LAYOUTS = (("概览", (20, 12, 298, 24)), ("左图", (170, 12, 150, 24)), ("右图", (20, 12, 150, 24)))


def _canvas(shapes):
    return ('<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>'
            f"{shapes}</p:spTree></p:cSld>")


def _xfrm(box, tag="a"):
    x, y, w, h = (v * EMU_MM for v in box)
    return f'<{tag}:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/></{tag}:xfrm>'


def _text(text, size=0):
    run = f' sz="{size}"' if size else ""
    return (f'<p:txBody><a:bodyPr wrap="square"/><a:lstStyle/><a:p><a:r><a:rPr lang="zh-CN"{run}/>'
            f"<a:t>{escape(text)}</a:t></a:r></a:p></p:txBody>")


def _placeholder(number, name, kind, box, text):
    place = f"<p:spPr>{_xfrm(box)}</p:spPr>" if box else "<p:spPr/>"
    return (f'<p:sp><p:nvSpPr><p:cNvPr id="{number}" name="{escape(name)}"/><p:cNvSpPr><a:spLocks noGrp="1"/></p:cNvSpPr>'
            f'<p:nvPr><p:ph type="{kind}"{" idx=" + chr(34) + "1" + chr(34) if kind == "body" else ""}/></p:nvPr></p:nvSpPr>'
            f"{place}{_text(text)}</p:sp>")


class _Slide:
    """Writes one slide and collects its relationships and package parts."""

    def __init__(self, deck, number, slide):
        self.deck, self.number, self.slide = deck, number, slide
        self.links = [("layout", "slideLayout", f"../slideLayouts/slideLayout{slide.layout + 1}.xml"),
                      ("notes", "notesSlide", f"../notesSlides/notesSlide{number}.xml")]
        self.ids = {s.name: i for i, s in enumerate(slide.shapes, 2)}
        self.next = 0

    def link(self, kind, target, external=False):
        key = f"rId{len(self.links)}"
        self.links.append((key, kind, target, *(("External",) if external else ())))
        return key

    def picture(self, shape):
        name = self.deck.image(shape.data)
        blip = self.link("image", f"../media/{name}")
        click = extra = ""
        media = shape.media
        if media:
            target = media.source if media.linked else f"../media/{media.source}"
            old = self.link(media.kind, target, media.linked)
            new = self.link(MEDIA, target, media.linked)
            inner = ""
            if media.trim:
                inner += f'<p14:trim st="{media.trim[0]}" end="{media.trim[1]}"/>'
            if media.bookmark:
                inner += f'<p14:bmkLst><p14:bmk name="{media.bookmark[0]}" time="{media.bookmark[1]}"/></p14:bmkLst>'
            if media.captions:
                track = self.link(TRACK, f"../media/{self.deck.caption(media.captions)}")
                key = str(UUID(int=self.number)).upper()
                inner += (f'<p14:extLst><p:ext uri="{{3AFAAA56-56D3-431D-BCD4-E75A35582382}}"><p17:tracksInfo xmlns:p17="{P17}" '
                          f'displayLoc="media"><p17:trackLst><p17:track id="{{{key}}}" label="中文" lang="zh-CN" r:embed="{track}"/>'
                          "</p17:trackLst></p17:tracksInfo></p:ext></p14:extLst>")
            click = '<a:hlinkClick r:id="" action="ppaction://media"/>'
            extra = (f'<a:{media.kind}File r:link="{old}"/><p:extLst><p:ext uri="{{DAA4B4D4-6D71-4841-9C94-3DE7FCFB9230}}">'
                     f'<p14:media xmlns:p14="{P14}" r:{"link" if media.linked else "embed"}="{new}">{inner}</p14:media>'
                     "</p:ext></p:extLst>")
        return (f'<p:pic><p:nvPicPr><p:cNvPr id="{self.ids[shape.name]}" name="{escape(shape.name)}">{click}</p:cNvPr>'
                f'<p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr>{extra}</p:nvPr></p:nvPicPr><p:blipFill>'
                f'<a:blip r:embed="{blip}"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{_xfrm(shape.box)}'
                '<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>')

    def shape(self, shape):
        number = self.ids[shape.name]
        if shape.kind == "picture":
            return self.picture(shape)
        if shape.kind == "chart":
            key = self.link("chart", f"../charts/{self.deck.chart(shape.data)}")
            return (f'<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{number}" name="{escape(shape.name)}"/>'
                    f'<p:cNvGraphicFramePr/><p:nvPr/></p:nvGraphicFramePr>{_xfrm(shape.box, "p")}<a:graphic><a:graphicData '
                    f'uri="{DRAW}/chart"><c:chart xmlns:c="{DRAW}/chart" r:id="{key}"/></a:graphicData></a:graphic></p:graphicFrame>')
        if shape.role == "title":
            return _placeholder(number, shape.name, "title", None, shape.text)
        box = shape.kind == "text"
        fill = "<a:noFill/>" if box else (f'<a:solidFill><a:srgbClr val="{shape.color}"><a:alpha val="{shape.alpha * 1000}"/>'
                                          "</a:srgbClr></a:solidFill>")
        return (f'<p:sp><p:nvSpPr><p:cNvPr id="{number}" name="{escape(shape.name)}"/><p:cNvSpPr{" txBox=" + chr(34) + "1" + chr(34) if box else ""}/>'
                f'<p:nvPr/></p:nvSpPr><p:spPr>{_xfrm(shape.box)}<a:prstGeom prst="{"rect" if box else "roundRect"}"><a:avLst/>'
                f"</a:prstGeom>{fill}</p:spPr>{_text(shape.text, shape.size)}</p:sp>")

    def transition(self):
        slide = self.slide
        if not slide.transition and slide.wait < 0:
            return ""
        wait = f' advTm="{slide.wait}"' if slide.wait >= 0 else ""
        kind = TRANSITIONS.get(slide.transition, "")
        if not kind:
            return f"<p:transition{wait}/>"
        return (f'<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:p14="{P14}" Requires="p14"><p:transition spd="med" '
                f'p14:dur="{TURN_MS}"{wait}>{kind}</p:transition></mc:Choice><mc:Fallback><p:transition spd="med"{wait}>{kind}'
                "</p:transition></mc:Fallback></mc:AlternateContent>")

    def key(self):
        self.next += 1
        return self.next

    def effect(self, effect):
        spid = self.ids[effect.name]
        target = f'<p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl>'
        node = {"click": "clickEffect", "with": "withEffect", "after": "afterEffect"}[effect.start]
        kinds = {"fade": 'presetID="10" presetClass="entr" presetSubtype="0"', "path": 'presetID="0" presetClass="path" presetSubtype="0"',
                 "play": 'presetID="1" presetClass="mediacall" presetSubtype="0"'}
        group = "" if effect.kind == "play" else ' grpId="0"' if self.built(effect.name) else ""
        outer = f'<p:cTn id="{self.key()}" {kinds[effect.kind]} fill="hold"{group} nodeType="{node}">'
        if effect.kind == "fade":
            inner = (f'<p:set><p:cBhvr><p:cTn id="{self.key()}" dur="1" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst>'
                     f"</p:cTn>{target}<p:attrNameLst><p:attrName>style.visibility</p:attrName></p:attrNameLst></p:cBhvr><p:to>"
                     f'<p:strVal val="visible"/></p:to></p:set><p:animEffect transition="in" filter="fade"><p:cBhvr>'
                     f'<p:cTn id="{self.key()}" dur="{effect.duration}"/>{target}</p:cBhvr></p:animEffect>')
        elif effect.kind == "path":
            x, y = (f"{v / 1000:g}" for v in effect.vector)
            repeat = f' repeatDur="{effect.until}" autoRev="1"' if effect.until else ""
            inner = (f'<p:animMotion origin="layout" path="M 0 0 L {x} {y} E" pathEditMode="relative" ptsTypes="AA"><p:cBhvr>'
                     f'<p:cTn id="{self.key()}" dur="{effect.duration}" fill="hold"{repeat}/>{target}<p:attrNameLst>'
                     "<p:attrName>ppt_x</p:attrName><p:attrName>ppt_y</p:attrName></p:attrNameLst></p:cBhvr></p:animMotion>")
        else:
            inner = (f'<p:cmd type="call" cmd="playFrom(0.0)"><p:cBhvr><p:cTn id="{self.key()}" dur="{effect.duration}" fill="hold"/>'
                     f"{target}</p:cBhvr></p:cmd>")
        return (f'<p:par>{outer}<p:stCondLst><p:cond delay="{effect.delay}"/></p:stCondLst><p:childTnLst>{inner}</p:childTnLst>'
                "</p:cTn></p:par>")

    def built(self, name):
        return next(s for s in self.slide.shapes if s.name == name).kind not in ("picture", "chart")

    def click(self, effects, lead):
        """One click step. Effects that wait for the previous one open a new inner block."""
        blocks, begin, finish = [[0, []]], 0, 0
        for effect in effects:
            if effect.start == "after":
                begin = finish
                blocks.append([begin, []])
            blocks[-1][1].append(effect)
            finish = max(finish, begin + effect.delay + effect.duration)
        out = f'<p:par><p:cTn id="{self.key()}" fill="hold"><p:stCondLst><p:cond delay="{lead}"/></p:stCondLst><p:childTnLst>'
        for at, items in blocks:
            out += (f'<p:par><p:cTn id="{self.key()}" fill="hold"><p:stCondLst><p:cond delay="{at}"/></p:stCondLst><p:childTnLst>'
                    + "".join(self.effect(e) for e in items) + "</p:childTnLst></p:cTn></p:par>")
        return out + "</p:childTnLst></p:cTn></p:par>"

    def timing(self):
        slide = self.slide
        media = [s for s in slide.shapes if s.media]
        if not slide.effects and not media:
            return ""
        root = self.key()
        main = [e for e in slide.effects if not e.trigger]
        body = ""
        if main:
            sequence, steps = self.key(), []
            for effect in main:
                if effect.start == "click" or not steps:
                    steps.append([])
                steps[-1].append(effect)
            inner = "".join(self.click(s, "indefinite") for s in steps)
            edge = "".join(f'<p:{side}CondLst><p:cond evt="on{side.title()}" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond>'
                           f"</p:{side}CondLst>" for side in ("prev", "next"))
            body += (f'<p:seq concurrent="1" nextAc="seek"><p:cTn id="{sequence}" dur="indefinite" nodeType="mainSeq">'
                     f"<p:childTnLst>{inner}</p:childTnLst></p:cTn>{edge}</p:seq>")
        for effect in slide.effects:
            if not effect.trigger:
                continue
            spid = self.ids[effect.trigger]
            if effect.bookmark:
                begin = (f'<p:cond evt="onMediaBookmark" delay="0"><p:tgtEl><p14:bmkTgt xmlns:p14="{P14}" spid="{spid}" '
                         f'bmkName="{effect.bookmark}"/></p:tgtEl></p:cond>')
            else:
                begin = f'<p:cond evt="onClick" delay="0"><p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl></p:cond>'
            sequence = self.key()
            body += (f'<p:seq concurrent="1" nextAc="seek"><p:cTn id="{sequence}" restart="whenNotActive" fill="hold" '
                     f'evtFilter="cancelBubble" nodeType="interactiveSeq"><p:stCondLst>{begin}</p:stCondLst><p:endSync evt="end" '
                     f'delay="0"><p:rtn val="all"/></p:endSync><p:childTnLst>{self.click([effect], 0)}</p:childTnLst></p:cTn>'
                     f"{begin.join(('<p:nextCondLst>', '</p:nextCondLst>'))}</p:seq>")
        for shape in media:
            pages = f' numSld="{shape.media.pages}"' if shape.media.pages > 1 else ""
            body += (f'<p:{shape.media.kind}><p:cMediaNode vol="80000"{pages}><p:cTn id="{self.key()}" fill="hold" display="0">'
                     f'<p:stCondLst><p:cond delay="indefinite"/></p:stCondLst></p:cTn><p:tgtEl><p:spTgt spid="{self.ids[shape.name]}"/>'
                     f"</p:tgtEl></p:cMediaNode></p:{shape.media.kind}>")
        built = [self.ids[n] for n in dict.fromkeys(e.name for e in slide.effects) if self.built(n)]
        builds = "".join(f'<p:bldP spid="{i}" grpId="0" animBg="1"/>' for i in built)
        return (f'<p:timing><p:tnLst><p:par><p:cTn id="{root}" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst>'
                f'{body}</p:childTnLst></p:cTn></p:par></p:tnLst>{f"<p:bldLst>{builds}</p:bldLst>" if builds else ""}</p:timing>')

    def xml(self):
        shapes = "".join(self.shape(s) for s in self.slide.shapes)
        return (f"{HEAD}<p:sld {NS}>{_canvas(shapes)}<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>"
                f"{self.transition()}{self.timing()}</p:sld>")


def _workbook(data):
    cells = Cells()
    rows = [row(1, cells.text("A1", "季度"), cells.text("B1", data.title))]
    rows += [row(i, cells.text(f"A{i}", label), cells.number(f"B{i}", value))
             for i, (label, value) in enumerate(zip(data.labels, data.values), 2)]
    output = BytesIO()
    with Zip(output) as archive:
        write_book(archive, {"Data": worksheet(rows)}, cells)
    return output.getvalue()


class _Deck:
    def __init__(self):
        self.parts, self.kinds, self.links, self.stored = {}, {}, {}, {}
        self.images = {}

    def add(self, name, kind, content, links=()):
        self.parts[name], self.kinds[name] = content, kind
        if links:
            self.links[name] = links

    def image(self, data):
        if id(data) not in self.images:
            name = f"image{len(self.images) + 1}.{'png' if data[:1] == bytes([0x89]) else 'jpg'}"
            self.images[id(data)] = name
            self.stored[f"ppt/media/{name}"] = data
        return self.images[id(data)]

    def caption(self, data):
        name = f"caption{sum(n.endswith('.vtt') for n in self.stored) + 1}.vtt"
        self.stored[f"ppt/media/{name}"] = data
        return name

    def chart(self, data):
        number = sum(n.startswith("ppt/charts/") for n in self.parts) + 1
        size = len(data.values) + 1
        xml = chart(data.title, "bar", (f"Data!$A$2:$A${size}", data.labels), (f"Data!$B$2:$B${size}", data.values),
                    '<c:externalData r:id="rId1"><c:autoUpdate val="0"/></c:externalData>')
        self.add(f"ppt/charts/chart{number}.xml", "drawingml.chart", xml,
                 [("rId1", "package", f"../embeddings/book{number}.xlsx")])
        self.stored[f"ppt/embeddings/book{number}.xlsx"] = _workbook(data)
        return f"chart{number}.xml"


def write(archive, slides, media=(), kind="presentation.main"):
    """`media` maps embedded file names to bytes."""
    deck = _Deck()
    levels = "".join(f'<a:lvl{n}pPr><a:defRPr sz="1800"/></a:lvl{n}pPr>' for n in range(1, 6))
    texts = (f'<p:txStyles><p:titleStyle><a:lvl1pPr><a:defRPr sz="3200"><a:solidFill><a:schemeClr val="tx1"/></a:solidFill>'
             f'<a:latin typeface="+mj-lt"/><a:ea typeface="+mj-ea"/></a:defRPr></a:lvl1pPr></p:titleStyle><p:bodyStyle>{levels}'
             f"</p:bodyStyle><p:otherStyle>{levels}</p:otherStyle></p:txStyles>")
    layouts = "".join(f'<p:sldLayoutId id="{2147483649 + i}" r:id="rId{i + 1}"/>' for i in range(len(LAYOUTS)))
    title = _placeholder(2, "标题", "title", (20, 12, 298, 24), "标题")
    background = '<p:bg><p:bgPr><a:solidFill><a:schemeClr val="bg1"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>'
    master = _canvas(title).replace("<p:cSld>", f"<p:cSld>{background}", 1)
    deck.add("ppt/slideMasters/slideMaster1.xml", SHOW + "slideMaster",
             f"{HEAD}<p:sldMaster {NS}>{master}{COLOR_MAP}<p:sldLayoutIdLst>{layouts}</p:sldLayoutIdLst>{texts}</p:sldMaster>",
             [(f"rId{i + 1}", "slideLayout", f"../slideLayouts/slideLayout{i + 1}.xml") for i in range(len(LAYOUTS))]
             + [("theme", "theme", "../theme/theme1.xml")])
    for i, (name, box) in enumerate(LAYOUTS, 1):
        inner = _canvas(_placeholder(2, "标题", "title", box, "标题")).replace("<p:cSld>", f'<p:cSld name="{name}">', 1)
        deck.add(f"ppt/slideLayouts/slideLayout{i}.xml", SHOW + "slideLayout",
                 f'{HEAD}<p:sldLayout {NS} type="titleOnly" preserve="1">{inner}<p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>'
                 "</p:sldLayout>", [("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")])
    body = _placeholder(2, "备注", "body", (20, 130, 150, 100), "备注")
    deck.add("ppt/notesMasters/notesMaster1.xml", SHOW + "notesMaster",
             f"{HEAD}<p:notesMaster {NS}>{_canvas(body)}{COLOR_MAP}</p:notesMaster>", [("rId1", "theme", "../theme/theme2.xml")])
    for n in (1, 2):
        deck.add(f"ppt/theme/theme{n}.xml", "theme", theme())
    rows = [("master", "slideMaster", "slideMasters/slideMaster1.xml"), ("notes", "notesMaster", "notesMasters/notesMaster1.xml"),
            ("props", "presProps", "presProps.xml"), ("theme", "theme", "theme/theme1.xml")]
    listed = ""
    for number, slide in enumerate(slides, 1):
        writer = _Slide(deck, number, slide)
        deck.add(f"ppt/slides/slide{number}.xml", SHOW + "slide", writer.xml(), writer.links)
        deck.add(f"ppt/notesSlides/notesSlide{number}.xml", SHOW + "notesSlide",
                 f'{HEAD}<p:notes {NS}>{_canvas(_placeholder(2, "备注", "body", None, slide.notes))}<p:clrMapOvr><a:masterClrMapping/>'
                 "</p:clrMapOvr></p:notes>", [("rId1", "notesMaster", "../notesMasters/notesMaster1.xml"),
                                              ("rId2", "slide", f"../slides/slide{number}.xml")])
        rows.append((f"slide{number}", "slide", f"slides/slide{number}.xml"))
        listed += f'<p:sldId id="{255 + number}" r:id="slide{number}"/>'
    deck.add("ppt/presProps.xml", SHOW + "presProps", f"{HEAD}<p:presentationPr {NS}><p:showPr><p:present/></p:showPr></p:presentationPr>")
    deck.add("ppt/presentation.xml", SHOW + kind,
             f'{HEAD}<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="master"/></p:sldMasterIdLst>'
             f'<p:notesMasterIdLst><p:notesMasterId r:id="notes"/></p:notesMasterIdLst><p:sldIdLst>{listed}</p:sldIdLst>'
             f'<p:sldSz cx="{SLIDE[0]}" cy="{SLIDE[1]}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>', rows)
    deck.stored |= {f"ppt/media/{name}": data for name, data in dict(media).items()}
    save(archive, "ppt/presentation.xml", deck.kinds, deck.parts, deck.links, deck.stored)
