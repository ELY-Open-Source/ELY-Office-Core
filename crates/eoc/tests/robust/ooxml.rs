use super::container::{escape, office, relationships};
use super::rng::Rng;
use super::run::Case;
use super::{images, snippets};

pub const TRANSITIONAL: &str = "http://schemas.openxmlformats.org";
pub const STRICT: &str = "http://purl.oclc.org/ooxml";

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Document,
    Template,
    Slideshow,
    Macro,
}

struct Names {
    main: String,
    rel: String,
    draw: String,
    mode: &'static str,
}

impl Names {
    // Macro-enabled packages exist only in the transitional class.
    fn new(rng: &mut Rng, kind: Kind, family: &str) -> Self {
        if kind != Kind::Macro && rng.one_in(2) {
            Self {
                main: format!("{STRICT}/{family}/main"),
                rel: format!("{STRICT}/officeDocument/relationships"),
                draw: format!("{STRICT}/drawingml"),
                mode: "strict",
            }
        } else {
            Self {
                main: format!("{TRANSITIONAL}/{family}/2006/main"),
                rel: format!("{TRANSITIONAL}/officeDocument/2006/relationships"),
                draw: format!("{TRANSITIONAL}/drawingml/2006"),
                mode: "transitional",
            }
        }
    }

    fn rels(&self, rows: &[(&str, &str, &str)]) -> Vec<u8> {
        let kinds: Vec<_> = rows
            .iter()
            .map(|(_, kind, _)| format!("{}/{kind}", self.rel))
            .collect();
        let rows: Vec<_> = rows
            .iter()
            .zip(&kinds)
            .map(|((id, _, target), kind)| (*id, kind.as_str(), *target))
            .collect();
        relationships(&rows)
    }
}

fn mime(family: &str, name: &str) -> String {
    format!("application/vnd.openxmlformats-officedocument.{family}.{name}+xml")
}

fn main_type(family: &str, native: &str, application: &str, kind: Kind) -> String {
    match kind {
        Kind::Document => mime(family, &format!("{native}.main")),
        Kind::Template => mime(family, "template.main"),
        Kind::Slideshow => mime(family, "slideshow.main"),
        Kind::Macro => format!("application/vnd.ms-{application}.{native}.macroEnabled.main+xml"),
    }
}

fn run_style(rng: &mut Rng) -> String {
    let mut out = String::new();
    if rng.one_in(3) {
        out.push_str("<w:b/>");
    }
    if rng.one_in(3) {
        out.push_str("<w:i/>");
    }
    if rng.one_in(5) {
        out.push_str(r#"<w:color w:val="1F4E79"/>"#);
    }
    if rng.one_in(4) {
        out.push_str(&format!(r#"<w:sz w:val="{}"/>"#, rng.between(12, 96)));
    }
    if rng.one_in(6) {
        out.push_str(r#"<w:u w:val="single"/>"#);
    }
    if rng.one_in(8) {
        out.push_str(r#"<w:vertAlign w:val="superscript"/>"#);
    }
    if out.is_empty() {
        out
    } else {
        format!("<w:rPr>{out}</w:rPr>")
    }
}

fn paragraph(rng: &mut Rng, expect: &mut Vec<String>) -> String {
    let mut props = String::new();
    if rng.one_in(5) {
        props.push_str("<w:keepNext/>");
    }
    if rng.one_in(4) {
        props.push_str(&format!(
            r#"<w:spacing w:before="{}" w:after="{}"/>"#,
            rng.between(0, 480),
            rng.between(0, 480)
        ));
    }
    if rng.one_in(4) {
        props.push_str(&format!(r#"<w:ind w:left="{}"/>"#, rng.between(0, 1440)));
    }
    if rng.one_in(3) {
        let align = rng.pick(&["center", "both"]);
        props.push_str(&format!(r#"<w:jc w:val="{align}"/>"#));
    }
    let mut out = "<w:p>".to_owned();
    if !props.is_empty() {
        out.push_str(&format!("<w:pPr>{props}</w:pPr>"));
    }
    for _ in 0..rng.below(4) {
        let text = rng.text();
        out.push_str(&format!(
            r#"<w:r>{}<w:t xml:space="preserve">{}</w:t></w:r>"#,
            run_style(rng),
            escape(&text)
        ));
        expect.push(text);
    }
    if rng.one_in(6) {
        out.push_str("<w:r><w:tab/></w:r>");
    }
    out.push_str("</w:p>");
    out
}

fn word_table(rng: &mut Rng, expect: &mut Vec<String>) -> String {
    let columns = 1 + rng.below(4);
    let width = 9000 / columns;
    let mut out = format!(
        r#"<w:tbl><w:tblPr><w:tblW w:w="{}" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr><w:tblGrid>"#,
        width * columns
    );
    out.push_str(&format!(r#"<w:gridCol w:w="{width}"/>"#).repeat(columns));
    out.push_str("</w:tblGrid>");
    for _ in 0..1 + rng.below(4) {
        out.push_str("<w:tr>");
        let mut column = 0;
        while column < columns {
            let span = 1 + rng.below(columns - column);
            let text = rng.text();
            out.push_str(&format!(
                r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/><w:gridSpan w:val="{span}"/></w:tcPr><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:tc>"#,
                width * span,
                escape(&text)
            ));
            expect.push(text);
            column += span;
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
    out
}

pub fn word(rng: &mut Rng, kind: Kind) -> Case {
    let ns = Names::new(rng, kind, "wordprocessingml");
    let mut expect = Vec::new();
    let mut body = String::new();
    for _ in 0..1 + rng.below(6) {
        body.push_str(&if rng.one_in(4) {
            word_table(rng, &mut expect)
        } else {
            paragraph(rng, &mut expect)
        });
    }
    body.push_str(&paragraph(rng, &mut expect));
    let chart = rng.one_in(4);
    if chart {
        body.push_str(&format!(
            r#"<w:p><w:r><w:drawing><wp:inline xmlns:wp="{0}/wordprocessingDrawing" distT="0" distB="0" distL="0" distR="0"><wp:extent cx="3600000" cy="2400000"/><wp:docPr id="1" name="Chart 1"/><a:graphic xmlns:a="{0}/main"><a:graphicData uri="{0}/chart"><c:chart xmlns:c="{0}/chart" r:id="rId1"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#,
            ns.draw
        ));
    }
    let xml = format!(
        r#"<w:document xmlns:w="{}" xmlns:r="{}" w:conformance="{}"><w:body>{body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#,
        ns.main, ns.rel, ns.mode
    );
    let mut items = vec![
        (
            "_rels/.rels".into(),
            String::new(),
            ns.rels(&[("rId1", "officeDocument", "word/document.xml")]),
        ),
        (
            "word/document.xml".into(),
            main_type("wordprocessingml", "document", "word", kind),
            xml.into_bytes(),
        ),
    ];
    if chart {
        let external = format!(
            r#"<c:externalData xmlns:r="{}" r:id="rId1"/></c:chartSpace>"#,
            ns.rel
        );
        let xml = snippets::chart_xml(rng, "S1", &ns.draw).replace("</c:chartSpace>", &external);
        let sheet = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
        items.extend([
            (
                "word/_rels/document.xml.rels".into(),
                String::new(),
                ns.rels(&[("rId1", "chart", "charts/chart1.xml")]),
            ),
            (
                "word/charts/chart1.xml".into(),
                mime("drawingml", "chart"),
                xml.into_bytes(),
            ),
            (
                "word/charts/_rels/chart1.xml.rels".into(),
                String::new(),
                ns.rels(&[("rId1", "package", "../embeddings/book1.xlsx")]),
            ),
            (
                "word/embeddings/book1.xlsx".into(),
                sheet.into(),
                data_book(&ns),
            ),
        ]);
    }
    if kind == Kind::Macro {
        macros(rng, "word", &mut items);
    }
    let deflate = rng.one_in(2);
    let mut case = Case::valid(office(items, deflate), expect);
    case.embedded = usize::from(chart);
    case
}

// The cells hold the values that chart_xml() caches.
fn data_book(ns: &Names) -> Vec<u8> {
    let main = match ns.mode {
        "strict" => format!("{STRICT}/spreadsheetml/main"),
        _ => format!("{TRANSITIONAL}/spreadsheetml/2006/main"),
    };
    let rows: String = (0..4)
        .map(|row| {
            let cells: String = (0..4)
                .map(|n| {
                    let at = format!("{}{}", column(n), row + 1);
                    let value = row * 4 + n;
                    if n == 0 {
                        format!(r#"<c r="{at}" t="inlineStr"><is><t>{value}</t></is></c>"#)
                    } else {
                        format!(r#"<c r="{at}"><v>{value}</v></c>"#)
                    }
                })
                .collect();
            format!(r#"<row r="{}">{cells}</row>"#, row + 1)
        })
        .collect();
    let items = vec![
        (
            "_rels/.rels".into(),
            String::new(),
            ns.rels(&[("rId1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml".into(),
            main_type("spreadsheetml", "sheet", "excel", Kind::Document),
            format!(
                r#"<workbook xmlns="{main}" xmlns:r="{}" conformance="{}"><sheets><sheet name="S1" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
                ns.rel, ns.mode
            )
            .into_bytes(),
        ),
        (
            "xl/worksheets/sheet1.xml".into(),
            mime("spreadsheetml", "worksheet"),
            format!(r#"<worksheet xmlns="{main}"><sheetData>{rows}</sheetData></worksheet>"#).into_bytes(),
        ),
        (
            "xl/_rels/workbook.xml.rels".into(),
            String::new(),
            ns.rels(&[("rId1", "worksheet", "worksheets/sheet1.xml")]),
        ),
    ];
    office(items, false)
}

fn macros(rng: &mut Rng, folder: &str, items: &mut Vec<(String, String, Vec<u8>)>) {
    let main = items[1].0.rsplit('/').next().unwrap().to_owned();
    let name = format!("{folder}/_rels/{main}.rels");
    let link = r#"<Relationship Id="rIdMacro" Type="http://schemas.microsoft.com/office/2006/relationships/vbaProject" Target="vbaProject.bin"/></Relationships>"#;
    if let Some((_, _, data)) = items.iter_mut().find(|(part, _, _)| *part == name) {
        let xml = String::from_utf8(std::mem::take(data)).unwrap();
        *data = xml.replace("</Relationships>", link).into_bytes();
    } else {
        let xml = String::from_utf8(relationships(&[])).unwrap();
        items.push((
            name,
            String::new(),
            xml.replace("</Relationships>", link).into_bytes(),
        ));
    }
    items.push((
        format!("{folder}/vbaProject.bin"),
        "application/vnd.ms-office.vbaProject".into(),
        rng.bytes(64),
    ));
}

fn column(index: usize) -> char {
    char::from(b'A' + index as u8)
}

/// Rules and sparklines that read any sheet of the workbook, also one that follows.
fn annotations(rng: &mut Rng, count: usize) -> String {
    let mut out = String::new();
    if rng.one_in(4) {
        out.push_str(&format!(
            r#"<dataValidations count="1"><dataValidation type="list" allowBlank="1" sqref="J8"><formula1>S{}!$A$1:$A$4</formula1></dataValidation></dataValidations>"#,
            1 + rng.below(count)
        ));
    }
    if rng.one_in(4) {
        out.push_str(&format!(
            r#"<extLst xmlns:x14="http://schemas.microsoft.com/office/spreadsheetml/2009/9/main" xmlns:xm="http://schemas.microsoft.com/office/excel/2006/main"><ext uri="{{05C60535-1F16-4fd2-B633-F4F36F0B64E0}}"><x14:sparklineGroups><x14:sparklineGroup markers="1"><x14:colorSeries rgb="FF010203"/><x14:sparklines><x14:sparkline><xm:f>S{}!$A2:C2</xm:f><xm:sqref>K2</xm:sqref></x14:sparkline></x14:sparklines></x14:sparklineGroup></x14:sparklineGroups></ext></extLst>"#,
            1 + rng.below(count)
        ));
    }
    out
}

fn sheet(rng: &mut Rng, ns: &Names, count: usize, expect: &mut Vec<String>) -> String {
    let mut rows = String::new();
    let mut row = 0;
    for _ in 0..rng.below(8) {
        row += 1 + rng.below(4);
        rows.push_str(&format!(r#"<row r="{row}">"#));
        for index in 0..6 {
            if rng.one_in(3) {
                continue;
            }
            let at = format!("{}{row}", column(index));
            rows.push_str(&match rng.below(6) {
                0 => {
                    let text = rng.text();
                    let cell = format!(
                        r#"<c r="{at}" t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
                        escape(&text)
                    );
                    expect.push(text);
                    cell
                }
                1 => format!(r#"<c r="{at}" t="b"><v>{}</v></c>"#, rng.below(2)),
                2 => format!(r#"<c r="{at}" t="e"><v>#DIV/0!</v></c>"#),
                3 => format!(
                    r#"<c r="{at}"><f>SUM(H1:H{row})+{}</f><v>{}</v></c>"#,
                    rng.below(100),
                    rng.below(1000)
                ),
                _ => format!(
                    r#"<c r="{at}"><v>{}</v></c>"#,
                    rng.between(-1_000_000, 1_000_000) as f64 / 64.0
                ),
            });
        }
        rows.push_str("</row>");
    }
    let merge = if rng.one_in(3) {
        let top = row + 2;
        format!(
            r#"<mergeCells count="1"><mergeCell ref="A{top}:C{}"/></mergeCells>"#,
            top + 1
        )
    } else {
        String::new()
    };
    let extra = annotations(rng, count);
    format!(
        r#"<worksheet xmlns="{}" xmlns:r="{}"><sheetData>{rows}</sheetData>{merge}{extra}</worksheet>"#,
        ns.main, ns.rel
    )
}

/// A newer chart above the first worksheet, with the note that older programs show.
fn extended_chart(
    rng: &mut Rng,
    ns: &Names,
    count: usize,
    items: &mut Vec<(String, String, Vec<u8>)>,
) {
    const OFFICE: &str = "http://schemas.microsoft.com/office";
    let cx = format!("{OFFICE}/drawing/2014/chartex");
    let (layout, other) = match rng.below(8) {
        0 => (
            r#"layoutId="waterfall""#,
            r#"<cx:layoutPr><cx:subtotals><cx:idx val="2"/></cx:subtotals></cx:layoutPr></cx:series>"#,
        ),
        1 => (
            r#"layoutId="clusteredColumn""#,
            r#"<cx:layoutPr><cx:binning underflow="2"><cx:binCount val="3"/></cx:binning></cx:layoutPr></cx:series>"#,
        ),
        2 => (
            r#"layoutId="clusteredColumn""#,
            r#"<cx:layoutPr><cx:aggregation/></cx:layoutPr><cx:axisId val="1"/></cx:series><cx:series layoutId="paretoLine" ownerIdx="0"><cx:axisId val="2"/></cx:series>"#,
        ),
        3 => (r#"layoutId="sunburst""#, "</cx:series>"),
        4 => (r#"layoutId="treemap""#, "</cx:series>"),
        5 => (r#"layoutId="boxWhisker""#, "</cx:series>"),
        6 => (r#"layoutId="funnel""#, "</cx:series>"),
        _ => (r#"layoutId="regionMap""#, "</cx:series>"),
    };
    let data = 1 + rng.below(count);
    let chart = format!(
        r#"<cx:chartSpace xmlns:cx="{cx}"><cx:chartData><cx:data id="0"><cx:strDim type="cat"><cx:f>S{data}!$A$1:$A$4</cx:f></cx:strDim><cx:numDim type="val"><cx:f>S{data}!$B$1:$B$4</cx:f></cx:numDim></cx:data></cx:chartData><cx:chart><cx:title/><cx:plotArea><cx:plotAreaRegion><cx:series {layout}><cx:tx><cx:txData><cx:v>{}</cx:v></cx:txData></cx:tx><cx:dataLabels><cx:visibility value="1"/></cx:dataLabels><cx:dataId val="0"/>{other}</cx:plotAreaRegion><cx:axis id="0"><cx:catScaling gapWidth="0.5"/><cx:tickLabels/></cx:axis><cx:axis id="1"><cx:valScaling/><cx:majorGridlines/><cx:tickLabels/></cx:axis><cx:axis id="2"><cx:valScaling max="1" min="0"/><cx:units unit="percentage"/></cx:axis></cx:plotArea><cx:legend/></cx:chart></cx:chartSpace>"#,
        escape(&rng.text())
    );
    let (x, a) = (
        format!("{}/spreadsheetDrawing", ns.draw),
        format!("{}/main", ns.draw),
    );
    let drawing = format!(
        r#"<x:wsDr xmlns:x="{x}" xmlns:a="{a}"><x:twoCellAnchor><x:from><x:col>0</x:col><x:colOff>0</x:colOff><x:row>0</x:row><x:rowOff>0</x:rowOff></x:from><x:to><x:col>3</x:col><x:colOff>0</x:colOff><x:row>9</x:row><x:rowOff>0</x:rowOff></x:to><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006"><mc:Choice xmlns:cx1="{OFFICE}/drawing/2015/9/8/chartex" Requires="cx1"><x:graphicFrame macro=""><x:nvGraphicFramePr><x:cNvPr id="2" name="Chart"/><x:cNvGraphicFramePr/></x:nvGraphicFramePr><x:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/></x:xfrm><a:graphic><a:graphicData uri="{cx}"><cx:chart xmlns:cx="{cx}" xmlns:r="{}" r:id="rId1"/></a:graphicData></a:graphic></x:graphicFrame></mc:Choice><mc:Fallback><x:sp macro="" textlink=""><x:nvSpPr><x:cNvPr id="0" name=""/><x:cNvSpPr/></x:nvSpPr><x:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="99" cy="99"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></x:spPr></x:sp></mc:Fallback></mc:AlternateContent><x:clientData/></x:twoCellAnchor></x:wsDr>"#,
        ns.rel
    );
    let sheet = &mut items[2].2;
    let text = String::from_utf8(std::mem::take(sheet)).unwrap();
    *sheet = text
        .replace("</worksheet>", r#"<drawing r:id="rId1"/></worksheet>"#)
        .into_bytes();
    items.extend([
        (
            "xl/worksheets/_rels/sheet1.xml.rels".into(),
            String::new(),
            ns.rels(&[("rId1", "drawing", "../drawings/drawing1.xml")]),
        ),
        (
            "xl/drawings/drawing1.xml".into(),
            "application/vnd.openxmlformats-officedocument.drawing+xml".into(),
            drawing.into_bytes(),
        ),
        (
            "xl/drawings/_rels/drawing1.xml.rels".into(),
            String::new(),
            relationships(&[(
                "rId1",
                &format!("{OFFICE}/2014/relationships/chartEx"),
                "../charts/chartEx1.xml",
            )]),
        ),
        (
            "xl/charts/chartEx1.xml".into(),
            "application/vnd.ms-office.chartex+xml".into(),
            chart.into_bytes(),
        ),
    ]);
}

/// Damaged workbooks repeat a name. Only the first sheet keeps it, and the document is read-only.
pub fn title(rng: &mut Rng, n: usize) -> usize {
    if rng.one_in(16) { 1 } else { n }
}

pub fn workbook(rng: &mut Rng, kind: Kind) -> Case {
    let ns = Names::new(rng, kind, "spreadsheetml");
    let mut expect = Vec::new();
    let count = 1 + rng.below(3);
    let mut sheets = String::new();
    let mut links = Vec::new();
    let mut items = vec![
        (
            "_rels/.rels".into(),
            String::new(),
            ns.rels(&[("rId1", "officeDocument", "xl/workbook.xml")]),
        ),
        (
            "xl/workbook.xml".into(),
            main_type("spreadsheetml", "sheet", "excel", kind),
            Vec::new(),
        ),
    ];
    for n in 1..=count {
        sheets.push_str(&format!(
            r#"<sheet name="S{}" sheetId="{n}" r:id="rId{n}"/>"#,
            title(rng, n)
        ));
        links.push((format!("rId{n}"), format!("worksheets/sheet{n}.xml")));
        items.push((
            format!("xl/worksheets/sheet{n}.xml"),
            mime("spreadsheetml", "worksheet"),
            sheet(rng, &ns, count, &mut expect).into_bytes(),
        ));
    }
    let names = if rng.one_in(3) {
        "<definedNames><definedName name=\"Total\">S1!$A$1:$B$4</definedName></definedNames>"
    } else {
        ""
    };
    items[1].2 = format!(
        r#"<workbook xmlns="{}" xmlns:r="{}" conformance="{}"><sheets>{sheets}</sheets>{names}</workbook>"#,
        ns.main, ns.rel, ns.mode
    )
    .into_bytes();
    let rows: Vec<_> = links
        .iter()
        .map(|(id, target)| (id.as_str(), "worksheet", target.as_str()))
        .collect();
    items.push((
        "xl/_rels/workbook.xml.rels".into(),
        String::new(),
        ns.rels(&rows),
    ));
    if kind == Kind::Macro {
        macros(rng, "xl", &mut items);
    }
    if rng.one_in(3) {
        extended_chart(rng, &ns, count, &mut items);
    }
    let deflate = rng.one_in(2);
    Case::valid(office(items, deflate), expect)
}

const TREE: &str =
    r#"<p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>"#;
const COLORS: &str = r#"<p:clrMap bg1="lt1" tx1="dk1" bg2="lt2" tx2="dk2" accent1="accent1" accent2="accent2" accent3="accent3" accent4="accent4" accent5="accent5" accent6="accent6" hlink="hlink" folHlink="folHlink"/>"#;

fn theme(ns: &Names) -> String {
    let colors: String = [
        "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
        "accent6", "hlink", "folHlink",
    ]
    .iter()
    .enumerate()
    .map(|(n, key)| {
        format!(
            r#"<a:{key}><a:srgbClr val="{:06X}"/></a:{key}>"#,
            n * 0x15_1515
        )
    })
    .collect();
    let font = r#"<a:latin typeface="Arial"/><a:ea typeface=""/><a:cs typeface=""/>"#;
    let fill = r#"<a:solidFill><a:schemeClr val="phClr"/></a:solidFill>"#;
    let line = format!(r#"<a:ln w="6350">{fill}</a:ln>"#);
    format!(
        r#"<a:theme xmlns:a="{}/main" name="EOC"><a:themeElements><a:clrScheme name="EOC">{colors}</a:clrScheme><a:fontScheme name="EOC"><a:majorFont>{font}</a:majorFont><a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name="EOC"><a:fillStyleLst>{}</a:fillStyleLst><a:lnStyleLst>{}</a:lnStyleLst><a:effectStyleLst>{}</a:effectStyleLst><a:bgFillStyleLst>{}</a:bgFillStyleLst></a:fmtScheme></a:themeElements></a:theme>"#,
        ns.draw,
        fill.repeat(3),
        line.repeat(3),
        "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3),
        fill.repeat(3)
    )
}

fn frame(rng: &mut Rng) -> String {
    format!(
        r#"<a:xfrm><a:off x="{}" y="{}"/><a:ext cx="{}" cy="{}"/></a:xfrm>"#,
        rng.between(0, 200) * 12700,
        rng.between(0, 200) * 12700,
        rng.between(20, 300) * 12700,
        rng.between(20, 300) * 12700
    )
}

fn shape(rng: &mut Rng, id: usize, picture: bool, expect: &mut Vec<String>) -> String {
    let place = frame(rng);
    if picture {
        return format!(
            r#"<p:pic><p:nvPicPr><p:cNvPr id="{id}" name="Picture {id}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId2"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{place}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#
        );
    }
    let text = rng.text();
    let size = rng.between(8, 72) * 100;
    let out = format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Text {id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr>{place}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="{size}"/><a:t>{}</a:t></a:r></a:p></p:txBody></p:sp>"#,
        escape(&text)
    );
    expect.push(text);
    out
}

pub fn deck(rng: &mut Rng, kind: Kind) -> Case {
    let ns = Names::new(rng, kind, "presentationml");
    let decl = format!(
        r#"xmlns:p="{}" xmlns:a="{}/main" xmlns:r="{}""#,
        ns.main, ns.draw, ns.rel
    );
    let mut expect = Vec::new();
    let count = 1 + rng.below(3);
    let part = |name: &str| mime("presentationml", name);
    let mut ids = String::new();
    let mut links = vec![
        (
            "rId1".to_owned(),
            "slideMaster",
            "slideMasters/slideMaster1.xml".to_owned(),
        ),
        ("rId2".to_owned(), "theme", "theme/theme1.xml".to_owned()),
    ];
    let empty = format!("<p:cSld><p:spTree>{TREE}</p:spTree></p:cSld>");
    let mut items = vec![
        (
            "_rels/.rels".into(),
            String::new(),
            ns.rels(&[("rId1", "officeDocument", "ppt/presentation.xml")]),
        ),
        (
            "ppt/presentation.xml".into(),
            main_type("presentationml", "presentation", "powerpoint", kind),
            Vec::new(),
        ),
        (
            "ppt/theme/theme1.xml".into(),
            "application/vnd.openxmlformats-officedocument.theme+xml".into(),
            theme(&ns).into_bytes(),
        ),
        (
            "ppt/slideMasters/slideMaster1.xml".into(),
            part("slideMaster"),
            format!(r#"<p:sldMaster {decl}>{empty}{COLORS}<p:sldLayoutIdLst><p:sldLayoutId id="2147483649" r:id="rId1"/></p:sldLayoutIdLst></p:sldMaster>"#).into_bytes(),
        ),
        (
            "ppt/slideMasters/_rels/slideMaster1.xml.rels".into(),
            String::new(),
            ns.rels(&[
                ("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml"),
                ("rId2", "theme", "../theme/theme1.xml"),
            ]),
        ),
        (
            "ppt/slideLayouts/slideLayout1.xml".into(),
            part("slideLayout"),
            format!(r#"<p:sldLayout {decl} type="blank">{empty}</p:sldLayout>"#).into_bytes(),
        ),
        (
            "ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(),
            String::new(),
            ns.rels(&[("rId1", "slideMaster", "../slideMasters/slideMaster1.xml")]),
        ),
    ];
    let picture = rng.one_in(2);
    for n in 1..=count {
        ids.push_str(&format!(
            r#"<p:sldId id="{}" r:id="rId{}"/>"#,
            255 + n,
            n + 2
        ));
        links.push((
            format!("rId{}", n + 2),
            "slide",
            format!("slides/slide{n}.xml"),
        ));
        let mut shapes = String::new();
        for id in 0..rng.below(4) {
            shapes.push_str(&shape(rng, id + 2, false, &mut expect));
        }
        if picture {
            shapes.push_str(&shape(rng, 9, true, &mut expect));
        }
        items.push((
            format!("ppt/slides/slide{n}.xml"),
            part("slide"),
            format!("<p:sld {decl}><p:cSld><p:spTree>{TREE}{shapes}</p:spTree></p:cSld></p:sld>")
                .into_bytes(),
        ));
        let mut rows = vec![("rId1", "slideLayout", "../slideLayouts/slideLayout1.xml")];
        if picture {
            rows.push(("rId2", "image", "../media/image1.png"));
        }
        items.push((
            format!("ppt/slides/_rels/slide{n}.xml.rels"),
            String::new(),
            ns.rels(&rows),
        ));
    }
    if picture {
        items.push((
            "ppt/media/image1.png".into(),
            "image/png".into(),
            images::png(rng),
        ));
    }
    items[1].2 = format!(
        r#"<p:presentation {decl} conformance="{}"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="9144000" cy="6858000"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#,
        ns.mode
    )
    .into_bytes();
    let rows: Vec<_> = links
        .iter()
        .map(|(id, kind, target)| (id.as_str(), *kind, target.as_str()))
        .collect();
    items.push((
        "ppt/_rels/presentation.xml.rels".into(),
        String::new(),
        ns.rels(&rows),
    ));
    if kind == Kind::Macro {
        macros(rng, "ppt", &mut items);
    }
    let deflate = rng.one_in(2);
    Case::valid(office(items, deflate), expect)
}
