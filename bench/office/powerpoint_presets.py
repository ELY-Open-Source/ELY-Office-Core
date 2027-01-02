"""Measures the preset shapes of PowerPoint and writes crates/eoc-io/src/slides/art/presets.txt.

make <folder> <deck>: build presets.pptx from any deck that PowerPoint wrote, then run
powerpoint_presets.ps1 -Folder <folder> through the Office lock, then fit <folder>.

Every point of an outline is a*width + b*height + c*(shorter side). Three sizes give the factors,
three others check them. A preset that does not follow this is left out and printed.
"""
import itertools, json, re, sys, zipfile
from pathlib import Path

NAMES = """
accentBorderCallout1 accentBorderCallout2 accentBorderCallout3 accentCallout1 accentCallout2 accentCallout3
actionButtonBackPrevious actionButtonBeginning actionButtonBlank actionButtonDocument actionButtonEnd
actionButtonForwardNext actionButtonHelp actionButtonHome actionButtonInformation actionButtonMovie
actionButtonReturn actionButtonSound arc bentArrow bentConnector4 bentUpArrow bevel blockArc borderCallout1
borderCallout2 borderCallout3 bracePair bracketPair callout1 callout2 callout3 can chevron circularArrow
cloudCallout cube curvedConnector2 curvedDownArrow curvedLeftArrow curvedRightArrow curvedUpArrow diamond
donut doubleWave downArrow downArrowCallout ellipse ellipseRibbon ellipseRibbon2 flowChartAlternateProcess
flowChartCollate flowChartConnector flowChartDecision flowChartDelay flowChartDisplay flowChartDocument
flowChartExtract flowChartInputOutput flowChartInternalStorage flowChartMagneticDisk flowChartMagneticDrum
flowChartMagneticTape flowChartManualInput flowChartManualOperation flowChartMerge flowChartMultidocument
flowChartOffpageConnector flowChartOnlineStorage flowChartOr flowChartPredefinedProcess flowChartPreparation
flowChartProcess flowChartPunchedCard flowChartPunchedTape flowChartSort flowChartSummingJunction
flowChartTerminator foldedCorner heart hexagon homePlate horizontalScroll irregularSeal1 irregularSeal2
leftArrow leftArrowCallout leftBrace leftBracket leftRightArrow leftRightArrowCallout leftRightUpArrow
leftUpArrow lightningBolt line moon noSmoking notchedRightArrow octagon parallelogram pentagon plaque plus
quadArrow quadArrowCallout rect ribbon ribbon2 rightArrow rightArrowCallout rightBrace rightBracket roundRect
rtTriangle smileyFace star16 star24 star32 star4 star5 star8 straightConnector1 stripedRightArrow sun
trapezoid triangle upArrow upArrowCallout upDownArrow upDownArrowCallout uturnArrow verticalScroll wave
wedgeEllipseCallout wedgeRectCallout wedgeRoundRectCallout
""".split()
U = 9525
SIZES = [(200, 100), (100, 200), (160, 160), (210, 64), (72, 190), (150, 120)]
FIT, HELD = [0, 1, 2], [3, 4, 5]
OUT = Path('crates/eoc-io/src/slides/art/presets.txt')
SHADES = {128: 'norm', 179: 'lighten', 153: 'lightenLess', 77: 'darken', 103: 'darkenLess'}
# Text areas that are not linear in the size, found from the same measurements.
AREAS = {
    'parallelogram': (['l1=+- w12 s5 0', 't1=*/ l1 h w', 'r1=+- w 0 l1', 'b1=+- h 0 t1', ], 'l1 t1 r1 b1', {'w12': '*/ w 1 12', 's5': '*/ ss 5 48'}),
    'trapezoid': (['t1=*/ l1 h w', 'r1=+- w 0 l1'], 'l1 t1 r1 b', {'l1': '*/ ss 1 6'}),
    'hexagon': (['l1=+- w12 s12 0', 't1=*/ l1 h w', 'r1=+- w 0 l1', 'b1=+- h 0 t1'], 'l1 t1 r1 b1', {'w12': '*/ w 1 12', 's12': '*/ ss 1 12'}),
    'plus': (['l1=?: d 0 q', 't1=?: d q 0', 'r1=+- w 0 l1', 'b1=+- h 0 t1'], 'l1 t1 r1 b1', {'d': '+- w 0 h', 'q': '*/ ss 1 4'}),
    'chevron': (['l1=?: d q 0', 'r1=+- w 0 l1'], 'l1 t r1 b', {'d': '+- w 0 ss', 'q': '*/ ss 1 2'}),
}


def make(folder, template):
    rgb = lambda c: f'<a:solidFill><a:srgbClr val="{c}"/></a:solidFill>'
    def shape(i, x, y, w, h, name, end):
        body = 'anchor="b"' if end else 'anchor="t"'
        al = 'r' if end else 'l'
        return (f'<p:sp><p:nvSpPr><p:cNvPr id="{i}" name="{name}|{w}x{h}|{al}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x*U}" y="{y*U}"/><a:ext cx="{w*U}" cy="{h*U}"/></a:xfrm>'
                f'<a:prstGeom prst="{name}"><a:avLst/></a:prstGeom>{rgb("808080")}<a:ln w="9525">{rgb("FF0000")}</a:ln></p:spPr>'
                f'<p:txBody><a:bodyPr lIns="0" tIns="0" rIns="0" bIns="0" wrap="square" {body}/><a:p><a:pPr algn="{al}"/><a:r><a:rPr lang="en-US" sz="100">{rgb("0000FF")}</a:rPr><a:t>x</a:t></a:r></a:p></p:txBody></p:sp>')
    cases = [(n, s, e) for e in (0, 1) for n in NAMES for s in SIZES]
    pages = [cases[i:i + 8] for i in range(0, len(cases), 8)]
    src = zipfile.ZipFile(template)
    slides = sorted(n for n in src.namelist() if re.match(r'ppt/slides/slide\d+\.xml$', n))
    base = src.read(slides[0]).decode('utf8'); rel = src.read(slides[0].replace('slides/', 'slides/_rels/') + '.rels')
    base = re.sub(r'<p:bg>.*?</p:bg>', '', base, flags=re.S); a, b = base.index('<p:sp>'), base.rindex('</p:spTree>')
    out = zipfile.ZipFile(folder / 'presets.pptx', 'w', zipfile.ZIP_DEFLATED)
    for n in src.namelist():
        if re.match(r'ppt/slides/', n): continue
        d = src.read(n)
        if n == '[Content_Types].xml':
            t = re.sub(r'<Override[^>]*?/ppt/slides/slide\d+\.xml[^>]*?/>', '', d.decode('utf8'))
            add = ''.join(f'<Override PartName="/ppt/slides/slide{i+1}.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/>' for i in range(len(pages)))
            d = t.replace('</Types>', add + '</Types>').encode()
        if n == 'ppt/_rels/presentation.xml.rels':
            t = re.sub(r'<Relationship [^>]*?slides/slide\d+\.xml[^>]*?/>', '', d.decode('utf8'))
            add = ''.join(f'<Relationship Id="rP{i+1}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide{i+1}.xml"/>' for i in range(len(pages)))
            d = t.replace('</Relationships>', add + '</Relationships>').encode()
        if n == 'ppt/presentation.xml':
            ids = ''.join(f'<p:sldId id="{300+i}" r:id="rP{i+1}"/>' for i in range(len(pages)))
            d = re.sub(r'<p:sldIdLst>.*?</p:sldIdLst>', f'<p:sldIdLst>{ids}</p:sldIdLst>', d.decode('utf8'), flags=re.S).encode()
        out.writestr(n, d)
    index = []
    for i, page in enumerate(pages):
        body = ''
        for k, (n, (w, h), e) in enumerate(page):
            x, y = 105 + (k % 4) * 320, 20 + (k // 4) * 360
            body += shape(k + 2, x, y, w, h, n, e); index.append([i + 1, k, n, w, h, e, x, y])
        out.writestr(f'ppt/slides/slide{i+1}.xml', base[:a] + body + base[b:])
        out.writestr(f'ppt/slides/_rels/slide{i+1}.xml.rels', rel)
    out.close(); json.dump(index, open(folder / 'index.json', 'w'))
    print(len(NAMES), 'presets', len(pages), 'slides')


def measure(folder):
    import pymupdf
    d = pymupdf.open(folder / 'presets.pdf')
    index = json.load(open(folder / 'index.json')); shapes = json.load(open(folder / 'shapes.json', encoding='utf8'))['rows']
    cell = {}
    for s, k, n, w, h, e, x, y in index: cell.setdefault(s, []).append((k, n, w, h, e, x, y))
    out = {}
    for s, items in cell.items():
        rows = [r for r in shapes if r['slide'] == s]
        draws = d[s - 1].get_drawings() if not items[0][4] or any(not i[4] for i in items) else []
        for (k, n, w, h, e, x, y), r in zip(items, rows):
            assert r['name'].startswith(n + '|')
            key = f'{n}|{w}x{h}'; it = out.setdefault(key, {'parts': [], 'text': [None] * 4, 'adjust': r['adjust']})
            l, t, tw, th = r['text']; l -= r['left']; t -= r['top']
            if e: it['text'][2:] = [round(l + tw, 2), round(t + th, 2)]
            else:
                it['text'][:2] = [round(l, 2), round(t, 2)]
                # a cell is 250 x 235 pixels; what a shape draws stays inside its own
                x0, y0, x1, y1 = [v * .75 for v in (x - 104, y - 20, x + 215, y + 339)]
                for g in draws:
                    c = g['rect']
                    if x0 <= (c.x0 + c.x1) / 2 < x1 and y0 <= (c.y0 + c.y1) / 2 < y1:
                        f = lambda p: [round(p.x - x * .75, 3), round(p.y - y * .75, 3)]
                        steps = []
                        for i in g['items']:
                            if i[0] == 're': q = i[1]; steps.append(['r', f(q.tl), f(q.br)])
                            elif i[0] == 'qu': steps.append(['q'] + [f(p) for p in (i[1].ul, i[1].ur, i[1].lr, i[1].ll)])
                            else: steps.append([i[0]] + [f(p) for p in i[1:]])
                        it['parts'].append({'type': g['type'], 'fill': g['fill'] and [round(v * 255) for v in g['fill']], 'line': g['color'] and [round(v * 255) for v in g['color']], 'close': g.get('closePath'), 'steps': steps})
    return out


def fit(folder):
    import numpy as np
    m, sizes = measure(folder), SIZES
    A = np.array([[w * .75, h * .75, min(w, h) * .75] for w, h in sizes]); inv = np.linalg.inv(A[FIT])
    kind = lambda p: (p['type'], p['fill'] and tuple(p['fill']))
    def variants(steps, n):
        """The steps with lines of no length put back, up to n steps."""
        miss = n - len(steps)
        if miss == 0: yield (), steps; return
        for at in itertools.combinations_with_replacement(range(len(steps) + 1), miss):
            out = list(steps)
            for i in reversed(at):
                p = out[i - 1][-1] if i else out[0][1]
                out.insert(i, ['l', p, p])
            yield at, out
    def solve(rows):
        v = np.array(rows); c = inv @ v[FIT]; return c, np.abs(A[HELD] @ c - v[HELD]).max()
    def part(ps):
        lists = [[s if s[0] in 'lc' else s for s in p['steps']] for p in ps]
        n = max(map(len, lists)); best = (None, 1e9, None)
        groups = {}
        for i, l in enumerate(lists): groups.setdefault(len(l), []).append(i)
        if any(n - k > 3 for k in groups): return best
        choices = [[(k, at) for at, _ in variants(lists[groups[k][0]], n)] for k in groups]
        if np.prod([len(c) for c in choices]) > 60000: return best
        for pick in itertools.product(*choices):
            at = dict(pick); full = []
            for l in lists:
                full.append(next(o for a, o in variants(l, n) if a == at[len(l)]) if n > len(l) else l)
            tags = [''.join(s[0] for s in l) for l in full]
            if len(set(tags)) > 1: continue
            c, e = solve([[v for s in l for q in s[1:] for v in q] for l in full])
            if e < best[1]: best = (c, e, tags[0])
            if e < .02: break
        return best

    def number(v):
        """A factor in 1/100000. Simple fractions are written exactly."""
        for d in (1, 2, 3, 4, 6, 8, 12, 16, 24, 32):
            if abs(v * d - round(v * d)) < 2e-4 * d: return round(round(v * d) * 100000 / d)
        return round(v * 100000)
    def token(c):
        terms = [(k, number(v)) for k, v in zip('whs', c)]
        return '+'.join(f'{k}{v}' for k, v in terms if v) or '0'
    lines, left = [], {}
    worst = 0
    for n in NAMES:
        ms = [m[f'{n}|{w}x{h}'] for w, h in sizes]
        parts = [[p for p in x['parts'] if p['fill'] != [255] * 3] for x in ms]
        if not parts[0] or len({tuple(map(kind, p)) for p in parts}) > 1: left[n] = 'parts'; continue
        fits = [part(list(ps)) for ps in zip(*parts)]; err = max(f[1] for f in fits)
        if err > .15: left[n] = f'{err:.2f} pt'; continue
        worst = max(worst, err)
        lines.append('@' + n)
        if n in AREAS:
            formulas, area, first = AREAS[n]
            lines += [f'= {k} {v}' for k, v in first.items()] + ['= ' + f.replace('=', ' ', 1) for f in formulas]
            lines.append('t ' + area)
        else:
            # A letter at the right end is measured a quarter point too wide.
            rows = np.array([[l, t, r - .25, b] for l, t, r, b in (x['text'] for x in ms)])
            c, e = solve(rows)
            if e > .3: raise SystemExit(f'{n}: text area off by {e:.2f} pt')
            lines.append('t ' + ' '.join(token(v) for v in c.T))
        for p, (c, _, tags) in zip(parts[0], fits):
            shade = SHADES[p['fill'][0]] if p['fill'] else 'none'
            points, k, at = [token(v) for v in c.T], 0, None
            steps = []
            for tag in tags:
                used = {'l': 4, 'c': 8, 'r': 4, 'q': 8}[tag]; q = points[k:k + used]; k += used
                if tag == 'r':
                    (x, y, u, v) = q; steps += ['M', x, y, 'L', u, y, 'L', u, v, 'L', x, v, 'Z']; at = None; continue
                if tag == 'q': steps += ['M', *q[:2], 'L', *q[2:4], 'L', *q[4:6], 'L', *q[6:], 'Z']; at = None; continue
                if at != q[:2]:
                    if at is not None and at == start: steps.append('Z')
                    steps += ['M', *q[:2]]; start = q[:2]
                steps += [{'l': 'L', 'c': 'C'}[tag], *q[2:]]; at = q[-2:]
            if at is not None and at == start: steps.append('Z')
            lines.append(f"p {shade} {int('s' in p['type'])} " + ' '.join(steps))
    OUT.write_text('\n'.join(lines) + '\n', 'utf8', newline='\n')
    print(sum(l[0] == '@' for l in lines), 'presets, worst', round(worst, 3), 'pt at the sizes that check;', 'left out:', left, OUT.stat().st_size, 'bytes')


if __name__ == '__main__':
    command, folder = sys.argv[1], Path(sys.argv[2])
    make(folder, sys.argv[3]) if command == 'make' else fit(folder)
