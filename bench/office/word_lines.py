"""word_lines.py make|ask|freeze: ask Word where it draws underlines, strikes and raised text.

make writes two documents from plain XML with one question per paragraph, ask lets Word export them to PDF, freeze reads
the PDFs and the fonts of Windows and keeps the numbers in crates/eoc-render/tests/word_lines.tsv. ask needs Word, freeze
needs pymupdf, fontTools and the fonts. Every number that the rules of EOC miss is printed.
"""
import re
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "bench/out/word-lines"
TABLE = ROOT / "crates/eoc-render/tests/word_lines.tsv"
OFFICE = ROOT.parents[1] / "office.py"
KINDS='single double thick words dotted dottedHeavy dash dashedHeavy dashLong dashLongHeavy dotDash dashDotHeavy dotDotDash dashDotDotHeavy wave wavyHeavy wavyDouble'.split()
v=lambda x:f'<w:vertAlign w:val="{x}"/>'; pos=lambda n:f'<w:position w:val="{n}"/>'; u=lambda k,c='':f'<w:u w:val="{k}"{c}/>'
ORDER=['rFonts','caps','smallCaps','strike','dstrike','color','position','sz','u','vertAlign']
F={'Arial':'arial.ttf','Times New Roman':'times.ttf','Calibri':'calibri.ttf','SimSun':'simsun.ttc','Microsoft YaHei':'msyh_0.ttc','Cambria':'cambria.ttc','Georgia':'georgia.ttf','Verdana':'verdana.ttf','SimHei':'simhei.ttf','KaiTi':'simkai.ttf','FangSong':'simfang.ttf','DengXian':'Deng.ttf','Microsoft JhengHei':'msjh.ttc','Yu Gothic':'YuGothR.ttc','MS Gothic':'msgothic.ttc','Malgun Gothic':'malgun.ttf'}


def rpr(font,size,props=''):
    own={m.group(1):m.group(0) for m in re.finditer(r'<w:(\w+)[^>]*/>',props)}
    la,ea=(font.split('/')*2)[:2]; own['rFonts']=f'<w:rFonts w:ascii="{la}" w:hAnsi="{la}" w:eastAsia="{ea}" w:cs="{la}"/>'; own.setdefault('sz',f'<w:sz w:val="{round(size*2)}"/>')
    return '<w:rPr>'+''.join(own[k] for k in ORDER if k in own)+'</w:rPr>'


def first():
    for f in ('Arial','Times New Roman'):
        for s in (12,24):
            for k in KINDS: yield 'kind',f,s,k,[(u(k),'Hxg two Hxg')]
    f,s='Arial',18
    for name,runs in {
        'color':[(u('single',' w:color="FF0000"')+'<w:color w:val="0000FF"/>','Hxg two')],'autocolor':[(u('single',' w:color="auto"')+'<w:color w:val="0000FF"/>','Hxg two')],
        'textcolor':[(u('single')+'<w:color w:val="0000FF"/>','Hxg two')],'strikecolor':[('<w:strike/><w:color w:val="0000FF"/>','Hxg two')],
        'mixed sizes':[(u('single'),'Hxg '),(u('single')+'<w:sz w:val="72"/>','Hxg '),(u('single'),'two')],'raised among plain':[(u('single'),'Hxg '),(u('single')+v('superscript'),'two '),(u('single'),'Hxg')],
        'position up':[(u('single')+pos(12),'Hxg two')],'position down':[(u('single')+pos(-12),'Hxg two')],'plain, position up':[(u('single'),'Hxg '),(u('single')+pos(12),'two')],
        'strike and position':[('<w:strike/>'+pos(12),'Hxg two')],'trailing blanks':[(u('single'),'Hxg two   ')],'both lines':[('<w:strike/>'+u('double'),'Hxg two')],
        'small caps struck':[('<w:smallCaps/><w:dstrike/>','Hxg two')]}.items(): yield 'case',f,s,name,runs
    for f in ('Arial','Times New Roman','Calibri','SimSun','Microsoft YaHei','Cambria'):
        for s in (10.5,12,18):
            for name,p in {'plain':'','super':v('superscript'),'sub':v('subscript'),'small':'<w:smallCaps/>','up3':pos(6),'down3':pos(-6),'up9':pos(18),'down9':pos(-18),'super up3':v('superscript')+pos(6)}.items():
                yield 'height',f,s,name,[('','Hxg '),(p,'two')]
                if name in('super','sub','up9','small'): yield 'height',f,s,name+' alone',[(p,'Hxg two')]
    for f in ('Arial','Times New Roman','Calibri','SimSun','Microsoft YaHei','Cambria','Georgia','Verdana'):
        for s in (8,9,10,11,12,14,16,20,22,24,28,36,48,72): yield 'rise',f,s,'both',[('','H'),(v('superscript'),'H'),(v('subscript'),'H'),('<w:smallCaps/>','h')]


def second():
    SIX={'single':u('single'),'double':u('double'),'thick':u('thick'),'wave':u('wave'),'strike':'<w:strike/>','dstrike':'<w:dstrike/>'}
    for f in ('Calibri','Cambria','Georgia','Verdana','SimSun','SimHei','KaiTi','FangSong','DengXian','Microsoft YaHei','Microsoft JhengHei','Yu Gothic','MS Gothic','Meiryo','Malgun Gothic'):
        for k,p in SIX.items(): yield 'font',f,72,k,[(p,'Hxg')]
    for f in ('SimSun','DengXian','Microsoft YaHei','SimHei'):
        for s in (10.5,24): yield 'font',f,s,'single',[(u('single'),'Hxg')]
    for f in ('Times New Roman/SimSun','Calibri/DengXian','Arial/Microsoft YaHei','Arial/SimHei'):
        for s in (12,72):
            for name,runs in {'cn single':[(u('single'),'中文')],'mix single':[(u('single'),'Hx中')],'cn double':[(u('double'),'中文')],'cn thick':[(u('thick'),'中文')],'cn wave':[(u('wave'),'中文')],'cn strike':[('<w:strike/>','中文')],'mix strike':[('<w:strike/>','Hx中')],
                'cn super':[('','中'),(v('superscript'),'中'),(v('subscript'),'中')]}.items(): yield 'pair',f,s,name,runs
    for name,runs in {'strike sizes':[('<w:strike/>','Hxg '),('<w:strike/><w:sz w:val="72"/>','two')],'strike raised':[('<w:strike/>','Hxg '),('<w:strike/>'+pos(12),'two')],'strike super':[('<w:strike/>','Hxg '),('<w:strike/>'+v('superscript'),'two')],
        'two kinds':[(u('single'),'Hxg '),(u('double'),'two')],'two colors':[(u('single'),'Hxg '),(u('single')+'<w:color w:val="FF0000"/>','two')],'two text colors, one line color':[(u('single',' w:color="00FF00"'),'Hxg '),(u('single',' w:color="00FF00"')+'<w:color w:val="FF0000"/>','two')],
        'down among plain':[(u('single'),'Hxg '),(u('single')+pos(-12),'two')],'big without line':[(u('single'),'Hxg '),('<w:sz w:val="72"/>','two')],'double with sizes':[(u('double'),'Hxg '),(u('double')+'<w:sz w:val="72"/>','two')],'two fonts':[(u('single'),'Hxg ')]}.items(): yield 'case','Arial',18,name,runs


def make(rows,target):
    N='http://schemas.openxmlformats.org/'; M=N+'wordprocessingml/2006/main'; R=N+'officeDocument/2006/relationships'; h='<?xml version="1.0" encoding="UTF-8" standalone="yes"?>'
    body=''
    for group,f,s,name,runs in rows():
        mark=rpr(f,s)
        body+=f'<w:p><w:pPr>{mark}</w:pPr>'+''.join(f'<w:r>{rpr(f,s,p)}<w:t xml:space="preserve">{t}</w:t></w:r>' for p,t in runs)+'</w:p>'
    with zipfile.ZipFile(target,'w',zipfile.ZIP_DEFLATED) as z:
        z.writestr('[Content_Types].xml',f'{h}<Types xmlns="{N}package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/settings.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml"/></Types>')
        z.writestr('_rels/.rels',f'{h}<Relationships xmlns="{N}package/2006/relationships"><Relationship Id="r1" Type="{R}/officeDocument" Target="word/document.xml"/></Relationships>')
        z.writestr('word/_rels/document.xml.rels',f'{h}<Relationships xmlns="{N}package/2006/relationships"><Relationship Id="r1" Type="{R}/settings" Target="settings.xml"/></Relationships>')
        z.writestr('word/settings.xml',f'{h}<w:settings xmlns:w="{M}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>')
        z.writestr('word/document.xml',f'{h}<w:document xmlns:w="{M}"><w:body>{body}<w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720" w:header="360" w:footer="360" w:gutter="0"/></w:sectPr></w:body></w:document>')
    print(target.name,len(list(rows())),'lines')


def read(rows,source):
    import pymupdf
    want=list(rows()); doc=pymupdf.open(source); got=[]
    for pn,pg in enumerate(doc):
        chars=[(c['origin'][0],c['origin'][1],c['c'],sp['size'],sp['font'],sp['color'],c['bbox'][2]) for b in pg.get_text('rawdict')['blocks'] for l in b.get('lines',[]) for sp in l['spans'] for c in sp['chars']]
        inks=[]
        for g in pg.get_drawings():
            r=g['rect']; inks.append((r.x0,r.y0,r.x1,r.y1,g.get('fill') or g.get('color'),g['type'],len(g['items']),g.get('width'),g.get('dashes')))
        # A paragraph starts at the left margin. Its first character gives the baseline of its first run.
        starts=sorted((i for i,c in enumerate(chars) if abs(c[0]-36)<.6 and c[2]!=' '),key=lambda i:i)
        for a,b in zip(starts,starts[1:]+[len(chars)]): got.append((pn,chars[a:b],inks))
    print('lines wanted',len(want),'found',len(got))
    if len(want)!=len(got):
        for w,g in zip(want,got):
            if ''.join(t for _,t in w[4]).strip().upper()!=''.join(c[2] for c in g[1]).strip().upper(): print('first difference',w,''.join(c[2] for c in g[1])); break
        sys.exit('the PDF has other lines than the document')
    res=[]
    for w,(pn,cs,inks) in zip(want,got):
        group,f,s,name,runs=w; base=cs[0][1]; x1=max(c[6] for c in cs if c[2]!=' ')
        mine=sorted(i for i in inks if i[0]<x1+40 and i[2]>36 and base-s*1.3<(i[1]+i[3])/2<base+s*.6)
        res.append(dict(group=group,font=f,size=s,name=name,page=pn,base=base,chars=[(c[2],round(c[0],2),round(base-c[1],3),round(c[3],3),c[5]) for c in cs],inks=[(round(i[0],2),round(base-i[3],3),round(i[2],2),round(base-i[1],3),i[4],i[5],i[6]) for i in mine],end=round(x1,2)))
    return res


def freeze():
    from fontTools.ttLib import TTFont
    def info(f):
        t=TTFont('C:/Windows/Fonts/'+F[f],fontNumber=0 if F[f].endswith('ttc') else -1); o,h,q=t['OS/2'],t['hhea'],t['post']
        return dict(units=t['head'].unitsPerEm,a=o.usWinAscent,d=o.usWinDescent,ha=h.ascent,hd=h.descent,hg=h.lineGap,typo=o.fsSelection>>7&1,ss=o.ySuperscriptYSize,so=o.ySuperscriptYOffset,bs=o.ySubscriptYSize,bo=o.ySubscriptYOffset,up=q.underlinePosition,ut=q.underlineThickness,sp=o.yStrikeoutPosition,st=o.yStrikeoutSize,ea=int(bool(o.ulCodePageRange1>>17&31)))
    I={f:info(f) for f in F}
    def script(i,s,low):
        u=i['units']; above=i['a']; full=i['ha']-i['hd']+i['hg']
        la=(above+.15*(i['a']+i['d'])) if i['ea'] else above+max(0,full-i['a']-i['d']); lb=i['d']+(.15*(i['a']+i['d']) if i['ea'] else 0)
        own,off,ink,line=(i['bs'],i['bo'],i['d'],lb) if low else (i['ss'],i['so'],above,la)
        size=max(1,int(own*s/u*2+.5))/2; return size,max(0,min(off*s/u,(line*s-ink*size)/u))
    a1,a2=(read(rows,OUT/name) for rows,name in ((first,'lines1.pdf'),(second,'lines2.pdf')))
    rows=[]; bad=0; worst=0
    for r in a1:
        if r['group']!='rise' : continue
        i=I[r['font']]; c=r['chars']; s=r['size']
        got=(c[1][3],c[1][2],c[2][3],-c[2][2]); own=script(i,s,False)+script(i,s,True); d=[abs(x-y) for x,y in zip(got,own)]
        if max(d)>.57: bad+=1; print('script off',r['font'],s,'Word',got,'rule',tuple(round(v,2) for v in own)); continue
        worst=max(worst,max(d)); rows.append('\t'.join(map(str,['script',r['font'],s,i['units'],i['a'],i['d'],i['ha'],i['hd'],i['hg'],i['ss'],i['so'],i['bs'],i['bo'],i['ea'],*got])))
    print('scripts kept',len(rows),'left out',bad,'largest difference in pt',round(worst,3))
    def lines(i,s,kind):
        u=i['units']; far,t=(.7*i['d']*s/u+.5,.05*s) if i['ea'] else (-i['up']*s/u,i['ut']*s/u); ea=i['ea']
        sp,st=i['sp']*s/u,i['st']*s/u
        gap=max(far/2,.96); heavy=(far,far+2*t) if ea else (far/2,far/2+t/2+gap)
        return {'single':[(far,far+t)],'double':[(far,far+t),(far+2*t,far+3*t)] if ea else [(far/2,far/2+t/2),(far/2+t/2+gap,far/2+t+gap)],'thick':[heavy],'strike':[(-sp,-sp+st)],'dstrike':[(-sp-st,-sp),(-sp+st,-sp+2*st)]}.get(kind) or {'dotted':[(far,far+t)],'dash':[(far,far+t)],'dashLong':[(far,far+t)],'dotDash':[(far,far+t)],'dotDotDash':[(far,far+t)],'words':[(far,far+t)]}.get(kind,[heavy])
    n=0; worst=0
    for r in a1+a2:
        if not(r['group']=='kind' or r['group']=='font' and r['font'] in F) or 'wav' in r['name']: continue
        i,s=I[r['font']],r['size']; bands=sorted({(round(-q[3],2),round(-q[1],2)) for q in r['inks']}); own=sorted(lines(i,s,r['name']))
        assert len(bands)==len(own),(r['font'],r['name'],bands,own)
        d=max(abs(x-y) for g,o in zip(bands,own) for x,y in zip(g,o)); worst=max(worst,d); n+=1
        if d>.25: print('line off',r['font'],s,r['name'],'Word',bands,'rule',[tuple(round(v,2) for v in o) for o in own])
        ink=r['inks']; runs=[round(ink[0][2]-ink[0][0],2),round(ink[1][0]-ink[0][2],2),round(ink[1][2]-ink[1][0],2),round(ink[2][0]-ink[1][2],2)] if len(ink)>5 else []
        rows.append('\t'.join(map(str,['line',r['font'],s,i['units'],i['d'],i['up'],i['ut'],i['sp'],i['st'],i['ea'],r['name'],' '.join(f'{x}/{y}' for x,y in bands),' '.join(map(str,runs))])))
    print('lines',n,'largest difference in pt',round(worst,3))
    TABLE.write_text('''# Microsoft Word 16.0.20625 on Windows, 2027-01-01, read from its PDF export, which has a grid of 0.12 pt.
# script, font, size, units of the em, Windows ascent and descent, hhea ascent, descent and gap, size and offset of superscript, of subscript, East Asian code page; then in pt: size and rise of superscript, size and fall of subscript. Cambria at 72 pt is left out: Word answers 42.96 and 27.48, 42.96 and 6.48, which no rule explains
# line, font, size, units of the em, Windows descent, underline position and thickness, strike position and size, East Asian code page, kind; then in pt: upper/lower edge of each line below the baseline, and ink gap ink gap where it is broken
'''+'\n'.join(rows)+'\n','utf8',newline='\n')
    print(TABLE.name,len(rows),'rows')


def ask():
    for name in ("lines1", "lines2"):
        script = Path(__file__).with_suffix(".ps1")
        subprocess.run([sys.executable, "-B", str(OFFICE), "word", "300", "pwsh", "-NoProfile", "-File", str(script), "-Source", str(OUT / f"{name}.docx"), "-Target", str(OUT / f"{name}.pdf")], check=True)


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    if sys.argv[1:] == ["make"]:
        make(first, OUT / "lines1.docx")
        make(second, OUT / "lines2.docx")
    elif sys.argv[1:] == ["ask"]:
        ask()
    elif sys.argv[1:] == ["freeze"]:
        freeze()
    else:
        sys.exit(__doc__)
