"""Measures how the presets of PowerPoint follow their adjustments and adds that to presets.txt.

Folders next to each other: presets (see powerpoint_presets.py), near, wide.
make <root>/near and make <root>/wide build the decks, powerpoint_presets.ps1 -Folder runs each
through the Office lock. Then powerpoint_presets.py fit <root>/presets writes the defaults to
crates/eoc-io/src/slides/art/presets.txt, and fit <root> adds the adjustments.

Near the defaults every point must be linear in {width, height, shorter side} x {1, adjustments}.
Over the whole range PowerPoint limits the values. The limit of each is taken from the values that
solve the measured outlines and is checked on every shape. A preset with a miss that is not explained
is left with its default outline and printed.
"""
import collections, json, math, random, re, sys, zipfile
from pathlib import Path
import numpy as np

OUT = Path('crates/eoc-io/src/slides/art/presets.txt')
SHADES = {128: 'norm', 179: 'lighten', 153: 'lightenLess', 77: 'darken', 103: 'darkenLess'}
U = 9525
# PowerPoint calls them adj or adj1, adj2 and so on, except in these.
NAMED = {'hexagon': ['adj', 'vf'], 'pentagon': ['hf', 'vf'], 'star5': ['adj', 'hf', 'vf']}
ANGLES = {'arc': [0, 1], 'blockArc': [0, 1], 'circularArrow': [1, 2, 3]}
# Text areas that are not linear, as formulas of the limited adjustments x1 and x2.
AREAS = {
    'parallelogram': ('l1 t1 r1 b1', ['w12 */ w 1 12', 'q */ ss x1 100000', 's5 */ q 5 12', 'l1 +- w12 s5 0', 't1 */ l1 h w', 'r1 +- w 0 l1', 'b1 +- h 0 t1']),
    'trapezoid': ('l1 t1 r1 b', ['q */ ss x1 100000', 'l1 */ q 2 3', 't1 */ l1 h w', 'r1 +- w 0 l1']),
    'hexagon': ('l1 t1 r1 b1', ['w12 */ w 1 12', 'q */ ss x1 100000', 's3 */ q 1 3', 'l1 +- w12 s3 0', 't1 */ l1 h w', 'r1 +- w 0 l1', 'b1 +- h 0 t1']),
    'plus': ('l1 t1 r1 b1', ['d +- w 0 h', 'q */ ss x1 100000', 'l1 ?: d 0 q', 't1 ?: d q 0', 'r1 +- w 0 l1', 'b1 +- h 0 t1']),
    'chevron': ('l1 t r1 b', ['q */ ss x1 100000', 'e +- w 0 q', 'd +- e 0 q', 'l1 ?: d q 0', 'r1 +- w 0 l1']),
}


def UNITS(n, count):
    names = NAMED.get(n) or (['adj'] if count == 1 else [f'adj{i + 1}' for i in range(count)])
    return [(a, 60000 if i in ANGLES.get(n, []) else 100000) for i, a in enumerate(names)]


def defaults(root):
    found = {}
    for r in json.load(open(root / 'presets' / 'shapes.json', encoding='utf8'))['rows']: found.setdefault(r['name'].split('|')[0], r['adjust'])
    return {n: d for n, d in found.items() if d}


def make(folder):
    folder.mkdir(exist_ok=True); wide = folder.name == 'wide'
    default, rnd, cases = defaults(folder.parent), random.Random(11 if wide else 7), []
    rgb = lambda c: f'<a:solidFill><a:srgbClr val="{c}"/></a:solidFill>'
    for n, d in sorted(default.items()):
        units = UNITS(n, len(d))
        for k in range(14 + 10 * len(d) if wide else 6 * (len(d) + 1) + 8):
            w, h, vals = rnd.randint(70, 210), rnd.randint(64, 200), []
            for v, (a, u) in zip(d, units):
                if k == 0 or wide and a in ('hf', 'vf'): new = round(v * u)
                elif wide: new = rnd.randrange(21600000) if u == 60000 else rnd.randint(-30000, 130000) + (k % 2) * (n == 'parallelogram') * 170000
                else: new = round(v * u * rnd.uniform(.72, 1.18))
                vals.append(new % 21600000 if u == 60000 else new)
            for e in (0, 1): cases.append([n, w, h, vals, e])
    json.dump(cases, open(folder / 'cases.json', 'w'))
    def shape(i, x, y, c):
        n, w, h, vals, e = c
        names = [a for a, _ in UNITS(n, len(vals))]
        av = ''.join(f'<a:gd name="{a}" fmla="val {v}"/>' for a, v in zip(names, vals)); al = 'r' if e else 'l'
        return (f'<p:sp><p:nvSpPr><p:cNvPr id="{i}" name="{n}|{w}x{h}|{al}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x*U}" y="{y*U}"/><a:ext cx="{w*U}" cy="{h*U}"/></a:xfrm>'
            f'<a:prstGeom prst="{n}"><a:avLst>{av}</a:avLst></a:prstGeom>{rgb("808080")}<a:ln w="9525">{rgb("FF0000")}</a:ln></p:spPr>'
            f'<p:txBody><a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0" wrap="square" anchor="{"b" if e else "t"}"/><a:p><a:pPr algn="{al}"/><a:r><a:rPr lang="en-US" sz="100">{rgb("0000FF")}</a:rPr><a:t>x</a:t></a:r></a:p></p:txBody></p:sp>')
    src = zipfile.ZipFile(folder.parent / 'presets' / 'presets.pptx')
    pages = [cases[i:i + 8] for i in range(0, len(cases), 8)]
    base = src.read('ppt/slides/slide1.xml').decode(); a, b = base.index('<p:sp>'), base.rindex('</p:spTree>'); rel = src.read('ppt/slides/_rels/slide1.xml.rels')
    out = zipfile.ZipFile(folder / 'presets.pptx', 'w', zipfile.ZIP_DEFLATED)
    for n in src.namelist():
        if n.startswith('ppt/slides/'): continue
        d = src.read(n).decode('utf8') if n.endswith(('.xml', '.rels')) else src.read(n)
        if n == '[Content_Types].xml':
            d = re.sub(r'<Override[^>]*?/ppt/slides/slide\d+\.xml[^>]*?/>', '', d).replace('</Types>', ''.join(f'<Override PartName="/ppt/slides/slide{i+1}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>' for i in range(len(pages))) + '</Types>')
        if n == 'ppt/_rels/presentation.xml.rels':
            d = re.sub(r'<Relationship [^>]*?slides/slide\d+\.xml[^>]*?/>', '', d).replace('</Relationships>', ''.join(f'<Relationship Id="rP{i+1}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{i+1}.xml"/>' for i in range(len(pages))) + '</Relationships>')
        if n == 'ppt/presentation.xml':
            d = re.sub(r'<p:sldIdLst>.*?</p:sldIdLst>', '<p:sldIdLst>' + ''.join(f'<p:sldId id="{300+i}" r:id="rP{i+1}"/>' for i in range(len(pages))) + '</p:sldIdLst>', d, flags=re.S)
        out.writestr(n, d)
    index = []
    for i, page in enumerate(pages):
        body = ''
        for k, c in enumerate(page):
            x, y = 105 + (k % 4) * 320, 20 + (k // 4) * 360
            body += shape(k + 2, x, y, c); index.append([i + 1, k, x, y, i * 8 + k])
        out.writestr(f'ppt/slides/slide{i+1}.xml', base[:a] + body + base[b:]); out.writestr(f'ppt/slides/_rels/slide{i+1}.xml.rels', rel)
    out.close(); json.dump(index, open(folder / 'index.json', 'w'))
    print(len(default), 'presets', len(cases), 'shapes', len(pages), 'slides')


def read(folder):
    import pymupdf
    cases = json.load(open(folder / 'cases.json')); cases = cases if isinstance(cases, list) else cases['cases']
    index = json.load(open(folder / 'index.json')); rows = json.load(open(folder / 'shapes.json', encoding='utf8'))['rows']
    d = pymupdf.open(folder / 'presets.pdf'); byslide = collections.defaultdict(list)
    for r in rows: byslide[r['slide']].append(r)
    cell = collections.defaultdict(list)
    for s, k, x, y, i in index: cell[s].append((k, x, y, i))
    got = collections.defaultdict(dict)
    for s, items in cell.items():
        draws = d[s - 1].get_drawings()
        for (k, x, y, i), r in zip(items, byslide[s]):
            n, w, h, vals, e = cases[i]; assert r['name'].startswith(n + '|')
            l, t, tw, th = r['text']; l -= r['left']; t -= r['top']; it = got[n].setdefault(i // 1 - e, {'w': w, 'h': h, 'vals': vals, 'text': [0] * 4, 'parts': []})
            if e: it['text'][2:] = [l + tw - .25, t + th]; continue
            it['text'][:2] = [l, t]; x0, y0, x1, y1 = [v * .75 for v in (x - 104, y - 20, x + 215, y + 339)]
            for g in draws:
                q = g['rect']
                if g['fill'] == (1, 1, 1) or not (x0 <= (q.x0 + q.x1) / 2 < x1 and y0 <= (q.y0 + q.y1) / 2 < y1): continue
                steps = []
                for m in g['items']:
                    pts = [m[1].tl, m[1].br] if m[0] == 're' else [m[1].ul, m[1].ur, m[1].lr, m[1].ll] if m[0] == 'qu' else m[1:]
                    steps.append([m[0][0]] + [(p.x - x * .75, p.y - y * .75) for p in pts])
                it['parts'].append([g['type'], g['fill'] and tuple(round(v * 255) for v in g['fill']), steps])
    return {n: list(v.values()) for n, v in got.items()}


LOW = {'none': lambda *_: -1e9, '0': lambda *_: 0., '1/4': lambda *_: .25, '1/8': lambda *_: .125, '-1/10': lambda *_: -.1}
# later adjustments may be limited by what earlier ones leave
HIGH = {'none': lambda *_: 1e9, '1/2': lambda w, h, s, v: .5, '1': lambda *_: 1., '1/4': lambda *_: .25, '1/5': lambda *_: .2, '1/3': lambda *_: 1 / 3, '3/4': lambda *_: .75, '15/32': lambda *_: 15 / 32, '1/10': lambda *_: .1, '(h-s)/2': lambda w, h, s, v: (h / s - 1) / 2,
    '1/8': lambda *_: .125,
    'w': lambda w, h, s, v: w / s, 'h': lambda w, h, s, v: h / s, 'w/2': lambda w, h, s, v: w / s / 2, 'h/2': lambda w, h, s, v: h / s / 2}


pts = lambda i: [v for p in i['parts'] for s in p[2] for q in s[1:] for v in q]
form = lambda i: str([(p[0], p[1], ''.join(s[0] for s in p[2])) for p in i['parts']])
def row(i, v):
    w, h = i['w'] * .75, i['h'] * .75; s = min(w, h)
    return [b * m for m in [1, *v] for b in (w, h, s)]
def drawn(parts, kinds):
    """Points of every part without steps of no length."""
    out = []
    for steps, kind in zip(parts, kinds):
        o = []
        for s in steps:
            p = np.array(s[1:], float)
            if s[0] == 'r': a, b = p; p = np.array([a, [b[0], a[1]], b, [a[0], b[1]], a])
            for q in p:
                if not o or np.abs(q - o[-1]).max() > .15: o.append(q)
        if len(o) < 2: continue
        q = np.array(o); area = abs(np.sum(q[:, 0] * np.roll(q[:, 1], 1) - q[:, 1] * np.roll(q[:, 0], 1))) / 2
        if kind == 'f' and area < 1: continue
        out.append(q)
    return out
def same(a, b):
    a, b = drawn(a[0], a[1]), drawn([p[2] for p in b], [p[0] for p in b])
    if len(a) != len(b): return False
    return all(alike(x, y) for x, y in zip(a, b))
def alike(x, y):
    if len(x) == len(y) and np.abs(x - y).max() < .3: return True
    # Steps of a tenth of a point can be merged in one list and not in the other.
    near = lambda a, b: all(np.abs(b - q).max(1).min() < .3 for q in a)
    if 0 < abs(len(x) - len(y)) <= 3 and min(len(x), len(y)) > 12 and near(x, y) and near(y, x): return True
    closed = lambda q: np.abs(q[0] - q[-1]).max() < .3
    if not closed(x) or not closed(y): return False
    x, y = corners(x[:-1]), corners(y[:-1])
    if len(x) != len(y): return False
    return any(np.abs(np.roll(z, k, 0) - y).max() < .3 for z in (x, x[::-1]) for k in range(len(x)))
def corners(q):
    """Without points in the middle of a straight line."""
    keep = list(q); moved = True
    while moved and len(keep) > 3:
        moved = False
        for k in range(len(keep)):
            a, b, c = keep[k - 1], keep[k], keep[(k + 1) % len(keep)]; d = c - a; l = np.hypot(*d)
            off = np.hypot(*(b - a)) if l < .15 else abs(d[0] * (b - a)[1] - d[1] * (b - a)[0]) / l
            if off < .1: del keep[k]; moved = True; break
    return np.array(keep)
# Presets whose outline is not linear, written from the measured outlines and checked on all of them.
TIP = '''= px */ w x1 100000
= py */ h x2 100000
= tx +- hc px 0
= ty +- vc py 0
= nx ?: x1 7 2
= ny ?: x2 7 2
= mx +- nx 3 0
= my +- ny 3 0
= cx */ w nx 12
= dx */ w mx 12
= cy */ h ny 12
= dy */ h my 12
= ax abs x1
= ay abs x2
= side +- ax 0 ay
= pos ?: x1 1 0
= neg ?: x1 0 1
= low ?: x2 1 0
= up ?: x2 0 1
= isr ?: side pos 0
= isl ?: side neg 0
= isb ?: side 0 low
= ist ?: side 0 up
= ox max w tx
= oy max h ty
= ix min 0 tx
= iy min 0 ty
= rx ?: isr ox w
= ry ?: isr ty cy
= lx ?: isl ix 0
= ly ?: isl ty dy
= bx ?: isb tx dx
= by ?: isb oy h
= ux ?: ist tx cx
= uy ?: ist iy 0
'''
WRITTEN = {
'wedgeRectCallout': 'a adj1 -20833 - -\na adj2 62500 - -\n' + TIP + '''t 0 0 w h
p norm 1 M 0 0 L cx 0 L ux uy L dx 0 L w 0 L w cy L rx ry L w dy L w h L dx h L bx by L cx h L 0 h L 0 dy L lx ly L 0 cy Z''',
'wedgeRoundRectCallout': 'a adj1 -20833 - -\na adj2 62500 - -\na adj3 16667 - -\n' + TIP + '''t s29289*3 s29289*3 w100000+s-29289*3 h100000+s-29289*3
p norm 1 M 0 s100000*3 A s100000*3 s100000*3 10800000 5400000 L cx 0 L ux uy L dx 0 L w100000+s-100000*3 0 A s100000*3 s100000*3 16200000 5400000 L w cy L rx ry L w dy L w100000 h100000+s-100000*3 A s100000*3 s100000*3 0 5400000 L dx h L bx by L cx h L s100000*3 h100000 A s100000*3 s100000*3 5400000 5400000 L 0 dy L lx ly L 0 cy Z''',
'wedgeEllipseCallout': '''a adj1 -20833 - -
a adj2 62500 - -
= dir at2 x1 x2
= len mod x1 x2 0
= far +- len 0 50000
= ex cos 50000 dir
= ey sin 50000 dir
= vx ?: far x1 ex
= vy ?: far x2 ey
= qx +- vx 50000 0
= qy +- vy 50000 0
= from +- dir 660000 0
= sx cos 50000 from
= sy sin 50000 from
= fx +- sx 50000 0
= fy +- sy 50000 0
t w14645 h14645 w85355 h85355
c norm 1 M qx qy L fx fy A 50000 50000 from 20280000 Z''',
'cube': '''a adj 25000 0 100000
t 0 s100000*1 w100000+s-100000*1 h
p norm 0 M 0 s100000*1 L w100000+s-100000*1 s100000*1 L w100000+s-100000*1 h L 0 h Z
p darkenLess 0 M w100000+s-100000*1 s100000*1 L w 0 L w h100000+s-100000*1 L w100000+s-100000*1 h Z
p lightenLess 0 M 0 s100000*1 L s100000*1 0 L w 0 L w100000+s-100000*1 s100000*1 Z
p none 1 M 0 s100000*1 L s100000*1 0 L w 0 L w h100000+s-100000*1 L w100000+s-100000*1 h L 0 h Z M 0 s100000*1 L w100000+s-100000*1 s100000*1 L w 0 M w100000+s-100000*1 s100000*1 L w100000+s-100000*1 h''',
}

WRITTEN['noSmoking'] = '''a adj 18750 0 50000
= dr */ ss x1 100000
= half */ dr 1 2
= iw +- wd2 0 dr
= ih +- hd2 0 dr
= ang at2 w h
= ca cos ih ang
= sa sin iw ang
= m mod ca sa 0
= n */ iw ih m
= da at2 n half
= t1 +- ang 0 da
= d2 */ da 2 1
= sw +- d2 0 10800000
= c1 cos ih t1
= s1 sin iw t1
= ex cat2 iw c1 s1
= ey sat2 ih c1 s1
= ax +- hc ex 0
= ay +- vc ey 0
= bx +- hc 0 ex
= by +- vc 0 ey
= t2 +- t1 10800000 0
t w14645 h14645 w85355 h85355
p norm 1 M 0 vc A wd2 hd2 10800000 5400000 A wd2 hd2 16200000 5400000 A wd2 hd2 0 5400000 A wd2 hd2 5400000 5400000 Z M ax ay A iw ih t1 sw Z M bx by A iw ih t2 sw Z'''


def curved(way, a1max='z2', a2max='50000'):
    """One figure for the four curved arrows: a counts towards the head, b across. Ellipse arcs have radii W and e."""
    flat = way in ('Right', 'Left'); W_, H_ = ('w', 'h') if flat else ('h', 'w')
    lines = ['a adj1 25000 - -', 'a adj2 50000 - -', 'a adj3 25000 - -', f'= m2 */ {a2max} {H_} ss', '= z2 pin 0 x2 m2', f'= z1 pin 0 x1 {a1max}',
        '= th */ ss z1 100000', '= aw */ ss z2 100000', '= q +/ th aw 4', f'= e +- {"hd2" if flat else "wd2"} 0 q', '= f +- e th 0', '= th2 */ th 1 2', '= aw2 */ aw 1 2',
        '= v1 */ th2 1 e', '= v2 */ v1 v1 1', '= v3 +- 1 0 v2', '= v4 sqrt v3', f'= reach */ {W_} v4 1', '= m3 */ reach 100000 ss', ('= z3 pin 0 x3 m3' if flat else '= z3 val x3'), '= ah */ ss z3 100000',
        f'= k1 */ ah 1 {W_}', '= k2 */ k1 k1 1', '= k3 +- 1 0 k2', '= k4 sqrt k3', '= dy */ e k4 1', '= y1 +- e dy 0', '= y2 +- f dy 0', '= ym +/ y1 y2 2', '= ya +- ym 0 aw2', '= yb +- ym aw2 0', '= yt +- e e th2'.replace('e e th2', 'e th2 0'), '= yt +- yt e 0'.replace('yt +- yt', 'yp +- yt'),
        '= sa at2 ah dy', '= ci at2 reach th2', '= d1 +- sa 0 ci', '= d2 +- sa ci 0', '= d3 +- 5400000 0 ci', '= d4 +- 5400000 ci 0', '= u1 +- 10800000 0 sa', '= u2 +- 10800000 ci 0', '= u3 +- 10800000 0 ci',
        f'= hx +- {W_} 0 ah', f'= ix +- {W_} 0 reach']
    used = {}
    def guide(name, formula): used.setdefault(name, f'= {name} {formula}'); return name
    def along(a):
        if way in ('Right', 'Down'): return a
        return {'0': W_, W_: '0'}.get(a) or guide('n' + a, f'+- {W_} 0 {a}')
    pt = lambda a, b: f'{along(a)} {b}' if flat else f'{b} {along(a)}'
    def arc(start, sweep):
        """Angles turn with the figure. A sweep may have a leading minus."""
        back, name = sweep.startswith('-'), sweep.lstrip('-')
        if way in ('Left', 'Down'): begin = guide('g' + start, f'+- {"10800000" if flat else "5400000"} 0 {start}'); back = not back
        elif way == 'Up': begin = guide('g' + start, f'+- {start} 0 5400000')
        else: begin = start
        turn = guide('b' + name, f'+- 0 0 {name}') if back else name
        return f'A {"w e" if flat else "e h"} {begin} {turn}'
    if way in ('Right', 'Down'):
        light = ['M', pt('0', 'e'), arc('10800000', '-sa'), 'L', pt('hx', 'ya'), 'L', pt(W_, 'yp'), 'L', pt('hx', 'yb'), 'L', pt('hx', 'y2'), arc('u1', 'sa'), 'Z']
        dark = ['M', pt(W_, 'th'), arc('16200000', '-d3'), arc('u3', 'd4'), 'Z']
        line = light[:-1] + ['L', pt('0', 'e'), arc('10800000', '5400000'), 'L', pt(W_, 'th'), arc('16200000', '-d3')]
    else:
        light = ['M', pt(W_, 'yp'), 'L', pt('hx', 'ya'), 'L', pt('hx', 'y1'), arc('u1', 'd1'), arc('u2', '-d2'), 'L', pt('hx', 'yb'), 'Z']
        dark = ['M', pt('0', 'f'), arc('10800000', '5400000'), 'L', pt(W_, '0'), arc('16200000', '-5400000'), 'Z']
        line = dark[:-1] + ['L', pt('0', 'f'), arc('10800000', '-sa'), 'L', pt('hx', 'yb'), 'L', pt(W_, 'yp'), 'L', pt('hx', 'ya'), 'L', pt('hx', 'y1'), arc('u1', 'd1')]
    return '\n'.join(lines + list(used.values()) + ['t 0 0 w h', 'p norm 0 ' + ' '.join(light), 'p darkenLess 0 ' + ' '.join(dark), 'p none 1 ' + ' '.join(line)])


for way in ('Right', 'Left', 'Up', 'Down'): WRITTEN[f'curved{way}Arrow'] = curved(way, 'z2' if way in ('Right', 'Left') else '100000')


# The middle of the band is an ellipse that lies adj5 of the shorter side within the box, and the band
# is adj1 thick around it. The base of the head goes through that ellipse in the direction adj3. It is
# parallel to the radius of the tip, adj2 further on, and twice adj5 long. The band ends where the base
# crosses its edges, each time at the place nearer to the corner of the head. Where the band is wider
# than the head, the corners are left out. The base turns at most until it touches a circle with the
# shorter radius of the inner edge, before or behind the center depending on where it starts.
WRITTEN['circularArrow'] = '''a adj1 12500 - -
a adj2 1142319 - -
a adj3 20457681 - -
a adj4 10800000 - -
a adj5 12500 - -
= z5 pin 0 x5 25000
= z1m */ z5 2 1
= z1 pin 0 x1 z1m
= end pin 1 x3 21599999
= st pin 0 x4 21599999
= r */ ss z5 100000
= half */ ss z1 200000
= mx +- wd2 0 r
= my +- hd2 0 r
= ox +- mx half 0
= oy +- my half 0
= ix +- mx 0 half
= iy +- my 0 half
= low min ix iy
= c1 cos my end
= s1 sin mx end
= ex cat2 mx c1 s1
= ey sat2 my c1 s1
= far mod ex ey 0
= q1 +- far low 0
= q2 +- far 0 low
= q3 */ q1 q2 1
= q4 sqrt q3
= touch at2 q4 low
= rest +- 10800000 0 touch
= side abs ex
= past +- side 0 low
= sign */ past ex 1
= most ?: sign touch rest
= turn pin 0 x2 most
= tip +- end turn 0
= ux cos w tip
= uy sin w tip
= rx cos r tip
= ry sin r tip
= c2 cos my tip
= s2 sin mx tip
= tx cat2 mx c2 s2
= ty sat2 my c2 s2
= g1 +- ex rx 0
= g2 +- ey ry 0
= h1 +- ex 0 rx
= h2 +- ey 0 ry
= om min ox oy
= oa */ ex om ox
= ob */ ey om oy
= oc */ ux om ox
= od */ uy om oy
= ol mod oc od 0
= o1 */ oa od ol
= o2 */ ob oc ol
= ok +- o1 0 o2
= o3 +- om ok 0
= o4 +- om 0 ok
= o5 */ o3 o4 1
= oh sqrt o5
= o6 */ ok od ol
= o7 */ oh oc ol
= o8 */ oh od ol
= o9 */ ok oc ol
= e1 +- o6 o7 0
= e2 +- o8 0 o9
= f1 +- o6 0 o7
= f2 +- 0 0 o8
= f3 +- f2 0 o9
= e3 */ e1 ox om
= e4 */ e2 oy om
= f4 */ f1 ox om
= f5 */ f3 oy om
= e5 +- e3 0 g1
= e6 +- e4 0 g2
= e7 mod e5 e6 0
= f6 +- f4 0 g1
= f7 +- f5 0 g2
= f8 mod f6 f7 0
= away +- f8 0 e7
= px ?: away e3 f4
= py ?: away e4 f5
= ia */ ex low ix
= ib */ ey low iy
= ic */ ux low ix
= id */ uy low iy
= il mod ic id 0
= i1 */ ia id il
= i2 */ ib ic il
= ik +- i1 0 i2
= i3 +- low ik 0
= i4 +- low 0 ik
= i5 */ i3 i4 1
= ih sqrt i5
= i6 */ ik id il
= i7 */ ih ic il
= i9 */ ih id il
= ig */ ik ic il
= a1 +- i6 i7 0
= a2 +- i9 0 ig
= b1 +- i6 0 i7
= b2 +- 0 0 i9
= b3 +- b2 0 ig
= a3 */ a1 ix low
= a4 */ a2 iy low
= b4 */ b1 ix low
= b5 */ b3 iy low
= a5 +- a3 0 h1
= a6 +- a4 0 h2
= a7 mod a5 a6 0
= b6 +- b4 0 h1
= b7 +- b5 0 h2
= b8 mod b6 b7 0
= near +- b8 0 a7
= jx ?: near a3 b4
= jy ?: near a4 b5
= vx +- jx 0 px
= vy +- jy 0 py
= reach mod vx vy 0
= wide */ r 2 1
= over +- wide 0 reach
= gx ?: over g1 px
= gy ?: over g2 py
= hx ?: over h1 jx
= hy ?: over h2 jy
= c3 cos oy st
= s3 sin ox st
= ax cat2 ox c3 s3
= ay sat2 oy c3 s3
= c4 cos iy st
= s4 sin ix st
= bx cat2 ix c4 s4
= by sat2 iy c4 s4
= po at2 px py
= w1 +- po 0 st
= w2 +- w1 21600000 0
= w3 +- w2 21600000 0
= w4 ?: w1 w1 w2
= wo ?: w4 w4 w3
= pi at2 jx jy
= w5 +- st 0 pi
= w6 +- w5 0 21600000
= w7 +- w6 0 21600000
= w8 ?: w6 w7 w6
= wi ?: w5 w8 w5
= X1 +- hc ax 0
= Y1 +- vc ay 0
= X2 +- hc gx 0
= Y2 +- vc gy 0
= X3 +- hc tx 0
= Y3 +- vc ty 0
= X4 +- hc hx 0
= Y4 +- vc hy 0
= X5 +- hc jx 0
= Y5 +- vc jy 0
= dx cos ox 2700000
= dy sin oy 2700000
= tl +- hc 0 dx
= tr +- hc dx 0
= tt +- vc 0 dy
= tb +- vc dy 0
t tl tt tr tb
p norm 1 M X1 Y1 A ox oy st wo L X2 Y2 L X3 Y3 L X4 Y4 L X5 Y5 A ix iy pi wi Z'''


def evaluate(block, w, h, vals):
    """Parts and text area of a block of presets.txt, worked out as the program does it."""
    s = min(w, h); k = dict(l=0, t=0, r=w, b=h, w=w, h=h, hc=w / 2, vc=h / 2, ss=s, wd2=w / 2, hd2=h / 2); rad = lambda a: math.radians(a / 60000)
    sides = {'w': w / s * 1e5, 'h': h / s * 1e5, 'w/2': w / s * 5e4, 'h/2': h / s * 5e4}; n = 0; out = []; text = None
    num = lambda t: k[t] if t in k else float(t)
    def place(t):
        if t in k: return k[t]
        try: return float(t)
        except ValueError: pass
        total = 0
        for term in t.split('+'):
            f = term[1:].split('*'); v = {'w': w, 'h': h, 's': s}[term[0]] * float(f[0]) / 1e5
            for a in f[1:]: v *= k['x' + a] / 1e5
            total += v
        return total
    for line in block.splitlines():
        kind, rest = line.split(' ', 1)
        if kind == 'a':
            name, d, lo, hi = rest.split(); v = vals[n]; n += 1
            if hi != '-': v = min(v, sides[hi] if hi in sides else float(hi))
            if lo != '-': v = max(v, float(lo))
            k[f'x{n}'] = v
        elif kind == '=':
            g, op, *a = rest.split(); x, y, z = (list(map(num, a)) + [0, 0])[:3]
            k[g] = {'*/': lambda: x * y / z if z else 0, '+-': lambda: x + y - z, '+/': lambda: (x + y) / z if z else 0, '?:': lambda: y if x > 0 else z, 'abs': lambda: abs(x), 'max': lambda: max(x, y), 'min': lambda: min(x, y), 'val': lambda: x, 'sqrt': lambda: math.sqrt(max(x, 0)),
                'pin': lambda: max(min(y, z), x), 'at2': lambda: math.degrees(math.atan2(y, x)) * 60000, 'cos': lambda: x * math.cos(rad(y)), 'sin': lambda: x * math.sin(rad(y)), 'tan': lambda: x * math.tan(rad(y)), 'mod': lambda: math.sqrt(x * x + y * y + z * z), 'cat2': lambda: x * math.cos(math.atan2(z, y)), 'sat2': lambda: x * math.sin(math.atan2(z, y))}[op]()
        elif kind == 't': text = [place(t) for t in rest.split()]
        else:
            shade, stroke, *ws = rest.split(); fx, fy = (w / 1e5, h / 1e5) if kind == 'c' else (1, 1); it = iter(ws); steps = []; at = start = None
            pt = lambda: (place(next(it)), place(next(it)))
            for c in it:
                if c == 'M': at = start = pt()
                elif c == 'L': p = pt(); steps.append(['l', at, p]); at = p
                elif c == 'C': a, b, d = pt(), pt(), pt(); steps.append(['c', at, a, b, d]); at = d
                elif c == 'Z':
                    if at != start: steps.append(['l', at, start])
                    at = start
                elif c == 'A':
                    (rx, ry), (st, sw) = pt(), pt()
                    seen = (lambda a: math.atan2(abs(rx) * math.sin(rad(a)), abs(ry) * math.cos(rad(a))) + 2 * math.pi * round(rad(a) / 2 / math.pi)) if rx and ry else rad
                    a0 = math.atan2(rx * math.sin(rad(st)), ry * math.cos(rad(st))) if rx and ry else rad(st); a1 = a0 + seen(st + sw) - seen(st); cx, cy = at[0] - rx * math.cos(a0), at[1] - ry * math.sin(a0); quarter = math.copysign(math.pi / 2, a1 - a0); m = max(1, math.ceil(abs(a1 - a0) / (math.pi / 2) - 1e-9))
                    for j in range(m):
                        u = a0 + j * quarter; v = a1 if j == m - 1 else u + quarter; q = 4 / 3 * math.tan((v - u) / 4); P = lambda a, e: (cx + rx * (math.cos(a) - e * math.sin(a)), cy + ry * (math.sin(a) + e * math.cos(a)))
                        steps.append(['c', at, P(u, q), P(v, -q), P(v, 0)]); at = P(v, 0)
            out.append((('fs' if stroke == '1' else 'f') if shade != 'none' else 's', [[x[0]] + [(p[0] * fx, p[1] * fy) for p in x[1:]] for x in steps]))
    return out, text



def traced(a, b):
    """Whether the parts a and b run along the same lines, in whatever direction and order of steps."""
    def points(steps):
        out = []
        for s in steps:
            p = np.array(s[1:], float)
            if s[0] == 'r': x, y = p; p = np.array([x, [y[0], x[1]], y, [x[0], y[1]], x])
            if s[0] == 'c':
                t = np.linspace(0, 1, 25)[:, None]; out.append(p[0] * (1 - t) ** 3 + 3 * p[1] * t * (1 - t) ** 2 + 3 * p[2] * t * t * (1 - t) + p[3] * t ** 3)
            else: out += [x + (y - x) * np.linspace(0, 1, 2 + int(np.abs(y - x).max() / 2))[:, None] for x, y in zip(p, p[1:])]
        # Steps without length are holes that have closed.
        return [o for o in out if np.ptp(o, axis=0).max() > .15]
    def near(xs, ys):
        segments = np.concatenate([np.stack([y[:-1], y[1:]], 1) for y in ys]); start, along = segments[:, 0], segments[:, 1] - segments[:, 0]; size = np.maximum((along ** 2).sum(1), 1e-9)
        for q in np.concatenate(xs):
            t = np.clip(((q - start) * along).sum(1) / size, 0, 1)
            if np.hypot(*(start + along * t[:, None] - q).T).min() > .3: return False
        return True
    x, y = points(a), points(b)
    return not x and not y or bool(x) and bool(y) and near(x, y) and near(y, x)


def odd(n, i):
    """Values for which PowerPoint draws lines that fold over themselves. They are not followed."""
    w, h, a = i['w'], i['h'], [v / 1e5 for v in i['vals']]; s = min(w, h)
    # The sides of a cube as deep as it is long are lines, drawn in another order.
    if n == 'cube': return a[0] >= 1
    if not n.startswith('curved'): return False
    flat = n in ('curvedRightArrow', 'curvedLeftArrow'); long, across = (w, h) if flat else (h, w)
    head = min(max(a[1], 0), across / s / 2); band = min(max(a[0], 0), head if flat else 1)
    # No band at all, a band that is thicker than the arc that carries it, or a head longer than the arrow.
    return band == 0 or s * band / 2 > across / 2 - s * (band + head) / 4 or not flat and s * a[2] > long


def matches(parts, measured):
    """Corner by corner, or for the same parts line by line."""
    if same(([p[1] for p in parts], [p[0] for p in parts]), measured): return True
    # A band without thickness is written as a fill and a line of their own.
    if len(parts) == 1 and parts[0][0] == 'fs' and [p[0] for p in measured[:2]] == ['f', 's'] and traced(parts[0][1], measured[0][2]): return True
    # A fill that has shrunk to a line is not in the file.
    flat = lambda steps: min(np.ptp(np.array([q for s in steps for q in s[1:]]), axis=0)) < .15
    mine = [p for p in parts if p[0] != 'f' or not flat(p[1])]; theirs = [p for p in measured if p[0] != 'f' or not flat(p[2])]
    # Parts of the shape in the next row can reach into the cell. They come after its own.
    return len(mine) <= len(theirs) and all(a[0] == b[0] and traced(a[1], b[2]) for a, b in zip(mine, theirs))


def outside(x):
    """Whether the middle of a part lies outside the cell of its shape, where it is not measured."""
    return not (-78 < (x[:, 0].min() + x[:, 0].max()) / 2 < 161 and -15 < (x[:, 1].min() + x[:, 1].max()) / 2 < 254)


def sparse(A, y, allowed):
    """Factors of one coordinate without the terms that it does not need, simple fractions first."""
    fits = lambda c: np.abs(A @ c - y).max() <= allowed
    def solve(use):
        c = np.zeros(A.shape[1]); c[use] = np.linalg.lstsq(A[:, use], y, rcond=None)[0] if use else []; return c
    use = list(range(A.shape[1])); c = solve(use); moved = True
    while moved and use:
        tries = [(np.abs(A @ solve([u for u in use if u != k]) - y).max(), k) for k in use]; e, k = min(tries); moved = e <= allowed
        if moved: use.remove(k); c = solve(use)
    for d in (1, 2, 3, 4, 6, 8, 12, 16, 24):
        R = np.round(c * d) / d
        if fits(R): return R
    return c


def model(n, near, wide):
    """Factors and limits of one preset, or the reason why there are none."""
    if n in ANGLES: return 'angles'
    main = collections.Counter(map(form, near)).most_common(1)[0][0]; near = [i for i in near if form(i) == main]
    val = lambda i: [v / 1e5 for v in i['vals']]
    A = np.array([row(i, val(i)) for i in near]); Y = np.array([pts(i) for i in near]); X = np.linalg.lstsq(A, Y, rcond=None)[0]
    worst = np.abs(A @ X - Y).max()
    if worst > .12: return f'not linear, {worst:.2f} pt'
    known = {}
    for k in range(Y.shape[1]):
        key = tuple(np.round(Y[:, k], 1))
        if key not in known: known[key] = sparse(A, Y[:, k], max(.02, worst * 1.25))
        X[:, k] = known[key]
    worst = np.abs(A @ X - Y).max()
    N, shape, size = len(near[0]['vals']), near[0]['parts'], lambda i: (i['w'], i['h'], min(i['w'], i['h']))
    solved = []
    for i in wide:
        if form(i) != main: continue
        b = np.array(size(i)) * .75; base = b @ X[:3]; M = np.array([b @ X[3 * (j + 1):3 * (j + 2)] for j in range(N)]).T
        v, _, rank, _ = np.linalg.lstsq(M, np.array(pts(i)) - base, rcond=None)
        if rank == N and np.abs(M @ v + base - pts(i)).max() < .2: solved.append((i, v))
    lists = []
    for j in range(N):
        hits = lambda c: sum(abs(max(min(val(i)[j], HIGH[c[1]](*size(i), [])), LOW[c[0]]()) - v[j]) < .012 for i, v in solved)
        scored = [(hits((l, u)), (l, u)) for l in LOW for u in HIGH]; top = max(t for t, _ in scored); lists.append([c for t, c in scored if t == top])
    def limited(i, pick): return [max(min(a, HIGH[u](*size(i), [])), LOW[l]()) for a, (l, u) in zip(val(i), pick)]
    def predict(i, pick):
        flat = iter(np.array(row(i, limited(i, pick))) @ X)
        return [[[st[0]] + [(next(flat), next(flat)) for _ in st[1:]] for st in p[2]] for p in shape]
    kinds = [p[0] for p in shape]
    bad = lambda pick: [i for i in wide if not same((predict(i, pick), kinds), i['parts'])]
    pick = [l[0] for l in lists]; best = len(bad(pick)); moved = True
    while moved and best:
        moved = False
        for j in range(N):
            for c in lists[j]:
                t = pick[:j] + [c] + pick[j + 1:]; b = len(bad(t))
                if b < best: pick, best, moved = t, b, True
    strangers = 0
    for i in bad(pick):
        mine, theirs = drawn(predict(i, pick), kinds), drawn([p[2] for p in i['parts']], [p[0] for p in i['parts']])
        lost = [x for x in mine if not any(alike(x, y) for y in theirs)]
        if any(not outside(x) for x in lost): return f'{best} of {len(wide)} do not follow'
        strangers += not lost
    if strangers > .07 * len(wide): return f'{strangers} of {len(wide)} have more parts'
    return X, pick, shape, near, lambda i: limited(i, pick), worst


def number(v):
    for d in (1, 2, 3, 4, 6, 8, 12, 16, 24, 32):
        if abs(v * d - round(v * d)) < 2e-4 * d: return round(round(v * d) * 100000 / d)
    return round(v * 100000)


def token(c, marks):
    terms = [(f'{"whs"[k % 3]}{number(v)}{marks[k // 3]}') for k, v in enumerate(c) if number(v)]
    return '+'.join(terms) or '0'


def area(n, near, limited):
    """The text area as a line of presets.txt with its formulas."""
    T = np.array([i['text'] for i in near]); full = lambda i: np.array([i['w'] * .75, i['h'] * .75, min(i['w'], i['h']) * .75])
    if n in AREAS:
        places, formulas = AREAS[n]; worst = 0
        for i, t in zip(near, T):
            w, h, s = full(i); known = {'w': w, 'h': h, 'ss': s, 'l': 0, 't': 0, 'r': w, 'b': h, **{f'x{j + 1}': v * 1e5 for j, v in enumerate(limited(i))}}
            get = lambda x: known[x] if x in known else float(x)
            for f in formulas:
                name, op, *args = f.split(); x, y, z = map(get, args)
                known[name] = {'*/': lambda: x * y / z, '+-': lambda: x + y - z, '?:': lambda: y if x > 0 else z}[op]()
            worst = max(worst, max(abs(known[p] - v) for p, v in zip(places.split(), t)))
        return worst, ['= ' + f for f in formulas] + ['t ' + places]
    N = len(near[0]['vals']); pairs = [(j, k) for j in range(N) for k in range(j, N)] if N < 3 else []
    marks = [''] + [f'*{j + 1}' for j in range(N)] + [f'*{j + 1}*{k + 1}' for j, k in pairs]
    best = None
    for m in (1, 1 + N, len(marks)):
        V = [[1, *limited(i), *(limited(i)[j] * limited(i)[k] for j, k in pairs)][:m] for i in near]
        A = np.array([[b * f for f in v for b in full(i)] for i, v in zip(near, V)])
        if len(near) < A.shape[1] + 2: break
        c = np.array([sparse(A, t, .3) for t in T.T]).T
        best = np.abs(A @ c - T).max(), ['t ' + ' '.join(token(v, marks) for v in c.T)]
        if best[0] < .3: break
    return best


def outline(X, shape, marks):
    lines, tokens = [], iter([token(v, marks) for v in X.T])
    for kind, fill, steps in shape:
        words, at, start = [], None, None
        for s in steps:
            q = [(next(tokens), next(tokens)) for _ in s[1:]]
            if s[0] == 'r': (x, y), (u, v) = q; q = [(x, y), (u, y), (u, v), (x, v)]
            if s[0] in 'rq': words += ['M', *q[0]] + [t for p in q[1:] for t in ('L', *p)] + ['Z']; at = None; continue
            if at != q[0]:
                if at is not None and at == start: words.append('Z')
                words += ['M', *q[0]]; start = q[0]
            words += [{'l': 'L', 'c': 'C'}[s[0]], *(t for p in q[1:] for t in p)]; at = q[-1]
        if at is not None and at == start: words.append('Z')
        lines.append(f"p {SHADES[fill[0]] if fill else 'none'} {int('s' in kind)} " + ' '.join(words))
    return lines


def fit(root):
    default, near, wide = defaults(root), read(root / 'near'), read(root / 'wide')
    limit = {'none': '-', '0': '0', **{k: k for k in ('w', 'h', 'w/2', 'h/2')}}
    if re.search(r'(?m)^a ', OUT.read_text('utf8')): raise SystemExit('run powerpoint_presets.py fit first: presets.txt already has adjustments')
    blocks = dict((b.split('\n', 1)[0], b) for b in OUT.read_text('utf8').split('@')[1:]); done, left = {}, {}
    for n, d in sorted(default.items()):
        if n in WRITTEN:
            bad, off = 0, 0
            for i in near[n] + wide[n]:
                parts, text = evaluate(WRITTEN[n], i['w'] * .75, i['h'] * .75, i['vals'])
                bad += not odd(n, i) and not matches(parts, i['parts'])
                off = max(off, max(abs(a - b) for a, b in zip(text, i['text'])))
            if bad or off > .3: raise SystemExit(f'{n}: {bad} shapes differ, text area off by {off:.2f} pt')
            blocks[n] = n + '\n' + WRITTEN[n] + '\n'; done[n] = (0, round(float(off), 2)); continue
        m = model(n, near[n], wide[n])
        if isinstance(m, str): left[n] = m; continue
        X, pick, shape, samples, limited, worst = m; off, text = area(n, samples, limited)
        if off > .6: left[n] = f'text area off by {off:.2f} pt'; continue
        if any((l == 'none') != (u == 'none') for l, u in pick): left[n] = f'a limit on one side only: {pick}'; continue
        marks = [''] + [f'*{j + 1}' for j in range(len(d))]; bound = lambda k: limit.get(k) or str(round(eval(k) * 100000))
        rows = [f'a {a} {round(v * 100000)} {bound(l)} {bound(u)}' for (a, _), v, (l, u) in zip(UNITS(n, len(d)), d, pick)]
        blocks[n] = '\n'.join([n, *rows, *text, *outline(X, shape, marks)]) + '\n'; done[n] = (round(float(worst), 3), round(float(off), 2))
    OUT.write_text(''.join('@' + blocks[n] for n in blocks), 'utf8', newline='\n')
    print(len(done), 'of', len(default), 'follow their adjustments; worst outline', max(v[0] for v in done.values()), 'pt, text area', max(v[1] for v in done.values()), 'pt'); print(' '.join(done))
    print('default outline only:'); [print('  ', n, why) for n, why in left.items()]; print(OUT.stat().st_size, 'bytes')


if __name__ == '__main__':
    command, folder = sys.argv[1], Path(sys.argv[2])
    make(folder) if command == 'make' else fit(folder)
