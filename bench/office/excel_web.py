"""Addresses for the web, and nodes that a path selects from a document. Nothing here reaches a network."""

# One path, //a, for each of these documents.
DOCUMENTS = (
    ' <a>1</a>', '<a>1</a> ', '<?xml version="1.0"?><a>1</a>', '<?xml version="1.0" encoding="utf-8"?><a>中</a>', '<a>1</a><a>2</a>', '<a>1', 'text', '',
    '<a>&lt;b&gt;&amp;</a>', '<a>&#65;&#x42;</a>', '<a>&nbsp;</a>', '<a><![CDATA[x<y]]></a>', '<a>x<!--c-->y</a>', '<a>x<b>y</b>z</a>', '<a>  x  y  </a>', '<A>1</A>',
    '<a b=1>1</a>', '<a>1</a><!--c-->', '<a></a>', '<a> </a>', '<a>#N/A</a>', '<a>=1+1</a>', '<a>true</a>', '<a>2021-01-02</a>', '<a>1e400</a>', '<a>0x10</a>',
    '<a>+5</a>', '<a>(5)</a>', '<a>.5</a>', '<a>5.</a>', "<a>'5</a>", '<a>1 2</a>', '<a>1 1/2</a>', '<a>中</a>', '<a>12345678901234567890</a>', '<a>1.00</a>', '<a>5 </a>',
    '<a>\xa05</a>', '<!DOCTYPE a [<!ENTITY e "x">]><a>&e;</a>', '<!DOCTYPE a><a>1</a>', '<?xml version="1.0" encoding="utf-16"?><a>1</a>',
    '<?xml version="1.0" encoding="gb2312"?><a>中</a>', '<?xml version="1.1"?><a>1</a>', '<?xml version="1.0" encoding="nosuch"?><a>1</a>', '<a>1</a><?pi x?>',
    '<a xml:space="preserve"> 1 </a>', '<a>&quot;&apos;&gt;</a>', '<a>&#0;</a>', '<a>&#1;</a>', "<a b='1' b='2'/>", '<a xmlns="u" >1</a>', "<a xmlns='u'>1</a>",
    '<a b="1" xmlns="u">1</a>', '<a>TRUE </a>', '<a>12:30 PM</a>', '<a>0 3/4</a>', '<a>Jan 2021</a>', '<a>-</a>', '<a>1,2</a>',
    '<a>1,234.5%</a>', '<a>-$5</a>', '<a>€5</a>', '<a>1e5%</a>', '<a>--5</a>', '<a>1/2/21 3:00</a>', '<a>24:00</a>', '<a>1900-01-00</a>', '<a>2021-01-02T03:04:05</a>',
    '<a>#DIV/0!</a>', '<a>0.1</a>', '<a>1E-400</a>', '<a>９</a>', '<a>@x</a>', '<a>+x</a>',
)
# A document and its paths.
PATHS = (
    ('<r a="1"><b i="x">1</b><b i="y">2.50</b><c>te xt</c><c> s </c><d/><e>TRUE</e><f>1/2/2021</f><g>1E3</g><h><k>7</k><k>8</k></h><n>-3</n><p>50%</p><q>$5</q><u>007</u><v>1,234</v><w>12:30</w></r>', (
        '//b', '/r/b', '/r/b[1]', '/r/b[2]', '/r/b[last()]', '/r/b[position()<2]', '//b/@i', '/r/@a', '//c', '//d', '//e', '//f', '//g', '//h', '//h/k', '//k[.=7]',
        '//k[.>7]', '//n', '//p', '//q', '//u', '//v', '//w', '/r', '/', '//zz', 'count(//b)', 'sum(//k)', 'string(//c)', "//b[@i='y']", "//b[contains(@i,'y')]",
        "//c[starts-with(.,'te')]", '//c[string-length(.)>3]', 'name(//b)', '//b/text()', '//h/*', '//*', '//k/..', '//k/parent::h', '//b/following-sibling::c',
        '//k|//n', '//b[1]|//k[1]', '//b[', 'b', 'r/b', './r/b', '', '//b[@i]', "//b[not(@i='x')]", "//c[normalize-space(.)='s']", '//k[position() mod 2=1]', '1+1',
        'true()', "'abc'", '//b[1]/@i', '//@*', '//h/node()', '//b[i', '//k[2]', '(//b)[2]', '//r/descendant::k', "//b[.='1' and @i='x']",
        "//b[translate(@i,'x','z')='z']", "//c[substring(.,1,2)='te']", "//b[lower-case(@i)='x']", '//k[. = max(//k)]', '//comment()', '//processing-instruction()',
        'string-length(//c)', "concat('a','b')", 'boolean(//b)', 'number(//k)', '//b[number(.)>1]', '//ancestor::r', '//k[ancestor::r]', "id('x')", '//b[sum(//k)=15]',
        '//b[round(.)=3]', '//b[floor(.)=2]', '//c[1]/text()', '$x', '//x:b', 'local-name(//b)', "//*[local-name()='b']", "//*[name()='k']",
    )),
    ('<a>1</a>', (
        '//a', '/', '//', '', '.', '..', '//a/', '//a//', 'a b', '//a]', 'a[', '//a[]', "//a['", '@', '//@', 'a|', '|a', '(//a', '//a)', '$a', '//a[1', '-1', '//a or 1',
        '//a and //a', '//a = 1', '//a + 1', '"x"', 'true()', '//a[true]', '//a[.=1]', '//a[foo()]', '//a[foo(1)]/b', '//b[foo()]', '//a[text(1)]', '//a[count()]',
        '//a[count(1)]', '//a[not()]', '//a[concat("a")]', '//a[substring("a")]', '//a[position(1)]', '//a[string(.,.)]', '//a[sum(1)]', '//a[lang()]', '//a[lang(1)]',
        '//a[key("a","b")]', '//a[current()]', '//a[processing-instruction(x)]', '//a[1|2]', '//a["x"|.]', '//a[(.)[1]]', '//a[string(.)[1]]', '//a["a"[1]]',
        '//a[id("x")/a]', '//a[.>"0"]', '//a[. > 0]', '//a[1<2<3]', '//a[3>2>1]', '//a[1=1=1]', '//a[- - 1=1]', '//a[--1=1]', '//a[.=.1+.9]', '//a[1.=1]', '//a[1.5.5]',
        '//a[.5=0.5]', '//a [ 1 ]', '// a', '/ a', '/ / a', 'child :: a', 'child:: a', '//a[ not ( b ) ]', 'descendant-or-self::a', '//a/namespace::node()',
        '//a/attribute::node()', 'div', '//a[div]', '//a[div div div=1]', '//a[* * *]', '//a[*]', '//a[2mod 2=0]', '//a[2 mod2=0]', '//a[2 mod 2=0]', '//a[1or 1]',
        '//a[.and .]', '//a["a"and"b"]', 'following::a', 'foo::a', '//a[string-length()=1]', '//a[normalize-space()=1]', '//a[number()=1]', '//a[name()="a"]',
        '//a[local-name()="a"]', '//a[string()="1"]', '//a[namespace-uri()=""]', '//a["é"="é"]', '//a["𝄞"="𝄞"]',
    )),
    ('<a xmlns="u">1</a>', (
        '//a', '//*', "//*[local-name()='a']",
    )),
    ('<x:a xmlns:x="u">1</x:a>', (
        '//a', '//x:a',
    )),
    ('<t><s>a</s><s>b</s><s>a</s></t>', (
        '//s[not(preceding::*=.)]', '//s[following::*=.]',
    )),
    ('<t><s>a</s><s>b</s></t>', (
        "//s[preceding::s[1]='a']",
    )),
    ('<r><a xmlns="u">1</a></r>', (
        '//a', "//*[local-name()='a']", "//*[namespace-uri()='u']",
    )),
    ('<r xmlns:x="u"><x:a>1</x:a></r>', (
        '//x:a', '//a', '//x:*', '//*',
    )),
    ('<r><x:a xmlns:x="u">1</x:a></r>', (
        '//x:a', '//a',
    )),
    ('<r xmlns="u"><b xmlns="">1</b><c>2</c></r>', (
        '//b', '//c', '/r/c', '/r', '/*/*', '//*[.=1]', '//*[local-name()="c"]',
    )),
    ('<r xmlns="u" xmlns:x="v"><c x:k="3" k="4">2</c></r>', (
        '//@k', '//@x:k', '//c[@x:k]', '//@*', '//namespace::*',
    )),
    ('<r xmlns:x="u" xmlns:y="u"><y:a>1</y:a></r>', (
        '//x:a',
    )),
    ('<r><c> s  t </c><c>s t</c><d> <e>1</e> </d><m>x<n>y</n>z</m></r>', (
        "//c[.=' s  t ']", "//c[.='s t']", "//c[.='s  t']", "//d[.='1']", "//m[.='xyz']", "//m[.='xz']", '//c[string-length()=6]', '//c[string-length()=4]', '//d/text()',
        '//d[count(node())=1]', "//m[text()='z']", "//m[text()='x']", '//m/text()[1]', '//m[count(text())=2]',
    )),
    ('<t><s>1</s><s>2</s><s>3</s><s>4</s><u>5</u></t>', (
        '//s[4]/preceding-sibling::s[1]', '//s[4]/preceding-sibling::s', '(//s[4]/preceding-sibling::s)[1]', '//u/preceding::*[2]', '//u/preceding::s[last()]',
        '//s[position()=last()-1]', '//s[.>1][.<4]', '//s[.>1][1]', '//s[last()>3]', '//s[position()>1 and position()<4]', '//s[1=1]', "//s['']", "//s['a']", '//s[0]',
        '//s[1.5]', '//s[-1]', '//u|//s', '//s[2]|//s[1]', '//s[. div 2 = 1]', '//s[. mod 2 = 0]', '//s[.-1=1]', '//s[.+1=3]', '//s[-.<-3]',
        '//s[count(preceding-sibling::*)=2]', "//s[string(.)='2']", "//s[number('x')=number('x')]", '//s[ceiling(. div 2)=1]', '//s[round(-1.5)=-1]',
        '//s[round(-2.5)=-2]', '//s[sum(//zz)=0]', '//s[boolean(//zz)]', '//s[not(//zz)]', '//s[.=//u - 1]', '//s[. != //s]', '//s[//s = .]', "//s[. = '1' or . = '3']",
        '//s[true()]', '//s[false()]', "//s[concat(.,'x')='2x']", "//s[substring('12345',2,1)=.]", "//s[substring('12345',1.5,2.6)='234']",
        "//s[substring('12345',0,3)='12']", "//s[substring-before('1/2','/')=.]", "//s[substring-after('1/2','/')=.]", "//s[translate('abc','abc','12')='12']",
        "//s[lang('en')]", '/t/s[3]/self::s', '//s[3]/self::u', '/t/child::s[2]', '/t/*[5]', '/descendant::s[2]', '//s[2]/..', '//s[2]/../u',
        '//s[2]/following-sibling::*[1]', '//s[2]/following::u', '/t/./s[1]', '/t//s[2]', 't', 't/s', 's', '/t/s/', '//', '//s[', '//s]', '//s[1]]', '//s [ 2 ]',
        ' //s[2] ', '//s[2] ', '//s[position ()=2]', '/ t / s[2]', 'child::t/s[2]', '//s[.=2', '//s[foo()]', '//s[count()]', "//s[contains('a')]", '//s[. = 2]/text()/..',
        "//s['2'=.]", '//s["2"=.]', '//node()[.=5]', '//*[self::u]', '//*[self::s or self::u][5]', '//s[1]/ancestor-or-self::*', '//t/descendant-or-self::u',
        '//s[div=1]', '//div', '//s[.=1e0]', '//s[. = .5+.5]', '//s[.>=3]', '//s[.<=1]', '//s[.!=1]', '(//s)[position()<3]', '(//s|//u)[last()]',
        '//s[position()=//u - 4]', "//s[id('a')]", "//s[format-number(.,'0')='2']", '//s[current()=2]', '//s[generate-id()=generate-id(//s[2])]',
        "//s[system-property('xsl:version')]", "//s[document('')]", "//s[ms:string-compare(.,'2')=0]", '//s[end()]', '//s[index()=0]', '//s[value()=2]', '//s[$and$]',
        "//s[nodeName()='s'][1]", '*', '/*', '/t/@*', '//s[1]/namespace::*', '//s[string(0.1+0.2)="0.3"]', '//s[string(0.1+0.2)="0.30000000000000004"]',
        '//s[string(1 div 3)="0.3333333333333333"]', '//s[string(1 div 3)="0.333333333333333"]', '//s[string(1 div 3)="0.33333333333333331"]',
        '//s[string(100000000000000000000)="100000000000000000000"]', '//s[string-length(string(1 div 3))=17]', '//s[string-length(string(1 div 3))=18]',
        '//s[string-length(string(1 div 3))=19]', '//s[string-length(string(1 div 3))=20]', '//s[string(1 div 0)="Infinity"]', '//s[string(-1 div 0)="-Infinity"]',
        '//s[string(0 div 0)="NaN"]', '//s[string(-0)="0"]', '//s[string(0.00000001)="0.00000001"]', '//s[string(1.50)="1.5"]',
        '//s[string(12345678901234567890)="12345678901234567000"]', '//s[string(12345678901234567890)="12345678901234567168"]',
        '//s[string(12345678901234567890)="12345678901234567890"]', '//s[string(true())="true"]', '//s[string(//s)="1"]', '//s[string(//zz)=""]',
        '//s[number("")=number("")]', '//s[number(" 2 ")=.]', '//s[number("+2")=.]', '//s[number("2.")=.]', '//s[number(".5")=0.5]', '//s[number("-2")=-.]',
        '//s[number("- 2")=-.]', '//s[number("1e0")=1]', '//s[number(true())=.]', '//s[number("2,0")=.]', '//s[number("-.5")=-0.5]', '//s[number("-")!=0]',
        '//s[substring("12345",0 div 0)=""]', '//s[substring("12345",-1 div 0)="12345"]', '//s[substring("12345",-42,1 div 0)="12345"]',
        '//s[substring("12345",-1 div 0,1 div 0)=""]', '//s[substring("12345",2)="2345"]', '//s[substring("12345",2,-1)=""]', '//s[substring("12345",2.5,1)="3"]',
        '//s[substring("12345","2",1)="2"]', '//s[substring("12345",.)="345"]', '//s[substring-after("abc","")="abc"]', '//s[substring-before("abc","")=""]',
        '//s[substring-after("abc","x")=""]', '//s[contains("abc","")]', '//s[starts-with("abc","")]', '//s[starts-with("","a")]', '//s[contains("aBc","b")]',
        '//s[translate("aabb","ab","x")="xx"]', '//s[translate("aab","aa","xy")="xxb"]', '//s[translate("abc","","x")="abc"]', '//s[normalize-space("  a  b ")="a b"]',
        '//s[normalize-space("\xa0a")="a"]', '//s[concat(1,2,3)="123"]', '//s[concat(1.0,"")="1"]', '//s[concat(.,.,.)="222"]', '//s[round(2.5)=3]', '//s[round(0.5)=1]',
        '//s[round(-0.5)=0]', '//s[round(-0.4)=0]', '//s[round("2.4")=.]', '//s[floor(-1.5)=-2]', '//s[ceiling(-1.5)=-1]', '//s[round(0 div 0)=0]', '//s[5 mod 3=2]',
        '//s[-5 mod 3=-2]', '//s[5 mod -3=2]', '//s[5.5 mod 2=1.5]', '//s[5 mod 0=0]', '//s[. mod 2=1]', '//s[1 div 0>5]', '//s[.=//s]', '//s[.!=//s]', '//s[.=//u]',
        '//s[.<//u]', '//s[//s=.]', '//s[//s=3]', '//s[//s!=3]', '//s[//s="x"]', '//s[//s=true()]', '//s[//zz=false()]', '//s[//zz=""]', '//s[//zz!=""]', '//s[.=true()]',
        '//s[true()>false()]', '//s["a"<"b"]', '//s["2"<"10"]', '//s["a"=true()]', '//s["1"=1]', '//s["1.0"=1]', '//s["1.0"="1"]', '//s[sum(//s)=10]',
        '//s[sum(//t)=12345]', '//s[count(//s|//s)=4]', '//s[count(//s|//u)=5]', '//s[last()-1]', '//s[position() mod 2=0]', '//s[position()<3][2]', '//s[2][1]',
        '//s[position()=last()]', '//s[last()][.=4]', '//s["0"]', '//s[""]', '//s[//s[2]]', '//s[(1)]', '//s[.=2 or .=3]', '//s[.>1 and .<4]', '//s[.=1 or .=2 and .=3]',
        '//s[1+1]', '//s[2*2]', '//s[6 div 3]', '//s[-(-2)]', '//s[boolean(0)]', '//s[boolean("0")]', '//s[boolean("")]', '//s[boolean(0 div 0)]', '//s[not(.=2)]',
        '//s[count(ancestor::node())=2]', '//s[count(ancestor::*)=1]', '//s[count(ancestor-or-self::node())=3]', '//s[count(following::*)=1]',
        '//s[count(/descendant::*)=6]', '//s[count(//node())=12]', '//s[count(//node())=11]', '//s[name(..)="t"]', '//s[name(/)=""]', '//s[name(//zz)=""]',
        '//s[local-name(//u)="u"]', '//s[name(.)="s"]', '//s[name("s")]', '/t/s/..//u', '/t/*[self::s][3]', '/t/*[last()]', '/t/*[last()-1]', '/t/child::node()[2]',
        '//s/following-sibling::*[last()]', '//u/preceding-sibling::*[last()]', '//u/preceding-sibling::*[position()<3]', '//s/parent::t/u', '//s/parent::x',
        '/descendant::s[last()]', '//s[1]/following::node()[2]', '//u/ancestor::t/s[1]', '//t//s[2]|//u|//s[1]', '(//s)[position()>1][1]',
        '(//s[2]|//s[3])/following-sibling::s[1]', 'id("a b")|//u', '//s[id(.)]', '//s[lang("")]', '//s[count(.//text())=1]', '//s[text()=3]', '//s[text()[1]=3]',
        '//s/text()/parent::s', '//s[count(text()/..)=1]', '//s[text()/self::text()]', '//s[text()/self::node()]', '//s[text()/following::u]',
    )),
    ('<t><s k="2"/><s k="1"/></t>', (
        '//s/@k', '//s[@k=1]/@k', '//s[@k>1]/@k', '//@k[.=1]', '//@k/..', '//s[@k][2]/@k',
    )),
    ('<a><?pi x?>1</a>', (
        '//a', '//processing-instruction()',
    )),
    ('<a><!--c-->1</a>', (
        '//comment()',
    )),
    ('<a xml:lang="en"><b>1</b></a>', (
        "//b[lang('en')]", '//@xml:lang',
    )),
    ('<a k=" x  y "/>', (
        '//@k',
    )),
    ('<a k=" 5 "/>', (
        '//@k',
    )),
    ('<a k=""/>', (
        '//@k',
    )),
    ('<a:b>1</a:b>', (
        '//b',
    )),
    ('<r xmlns="u"><c>2</c></r>', (
        '//c', '/r/c', '//r/c', "//*[local-name()='c']", '/r',
    )),
    ('<r xmlns="u">3<c>2</c></r>', (
        '//r', '/r', '/*', '//c',
    )),
    ('<r xmlns="u" xmlns:x="v"><c>2</c></r>', (
        '//c', '//x:c',
    )),
    ('<r xmlns:x="v" xmlns="u"><c>2</c></r>', (
        '//c',
    )),
    ('<r xmlns="u" k="5"/>', (
        '//r/@k', '/r/@k',
    )),
    ('<r><c xmlns="u">2</c><c>3</c></r>', (
        '//c',
    )),
    ('<a xmlns="u"><a>1</a></a>', (
        '//a', '//a/a',
    )),
    ('<a xmlns="http://www.w3.org/2005/Atom"><t>1</t></a>', (
        '//t', '//a/t',
    )),
    ('<x:r xmlns:x="u"><x:c>1</x:c><c>2</c></x:r>', (
        '//x:c', '//c', '/x:r/c',
    )),
    ('<r><x:a xmlns:x="u">1</x:a><x:a xmlns:x="w">2</x:a></r>', (
        '//x:a',
    )),
    ('<r><y:a xmlns:y="u">1</y:a><z:b xmlns:z="u">2</z:b></r>', (
        '//y:b', '//z:a', '//z:b',
    )),
    ('<d> <e>1</e> </d>', (
        '/d/e[count(../node())=0]', '/d/e[count(../text())=0]', '/d/e[string-length(..)=0]', '/d/e[count(../node())=1]', '/d/e[count(../text())=1]',
        '/d/e[string-length(..)=1]', '/d/e[count(../node())=2]', '/d/e[count(../text())=2]', '/d/e[string-length(..)=2]', '/d/e[count(../node())=3]',
        '/d/e[count(../text())=3]', '/d/e[string-length(..)=3]', "/d/e[..=' 1']", "/d/e[..='1 ']", "/d/e[..=' 1 ']", '/d/node()', '/d/text()', '/d/node()[1]',
        '/d/node()[2]', '/d/node()[3]',
    )),
    ('<d>\xa0<e>1</e></d>', (
        '/d/e[count(../node())=2]',
    )),
    ('<d>x <e>1</e> <f>2</f> y</d>', (
        '/d/e[count(../node())=3]', '/d/e[string-length(..)=6]', '/d/e[count(../node())=4]', '/d/e[string-length(..)=7]', '/d/e[count(../node())=5]',
        '/d/e[string-length(..)=8]', '/d', "/d/e[..='x 1 2 y']", "/d/e[..='x12 y']",
    )),
    ('<d> <e> </e> </d>', (
        '//e[string-length(.)=1]', '//e[string-length(.)=0]', '//e[count(node())=1]',
    )),
    ('<d xml:space="preserve"> <e>1</e> </d>', (
        '//e[count(../node())=3]',
    )),
    ('<r xmlns="u" k="7"><c k="4">2</c><c>3<d>5</d></c></r>', (
        '//c', '//c[1]', '//c[2]', '//c[@k]', '//c[@k="4"]', '//c[d]', '//c[d=5]', '//c[.="2"]', '//r[c]', '//r[c]/c', '/r/c[1]', '/r/c[last()]', 'child::r',
        '/child::r/child::c', '//r/child::c[@k]', '/r/descendant::c', '//c/..', '//d/parent::c', '//d/ancestor::r', '//c|//d', '//c | //d', '//r/c/d', '//r//d',
        '//c[count(d)=1]', '//c[not(d)]', '//c[d and not(@k)]', '//c[@k or d]', '//c[position()=1]', '//c[contains(.,"2")]', '//c[name()="c"]', '//c[local-name()="c"]',
        '//c[namespace-uri()="u"]', '//*[name()="c"]', '//*[self::c]', '//c[following-sibling::c]', '//c[../@k]', '//c[../c]', '//c[/r]', '//c[//d]', '//c[@*]', '//c[*]',
        '//c[text()]', '//c[string-length(d)=1]', '//c[sum(d)=5]', '(//c)[2]', '(//c)[1]/@k', '//c/@k', '/r/@k', '//@k', '*', 'r', 'r/c', './r', './/c', '//*',
        '//c[d div 5=1]', '//c[d*1=5]', '//c[d mod 3=2]', '//c["d"]', '//c[.=//c[1]]', 'id("x")|//c',
    )),
    ('<r xmlns="u" xmlns:x="v"><c x:k="3" k="4">2</c><x:c>6</x:c><x:c k="1"><c>8</c></x:c></r>', (
        '//c', '//x:c', '//c[@x:k]', '//c[@k]', '//c[@k=4]', '//c/@x:k', '//c/@k', '//x:c/c', '//x:c[c]', '//x:c[@k]', '//c[../x:c]', '/r/x:c', '/r/c', '//c|//x:c',
        '//x:*', '//*[@x:k]', '/r/*[@x:k]', '//r[x:c]', '//c[1]', '//c[.=2]',
    )),
    ('<r xmlns:x="v"><c x:k="3" k="4">2</c><x:c>6</x:c></r>', (
        '//c[@x:k]', '//c[@k]', '//c[@x:k=3]', '//r[x:c]/c', '//c[../x:c]', '//*[@x:k]', '//c/@x:k',
    )),
    ('<r xmlns=""><b>1</b></r>', (
        '//b',
    )),
    ('<r><b xmlns="">1</b></r>', (
        '//b',
    )),
    ('<r xmlns="u"><b xmlns="u">1</b></r>', (
        '//b', '/r/b',
    )),
    ('<r xmlns="u"><b xmlns="v">1</b><c>2</c></r>', (
        '//b', '//c', '/r', '/r/c', '/*/*', '//*',
    )),
    ('<r><b xmlns="u">1</b><b>2</b><x xmlns="v">3</x></r>', (
        '//b', '//x', '/r/b', '/*/*',
    )),
    ('<r><x:a xmlns:x="u">1</x:a><x:a xmlns:x="w">2</x:a><b>3</b></r>', (
        '//b', '//*', '/r/b', '//x:a[1]', '/r/x:a',
    )),
    ('<r><x:a xmlns:x="w">2</x:a><x:a xmlns:x="u">1</x:a><b>3</b></r>', (
        '//b', '//x:a',
    )),
    ('<r><x:a xmlns:x="u">1</x:a><x:a xmlns:x="u">2</x:a><b>3</b></r>', (
        '//b', '//x:a',
    )),
    ('<r xmlns:x="u"><x:a xmlns:x="w">2</x:a><x:b>1</x:b></r>', (
        '//x:a', '//x:b', '//*[local-name()="a"]',
    )),
    ('<r xmlns:x="u"><p><x:a>1</x:a></p><q xmlns:x="w"><x:a>2</x:a></q></r>', (
        '//x:a', '//p', '//q/*',
    )),
    ('<r xmlns:x="u"><y:a xmlns:y="u">1</y:a></r>', (
        '//x:a', '//y:a',
    )),
    ('<x:r xmlns:x="u" xmlns="u"><c>1</c><x:c>2</x:c></x:r>', (
        '//c', '//x:c', '/r/c',
    )),
    ('<x:r xmlns:x="u" xmlns="v"><c>1</c><x:c>2</x:c></x:r>', (
        '//c', '//x:c', '/x:r/c',
    )),
    ('<a><xml:b>1</xml:b><c xml:lang="en">2</c></a>', (
        '//xml:b', '//@xml:lang', '//c[@xml:lang="en"]', '//c[lang("en")]',
    )),
    ('<r xmlns="u"><c xml:lang="en">2</c></r>', (
        '//c[lang("en")]', '//c[@xml:lang]',
    )),
    ('<r xmlns="u" k="7">9<c k="4">2</c><c k="a:b">3<d>5</d></c></r>', (
        'r', '*', './r', '/r', ' r', ' /r', '/ r', '// c', '//c [1]', 'child::r', '/child::r', '/child::*', '(r)', '(/r)', '(//c)', '( //c)', 'r|r/c', '/r|/r/c',
        '/r/c|r/c', '/r/c|r', 'c|/r', '//c[@k="a:b"]', '//c[.!="("]', '//c[.!="x"]', '//c[.!="x/y"]', '//c[.!="/"]', '//c[1]/../c[2]', '//c[../c=2]', '//c[@k][1]',
        '//c[@k=4 or @k=5]', '//c[1 div 1]', '//c[2 - 1]', '//c[-1+2]', '//c[d=5 or 1=1]', '//c[d=5 or 1=2]', '//c[d or ../c]', '//c[(1)]', '//c[(1=1)]', '//c[1][1=1]',
        '//c/self::c', '//c/.', '//c/./d', '//c//d', '//d/..', '//d/../../c', '//d/../@k', '//c/text()', '/descendant-or-self::node()/c', '/node()/c', '//node()/c',
        '//*/c', '//*/d', '/*/*', '/r/*', '//c[*=5]', '//*[c]', '//*[../c]', '//*[c=2]', '//*[c=2]/c', '//*[c[1]]', '//c[1]|//d[1]', '//c[1] | r', '//c[not(../x)]',
        '//*[not(c)]', '//*[count(c)=0]', '//*[count(./c)=2]', '//*[count(./c)=0]', '//*[count(../c)=2]', '//*[(./c)]', '//c[//c[last()]]', '//c[../c[last()]]',
        '//c[last()]/d', '//c[last()]/../c[1]', '//x', 'c', '//C', '//c-d', '//*[string-length("x/y")=3]/@k', '//*[string-length("x/y")=4]/@k',
        '//*[string-length("x/y")=5]/@k', '//*[string-length("x/y")=6]/@k', '//*[string-length("x/y")=7]/@k', '//*[string-length("x/y")=8]/@k',
        '//*[string-length("x/y")=9]/@k', '//*[string-length("x/y")=10]/@k', '//*[string-length("x/y")=11]/@k', '//*[string-length("x/y")=12]/@k',
        '//*[string-length("x/y")=13]/@k', '//*[string-length("x/y")=14]/@k', '//*[string-length("x/y")=15]/@k', '//*[string-length("/y")=3]/@k',
        '//*[string-length("x/")=2]/@k', '//*[string-length("/y")=4]/@k', '//*[string-length("x/")=3]/@k', '//*[string-length("/y")=5]/@k',
        '//*[string-length("x/")=4]/@k', '//*[string-length("/y")=6]/@k', '//*[string-length("x/")=5]/@k', '//*[string-length("/y")=7]/@k',
        '//*[string-length("x/")=6]/@k', '//*[string-length("/y")=8]/@k', '//*[string-length("x/")=7]/@k', '//*[string-length("/y")=9]/@k',
        '//*[string-length("x/")=8]/@k', '//*[string-length("/y")=10]/@k', '//*[string-length("x/")=9]/@k', '//*[string-length("/y")=11]/@k',
        '//*[string-length("x/")=10]/@k', '//*[substring-after("x/y:z",":")="z"]/@k', '//*[contains("x/y",":")]/@k', '//*[contains("x/y",":y")]/@k',
        '//*[contains("x/ y",":y")]/@k', '//*[contains("x/ y",": y")]/@k', '//*[contains("x/1",":1")]/@k', '//*[contains("x/é",":é")]/@k', '//*[contains("x/_",":_")]/@k',
        '//*[contains("x/-",":-")]/@k', '//*[contains("x/@k",":")]/@k', '//*[contains("x/.",":")]/@k', '//*[contains("x/*",":")]/@k', '//*[contains("x/y","ns")]/@k',
        '//*[contains("x/y","default")]/@k', '//*[contains("x/y","xl")]/@k', '//*[contains("x/y","x:")]/@k', '//*[contains("x/","/:")]/@k',
        '//*[contains("a b/c",":b")]/@k', '//*[starts-with("y",":")]/@k', '//*[string-length("x/")=12]/@k', '//*[string-length("x/")=22]/@k',
        '//*[string-length("x/ y")=4]/@k', '//*[string-length("x/ y")=14]/@k', '//*[string-length("x/ y")=24]/@k', '//*[string-length("x/ ")=3]/@k',
        '//*[string-length("x/ ")=13]/@k', '//*[string-length("x/ ")=23]/@k', '//*[string-length("x/1")=3]/@k', '//*[string-length("x/1")=13]/@k',
        '//*[string-length("x/1")=23]/@k', '//*[string-length("x/@k")=4]/@k', '//*[string-length("x/@k")=14]/@k', '//*[string-length("x/@k")=24]/@k',
        '//*[string-length("x/.")=3]/@k', '//*[string-length("x/.")=13]/@k', '//*[string-length("x/.")=23]/@k', '//*[string-length("x/..")=4]/@k',
        '//*[string-length("x/..")=14]/@k', '//*[string-length("x/..")=24]/@k', '//*[string-length("x/*")=3]/@k', '//*[string-length("x/*")=13]/@k',
        '//*[string-length("x/*")=23]/@k', '//*[string-length("x/-")=3]/@k', '//*[string-length("x/-")=13]/@k', '//*[string-length("x/-")=23]/@k',
        '//*[string-length("x/é")=3]/@k', '//*[string-length("x/é")=13]/@k', '//*[string-length("x/é")=23]/@k', '//*[string-length("x/$")=3]/@k',
        '//*[string-length("x/$")=13]/@k', '//*[string-length("x/$")=23]/@k', '//*[string-length("x/[")=3]/@k', '//*[string-length("x/[")=13]/@k',
        '//*[string-length("x/[")=23]/@k', '//*[string-length("x/|")=3]/@k', '//*[string-length("x/|")=13]/@k', '//*[string-length("x/|")=23]/@k',
        '//*[string-length("x/\'")=3]/@k', '//*[string-length("x/\'")=13]/@k', '//*[string-length("x/\'")=23]/@k', '//*[string-length("x//y")=4]/@k',
        '//*[string-length("x//y")=14]/@k', '//*[string-length("x//y")=24]/@k', '//*[string-length("/")=1]/@k', '//*[string-length("/")=11]/@k',
        '//*[string-length("/")=21]/@k', '//*[string-length("x/y/z")=5]/@k', '//*[string-length("x/y/z")=15]/@k', '//*[string-length("x/y/z")=25]/@k',
        '//*[string-length("x/.y")=4]/@k', '//*[string-length("x/.y")=14]/@k', '//*[string-length("x/.y")=24]/@k', '//*[string-length("x/=")=3]/@k',
        '//*[string-length("x/=")=13]/@k', '//*[string-length("x/=")=23]/@k', '//*[string-length("x/#")=3]/@k', '//*[string-length("x/#")=13]/@k',
        '//*[string-length("x/#")=23]/@k', '//*[string-length("x/,")=3]/@k', '//*[string-length("x/,")=13]/@k', '//*[string-length("x/,")=23]/@k',
        '//*[string-length("x/]")=3]/@k', '//*[string-length("x/]")=13]/@k', '//*[string-length("x/]")=23]/@k', '//*[string-length("x/+")=3]/@k',
        '//*[string-length("x/+")=13]/@k', '//*[string-length("x/+")=23]/@k', '//*[string-length("x/)")=3]/@k', '//*[string-length("x/)")=13]/@k',
        '//*[string-length("x/)")=23]/@k', "//*[string-length('x/')=12]/@k", "//*[string-length('x/')=2]/@k",
        '//*[starts-with(substring-after("x/y","x/"),"xldefault")]/@k', '//*[substring("x/y",3,9)="xldefault"]/@k', '//xldefault:c',
    )),
    ('<r xmlns="u"><_c>1</_c><é>2</é><c-d>3</c-d><c.d>4</c.d><中>5</中><div>6</div><c1>7</c1></r>', (
        '//_c', '//é', '//c-d', '//c.d', '//中', '//div', '//c1', 'r/_c', '//_c|//é',
    )),
    ('<r><c xml:lang="en">2</c></r>', (
        '//c', '//c[@xml:lang="en"]', '//@xml:lang', '//c[lang("en")]',
    )),
    ('<r><xml:b>1</xml:b><c>2</c></r>', (
        '//c', '//*[1]',
    )),
    ('<r xmlns:xml="http://www.w3.org/XML/1998/namespace"><c xml:lang="en">2</c></r>', (
        '//c', '//@xml:lang',
    )),
    ('<r><c xml:space="preserve"> 2 </c></r>', (
        '//c', '//@xml:space', '//c[@xml:space]', '//c[@*]', '//@*',
    )),
    ('<r xmlns="">1<b>2</b></r>', (
        '/r', '/*', '//b', '//*', '//@k', '//*[count(./b)=0]', '//*[not(./b)]', '/r|/*', '//*[string-length("x/y")=13]', '//*[string-length("x/y")=3]', '//*[b]',
        '//*[self::r]', '//self::b', '//xldefault:b', '/child::r',
    )),
    ('<r>1<b xmlns="">2</b></r>', (
        '/r', '//b',
    )),
    ('<r>1<b xmlns="u">2</b><c xmlns="">3</c></r>', (
        '/r', '//c', '//*',
    )),
    ('<r>1<b xmlns="u">2</b></r>', (
        '/r', '//*',
    )),
    ('<r>1<b xmlns="u"><c xmlns="">3</c></b></r>', (
        '/r', '//c',
    )),
    ('<x:r xmlns:x="u">1<c xmlns="">2</c><c xmlns="u">3</c></x:r>', (
        '//c', '/x:r',
    )),
    ('<x:r xmlns:x="u">1<c xmlns="u">3</c></x:r>', (
        '//c', '/x:r', '//x:c',
    )),
    ('<r xmlns="&#117;"><c>2</c></r>', (
        '//c',
    )),
    ('<r xmlns="u&amp;v"><c>2</c></r>', (
        '//c',
    )),
    ('<r xmlns="u\'v"><c>2</c></r>', (
        '//c',
    )),
    ('<r xmlns=\'u"v\'><c>2</c></r>', (
        '//c', '/*/*',
    )),
    ('<r xmlns:x="u v"><x:c>2</x:c></r>', (
        '//x:c',
    )),
    ('<r xmlns="u v"><c>2</c></r>', (
        '//c',
    )),
    ('<r xmlns=" u "><c>2</c></r>', (
        '//c',
    )),
    ('<r xmlns="u"><c>2</c><d xmlns="U">3</d></r>', (
        '//c',
    )),
    ('<r xmlns:a="u" xmlns:b="v"><a:c>1</a:c><b:c>2</b:c></r>', (
        '//a:c|//b:c', '//a:c[1]', '//*[self::a:c]',
    )),
    ('<r xmlns:x="u&amp;v">1<b>2</b><x:c>3</x:c></r>', (
        '//b', '/*', '//x:c',
    )),
    ('<r xmlns:x="u\'v">1<b>2</b><x:c>3</x:c></r>', (
        '//b', '/*', '//x:c',
    )),
    ('<r xmlns:x="u&lt;v">1</r>', (
        '/r',
    )),
    ('<r xmlns="u&amp;v">1</r>', (
        '/*',
    )),
    ('<r xmlns="u&gt;v"><c>1</c></r>', (
        '//c', '/*/*',
    )),
    ('<r xmlns="u&amp;amp;v"><c>1</c></r>', (
        '//c', '/*/*',
    )),
    ('<r xmlns:x="u"><b xmlns:x="v"/>1</r>', (
        '/r',
    )),
    ('<r><xml:b/>1</r>', (
        '/r',
    )),
    ('<r xmlns:xldefault="w" xmlns="u"><c>1</c></r>', (
        '//c', '/*/*',
    )),
    ('<r xmlns:xldefault="w"><c>1</c></r>', (
        '//c',
    )),
    ('<a>𝄞</a>', (
        '//a[string-length(.)=2]', '//a[string-length(.)=1]',
    )),
    ('<a>𝄞b</a>', (
        '//a[substring(.,2,1)="b"]', '//a[substring(.,3,1)="b"]',
    )),
    ('<r a="1" b="x y" c="3"><i a="2">p<!--note-->q<?go now?></i><i>w<![CDATA[ & ]]>z</i></r>', (
        '//i', '//i[text()="p"]', '//i[text()="q"]', '//i[text()="w & z"]', '//i[count(text())=1]', '//i[count(text())=2]', '//i[count(node())=4]',
        '//i[count(node())=3]', '//i[count(node())=1]', '//i[comment()]', '//i[comment()="note"]', '//i[string(comment())="note"]', '//i[processing-instruction()]',
        '//i[processing-instruction("go")]', '//i[processing-instruction("no")]', '//i[processing-instruction()="now"]', '//i[name(processing-instruction())="go"]',
        '//i[local-name(processing-instruction())="go"]', '//i[name(comment())=""]', '//i[string(.)="pq"]', '/r/@*', '/r/@*[2]', '/r/@*[last()]', '/r/@*[name()="c"]',
        '/r/@*[.>1]', '//@a', '//@a[.=2]', '//@a/..', '//@a/../i', '//@*[local-name()="a"]', '//@a/parent::i', '//@a/self::node()', '//@a/self::a', '//@a/self::*',
        '//@a/ancestor::r/@b', '//@a/following::i', '//@a/preceding::i', '//@a/descendant-or-self::node()', '//@a/child::node()', '//@a/@a', '//@a/following-sibling::*',
        '//i/attribute::a', '//i/attribute::*', '//i[@a]', '//i[not(@a)]', '//i[@a=2]/@a', '//i[@*]', '//i[@a="2"]|/r/@c', '/r/@c|/r/@a', '/r/@b|//i',
        '//@b[contains(.," ")]', '//@node()', '//@text()', '//i[@z=""]', '//i[string(@z)=""]', '/r/@a=1', '//i[../@a=1]',
    )),
    ('<r xmlns:p="u" xmlns:q="v" p:k="1" q:k="2" k="3"><p:a>4</p:a><q:a>5</q:a><a>6</a></r>', (
        '//p:a', '//q:a', '//a', '//p:*', '//*[local-name()="a"]', '//*[name()="p:a"]', '//*[name()="a"]', '//*[namespace-uri()="u"]', '//*[namespace-uri()=""]', '/r/@k',
        '/r/@p:k', '/r/@q:k', '/r/@p:*', '/r/@*', '/r/@*[name()="q:k"]', '/r/@*[local-name()="k"]', '/r/@*[namespace-uri()="v"]', '//z:a', '//p:a|//q:a',
        '/r/namespace::*', '/r/namespace::p', '/r/namespace::xml', '/r/namespace::*[name()="p"]', '/r/namespace::node()[2]', '/r/namespace::p/..', '//p:a/namespace::*',
        '/r/namespace::p|/r/@k', '//a/namespace::q', '//p:a[1]', '//p:a[//q:a]', '//p:a/following-sibling::q:a',
    )),
    ('<r><a>1</a></r>', (
        '//a[(((((1)))))]', '//a[((((((((((((((((((((1))))))))))))))))))))]', '//a[((((((((((((((((((((((((((((((((((((((((1))))))))))))))))))))))))))))))))))))))))]',
        '//a[--1=1]', '//a[---1=1]', '//a[----1=1]',
        '//a[1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1][1]',
        '/r/a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a/../a',
        '//a[//a[//a[//a[//a[1]]]]]',
    )),
)
WRITTEN = (
    '=FILTERXML("<a>1</a>","//a["&REPT("(",61)&"1"&REPT(")",61)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",61)&REPT("]",61))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",64)&"1"&REPT(")",64)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",64)&REPT("]",64))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",67)&"1"&REPT(")",67)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",67)&REPT("]",67))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",70)&"1"&REPT(")",70)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",70)&REPT("]",70))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",73)&"1"&REPT(")",73)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",73)&REPT("]",73))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",76)&"1"&REPT(")",76)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",76)&REPT("]",76))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",79)&"1"&REPT(")",79)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",79)&REPT("]",79))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",82)&"1"&REPT(")",82)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",82)&REPT("]",82))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",85)&"1"&REPT(")",85)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",85)&REPT("]",85))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",88)&"1"&REPT(")",88)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",88)&REPT("]",88))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",91)&"1"&REPT(")",91)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",91)&REPT("]",91))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",94)&"1"&REPT(")",94)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",94)&REPT("]",94))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",97)&"1"&REPT(")",97)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",97)&REPT("]",97))',
    '=FILTERXML("<a>1</a>","//a["&REPT("not(",61)&"1"&REPT(")",61)&"]")', '=FILTERXML("<a>1</a>","//a["&REPT("(",61)&"//a"&REPT(")",61)&"]")',
    '=FILTERXML("<a>1</a>",REPT("(",61)&"//a"&REPT(")",61))', '=FILTERXML("<a>1</a>","//a["&REPT("(1+",61)&"0"&REPT(")",61)&">0]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("string(",61)&"1"&REPT(")",61)&"]")', '=FILTERXML("<a>1</a>","//a["&REPT("not(",64)&"1"&REPT(")",64)&"]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",64)&"//a"&REPT(")",64)&"]")', '=FILTERXML("<a>1</a>",REPT("(",64)&"//a"&REPT(")",64))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(1+",64)&"0"&REPT(")",64)&">0]")', '=FILTERXML("<a>1</a>","//a["&REPT("string(",64)&"1"&REPT(")",64)&"]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("not(",70)&"1"&REPT(")",70)&"]")', '=FILTERXML("<a>1</a>","//a["&REPT("(",70)&"//a"&REPT(")",70)&"]")',
    '=FILTERXML("<a>1</a>",REPT("(",70)&"//a"&REPT(")",70))', '=FILTERXML("<a>1</a>","//a["&REPT("(1+",70)&"0"&REPT(")",70)&">0]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("string(",70)&"1"&REPT(")",70)&"]")', '=FILTERXML("<a>1</a>","//a["&REPT("not(",80)&"1"&REPT(")",80)&"]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",80)&"//a"&REPT(")",80)&"]")', '=FILTERXML("<a>1</a>",REPT("(",80)&"//a"&REPT(")",80))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(1+",80)&"0"&REPT(")",80)&">0]")', '=FILTERXML("<a>1</a>","//a["&REPT("string(",80)&"1"&REPT(")",80)&"]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("not(",90)&"1"&REPT(")",90)&"]")', '=FILTERXML("<a>1</a>","//a["&REPT("(",90)&"//a"&REPT(")",90)&"]")',
    '=FILTERXML("<a>1</a>",REPT("(",90)&"//a"&REPT(")",90))', '=FILTERXML("<a>1</a>","//a["&REPT("(1+",90)&"0"&REPT(")",90)&">0]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("string(",90)&"1"&REPT(")",90)&"]")', '=FILTERXML("<a>1</a>","//a["&REPT("not(",98)&"1"&REPT(")",98)&"]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",98)&"//a"&REPT(")",98)&"]")', '=FILTERXML("<a>1</a>",REPT("(",98)&"//a"&REPT(")",98))',
    '=FILTERXML("<a>1</a>","//a["&REPT("(1+",98)&"0"&REPT(")",98)&">0]")', '=FILTERXML("<a>1</a>","//a["&REPT("string(",98)&"1"&REPT(")",98)&"]")',
    '=FILTERXML("<d>x <e>1</e> <f>2</f> y</d>","/d")', '=FILTERXML("<d> x<e>1</e>  y  </d>","/d")', '=FILTERXML("<d>a b <e/> c</d>","/d")',
    '=FILTERXML("<d>a<![CDATA[ b ]]>c</d>","/d")', '=FILTERXML("<d>a <!--x--> c</d>","/d")', '=FILTERXML("<d>a&#32;<e/>c</d>","/d")',
    '=FILTERXML("<d>a<![CDATA[ ]]><e/>c</d>","/d")', '=FILTERXML("<d xml:space=""preserve"">a <e/> c</d>","/d")',
    '=FILTERXML("<d>a <b xml:space=""preserve""> b </b> c</d>","/d")', '=FILTERXML("<d>a"&CHAR(10)&"<e/>"&CHAR(10)&"c</d>","/d")', '=FILTERXML("<d>1 <e/> 2</d>","/d")',
    '=LEN(FILTERXML("<d> a  b <e/></d>","/d"))',
    '=FILTERXML("<r xmlns=""u""><c>2</c></r>","//c[.!=""x"&CHAR(9)&"/y""]")',
    '=NOSUCH("a")', '=FILTERXML("<a>"&CHAR(10)&"x"&CHAR(10)&"</a>","//a")', '=FILTERXML("<a>"&CHAR(9)&"5</a>","//a")', '=FILTERXML(5,"//a")', '=FILTERXML(#N/A,"//a")',
    '=FILTERXML("<a>1</a>",#DIV/0!)', '=FILTERXML("<a>1</a>",5)', '=FILTERXML({"<a>1</a>","<a>2</a>"},"//a")', '=FILTERXML("<a><b>1</b><b>2</b></a>",{"//b","//a"})',
    '=FILTERXML("<a><b>1</b><b>2</b></a>","//b")+1', '=TYPE(FILTERXML("<a>1</a>","//a"))', '=SUM(FILTERXML("<a><b>1</b><b>2</b></a>","//b"))',
    '=ROWS(FILTERXML("<a>"&REPT("<b>1</b>",2000)&"</a>","//b"))', '=FILTERXML("<a>1</a>",)', '=FILTERXML(,"//a")', '=ISREF(FILTERXML("<a>1</a>","//a"))',
    '=ISBLANK(FILTERXML("<a/>","//a"))', '=LEN(FILTERXML("<a/>","//a"))', '=FILTERXML("<t><s>"&SUBSTITUTE("a,b,3",",","</s><s>")&"</s></t>","//s")',
    '=FILTERXML("<t><s>"&SUBSTITUTE("a,b,3",",","</s><s>")&"</s></t>","//s[.*0=0]")',
    '=FILTERXML("<t><s>"&SUBSTITUTE("a,b,3",",","</s><s>")&"</s></t>","//s[not(.*0=0)]")', '=LEN(FILTERXML("<a>"&REPT("x",32760)&"</a>","//a"))',
    '=LEN(FILTERXML("<a k="""&REPT("x",1000)&"""/>","//@k"))', '=FILTERXML("<a>1</a>","//a"&REPT("[1]",300))', '=FILTERXML("<a>1</a>","//a"&REPT("[1]",340))',
    '=FILTERXML("<a>1</a>","//a"&REPT("[1]",400))', '=FILTERXML("<a k="""&CHAR(10)&"x""/>","//@k")', '=FILTERXML(REPT("<a>",300)&"1"&REPT("</a>",300),"//a[not(a)]")',
    '=FILTERXML(REPT("<a>",1000)&"1"&REPT("</a>",1000),"//a[not(a)]")', '=FILTERXML("<a>1</a>",TRUE)', '=FILTERXML(TRUE,"//a")',
    '=FILTERXML("<a>"&CHAR(160)&"</a>","//a")', '=FILTERXML("<a>x"&CHAR(13)&CHAR(10)&"y</a>","//a")', '=CODE(MID(FILTERXML("<a>x"&CHAR(13)&CHAR(10)&"y</a>","//a"),2,1))',
    '=FILTERXML(REPT("<a>",200)&"1"&REPT("</a>",200),"//a[not(a)]")', '=FILTERXML(REPT("<a>",253)&"1"&REPT("</a>",253),"//a[not(a)]")',
    '=FILTERXML(REPT("<a>",254)&"1"&REPT("</a>",254),"//a[not(a)]")', '=FILTERXML(REPT("<a>",255)&"1"&REPT("</a>",255),"//a[not(a)]")',
    '=FILTERXML(REPT("<a>",256)&"1"&REPT("</a>",256),"//a[not(a)]")', '=FILTERXML(REPT("<a>",257)&"1"&REPT("</a>",257),"//a[not(a)]")',
    '=FILTERXML(REPT("<a>",260)&"1"&REPT("</a>",260),"//a[not(a)]")', '=FILTERXML("<a>1</a>",REPT(" ",1018)&"//a")', '=FILTERXML("<a>1</a>",REPT(" ",1019)&"//a")',
    '=FILTERXML("<a>1</a>",REPT(" ",1020)&"//a")', '=FILTERXML("<a>1</a>",REPT(" ",1021)&"//a")', '=FILTERXML("<a>1</a>",REPT(" ",1022)&"//a")',
    '=FILTERXML("<a>1</a>",REPT(" ",1023)&"//a")', '=LEN(FILTERXML("<a>"&REPT("x ",16000)&"</a>","//a"))',
    '=FILTERXML("<r xmlns=""u"" k=""7"">9<c k=""4"">2</c><c k=""a:b"">3<d>5</d></c></r>","//c["&REPT(" ",980)&"@k=4]")',
    '=FILTERXML("<r xmlns=""u"" k=""7"">9<c k=""4"">2</c><c k=""a:b"">3<d>5</d></c></r>","//c["&REPT(" ",1000)&"@k=4]")',
    '=FILTERXML("<r xmlns=""u"" k=""7"">9<c k=""4"">2</c><c k=""a:b"">3<d>5</d></c></r>","//c["&REPT(" ",1010)&"@k=4]")',
    '=FILTERXML("<r xmlns=""u"" k=""7"">9<c k=""4"">2</c><c k=""a:b"">3<d>5</d></c></r>","//c["&REPT(" ",1011)&"@k=4]")',
    '=FILTERXML("<r xmlns=""u"" k=""7"">9<c k=""4"">2</c><c k=""a:b"">3<d>5</d></c></r>","//c["&REPT(" ",1012)&"@k=4]")',
    '=FILTERXML(REPT("<a>",255)&"<b/>1"&REPT("</a>",255),"//a[b]")', '=FILTERXML(REPT("<a>",256)&"<b/>1"&REPT("</a>",256),"//a[b]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",60)&"1"&REPT(")",60)&"]")', '=FILTERXML("<a>1</a>","//a["&REPT("(",99)&"1"&REPT(")",99)&"]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",150)&"1"&REPT(")",150)&"]")', '=FILTERXML("<a>1</a>","//a["&REPT("(",300)&"1"&REPT(")",300)&"]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("(",500)&"1"&REPT(")",500)&"]")', '=FILTERXML("<a>1</a>","//a"&REPT("[1]",100))', '=FILTERXML("<a>1</a>","//a"&REPT("[1]",300))',
    '=FILTERXML("<a>1</a>","//a"&REPT("[//a",20)&REPT("]",20))', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",60)&REPT("]",60))',
    '=FILTERXML("<a>1</a>","//a"&REPT("[//a",99)&REPT("]",99))', '=FILTERXML("<a>1</a>","//a"&REPT("[//a",150)&REPT("]",150))',
    '=FILTERXML("<a>1</a>","//a"&REPT("[//a",200)&REPT("]",200))', '=FILTERXML("<a>1</a>","//a["&REPT("-",100)&"1=1]")',
    '=FILTERXML("<a>1</a>","//a["&REPT("-",500)&"1=1]")', '=FILTERXML("<a><b>1</b></a>",{"//a";"//b"})', '=FILTERXML({"<a>1</a>","<a>2</a>"},"//a")',
    '=FILTERXML("<a>&#32;</a>","//a[string-length(.)=1]")', '=FILTERXML("<d>&#32;<a>1</a></d>","//a[count(../node())=2]")',
    '=FILTERXML("<d><![CDATA[ ]]><a>1</a></d>","//a[count(../node())=2]")', '=FILTERXML(" <a>1</a> ","//a")', '=FILTERXML(" <?xml version=""1.0""?><a>1</a>","//a")',
    '=FILTERXML("<a>]]></a>","//a")', '=FILTERXML("<a>x]]>y</a>","//a")', '=FILTERXML("<a b=""<"">1</a>","//a")', '=FILTERXML("<a>&amp;lt;</a>","//a")',
    '=FILTERXML("<a>&quot;&apos;&gt;</a>","//a")', '=FILTERXML("<A>1</A>","//a")', '=FILTERXML("<a b=""x"&CHAR(10)&"y"">1</a>","//a[@b=""x y""]")',
    '=FILTERXML("<a b=""x&#10;y"">1</a>","string-length(//@b)")', '=FILTERXML("<a b=""x&#10;y"">1</a>","//a[@b=""x y""]")', '=FILTERXML("<a b="" 5 "">1</a>","//@b")',
    '=FILTERXML("<?xml version=""1.0"" standalone=""yes""?><a>1</a>","//a")', '=FILTERXML("<?xml version=""1.0"" standalone=""x""?><a>1</a>","//a")',
    '=FILTERXML("<?xml version=""2.0""?><a>1</a>","//a")', '=FILTERXML("<?xml?><a>1</a>","//a")', '=FILTERXML("<a><!-- -- --></a>","//a")',
    '=FILTERXML("<a>1<!-- x -></a>","//a")', '=FILTERXML("<a><?xml version=""1.0""?>1</a>","//a")', '=FILTERXML("<a:b>1</a:b>","//*")', '=FILTERXML("<a>1</A>","//a")',
    '=FILTERXML("<1a>1</1a>","//*")', '=FILTERXML("<a b=1>1</a>","//a")', '=FILTERXML("<a b>1</a>","//a")', '=FILTERXML("<a b=""1""c=""2"">1</a>","//a")',
    '=FILTERXML("<a>1</a>x","//a")', '=FILTERXML("x<a>1</a>","//a")', '=FILTERXML("<a>1</a ><!--x--> ","//a")', '=FILTERXML("<a >1</a>","//a")',
    '=FILTERXML("< a>1</a>","//a")', '=FILTERXML("<a>&x;</a>","//a")', '=FILTERXML("<a>& b</a>","//a")', '=FILTERXML("<a>&#xD834;</a>","//a")',
    '=FILTERXML("<a>&#x1D11E;</a>","//a")', '=FILTERXML("<a>"&UNICHAR(65534)&"</a>","//a")', '=FILTERXML("<a>"&CHAR(1)&"</a>","//a")',
    '=FILTERXML(UNICHAR(65279)&"<a>1</a>","//a")',
    '=FILTERXML("<?xml version=""1.0"""&CHAR(9)&"?><a>1</a>","//a")',
    '=FILTERXML("<a>-2</a>","//a[number(""-"&CHAR(9)&"2"")=.]")',
    '=UNICODE(MID(FILTERXML("<a b=""x"&CHAR(9)&"y""/>","//@b"),2,1))',
    '=UNICODE(MID(FILTERXML("<a b=""x"&CHAR(13)&"y""/>","//@b"),2,1))',
    '=LEN(FILTERXML("<a b=""x"&CHAR(13)&CHAR(10)&"y""/>","//@b"))',
    '=FILTERXML("<a b=""x"&CHAR(10)&"y"">1</a>","//a[@b=""x"&CHAR(10)&"y""]")',
)
# Texts that only look like a moment, and moments as XML writes them.
MOMENTS = (
    '2021-01-02T03:04:05', '2021-01-02T03:04', '2021-01-02T03', '2021-01-02T', '2021-01-02Z', '2021-01-02TZ', '2021-01-02T03Z', '2021-01-02T03:04:05Z', '2021-01-02T03:04:05z',
    '2021-01-02T03:04:05 Z', '2021-01-02T03:04:05ZZ', '2021-01-02T03:04:05+01:00', '2021-01-02T03:04:05.5Z', '2021-01-02T03:04:05,5', '2021-01-02T03:04:05.', '2021-01-02T03:04:',
    '2021-01-02T3:04', '2021-01-02T03:4', '2021-01-02T03:60', '2021-01-02T03:04:60', '2021-1-2T3:4:5', '2021-01-02t03:04', '2021-01-02 T03:04', '2021-01-02T 03:04',
    '2021-01-02T25:00', '2021-01-02T24:00', '2021-01-02T24', '2021-01-02T24:00:00', '2021-01-02T24:01', '2021-01-02T24:00:01', '2021-01-02T24:00:00.5', '9999-12-31T23:59:59',
    '9999-12-31T24:00', '20210102T030405', '2021-01-02T0304', '2021-01-02T03:04 PM', '2021/01/02T03:04', '1/2/2021T03:04', 'T03:04', '2021-01T03:04', '021-01-02T03:04',
    '10000-01-01T00:00', '1899-12-31T00:00', '1900-01-00T00:00', '1900-00-01T00:00', '1900-01-01T00:00', '1900-02-29T00:00', '1900-03-01T06:00', '2021-02-30T00:00',
    '2021-13-02T03:04', '2000-02-29T00:00', '2100-02-29T00:00', ' 2021-01-02T03:04 ', '1900-01-01T00:00:00.5', '1900-01-01T00:00:00.999', '1900-01-01T00:00:00.9999',
    '1900-01-01T00:00:00.0674', '1900-01-01T00:00:00.0675', '1900-01-01T00:00:00.12345678', '1900-01-01T00:00:00.9999999999999999999', '1900-01-01T13:47:11.1234',
    '1900-01-01T13:47:11.98765', '1900-01-01T13:47:11.123456789', '2021-01-02T23:59:59.9999',
)
DECLARATIONS = (
    'version="1.0" ', "version='1.0'", 'version = "1.0"', 'version="1.0" standalone="no"', 'version="1.0" standalone="YES"', 'version="1.0" foo="1"',
    'encoding="utf-8"', 'encoding="utf-8" version="1.0"', 'version="1.0" standalone="yes" encoding="utf-8"', 'version="1.0"encoding="utf-8"', 'version="1.00"', 'version="1"',
    'version=" 1.0"', 'version="1.0" encoding=""', 'version="1.0" encoding="a b"', 'version="1.0" encoding="iso-8859-1" standalone="yes" ',
)
# References to characters, and white space in an attribute.
CHARACTERS = (
    '&#xD834;', '&#xD834;&#xDD1E;', '&#xFFFE;', '&#xFFFF;', '&#x1FFFE;', '&#x10FFFF;', '&#x110000;', '&#9;', '&#x85;', '&#127;', '&#11;', '&#x0041;', '&#xFFFD;', '&#X41;',
    '&#65', '&# 65;', '&#;', '&#xE000;', '&#13;', '&#13;&#10;', '&#10;',
)
PARTS = '<t><s>1</s><s>2</s><s>3</s></t>'
NUMBERS = ('-  2', '- 2 ', ' - 2', '--2', '- .5', '-', '- ', '2 2', '+ 2')
PLACES = ('-1 div 0', '1 div 0', '-1 div 0,5', '1,1 div 0', '-5,1 div 0', '0 div 0', '1,0 div 0', '-3000000000', '3000000000', '1,3000000000', '-3000000000,3000000010')
# What opens and closes, and how often Excel reads it in each other.
NESTED = (
    ('(', ')', 91), ('not(', ')', 91), ('string(', ')', 83), ('concat("1",', ')', 83), ('-(', ')', 83), ('--(', ')', 77), ('---(', ')', 71), ('//a[', ']', 77), ('a[', ']', 77),
    ('//a/a[', ']', 71), ('(//a)[', ']', 91), ('(//a)/a[', ']', 83), ('count(//a[', '])', 40), ('not(//a[', '])', 41), ('not(-(', '))', 43), ('-string(', ')', 77),
)
# Beside forty brackets, a run of this many minus signs fills the store before each of these.
LEAVES = (('1', 567), ('//a', 565), ('.', 566), ('..', 566), ('a', 565), ('//a/a/a', 564), ('/', 565), ('true()', 567), ('last()', 566), ('string(1)', 555), ('(1)', 556))
URLS = (
    '=ENCODEURL("a b/中")', '=ENCODEURL(" !""#$%&\'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~")', '=ENCODEURL("é")',
    '=ENCODEURL("ß€")', '=ENCODEURL("😀")', '=ENCODEURL("")', '=ENCODEURL("%20")', '=ENCODEURL("~")', '=ENCODEURL("a+b&c=d?e#f")', '=ENCODEURL("İ")', '=ENCODEURL("\xa0")',
    '=ENCODEURL("xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx")', '=ENCODEURL(5)', '=ENCODEURL(1.5)', '=ENCODEURL(TRUE)', '=ENCODEURL(#N/A)', '=ENCODEURL(1/0)',
    '=ENCODEURL({"a b","c d"})', '=ENCODEURL(CHAR(10))', '=ENCODEURL(CHAR(127))', '=ENCODEURL(UNICHAR(55357))', '=ENCODEURL(1E+20)', '=LEN(ENCODEURL(REPT("中",3640)))',
    '=LEN(ENCODEURL(REPT("中",3641)))', '=LEN(ENCODEURL(REPT("a",32767)))', '=LEN(ENCODEURL(REPT(" ",10923)))', '=LEN(ENCODEURL(REPT(" ",10922)))',
)


def quoted(text):
    return '"' + text.replace('"', '""') + '"'


def urls(c):
    """Every sign of ASCII, other scripts, and the longest results."""
    for formula in URLS:
        c.add("ENCODEURL", formula, (8, 8))


def nodes(c):
    """Axes, tests, functions, namespaces, wrong documents and wrong paths."""
    for document in DOCUMENTS:
        c.call("FILTERXML", [quoted(document), quoted("//a")], (1, 1))
    for document, paths in PATHS:
        for path in paths:
            c.call("FILTERXML", [quoted(document), quoted(path)], (8, 8))
    for moment in MOMENTS:
        c.call("FILTERXML", [quoted(f"<a>{moment}</a>"), quoted("//a")], (1, 1))
    for declaration in DECLARATIONS:
        c.call("FILTERXML", [quoted(f"<?xml {declaration}?><a>1</a>"), quoted("//a")], (1, 1))
    for start in ('<?XML version="1.0"?>', '<?xmlx version="2.0"?>', "<?Xml x?>"):
        c.call("FILTERXML", [quoted(start + "<a>1</a>"), quoted("//a")], (1, 1))
    for text in CHARACTERS:
        c.call("FILTERXML", [quoted(f"<a>x{text}y</a>"), quoted("//a")], (1, 1))
        c.call("FILTERXML", [quoted(f'<a b="x{text}y"/>'), quoted("//@b")], (1, 1))
    for number in NUMBERS:
        for test in (f'number("{number}")=-2', f'string(number("{number}"))="NaN"'):
            c.call("FILTERXML", [quoted(PARTS), quoted(f"//s[{test}]")], (8, 8))
    for places in PLACES:
        for test in (f'substring("12345",{places})="12345"', f'string-length(substring("12345",{places}))=0'):
            c.call("FILTERXML", [quoted(PARTS), quoted(f"//s[{test}]")], (8, 8))
    for start, end, most in NESTED:
        for count in (most, most + 1):
            path = f'"//a[1 or "&REPT({quoted(start)},{count})&"1"&REPT({quoted(end)},{count})&"]"'
            c.call("FILTERXML", [quoted("<a>1</a>"), path], (8, 8))
    for leaf, most in LEAVES:
        for count in (most, most + 1):
            path = f'"//a[1 or "&REPT("(",40)&REPT("-",{count})&{quoted(leaf)}&REPT(")",40)&"]"'
            c.call("FILTERXML", [quoted("<a>1</a>"), path], (8, 8))
    for formula in WRITTEN:
        c.add("FILTERXML", formula, (8, 8))


GROUPS = (urls, nodes)
