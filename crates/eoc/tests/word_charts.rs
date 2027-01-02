use std::collections::BTreeMap;
use std::io::{Cursor, Write};

use eoc::model::{
    Cell, CellAddress, CellRange, Chart, ChartKind, DocumentId, ModelError, Object, ObjectId,
    Series, SeriesData, Snapshot, Table,
};
use eoc::{
    Conformance::{self, Strict, Transitional},
    FileError, FileFormat,
    FileFormat::{Docx, Odt, Xlsx},
    Input,
    OdfVersion::{self, V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session, chart,
};
use roxmltree::Node;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;
type Parts = BTreeMap<String, Vec<u8>>;

const WORD: [FileFormat; 2] = [Docx(Strict), Docx(Transitional)];
const OPEN: [FileFormat; 4] = [Odt(V1_2), Odt(V1_3), Odt(V1_4), Odt(V1_4Extended)];
const DOCUMENT: &str = "word/document.xml";
const TYPES: &str = "[Content_Types].xml";
const LINKS: &str = "word/_rels/document.xml.rels";
const PACKAGE_RELS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const CHART_TYPE: &str = "application/vnd.openxmlformats-officedocument.drawingml.chart+xml";
const BOOK_TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const C_REL: [&str; 2] = ["rId31", "rId4"];
const B_REL: &str = "rId9";
const CONTENT: &str = "content.xml";
const INDEX: &str = "META-INF/manifest.xml";
const ODF_TYPE: &str = "application/vnd.oasis.opendocument.chart";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const CHART: &str = "urn:oasis:names:tc:opendocument:xmlns:chart:1.0";
const LOCAL: &str = "local-table";

#[derive(Clone, Copy)]
struct Sample {
    title: &'static str,
    name: &'static str,
    middle: &'static str,
    values: [Option<&'static str>; 3],
}

const FIRST: Sample = Sample {
    title: "X",
    name: "B1",
    middle: "Q2",
    values: [Some("6"), None, Some("0")],
};
const SECOND: Sample = Sample {
    title: "Y",
    name: "E1",
    middle: "Q4",
    values: [Some("7"), Some("4"), Some("-1")],
};
const UPDATED: Sample = Sample {
    title: "X & Y < 8",
    name: "B < 2",
    middle: "Q4",
    values: [Some("8"), Some("-2.5"), Some("0")],
};
const OTHER: Sample = Sample {
    title: "L & 2",
    name: "F1",
    middle: "Q2",
    values: [Some("9"), None, Some("-7")],
};

impl Sample {
    fn categories(self) -> [&'static str; 3] {
        ["Q1", self.middle, "Q3"]
    }

    fn definition(self, sheet: ObjectId) -> Chart {
        let range = |first_column| CellRange {
            table: sheet,
            first_row: 1,
            first_column,
            row_count: 3,
            column_count: 1,
        };
        let mut series = Series::new(self.name.into(), ChartKind::Column, range(1));
        series.name_cell = Some(CellAddress {
            table: sheet,
            row: 0,
            column: 1,
        });
        series.categories = Some(range(0));
        series.labels.value = true;
        Chart::new(self.title.into(), vec![series])
    }

    fn data(self) -> SeriesData {
        SeriesData {
            name: self.name.into(),
            categories: Some(
                self.categories()
                    .into_iter()
                    .map(|s| Some(s.into()))
                    .collect(),
            ),
            values: self
                .values
                .into_iter()
                .map(|v| v.map(|n| n.parse().unwrap()))
                .collect(),
            outer: Vec::new(),
            category_numbers: None,
            value_format: None,
            category_format: None,
            hidden: Vec::new(),
            errors: Vec::new(),
        }
    }

    fn populate(self, table: &mut Table) -> Result<()> {
        table.set(0, 1, cell(self.name))?;
        for (index, (label, number)) in self.categories().into_iter().zip(self.values).enumerate() {
            let row = index as u32 + 1;
            table.set(row, 0, cell(label))?;
            if let Some(n) = number {
                table.set(row, 1, cell(n))?;
            } else {
                table.remove(row, 1);
            }
        }
        Ok(())
    }

    fn check_table(self, table: &Table) {
        let text = |row, col| {
            table
                .cell(row, col)
                .map(|c| c.text.as_str())
                .filter(|s| !s.is_empty())
        };
        assert_eq!(text(0, 1), Some(self.name));
        for (i, (label, number)) in self.categories().into_iter().zip(self.values).enumerate() {
            assert_eq!(text(i as u32 + 1, 0), Some(label));
            assert_eq!(text(i as u32 + 1, 1), number);
        }
    }
}

fn cell(text: &str) -> Cell {
    Cell {
        text: text.into(),
        ..Cell::default()
    }
}

fn grid(snapshot: &Snapshot, id: ObjectId) -> Result<&Table> {
    let Object::Table(table) = snapshot.model().object(id)? else {
        return Err(FileError::InvalidPackage);
    };
    Ok(table)
}

fn graph(snapshot: &Snapshot, id: ObjectId) -> Result<&Chart> {
    let Object::Chart(chart) = snapshot.model().object(id)? else {
        return Err(FileError::InvalidPackage);
    };
    Ok(chart)
}

fn file(format: FileFormat, i: usize) -> String {
    match format {
        Docx(_) => format!("word/charts/chart{}.xml", i + 1),
        Odt(_) => format!("Object{}/{CONTENT}", i + 1),
        _ => unreachable!(),
    }
}

fn book(i: usize) -> String {
    format!("word/embeddings/{}.xlsx", i + 1)
}

fn body(format: FileFormat) -> &'static str {
    if matches!(format, Docx(_)) {
        DOCUMENT
    } else {
        CONTENT
    }
}

fn xml(data: &[u8]) -> Result<&str> {
    std::str::from_utf8(data).map_err(|_| FileError::InvalidXml)
}

fn seed(class: Conformance, sample: Sample) -> Result<(Session<'static>, Snapshot, ObjectId)> {
    let mut session = Session::default();
    let workbook = session.create(Xlsx(class))?;
    let doc = session.document(workbook)?;
    let original = doc.snapshot()?;
    let id = original.model().order()[0];
    let mut table = grid(&original, id)?.clone();
    sample.populate(&mut table)?;
    table.set(0, 3, cell("EOC"))?;
    let edited = doc.edit(original.version(), |tx| {
        tx.replace(id, Object::Table(table))?;
        tx.insert(Object::Chart(sample.definition(id)))?;
        Ok(())
    })?;
    let chart = edited.model().order()[1];
    Ok((session, edited, chart))
}

fn namespaces(class: Conformance) -> (&'static str, &'static str) {
    match class {
        Strict => (
            "http://purl.oclc.org/ooxml/drawingml",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/drawingml/2006",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    }
}

fn drawing(class: Conformance, i: usize) -> String {
    let (drawing, rel) = namespaces(class);
    let (start, wrap, end) = if i == 0 {
        ("<wp:inline>", "", "</wp:inline>")
    } else {
        (
            concat!(
                r#"<wp:anchor simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">"#,
                r#"<wp:simplePos x="0" y="0"/>"#,
                r#"<wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>"#,
                r#"<wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>"#,
            ),
            "<wp:wrapNone/>",
            "</wp:anchor>",
        )
    };
    let id = i + 1;
    let reference = C_REL[i];
    format!(
        r#"<w:p><w:r><w:drawing xmlns:wp="{drawing}/wordprocessingDrawing" xmlns:a="{drawing}/main" xmlns:c="{drawing}/chart" xmlns:r="{rel}">{start}<wp:extent cx="3600000" cy="1800000"/>{wrap}<wp:docPr id="{id}" name="C{id}"/><a:graphic><a:graphicData uri="{drawing}/chart"><c:chart r:id="{reference}"/></a:graphicData></a:graphic>{end}</w:drawing></w:r></w:p>"#
    )
}

fn docx(parts: &mut Parts, class: Conformance, protected: bool) -> Result<()> {
    let (_, rel) = namespaces(class);
    let mut overrides = String::new();
    let mut links = Vec::new();
    let mut content = "<w:p><w:r><w:t>1</w:t></w:r></w:p>".to_owned();
    for (i, sample) in [FIRST, SECOND].into_iter().enumerate() {
        let n = i + 1;
        let (session, source, id) = seed(class, sample)?;
        let (chart, data) = session.encode_embedded_chart(&source, id, B_REL)?;
        let name = file(Docx(class), i);
        let workbook = book(i);
        overrides.push_str(&format!(
            r#"<Override PartName="/{name}" ContentType="{CHART_TYPE}"/><Override PartName="/{workbook}" ContentType="{BOOK_TYPE}"/>"#
        ));
        links.push(format!(
            r#"<Relationship Id="{}" Type="{rel}/chart" Target="charts/chart{n}.xml"/>"#,
            C_REL[i]
        ));
        let refs = format!(
            r#"<Relationships xmlns="{PACKAGE_RELS}"><Relationship Id="{B_REL}" Type="{rel}/package" Target="../embeddings/{n}.xlsx"/></Relationships>"#
        );
        parts.insert(
            format!("word/charts/_rels/chart{n}.xml.rels"),
            refs.into_bytes(),
        );
        parts.insert(name, chart.into_bytes());
        parts.insert(workbook, data);
        let frame = drawing(class, i);
        if i == 0 && protected {
            content.push_str(&format!(
                r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent>{frame}</w:sdtContent></w:sdt>"#
            ));
        } else {
            content.push_str(&frame);
        }
    }
    // Relationship order differs from anchor order.
    links.reverse();
    let rels = format!(
        r#"<Relationships xmlns="{PACKAGE_RELS}">{}</Relationships>"#,
        links.concat()
    );
    parts.insert(LINKS.into(), rels.into_bytes());
    let types = xml(&parts[TYPES])?.replace("</Types>", &format!("{overrides}</Types>"));
    parts.insert(TYPES.into(), types.into_bytes());
    let text = xml(&parts[DOCUMENT])?.replace("<w:p/>", &content);
    parts.insert(DOCUMENT.into(), text.into_bytes());
    Ok(())
}

fn odt(parts: &mut Parts, version: OdfVersion, protected: bool) -> Result<()> {
    let mut content = "<text:p>1</text:p>".to_owned();
    let mut entries = String::new();
    for (i, sample) in [FIRST, SECOND].into_iter().enumerate() {
        let (_, source, id) = seed(Strict, sample)?;
        let sheet = graph(&source, id)?.series[0].values.unwrap().table;
        let data = chart::write_odf(&source, id, &[(sheet, LOCAL)], version)?
            .replace(r#"xlink:href="..""#, r#"xlink:href=".""#);
        let name = file(Odt(version), i);
        let n = i + 1;
        entries.push_str(&format!(
            r#"<manifest:file-entry manifest:full-path="Object{n}/" manifest:media-type="{ODF_TYPE}"/><manifest:file-entry manifest:full-path="{name}" manifest:media-type="text/xml"/>"#
        ));
        parts.insert(name, data.into_bytes());
        let frame = format!(
            r#"<text:p><draw:frame text:anchor-type="as-char" svg:width="10cm" svg:height="5cm"><draw:object xmlns:xlink="{XLINK}" xlink:href="./Object{n}" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/></draw:frame></text:p>"#
        );
        if protected && i == 0 {
            content.push_str(&format!(
                r#"<text:section text:name="Q1" text:protected="true">{frame}</text:section>"#
            ));
        } else {
            content.push_str(&frame);
        }
    }
    let text = xml(&parts[CONTENT])?.replace("<text:p/>", &content);
    parts.insert(CONTENT.into(), text.into_bytes());
    let manifest = xml(&parts[INDEX])?.replace(
        "</manifest:manifest>",
        &format!("{entries}</manifest:manifest>"),
    );
    parts.insert(INDEX.into(), manifest.into_bytes());
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Anchors {
    Separate,
    Protected,
    Shared,
}

fn fixture(format: FileFormat, anchors: Anchors) -> Result<Vec<u8>> {
    let mut blank = Session::default();
    let id = blank.create(format)?;
    assert_eq!(blank.word_chart_count(id)?, 0);
    let mut parts = Parts::new();
    for part in blank.parts(id)? {
        parts.insert(part.name.to_owned(), blank.part(id, part.name)?.to_vec());
    }
    let protected = anchors == Anchors::Protected;
    match format {
        Docx(class) => docx(&mut parts, class, protected)?,
        Odt(version) => odt(&mut parts, version, protected)?,
        _ => unreachable!(),
    }
    if anchors == Anchors::Shared {
        let (second, first) = match format {
            Docx(_) => (C_REL[1], C_REL[0]),
            Odt(_) => ("./Object2", "./Object1"),
            _ => unreachable!(),
        };
        let path = body(format);
        let text = xml(&parts[path])?.replace(second, first);
        parts.insert(path.into(), text.into_bytes());
    }
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    if let Some(data) = parts.remove("mimetype") {
        zip.start_file("mimetype", opts)?;
        zip.write_all(&data)?;
    }
    for (name, data) in parts {
        zip.start_file(name, opts)?;
        zip.write_all(&data)?;
    }
    Ok(zip.finish()?.into_inner())
}

fn open(
    session: &mut Session<'_>,
    parent: DocumentId,
    index: usize,
    expected: Sample,
) -> Result<(Snapshot, ObjectId)> {
    let (doc, id) = session.open_word_chart(parent, index)?;
    let snapshot = session.document(doc)?.snapshot()?;
    let chart = graph(&snapshot, id)?;
    let sheet = chart.series[0].values.unwrap().table;
    assert_eq!(chart, &expected.definition(sheet));
    expected.check_table(grid(&snapshot, sheet)?);
    assert_eq!(snapshot.chart_data(id)?.series, [expected.data()]);
    Ok((snapshot, id))
}

fn revise(
    session: &Session<'_>,
    source: &(Snapshot, ObjectId),
    sample: Sample,
) -> Result<Snapshot> {
    let (base, id) = source;
    let mut chart = graph(base, *id)?.clone();
    let sheet = chart.series[0].values.unwrap().table;
    let mut table = grid(base, sheet)?.clone();
    sample.populate(&mut table)?;
    // Only the linked cell changes the series name.
    chart.title = sample.title.into();
    let document = session.document(base.version().document)?;
    let updated = document.edit(base.version(), |tx| {
        tx.replace(sheet, Object::Table(table))?;
        tx.replace(*id, Object::Chart(chart))
    })?;
    assert_eq!(updated.chart_data(*id)?.series, [sample.data()]);
    Ok(updated)
}

fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Node<'a, 'i> {
    let mut children = node.children().filter(|n| n.tag_name().name() == name);
    let first = children.next().unwrap();
    assert!(children.next().is_none());
    first
}

fn cache(series: Node<'_, '_>, field: &str, cells: &str, values: &[Option<&str>]) {
    let (reference, cache) = if field == "val" {
        ("numRef", "numCache")
    } else {
        ("strRef", "strCache")
    };
    let source = child(child(series, field), reference);
    assert!(child(source, "f").text().unwrap().ends_with(cells));
    let data = child(source, cache);
    let count = child(data, "ptCount").attribute("val").unwrap();
    assert_eq!(count.parse::<usize>().unwrap(), values.len());
    let actual: Vec<_> = data
        .children()
        .filter(|n| n.tag_name().name() == "pt")
        .map(|point| {
            let index = point.attribute("idx").unwrap().parse::<usize>().unwrap();
            (index, child(point, "v").text().unwrap())
        })
        .collect();
    let expected: Vec<_> = values
        .iter()
        .enumerate()
        .filter_map(|(i, value)| value.map(|v| (i, v)))
        .collect();
    assert_eq!(actual, expected);
}

fn check_docx_chart(
    source: &str,
    workbook: &[u8],
    class: Conformance,
    expected: Sample,
) -> Result<()> {
    let tree = roxmltree::Document::parse(source).unwrap();
    let root = tree.root_element();
    let (drawing, rel) = namespaces(class);
    assert!(root.has_tag_name((format!("{drawing}/chart").as_str(), "chartSpace")));
    assert_eq!(
        child(root, "externalData").attribute((rel, "id")),
        Some(B_REL)
    );
    let chart = child(root, "chart");
    let title = child(chart, "title")
        .descendants()
        .find(|n| n.tag_name().name() == "t")
        .unwrap();
    assert_eq!(title.text(), Some(expected.title));
    let series = child(child(child(chart, "plotArea"), "barChart"), "ser");
    cache(series, "tx", "!$B$1", &[Some(expected.name)]);
    cache(
        series,
        "cat",
        "!$A$2:$A$4",
        &expected.categories().map(Some),
    );
    cache(series, "val", "!$B$2:$B$4", &expected.values);

    let mut session = Session::default();
    let document = session.open_bytes(workbook)?;
    assert_eq!(session.input(document)?, Input::Document(Xlsx(class)));
    let snapshot = session.document(document)?.snapshot()?;
    let table = grid(&snapshot, snapshot.model().order()[0])?;
    expected.check_table(table);
    assert_eq!(table.cell(0, 3).unwrap().text, "EOC");
    let raw = session.part(document, "xl/worksheets/sheet1.xml")?;
    let sheet = roxmltree::Document::parse(xml(raw)?).unwrap();
    for (address, value) in ["B2", "B3", "B4"].into_iter().zip(expected.values) {
        let cell = sheet
            .descendants()
            .find(|n| n.attribute("r") == Some(address));
        if value.is_some() {
            assert_eq!(cell.unwrap().attribute("t").unwrap_or("n"), "n");
        }
        let stored = cell
            .and_then(|c| c.children().find(|n| n.tag_name().name() == "v"))
            .and_then(|v| v.text());
        assert_eq!(stored, value);
    }
    Ok(())
}

fn odt_text(parent: Node<'_, '_>) -> String {
    let mut text = String::new();
    for node in child(parent, "p").children() {
        if node.is_text() {
            text.push_str(node.text().unwrap());
        } else {
            assert_eq!(node.tag_name().name(), "s");
            text.push(' ');
        }
    }
    text
}

fn cells<'a, 'i>(row: Node<'a, 'i>) -> [Node<'a, 'i>; 2] {
    let mut columns = row
        .children()
        .filter(|n| n.has_tag_name((TABLE, "table-cell")));
    let cells = [columns.next().unwrap(), columns.next().unwrap()];
    assert!(columns.next().is_none());
    cells
}

fn check_odt_chart(source: &str, expected: Sample) {
    let tree = roxmltree::Document::parse(source).unwrap();
    let graph = tree
        .descendants()
        .find(|n| n.has_tag_name((CHART, "chart")))
        .unwrap();
    assert_eq!(graph.attribute((XLINK, "href")), Some("."));
    assert_eq!(odt_text(child(graph, "title")), expected.title);
    let plot = child(graph, "plot-area");
    let series = child(plot, "series");
    assert_eq!(
        series.attribute((CHART, "values-cell-range-address")),
        Some("$'local-table'.$B$2:.$B$4")
    );
    assert_eq!(
        series.attribute((CHART, "label-cell-address")),
        Some("$'local-table'.$B$1")
    );
    let categories = plot
        .descendants()
        .find(|n| n.has_tag_name((CHART, "categories")))
        .unwrap();
    assert_eq!(
        categories.attribute((TABLE, "cell-range-address")),
        Some("$'local-table'.$A$2:.$A$4")
    );
    let table = child(graph, "table");
    assert_eq!(table.attribute((TABLE, "name")), Some(LOCAL));
    let header = child(child(table, "table-header-rows"), "table-row");
    assert_eq!(odt_text(cells(header)[1]), expected.name);
    let mut rows = child(table, "table-rows")
        .children()
        .filter(Node::is_element);
    for (category, value) in expected.categories().into_iter().zip(expected.values) {
        let [label, number] = cells(rows.next().unwrap());
        assert_eq!(odt_text(label), category);
        assert_eq!(
            number.attribute((OFFICE, "value-type")),
            value.map(|_| "float")
        );
        assert_eq!(number.attribute((OFFICE, "value")), value);
        if let Some(text) = value {
            assert_eq!(odt_text(number), text);
        } else {
            assert!(
                number
                    .descendants()
                    .filter(Node::is_text)
                    .all(|n| n.text().unwrap().is_empty())
            );
        }
    }
    assert!(rows.next().is_none());
}

fn check_text(snapshot: &Snapshot, text: &str) -> Result<()> {
    let model = snapshot.model();
    assert_eq!(
        model.object(model.order()[0])?,
        &Object::Paragraph(text.into())
    );
    Ok(())
}

fn check_saved(
    session: &Session<'_>,
    parent: &Snapshot,
    supplied: &[&Snapshot],
    expected: [Sample; 2],
    changed: &[usize],
    text: &str,
) -> Result<()> {
    let original = parent.version().document;
    let Input::Document(format) = session.input(original)? else {
        panic!()
    };
    let output = session.encode_with_word_charts(parent, SaveTarget::NewFile, supplied)?;
    let mut reopened = Session::default();
    let id = reopened.open_bytes(&output)?;
    assert_eq!(reopened.input(id)?, Input::Document(format));
    assert_eq!(reopened.word_chart_count(id)?, 2);
    check_text(&reopened.document(id)?.snapshot()?, text)?;
    assert_eq!(session.parts(original)?.len(), reopened.parts(id)?.len());
    for part in session.parts(original)? {
        let name = part.name;
        let touched = changed
            .iter()
            .any(|&i| name == file(format, i) || (matches!(format, Docx(_)) && name == book(i)));
        if !touched && (name != body(format) || text == "1") {
            assert_eq!(
                reopened.part(id, name)?,
                session.part(original, name)?,
                "{name}"
            );
        }
    }
    for (i, sample) in expected.into_iter().enumerate() {
        let source = xml(reopened.part(id, &file(format, i))?)?;
        match format {
            Docx(class) => check_docx_chart(source, reopened.part(id, &book(i))?, class, sample)?,
            Odt(_) => check_odt_chart(source, sample),
            _ => unreachable!(),
        }
        open(&mut reopened, id, i, sample)?;
    }
    Ok(())
}

fn roundtrip(format: FileFormat) -> Result<()> {
    let mut session = Session::default();
    let parent = session.open_bytes(&fixture(format, Anchors::Separate)?)?;
    assert_eq!(session.input(parent)?, Input::Document(format));
    assert_eq!(session.word_chart_count(parent)?, 2);
    assert_eq!(
        session.open_word_chart(parent, 2),
        Err(FileError::InvalidRange)
    );
    let base = session.document(parent)?.snapshot()?;
    check_text(&base, "1")?;
    let first = open(&mut session, parent, 0, FIRST)?;
    let second = open(&mut session, parent, 1, SECOND)?;
    check_saved(
        &session,
        &base,
        &[&first.0, &second.0],
        [FIRST, SECOND],
        &[],
        "1",
    )?;

    let paragraph = base.model().order()[0];
    let edited = session.document(parent)?.edit(base.version(), |tx| {
        tx.replace(paragraph, Object::Paragraph("2".into()))
    })?;
    let a = revise(&session, &first, UPDATED)?;
    let b = revise(&session, &second, OTHER)?;
    check_saved(&session, &base, &[&a], [UPDATED, SECOND], &[0], "1")?;
    // A live edit in an omitted child must never leak into the package.
    check_saved(&session, &edited, &[&a], [UPDATED, SECOND], &[0], "2")?;
    check_saved(&session, &edited, &[&b, &a], [UPDATED, OTHER], &[0, 1], "2")?;
    let undone = session.document(a.version().document)?.undo(a.version())?;
    check_saved(&session, &edited, &[&undone], [FIRST, SECOND], &[], "2")?;
    check_saved(&session, &base, &[], [FIRST, SECOND], &[], "1")
}

#[test]
fn docx_inline_and_floating_charts_reopen_with_independent_workbooks() -> Result<()> {
    for format in WORD {
        roundtrip(format)?;
    }
    Ok(())
}

#[test]
fn odt_charts_reopen_with_their_own_tables_across_profiles() -> Result<()> {
    for format in OPEN {
        roundtrip(format)?;
    }
    Ok(())
}

#[test]
fn child_snapshots_belong_to_one_live_parent_and_one_destination() -> Result<()> {
    for format in WORD.into_iter().chain(OPEN) {
        let mut session = Session::default();
        let bytes = fixture(format, Anchors::Separate)?;
        let parent = session.open_bytes(&bytes)?;
        let other = session.open_bytes(&bytes)?;
        let base = session.document(parent)?.snapshot()?;
        let foreign = session.document(other)?.snapshot()?;
        let child = open(&mut session, parent, 0, FIRST)?;
        let edited = revise(&session, &child, UPDATED)?;
        let target = SaveTarget::NewFile;
        let wrong = FileError::Model(ModelError::WrongDocument);
        assert_eq!(
            session.encode_with_word_charts(&base, target, &[&edited, &edited]),
            Err(FileError::InvalidRange)
        );
        let duplicate = open(&mut session, parent, 0, FIRST)?;
        assert_eq!(
            session.encode_with_word_charts(&base, target, &[&edited, &duplicate.0]),
            Err(FileError::InvalidRange)
        );
        assert_eq!(
            session.encode_with_word_charts(&foreign, target, &[&edited]),
            Err(wrong)
        );
        assert_eq!(
            session.encode_with_word_charts(&base, target, &[&foreign]),
            Err(wrong)
        );
        assert_eq!(
            session.encode_with_word_charts(&base, SaveTarget::Original, &[&edited]),
            Err(FileError::NeedsNewFile)
        );
        session.close(edited.version().document)?;
        assert_eq!(
            session.encode_with_word_charts(&base, target, &[&edited]),
            Err(wrong)
        );
        check_saved(&session, &base, &[], [FIRST, SECOND], &[], "1")?;
    }
    Ok(())
}

#[test]
fn protected_anchor_cannot_be_edited_and_does_not_hide_its_neighbour() -> Result<()> {
    for format in WORD.into_iter().chain(OPEN) {
        let mut session = Session::default();
        let parent = session.open_bytes(&fixture(format, Anchors::Protected)?)?;
        assert_eq!(session.word_chart_count(parent)?, 2);
        assert_eq!(session.open_word_chart(parent, 0), Err(FileError::ReadOnly));
        open(&mut session, parent, 1, SECOND)?;
    }
    Ok(())
}

#[test]
fn shared_chart_requires_a_unique_destination_and_a_complete_parent() -> Result<()> {
    for format in WORD.into_iter().chain(OPEN) {
        let mut session = Session::default();
        let bytes = fixture(format, Anchors::Shared)?;
        let parent = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(session.word_chart_count(parent), Err(FileError::Incomplete));
        assert_eq!(
            session.open_word_chart(parent, 0),
            Err(FileError::Incomplete)
        );
        let remaining = session.prepare_load(parent, 2)?.unwrap();
        session.publish_load(parent, remaining)?;
        assert_eq!(session.word_chart_count(parent)?, 2);
        for index in 0..2 {
            assert_eq!(
                session.open_word_chart(parent, index),
                Err(FileError::Unrepresentable)
            );
        }
    }
    Ok(())
}
