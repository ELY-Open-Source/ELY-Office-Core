from gen import ods
from gen.odf import meta, root, save
from gen.pptx import LAYOUTS
from gen.wire import escape

FONTS = ('<office:font-face-decls><style:font-face style:name="Arial" svg:font-family="Arial"/>'
         '<style:font-face style:name="SimSun" svg:font-family="SimSun"/></office:font-face-decls>')
TYPEFACE = 'style:font-name="Arial" style:font-name-asian="SimSun"'
PAGE = ("338.6667mm", "190.5mm")
FILTERS = {"fade": 'smil:type="fade" smil:subtype="crossfade"', "push": 'smil:type="pushWipe" smil:subtype="fromBottom"',
           "wipe": 'smil:type="barWipe" smil:subtype="leftToRight" smil:direction="reverse"'}


def _seconds(millis):
    return f"{millis // 1000}.{millis % 1000:03d}s"


def _at(box):
    return " ".join(f'svg:{k}="{v}mm"' for k, v in zip(("x", "y", "width", "height"), box))


def _styles(version, extended):
    layouts = "".join(f'<style:presentation-page-layout style:name="L{i}" style:display-name="{name}"><presentation:placeholder '
                      f'presentation:object="title" {_at(box)}/></style:presentation-page-layout>'
                      for i, (name, box) in enumerate(LAYOUTS))
    return f"""{root("document-styles", version, extended)}{FONTS}<office:styles>
<style:default-style style:family="graphic"><style:graphic-properties draw:stroke="none"/><style:text-properties {TYPEFACE}
fo:font-size="18pt" style:font-size-asian="18pt" fo:color="#142f43"/></style:default-style>
<style:style style:name="standard" style:family="graphic"/>
<style:style style:name="Default-title" style:family="presentation"><style:graphic-properties draw:stroke="none" draw:fill="none"/>
<style:text-properties {TYPEFACE} fo:font-size="32pt" style:font-size-asian="32pt"/></style:style>
<style:style style:name="Default-notes" style:family="presentation"><style:graphic-properties draw:stroke="none" draw:fill="none"/>
</style:style>{layouts}</office:styles><office:automatic-styles><style:page-layout style:name="Screen"><style:page-layout-properties
fo:margin="0mm" fo:page-width="{PAGE[0]}" fo:page-height="{PAGE[1]}" style:print-orientation="landscape"/></style:page-layout>
<style:page-layout style:name="NotesPage"><style:page-layout-properties fo:margin="0mm" fo:page-width="190.5mm"
fo:page-height="254mm" style:print-orientation="portrait"/></style:page-layout>
<style:style style:name="MasterPage" style:family="drawing-page"><style:drawing-page-properties draw:background-size="border"
draw:fill="solid" draw:fill-color="#ffffff"/></style:style></office:automatic-styles><office:master-styles><draw:layer-set>
<draw:layer draw:name="layout"/><draw:layer draw:name="background"/><draw:layer draw:name="backgroundobjects"/>
</draw:layer-set><style:master-page style:name="Default" style:page-layout-name="Screen" draw:style-name="MasterPage"><draw:frame
presentation:style-name="Default-title" draw:layer="backgroundobjects" {_at((20, 12, 298, 24))} presentation:class="title"
presentation:placeholder="true"><draw:text-box/></draw:frame><presentation:notes style:page-layout-name="NotesPage">
<draw:page-thumbnail {_at((20, 10, 150, 84))} presentation:class="page"/></presentation:notes></style:master-page>
</office:master-styles></office:document-styles>"""


def _effect(effect, target):
    preset = {"fade": ("entrance", "ooo-entrance-fade-in"), "path": ("motion-path", "ooo-motionpath-line")}[effect.kind]
    node = {"click": "on-click", "with": "with-previous", "after": "after-previous"}[effect.start]
    common = f'smil:dur="{_seconds(effect.duration)}" smil:targetElement="{target}"'
    if effect.kind == "fade":
        inner = (f'<anim:set smil:begin="0s" smil:dur="0.001s" smil:fill="hold" smil:targetElement="{target}" '
                 f'smil:attributeName="visibility" smil:to="visible"/><anim:transitionFilter {common} {FILTERS["fade"]}/>')
    else:
        x, y = (f"{v / 1000:g}" for v in effect.vector)
        inner = f'<anim:animateMotion {common} smil:attributeName="position" smil:fill="hold" svg:path="M 0 0 L {x} {y}"/>'
    return (f'<anim:par smil:begin="{_seconds(effect.delay)}" smil:fill="hold" presentation:node-type="{node}" '
            f'presentation:preset-class="{preset[0]}" presentation:preset-id="{preset[1]}">{inner}</anim:par>')


def _timing(slide, name, ids):
    body = ""
    if slide.transition:
        body = (f'<anim:par smil:begin="{name}.begin"><anim:transitionFilter smil:dur="0.500s" '
                f'{FILTERS[slide.transition]}/></anim:par>')
    if slide.effects:
        blocks, begin, finish = [[0, ""]], 0, 0
        for effect in slide.effects:
            if effect.start == "after":
                begin = finish
                blocks.append([begin, ""])
            blocks[-1][1] += _effect(effect, ids[effect.name])
            finish = max(finish, begin + effect.delay + effect.duration)
        steps = "".join(f'<anim:par smil:begin="{_seconds(at)}">{inner}</anim:par>' for at, inner in blocks)
        body += (f'<anim:seq presentation:node-type="main-sequence"><anim:par smil:begin="next">{steps}</anim:par></anim:seq>')
    return f'<anim:par presentation:node-type="timing-root">{body}</anim:par>' if body else ""


def write(archive, slides, version, extended, kind="presentation"):
    stored, images, objects, parts = {}, {}, [], {}
    pages, page_styles = [], []
    for number, slide in enumerate(slides, 1):
        name = f"page{number}"
        ids = {s.name: f"p{number}s{i}" for i, s in enumerate(slide.shapes)}
        out = []
        for shape in slide.shapes:
            box = LAYOUTS[slide.layout][1] if shape.role == "title" else shape.box
            head = f'xml:id="{ids[shape.name]}" draw:id="{ids[shape.name]}" draw:name="{escape(shape.name)}" {_at(box)}'
            style = "" if shape.role == "title" else f' text:style-name="Text{shape.size}"'
            words = f"<text:p{style}>{escape(shape.text)}</text:p>"
            if shape.kind == "picture":
                key = id(shape.data)
                if key not in images:
                    images[key] = f"Pictures/image{len(images) + 1}.{'png' if shape.data[:1] == bytes([0x89]) else 'jpg'}"
                    stored[images[key]] = shape.data
                out.append(f'<draw:frame draw:style-name="Plain" draw:layer="layout" {head}><draw:image xlink:href="{images[key]}" '
                           'xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/></draw:frame>')
            elif shape.kind == "chart":
                folder = f"Object {len(objects) + 1}"
                objects.append((folder, "chart"))
                parts[f"{folder}/content.xml"] = ods.chart("bar", shape.data.title, shape.data.labels, shape.data.values, None,
                                                           version, extended)
                out.append(f'<draw:frame draw:style-name="Plain" draw:layer="layout" {head}><draw:object xlink:href="./{folder}" '
                           'xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/></draw:frame>')
            elif shape.role == "title":
                out.append(f'<draw:frame presentation:style-name="Default-title" draw:layer="layout" {head} '
                           f'presentation:class="title"><draw:text-box>{words}</draw:text-box></draw:frame>')
            else:
                out.append(f'<draw:frame draw:style-name="Plain" draw:layer="layout" {head}><draw:text-box>{words}</draw:text-box>'
                           "</draw:frame>")
        turn = f'presentation:transition-type="automatic" presentation:duration="PT{_seconds(slide.wait)[:-1]}S"' \
            if slide.wait >= 0 else 'presentation:transition-type="manual"'
        page_styles.append(f'<style:style style:name="P{number}" style:family="drawing-page"><style:drawing-page-properties {turn} '
                           'presentation:background-visible="true" presentation:background-objects-visible="true"/></style:style>')
        notes = (f'<presentation:notes draw:style-name="P{number}"><draw:page-thumbnail {_at((20, 10, 150, 84))} '
                 f'draw:page-number="{number}" presentation:class="page"/><draw:frame presentation:style-name="Default-notes" '
                 f'{_at((20, 130, 150, 100))} presentation:class="notes"><draw:text-box><text:p>{escape(slide.notes)}</text:p>'
                 "</draw:text-box></draw:frame></presentation:notes>")
        pages.append(f'<draw:page draw:name="{name}" xml:id="{name}" draw:id="{name}" draw:style-name="P{number}" '
                     f'draw:master-page-name="Default" presentation:presentation-page-layout-name="L{slide.layout}">'
                     f'{"".join(out)}{_timing(slide, name, ids)}{notes}</draw:page>')

    sizes = "".join(f'<style:style style:name="Text{n}" style:family="paragraph"><style:text-properties {TYPEFACE} fo:font-size="{n // 100}pt" '
                    f'style:font-size-asian="{n // 100}pt"/></style:style>' for n in sorted({s.size for p in slides for s in p.shapes}))

    def content():
        yield root("document-content", version, extended) + FONTS + "<office:automatic-styles>" + "".join(page_styles)
        yield ('<style:style style:name="Plain" style:family="graphic" style:parent-style-name="standard"><style:graphic-properties '
               f'draw:stroke="none" draw:fill="none"/></style:style>{sizes}</office:automatic-styles><office:body><office:presentation>')
        yield from pages
        yield "</office:presentation></office:body></office:document-content>"

    parts = {"content.xml": content(), "styles.xml": _styles(version, extended), "meta.xml": meta(version, extended), **parts}
    save(archive, kind, version, extended, parts, stored, objects)
