use super::*;
use Conformance::{Strict, Transitional};
use eoc_model::{
    Alignment, BorderStyle, CellAddress, CellBorder, CellDirection, DiagnosticKind, Document,
    Location, Model, ModelError, Object, ObjectId, ParagraphFormat, PreferredWidth, Snapshot,
    Transaction, VerticalAlign,
};

use crate::opc::Opc;
use crate::{Parts, word};

const CLASSES: [Conformance; 2] = [Strict, Transitional];
const MAIN: &str = "word/document.xml";

fn document(inner: &str, class: Conformance) -> String {
    format!(r#"<w:tbl xmlns:w="{}">{inner}</w:tbl>"#, class.word())
}

/// A document with this table alone, and the styles or the theme it uses.
fn package(table: &str, class: Conformance, related: &[(&str, &str)]) -> Result<Parts> {
    let mut parts = crate::opc::unstyled(class)?;
    let (w, r) = (class.word(), class.rel());
    parts.set(
        MAIN,
        format!(
            r#"<w:document xmlns:w="{w}" xmlns:x="http://schemas.microsoft.com/office/word/2010/wordml"><w:body>{table}</w:body></w:document>"#
        ),
    )?;
    let mut links = String::new();
    for (kind, text) in related {
        links.push_str(&format!(
            r#"<Relationship Id="{kind}" Type="{r}/{kind}" Target="{kind}.xml"/>"#
        ));
        parts.add(&format!("word/{kind}.xml"), (*text).to_owned())?;
    }
    if !links.is_empty() {
        parts.add(
            "word/_rels/document.xml.rels",
            format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{links}</Relationships>"#
            ),
        )?;
    }
    Ok(parts)
}

fn load(parts: &Parts, remaining: &mut usize) -> Result<Model> {
    let mut model = Model::default();
    word::read(&Opc::open(parts)?, 0..usize::MAX, &mut model, remaining)?;
    Ok(model)
}

/// The table with the text of its cells in one piece. Unsupported when it was only kept.
fn plain(model: &Model) -> Result<Table> {
    let &id = model.order().first().ok_or(Error::Unsupported)?;
    Ok(model.plain_table(id)?)
}

fn open(parts: &Parts) -> Result<Table> {
    plain(&load(parts, &mut MAX_EXPANDED_BYTES.clone())?)
}

fn decode(source: &str, class: Conformance) -> Result<Table> {
    open(&package(source, class, &[])?)
}

/// The markup of this table after it was inserted into a new document.
fn write(table: &Table, class: Conformance) -> Result<String> {
    let parts = package("", class, &[])?;
    let (_, saved) = edit(&parts, |tx, _| {
        let id = tx.insert(Object::Table(table.clone()))?;
        tx.adopt_cells(id)
    })?;
    let text = text(&saved)?;
    let range = text.find("<w:tbl ").zip(text.rfind("</w:body>"));
    let (start, end) = range.ok_or(Error::InvalidPackage)?;
    Ok(text[start..end].to_owned())
}

/// The first block of a cell.
fn block(model: &Model, row: u32, column: u32) -> ObjectId {
    let table = model.order()[0];
    let cell = CellAddress { table, row, column };
    model.story(cell).unwrap()[0]
}

/// The edited document, and the package as it is written then.
fn edit(
    parts: &Parts,
    change: impl FnOnce(&mut Transaction<'_>, &Model) -> std::result::Result<(), ModelError>,
) -> Result<(Snapshot, Parts)> {
    let doc = Document::new(load(parts, &mut MAX_EXPANDED_BYTES.clone())?)?;
    let before = doc.snapshot()?;
    let after = doc.edit(before.version(), |tx| change(tx, before.model()))?;
    let mut saved = parts.clone();
    Opc::open(parts)?.write(before.model(), after.model(), &mut saved)?;
    Ok((after, saved))
}

fn text(parts: &Parts) -> Result<&str> {
    std::str::from_utf8(parts.bytes(MAIN)?).map_err(|_| Error::InvalidPackage)
}

fn cell(text: &str) -> Cell {
    Cell {
        text: text.into(),
        ..Cell::default()
    }
}

fn edge(style: BorderStyle, width: u16) -> CellBorder {
    CellBorder {
        width_eighth_pt: width,
        color: [0x16, 0x34, 0x5A],
        style,
    }
}

fn single(text: &str) -> Result<Table> {
    let mut table = Table::new(1, 1)?;
    table.set(0, 0, cell(text))?;
    Ok(table)
}

#[test]
fn cell_run_languages_survive_a_rebuild_and_declarations_we_do_not_model_survive_an_edit()
-> Result<()> {
    let row = r#"<w:tr><w:tc><w:p><w:r><w:rPr><w:lang w:val="en-GB"/></w:rPr><w:t>colour</w:t></w:r></w:p></w:tc></w:tr>"#;
    for class in CLASSES {
        let table = decode(&document(row, class), class)?;
        let layout = table.document_layout().unwrap();
        assert_eq!(
            layout.cells[&(0, 0)].format.language.as_deref(),
            Some("en-GB")
        );
        assert_eq!(decode(&write(&table, class)?, class)?, table);
        let other = row.replace("<w:lang ", r#"<w:lang w:eastAsia="zh-CN" "#);
        let source = package(&document(&other, class), class, &[])?;
        assert_eq!(open(&source)?, table);
        let (_, saved) = edit(&source, |tx, model| {
            tx.replace(block(model, 0, 0), Object::Paragraph("color".into()))
        })?;
        assert_eq!(text(&saved)?, text(&source)?.replace("colour", "color"));
    }
    Ok(())
}

#[test]
fn fixed_contract_grid_preserves_header_body_and_nonbreaking_row_dimensions() -> Result<()> {
    for class in CLASSES {
        let mut raw = String::from(
            r#"
            <w:tblPr><w:tblW w:w="9360" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
            <w:tblGrid><w:gridCol w:w="1in"/><w:gridCol w:w="7920"/></w:tblGrid>"#,
        );
        for index in 0..45 {
            let header = if index == 0 { "<w:tblHeader/>" } else { "" };
            raw.push_str(&format!(r#"
                <w:tr><w:trPr><w:cantSplit/><w:trHeight w:val="480" w:hRule="exact"/>{header}</w:trPr>
                <w:tc><w:tcPr><w:tcW w:w="1440" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>{index}</w:t></w:r></w:p></w:tc>
                <w:tc><w:tcPr><w:tcW w:w="7920" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>1250.00</w:t></w:r></w:p></w:tc></w:tr>"#));
        }
        let original = decode(&document(&raw, class), class)?;
        assert_eq!((original.rows(), original.columns()), (45, 2));
        assert_eq!(original.cell(44, 0), Some(&cell("44")));
        let layout = original.document_layout().unwrap();
        assert!(layout.fixed);
        assert_eq!(layout.header_rows, 1);
        assert_eq!(layout.widths, [1440, 7920]);
        assert_eq!(layout.preferred_width, Some(PreferredWidth::Twips(9360)));
        assert_eq!(
            layout.cells[&(44, 0)].preferred_width,
            Some(PreferredWidth::Twips(1440))
        );
        assert_eq!(layout.rows.len(), 45);
        assert!(
            layout
                .rows
                .values()
                .all(|r| r.keep_together && r.exact && r.height == Some(480))
        );
        let mut edited = original.clone();
        edited.set(44, 1, cell("1275.00"))?;
        assert_eq!(decode(&write(&edited, class)?, class)?, edited);
        assert_eq!(original.cell(44, 1), Some(&cell("1250.00")));
    }
    Ok(())
}

#[test]
fn merged_rectangles_keep_ordered_nested_blocks_outer_edges_and_editable_split_cells() -> Result<()>
{
    let mut source = Table::new(3, 3)?;
    source.set(0, 0, cell(" A&<\t\n\n中 "))?;
    source.set(0, 2, cell("B"))?;
    source.set(1, 2, cell("C"))?;
    source.set(2, 1, cell("D"))?;
    source.merge(0, 0, 2, 2)?;
    let mut layout = TableLayout {
        widths: vec![720, 1440, 2160],
        header_rows: 2,
        ..TableLayout::default()
    };
    layout.rows.insert(
        2,
        RowLayout {
            height: Some(400),
            ..RowLayout::default()
        },
    );
    layout.cells.insert(
        (0, 0),
        CellLayout {
            preferred_width: None,
            margins: [None; 4],
            format: eoc_model::Format {
                bold: Some(true),
                ..eoc_model::Format::default()
            },
            complex: eoc_model::ComplexValues::default(),
            horizontal: Some(Alignment::Center),
            line: Some(eoc_model::LineSpacing::Exact(300)),
            vertical: VerticalAlign::Bottom,
            direction: CellDirection::RightToLeft,
            fill: Some([0x47, 0xB2, 0xAB]),
            transparency: 0,
            borders: [
                Some(edge(BorderStyle::Single, 8)),
                Some(edge(BorderStyle::Dotted, 4)),
                Some(edge(BorderStyle::Double, 12)),
                Some(edge(BorderStyle::Dashed, 6)),
            ],
            story: Vec::new(),
            runs: None,
            flow: None,
            nested: vec![
                (0, single("1")?),
                (1, single("2")?),
                (1, single("3")?),
                (3, single("4")?),
            ],
        },
    );
    for (position, direction, horizontal) in [
        ((0, 2), CellDirection::TopToBottom, Alignment::End),
        ((1, 2), CellDirection::BottomToTop, Alignment::Start),
        ((2, 1), CellDirection::LeftToRight, Alignment::Justify),
    ] {
        layout.cells.insert(
            position,
            CellLayout {
                horizontal: Some(horizontal),
                vertical: VerticalAlign::Center,
                direction,
                ..CellLayout::default()
            },
        );
    }
    source.set_document_layout(layout)?;
    for class in CLASSES {
        let written = write(&source, class)?;
        let w = class.word();
        let doc = xml::parse(&written)?;
        let root = doc.root_element();
        assert!(root.has_tag_name((w, "tbl")));
        let descendants = |tag| root.descendants().filter(move |n| n.has_tag_name((w, tag)));
        let values = |tag| {
            descendants(tag)
                .map(|n| n.attribute((w, "val")).unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(values("gridSpan"), ["2", "2"]);
        assert_eq!(values("vMerge"), ["restart", "continue"]);
        let expected = if class == Strict {
            ["rl", "lr"]
        } else {
            ["tbRl", "btLr"]
        };
        assert_eq!(values("textDirection"), expected);
        assert_eq!(descendants("bidi").count(), 4);
        let first = descendants("tc").next().unwrap();
        let blocks = first
            .children()
            .filter(Node::is_element)
            .map(|n| n.tag_name().name())
            .collect::<Vec<_>>();
        assert_eq!(
            blocks,
            ["tcPr", "tbl", "p", "tbl", "tbl", "p", "p", "tbl", "p"]
        );
        let edges = descendants("tcBorders")
            .map(|node| {
                node.children()
                    .filter(Node::is_element)
                    .map(|n| n.tag_name().name())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            edges,
            [vec!["top", "start", "end"], vec!["start", "bottom", "end"]]
        );
        // The cell ended with a table, so an empty line follows it.
        let mut expected = source.clone();
        let mut head = source.cell(0, 0).unwrap().clone();
        head.text.push('\n');
        expected.set(0, 0, head)?;
        let mut copy = decode(&written, class)?;
        assert_eq!(copy, expected);
        assert!(!copy.is_anchor(1, 1));
        copy.split(0, 0)?;
        assert!(copy.is_anchor(1, 1));
        copy.set(1, 1, cell("5"))?;
        let result = write(&copy, class)?;
        assert!(!result.contains("vMerge") && !result.contains("gridSpan"));
        assert_eq!(decode(&result, class)?, copy);
    }
    Ok(())
}

#[test]
fn inferred_grids_read_without_properties_and_legacy_horizontal_groups_normalize() -> Result<()> {
    for class in CLASSES {
        let bare = document(
            r#"<w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr>"#,
            class,
        );
        assert_eq!(decode(&bare, class)?, Table::new(1, 2)?);
        let inferred = document(
            r#"<w:tr>
            <w:tc><w:tcPr><w:tcW w:w="1in"/></w:tcPr><w:p/></w:tc>
            <w:tc><w:tcPr><w:tcW w:w="720" w:type="dxa"/></w:tcPr><w:p/></w:tc></w:tr>"#,
            class,
        );
        let table = decode(&inferred, class)?;
        let layout = table.document_layout().unwrap();
        assert!(layout.widths.is_empty());
        assert_eq!(
            layout.cells[&(0, 0)].preferred_width,
            Some(PreferredWidth::Twips(1440))
        );
        assert_eq!(
            layout.cells[&(0, 1)].preferred_width,
            Some(PreferredWidth::Twips(720))
        );
        assert_eq!(table.cells().count(), 0);
        assert_eq!(decode(&write(&table, class)?, class)?, table);
    }
    let legacy = r#"<w:tr>
        <w:tc><w:tcPr><w:hMerge w:val="restart"/><w:tcBorders><w:left w:val="single" w:color="16345A" w:sz="8"/></w:tcBorders></w:tcPr>
        <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>A</w:t></w:r></w:p></w:tc>
        <w:tc><w:tcPr><w:hMerge/><w:tcBorders><w:right w:val="double" w:color="16345A" w:sz="12"/></w:tcBorders></w:tcPr><w:p/></w:tc>
        </w:tr>"#;
    let table = decode(&document(legacy, Transitional), Transitional)?;
    assert_eq!(table.cell(0, 0).unwrap().column_span, 2);
    let layout = &table.document_layout().unwrap().cells[&(0, 0)];
    assert_eq!(layout.horizontal, Some(Alignment::End));
    assert_eq!(layout.borders[3], Some(edge(BorderStyle::Single, 8)));
    assert_eq!(layout.borders[1], Some(edge(BorderStyle::Double, 12)));
    let normalized = write(&table, Strict)?;
    assert!(normalized.contains("gridSpan") && !normalized.contains("hMerge"));
    assert_eq!(decode(&normalized, Strict)?, table);
    assert_eq!(
        decode(&document(legacy, Strict), Strict),
        Err(Error::Unsupported)
    );
    Ok(())
}

#[test]
fn inside_edges_do_not_escape_the_last_merged_row_or_column() -> Result<()> {
    let borders = r#"<w:tblPr><w:tblBorders><w:insideH w:val="single" w:color="16345A" w:sz="8"/>
        <w:insideV w:val="single" w:color="16345A" w:sz="8"/></w:tblBorders></w:tblPr>"#;
    let rows = r#"<w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p/></w:tc></w:tr>
        <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc></w:tr>"#;
    // The table keeps its line between rows, and nothing else. No cell shows it.
    let own = TableLayout {
        lines: [None, None, Some(edge(BorderStyle::Single, 8))],
        ..TableLayout::default()
    };
    for class in CLASSES {
        let merged = decode(&document(&format!("{borders}{rows}"), class), class)?;
        assert_eq!(merged.cell(0, 0).unwrap().row_span, 2);
        assert_eq!(merged.document_layout(), Some(&own));
        let bottom=rows.replace("<w:vMerge/>", r#"<w:vMerge/><w:tcBorders><w:bottom w:val="double" w:color="16345A" w:sz="12"/></w:tcBorders>"#);
        let framed = decode(&document(&format!("{borders}{bottom}"), class), class)?;
        assert_eq!(
            framed.document_layout().unwrap().cells[&(0, 0)].borders,
            [None, None, Some(edge(BorderStyle::Double, 12)), None]
        );
    }
    let cols = r#"<w:tr><w:tc><w:tcPr><w:hMerge w:val="restart"/></w:tcPr><w:p/></w:tc>
        <w:tc><w:tcPr><w:hMerge/></w:tcPr><w:p/></w:tc></w:tr>"#;
    let merged = decode(
        &document(&format!("{borders}{cols}"), Transitional),
        Transitional,
    )?;
    assert_eq!(merged.cell(0, 0).unwrap().column_span, 2);
    assert_eq!(merged.document_layout(), Some(&own));
    Ok(())
}

#[test]
fn explicit_edges_survive_conflicts_with_other_cells_and_grid_defaults() -> Result<()> {
    let raw = r#"<w:tblPr><w:tblBorders>
        <w:top w:val="single" w:sz="8" w:color="16345A"/>
        <w:insideV w:val="dotted" w:sz="4" w:color="16345A"/>
        </w:tblBorders><w:shd w:val="clear" w:fill="47B2AB"/></w:tblPr>
        <w:tr><w:tc><w:tcPr><w:tcBorders><w:end w:val="double" w:color="16345A" w:sz="12"/></w:tcBorders></w:tcPr><w:p/></w:tc>
        <w:tc><w:tcPr><w:tcBorders><w:start w:val="single" w:sz="8" w:color="16345A"/></w:tcBorders>
        <w:shd w:val="clear" w:fill="F7C478"/></w:tcPr><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr>"#;
    for class in CLASSES {
        let table = decode(&document(raw, class), class)?;
        let cells = &table.document_layout().unwrap().cells;
        let a = &cells[&(0, 0)];
        let b = &cells[&(0, 1)];
        assert_eq!(a.borders[0], Some(edge(BorderStyle::Single, 8)));
        assert_eq!(a.fill, Some([0x47, 0xB2, 0xAB]));
        assert_eq!(b.fill, Some([0xF7, 0xC4, 0x78]));
        assert_eq!(a.borders[1], Some(edge(BorderStyle::Double, 12)));
        assert_eq!(b.borders[3], Some(edge(BorderStyle::Single, 8)));
        assert_eq!(
            CellBorder::resolve(a.borders[1], b.borders[3]),
            a.borders[1]
        );
        assert_eq!(b.borders[1], Some(edge(BorderStyle::Dotted, 4)));
        assert_eq!(decode(&write(&table, class)?, class)?, table);
    }
    Ok(())
}

#[test]
fn text_and_options_we_do_not_model_leave_the_table_readable_and_its_source_intact() -> Result<()> {
    let known = [
        r#"<w:tblPr><w:tblStyle w:val="N"/></w:tblPr><w:tr><w:tc><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:hyperlink><w:r><w:t>X</w:t></w:r></w:hyperlink></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>A</w:t></w:r><w:r><w:t>1</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:br w:type="page"/></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p/><w:p><w:pPr><w:bidi/></w:pPr></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:shd w:val="clear" w:themeFill="accent2"/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcBorders><w:top w:val="single" w:sz="8" w:color="auto"/></w:tcBorders></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p/></w:tc></w:tr><w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:p/></w:tc></w:tr>"#,
        r#"<w:tblGrid><w:gridCol w:w="100"/><w:gridCol/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="200"/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcW w:type="pct" w:w="50.0000001%"/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc xmlns:x="urn:x" x:k="1"><w:p/></w:tc></w:tr>"#,
    ];
    for class in CLASSES {
        for input in known {
            let source = document(input, class);
            let parts = package(&format!("{source}<w:p/>"), class, &[])?;
            let model = load(&parts, &mut MAX_EXPANDED_BYTES.clone())?;
            let &[table, _] = model.order() else {
                return Err(Error::InvalidPackage);
            };
            assert!(matches!(model.object(table)?, Object::Table(_)), "{input}");
            let (_, saved) = edit(&parts, |tx, model| {
                tx.replace(model.order()[1], Object::Paragraph("1".into()))
            })?;
            assert!(text(&saved)?.contains(&source), "{input}");
        }
    }
    let class = Transitional;
    let layout = |index: usize| -> Result<TableLayout> {
        let table = decode(&document(known[index], class), class)?;
        Ok(table.document_layout().cloned().unwrap_or_default())
    };
    assert_eq!(layout(5)?, TableLayout::default());
    assert_eq!(
        layout(6)?.cells[&(0, 0)].borders[0],
        Some(CellBorder {
            width_eighth_pt: 8,
            color: [0; 3],
            style: BorderStyle::Single
        })
    );
    assert_eq!(layout(7)?.header_rows, 0);
    assert_eq!(layout(8)?.widths, [100]);
    Ok(())
}

#[test]
fn the_place_of_a_table_is_read_from_style_table_and_first_row_and_written_back() -> Result<()> {
    let class = Transitional;
    let w = class.word();
    let styles = format!(
        r#"<w:styles xmlns:w="{w}"><w:style w:type="table" w:default="1" w:styleId="N"><w:tblPr><w:tblInd w:w="0" w:type="dxa"/></w:tblPr></w:style><w:style w:type="table" w:styleId="C"><w:basedOn w:val="N"/><w:tblPr><w:jc w:val="center"/><w:tblInd w:w="700" w:type="dxa"/></w:tblPr></w:style></w:styles>"#
    );
    let centred = r#"<w:tblStyle w:val="C"/>"#;
    let unknown = |model: &Model| {
        let all = model.diagnostics();
        all.filter(|d| d.kind == DiagnosticKind::UnknownLayoutOption)
            .count()
    };
    for (properties, first, second, alignment, indent, named) in [
        ("", "", "", None, Some(0), 0),
        (centred, "", "", Some(Alignment::Center), Some(700), 0),
        (
            r#"<w:jc w:val="right"/>"#,
            "",
            "",
            Some(Alignment::End),
            Some(0),
            0,
        ),
        (
            r#"<w:tblInd w:w="-300" w:type="dxa"/>"#,
            "",
            "",
            None,
            Some(-300),
            0,
        ),
        (r#"<w:tblInd w:w="900"/>"#, "", "", None, Some(900), 0),
        (
            r#"<w:tblInd w:w="900" w:type="pct"/>"#,
            "",
            "",
            None,
            Some(0),
            1,
        ),
        ("", "center", "center", Some(Alignment::Center), Some(0), 0),
        ("", "center", "", Some(Alignment::Center), Some(0), 1),
        (r#"<w:jc w:val="both"/>"#, "", "", None, Some(0), 1),
    ] {
        let row = |jc: &str| {
            let jc = if jc.is_empty() {
                String::new()
            } else {
                format!(r#"<w:trPr><w:jc w:val="{jc}"/></w:trPr>"#)
            };
            format!("<w:tr>{jc}<w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc></w:tr>")
        };
        let inner = format!(
            "<w:tblPr>{properties}</w:tblPr>{}{}",
            row(first),
            row(second)
        );
        let source = document(&inner, class);
        let parts = package(&source, class, &[("styles", &styles)])?;
        let model = load(&parts, &mut MAX_EXPANDED_BYTES.clone())?;
        let layout = plain(&model)?
            .document_layout()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            (layout.alignment, layout.indent),
            (alignment, indent),
            "{inner}"
        );
        assert_eq!(unknown(&model), named, "{inner}");
    }
    for class in CLASSES {
        let mut table = single("1")?;
        table.set_document_layout(TableLayout {
            alignment: Some(Alignment::End),
            indent: Some(-40),
            lines: [
                Some(edge(BorderStyle::Single, 4)),
                None,
                Some(edge(BorderStyle::Double, 6)),
            ],
            widths: vec![900],
            ..TableLayout::default()
        })?;
        let written = write(&table, class)?;
        assert_eq!(decode(&written, class)?, table);
        let parts = package(&written, class, &[])?;
        let (after, saved) = edit(&parts, |tx, model| {
            let id = model.order()[0];
            let Object::Table(table) = model.object(id)? else {
                return Err(ModelError::InvalidLocation);
            };
            let mut table = table.clone();
            let mut layout = table.document_layout().cloned().unwrap_or_default();
            layout.alignment = Some(Alignment::Center);
            layout.indent = Some(60);
            table.set_document_layout(layout)?;
            tx.replace(id, Object::Table(table))
        })?;
        assert_eq!(open(&saved)?, plain(after.model())?);
    }
    Ok(())
}

#[test]
fn the_direction_of_a_table_is_read_changed_and_written_back() -> Result<()> {
    for class in CLASSES {
        for (mark, direction) in [
            ("", false),
            ("<w:bidiVisual/>", true),
            (r#"<w:bidiVisual w:val="0"/>"#, false),
        ] {
            let source = document(
                &format!(
                    r#"<w:tblPr>{mark}<w:tblW w:w="0" w:type="auto"/></w:tblPr><w:tr><w:tc><w:p/></w:tc></w:tr>"#
                ),
                class,
            );
            let bytes = package(&source, class, &[])?.encode()?;
            let (package, doc) = crate::Package::open(&bytes)?;
            let before = doc.snapshot()?;
            let id = before.model().order()[0];
            let found = |snapshot: &Snapshot| -> Result<bool> {
                let model = snapshot.model();
                let Object::Table(table) = model.object(model.order()[0])? else {
                    return Err(Error::InvalidPackage);
                };
                let named = model.diagnostics();
                assert_eq!(
                    named
                        .filter(|d| d.kind == DiagnosticKind::UnknownLayoutOption)
                        .count(),
                    0
                );
                Ok(table.document_layout().is_some_and(|l| l.right_to_left))
            };
            assert_eq!(found(&before)?, direction, "{mark}");
            let after = doc.edit(before.version(), |tx| {
                tx.edit_table(id, |table| {
                    let mut layout = table.document_layout().cloned().unwrap_or_default();
                    layout.right_to_left = !direction;
                    table.set_document_layout(layout)
                })
            })?;
            let (_, again) = crate::Package::open(&package.encode(&after)?)?;
            assert_eq!(found(&again.snapshot()?)?, !direction, "{mark}");
        }
    }
    Ok(())
}

#[test]
fn a_new_table_takes_the_margins_of_the_default_style_and_can_be_saved() -> Result<()> {
    for class in CLASSES {
        let w = class.word();
        let styles = format!(
            r#"<w:styles xmlns:w="{w}"><w:style w:type="table" w:default="1" w:styleId="T"><w:name w:val="Normal Table"/><w:tblPr><w:tblInd w:w="0" w:type="dxa"/></w:tblPr></w:style></w:styles>"#
        );
        let body = "<w:p><w:r><w:t>1</w:t></w:r></w:p>";
        let bytes = package(body, class, &[("styles", &styles)])?.encode()?;
        let (package, doc) = crate::Package::open(&bytes)?;
        let before = doc.snapshot()?;
        let after = doc.edit(before.version(), |tx| {
            tx.insert(Object::Table(Table::new(2, 3)?)).map(drop)
        })?;
        let margins = |snapshot: &Snapshot| -> Result<([u32; 4], Option<i32>)> {
            let model = snapshot.model();
            let Object::Table(table) = model.object(model.order()[1])? else {
                return Err(Error::InvalidPackage);
            };
            let layout = table.document_layout().cloned().unwrap_or_default();
            let settings = model.word_settings();
            let indent = layout.indent.or(settings.table_indent);
            Ok((layout.word_cell_margins(settings, 1, 2), indent))
        };
        assert_eq!(margins(&after)?, ([0, 108, 0, 108], Some(0)));
        let (_, again) = crate::Package::open(&package.encode(&after)?)?;
        assert_eq!(margins(&again.snapshot()?)?, margins(&after)?);
    }
    Ok(())
}

#[test]
fn a_table_can_be_added_before_marked_paragraphs_and_between_entries_of_a_contents_list()
-> Result<()> {
    let run = |inner: &str| format!("<w:r>{inner}</w:r>");
    let mark = |kind: &str| run(&format!(r#"<w:fldChar w:fldCharType="{kind}"/>"#));
    let paragraph = |id: u32, inner: &str| {
        format!(
            r#"<w:p xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml" w14:paraId="0000000{id}" w14:textId="77777777">{inner}</w:p>"#
        )
    };
    let text = |value: &str| run(&format!("<w:t>{value}</w:t>"));
    let marked = [
        paragraph(1, &text("1")),
        paragraph(
            2,
            &format!(
                r#"<w:bookmarkStart w:id="0" w:name="a"/>{}<w:bookmarkEnd w:id="0"/>"#,
                text("2")
            ),
        ),
        paragraph(3, &text("3")),
    ]
    .concat();
    let code = run(r#"<w:instrText xml:space="preserve"> TOC \o "1-3" </w:instrText>"#);
    let contents = [
        paragraph(
            1,
            &[mark("begin"), code, mark("separate"), text("1")].concat(),
        ),
        paragraph(2, &text("2")),
        paragraph(3, &text("3")),
        paragraph(4, &mark("end")),
    ]
    .concat();
    let centred = ParagraphFormat {
        alignment: Some(Alignment::Center),
        ..ParagraphFormat::default()
    };
    for class in CLASSES {
        for (body, count) in [(&marked, 3), (&contents, 4)] {
            let bytes = package(body, class, &[])?.encode()?;
            let (package, doc) = crate::Package::open(&bytes)?;
            let before = doc.snapshot()?;
            assert_eq!(before.model().order().len(), count);
            let after = doc.edit(before.version(), |tx| {
                let id = tx.insert(Object::Table(Table::new(2, 3)?))?;
                tx.move_to(id, 1)?;
                tx.adopt_cells(id)?;
                let cell = CellAddress {
                    table: id,
                    row: 1,
                    column: 2,
                };
                let block = tx.model().story(cell)?[0];
                tx.set_paragraph_format(block, centred)
            })?;
            let (_, again) = crate::Package::open(&package.encode(&after)?)?;
            let again = again.snapshot()?;
            let model = again.model();
            let cell = CellAddress {
                table: model.order()[1],
                row: 1,
                column: 2,
            };
            assert_eq!(model.paragraph_format(model.story(cell)?[0])?, centred);
            let kinds: Vec<_> = model
                .order()
                .iter()
                .map(|&id| Ok(matches!(model.object(id)?, Object::Table(_))))
                .collect::<Result<_>>()?;
            let expected: Vec<_> = (0..=count).map(|i| i == 1).collect();
            assert_eq!(kinds, expected, "{class:?}");
        }
    }
    Ok(())
}

#[test]
fn a_row_height_without_a_rule_is_a_minimum_as_in_word() -> Result<()> {
    for class in CLASSES {
        for (rule, expected) in [
            ("", Some((1200, false))),
            (r#" w:hRule="atLeast""#, Some((1200, false))),
            (r#" w:hRule="exact""#, Some((1200, true))),
            (r#" w:hRule="auto""#, None),
        ] {
            let row = format!(
                r#"<w:tr><w:trPr><w:trHeight w:val="1200"{rule}/></w:trPr><w:tc><w:p/></w:tc></w:tr>"#
            );
            let table = decode(&document(&row, class), class)?;
            let rows = table.document_layout().map(|layout| &layout.rows);
            let height = rows.and_then(|rows| rows.get(&0));
            let found = height.and_then(|row| Some((row.height?, row.exact)));
            assert_eq!(found, expected, "{rule}");
        }
    }
    Ok(())
}

#[test]
fn the_built_in_table_style_has_the_cell_margins_of_word_whatever_it_states() -> Result<()> {
    let class = Transitional;
    let w = class.word();
    let margins = r#"<w:tblCellMar><w:top w:w="40" w:type="dxa"/><w:left w:w="300" w:type="dxa"/><w:right w:w="200" w:type="dxa"/></w:tblCellMar>"#;
    let row = "<w:tr><w:tc><w:p/></w:tc></w:tr>";
    let own = r#"<w:tblCellMar><w:left w:w="5" w:type="dxa"/></w:tblCellMar>"#;
    for (name, style, direct, expected) in [
        ("Normal Table", margins, "", [0, 108, 0, 108]),
        ("Normal Table", "", "", [0, 108, 0, 108]),
        ("Normal Table", margins, own, [0, 108, 0, 5]),
        ("Mine", margins, "", [40, 200, 0, 300]),
        ("", "", "", [0, 10, 0, 10]),
    ] {
        let used = if name.is_empty() {
            String::new()
        } else {
            format!(
                r#"<w:style w:type="table" w:default="1" w:styleId="T"><w:name w:val="{name}"/><w:tblPr>{style}</w:tblPr></w:style>"#
            )
        };
        let other = r#"<w:style w:type="table" w:styleId="O"><w:name w:val="O"/></w:style>"#;
        let styles = format!(r#"<w:styles xmlns:w="{w}">{used}{other}</w:styles>"#);
        let source = document(&format!("<w:tblPr>{direct}</w:tblPr>{row}"), class);
        let table = open(&package(&source, class, &[("styles", &styles)])?)?;
        let layout = table.document_layout().cloned().unwrap_or_default();
        assert_eq!(
            layout.word_cell_margins(&eoc_model::WordSettings::default(), 0, 0),
            expected,
            "{name} {style} {direct}"
        );
        // A style without margins that is not based on the built-in one.
        let bound = r#"<w:tblPr><w:tblStyle w:val="O"/></w:tblPr>"#;
        let source = document(&format!("{bound}{row}"), class);
        let table = open(&package(&source, class, &[("styles", &styles)])?)?;
        let layout = table.document_layout().cloned().unwrap_or_default();
        assert_eq!(
            layout.word_cell_margins(&eoc_model::WordSettings::default(), 0, 0),
            [0; 4]
        );
    }
    Ok(())
}

#[test]
fn a_table_that_would_lose_text_returns_the_original_without_charging_the_budget() -> Result<()> {
    let continuation = r#"<w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p/></w:tc></w:tr>
        <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc></w:tr>"#;
    for class in CLASSES {
        let source = document(continuation, class);
        let tree = xml::parse(&source)?;
        assert!(shape(tree.root_element(), class.word())?.is_none());
        let parts = package(&source, class, &[])?;
        let (mut budget, mut empty) = (64 * 1024, 64 * 1024);
        let model = load(&parts, &mut budget)?;
        load(&package("", class, &[])?, &mut empty)?;
        assert_eq!(budget, empty);
        assert_eq!(plain(&model), Err(Error::Unsupported));
        assert!(model.diagnostics().any(|d| {
            d.kind == DiagnosticKind::UnsupportedObject
                && matches!(&d.location, Location::Source { object: None, bytes, .. }
                    if text(&parts).is_ok_and(|text| text[bytes.clone()] == source))
        }));
    }
    Ok(())
}

#[test]
fn theme_references_override_cached_colours_and_preserve_unselected_properties() -> Result<()> {
    for class in CLASSES {
        let w = class.word();
        let colors = [
            "dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5",
            "accent6", "hlink", "folHlink",
        ]
        .map(|slot| format!(r#"<a:{slot}><a:srgbClr val="4F81BD"/></a:{slot}>"#))
        .concat();
        let fonts = r#"<a:latin typeface="EOC"/><a:ea typeface=""/><a:cs typeface=""/>"#;
        let theme = format!(
            r#"<a:theme xmlns:a="{}"><a:themeElements><a:clrScheme name="EOC">{colors}</a:clrScheme>
            <a:fontScheme name="EOC"><a:majorFont>{fonts}</a:majorFont><a:minorFont>{fonts}</a:minorFont></a:fontScheme>
            <a:fmtScheme name="EOC"/></a:themeElements></a:theme>"#,
            class.drawing()
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{w}">
            <w:style w:type="table" w:default="1" w:styleId="T0">
            <w:rPr><w:rFonts w:asciiTheme="minorAscii"/><w:color w:val="000000" w:themeColor="accent1" w:themeTint="99" w:themeShade="00"/></w:rPr>
            <w:tblPr><w:tblBorders><w:top w:val="single" w:sz="8" w:color="112233" w:themeColor="accent1" w:themeShade="00"/></w:tblBorders></w:tblPr>
            <w:tcPr><w:shd w:val="clear" w:fill="FF0000" w:themeFill="accent1"/></w:tcPr>
            </w:style></w:styles>"#
        );
        let input = document(
            r#"<w:tr><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc></w:tr>"#,
            class,
        );
        let source = package(&input, class, &[("styles", &styles), ("theme", &theme)])?;
        let table = open(&source)?;
        let layout = &table.document_layout().unwrap().cells[&(0, 0)];
        assert_eq!(layout.fill, Some([0x4F, 0x81, 0xBD]));
        assert_eq!(layout.borders[0].unwrap().color, [0; 3]);
        assert_eq!(layout.format.color_rgb, Some([0x95, 0xB3, 0xD7]));
        assert_eq!(layout.format.font_family.as_deref(), Some("EOC"));
        let mut changed = table.clone();
        changed.set(0, 0, cell("2"))?;
        let (after, saved) = edit(&source, |tx, model| {
            tx.replace(block(model, 0, 0), Object::Paragraph("2".into()))
        })?;
        assert_eq!(plain(after.model())?, changed);
        assert_eq!(text(&saved)?, text(&source)?.replace(">1<", ">2<"));
        assert_eq!(open(&saved)?, changed);
        let malformed = styles.replace(r#"themeTint="99""#, r#"themeTint="9""#);
        let bad = package(&input, class, &[("styles", &malformed), ("theme", &theme)])?;
        assert_eq!(open(&bad), Err(Error::InvalidPackage));
    }
    Ok(())
}

#[test]
fn direct_changes_in_occupied_and_empty_styled_cells_reopen_without_flattening() -> Result<()> {
    for class in CLASSES {
        let w = class.word();
        let styles = format!(
            r#"<w:styles xmlns:w="{w}"><w:style w:type="table" w:styleId="T0">
            <w:pPr><w:jc w:val="center"/></w:pPr>
            <w:rPr><w:b/><w:i/><w:color w:val="010203"/><w:sz w:val="24"/></w:rPr>
            <w:tcPr><w:shd w:val="clear" w:fill="777777"/><w:vAlign w:val="center"/></w:tcPr>
            <w:tblStylePr w:type="firstRow"><w:tcPr><w:tcBorders>
                <w:bottom w:val="double" w:sz="12" w:color="010203"/>
            </w:tcBorders></w:tcPr></w:tblStylePr>
        </w:style></w:styles>"#
        );
        let table = document(
            r#"<w:tblPr><w:tblStyle w:val="T0"/></w:tblPr>
            <w:tr><w:tc><w:tcPr><w:cnfStyle w:firstRow="1"/></w:tcPr><w:p><w:r><w:t>0</w:t></w:r></w:p></w:tc>
            <w:tc><w:p/></w:tc></w:tr>"#,
            class,
        );
        let source = package(&table, class, &[("styles", &styles)])?;
        let before = open(&source)?;
        let mut changed = before.clone();
        let mut layout = changed.document_layout().unwrap().clone();
        let restyle = |style: &mut CellLayout| {
            style.vertical = VerticalAlign::Bottom;
            style.fill = None;
            style.borders[2] = None;
            style.borders[1] = Some(edge(BorderStyle::Dashed, 8));
        };
        for column in [0, 1] {
            changed.set(0, column, cell("形式"))?;
            let style = layout.cells.get_mut(&(0, column)).unwrap();
            restyle(style);
            style.horizontal = Some(Alignment::End);
            style.format.bold = Some(false);
        }
        changed.set_document_layout(layout)?;
        let (edited, saved) = edit(&source, |tx, model| {
            let id = model.order()[0];
            let Object::Table(mut grid) = model.object(id)?.clone() else {
                return Err(ModelError::InvalidLocation);
            };
            let mut layout = grid.document_layout().unwrap().clone();
            for column in [0, 1] {
                restyle(layout.cells.get_mut(&(0, column)).unwrap());
                let line = block(model, 0, column);
                tx.replace(line, Object::Paragraph("形式".into()))?;
                let alignment = Some(Alignment::End);
                tx.set_paragraph_format(
                    line,
                    ParagraphFormat {
                        alignment,
                        ..ParagraphFormat::default()
                    },
                )?;
                let bold = Some(false);
                tx.set_text_format(
                    line,
                    0.."形式".len(),
                    eoc_model::Format {
                        bold,
                        ..eoc_model::Format::default()
                    },
                )?;
            }
            grid.set_document_layout(layout)?;
            tx.replace(id, Object::Table(grid))
        })?;
        assert_eq!(plain(edited.model())?, changed);
        let raw = text(&saved)?;
        assert_eq!(raw.matches("bCs").count(), 2);
        assert!(!raw.contains("010203") && !raw.contains("777777"));
        assert_eq!(open(&saved)?, changed);
    }
    Ok(())
}

#[test]
fn corrupt_rectangles_duplicate_properties_and_empty_cells_are_rejected() -> Result<()> {
    let invalid = [
        r#"<w:tr><w:tc/></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:gridSpan w:val="0"/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr/><w:tcPr/><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/><w:gridSpan w:val="2"/></w:tcPr><w:p/></w:tc></w:tr>
        <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:shd w:val="clear" w:fill="12AB"/></w:tcPr><w:p/></w:tc></w:tr>"#,
    ];
    for class in CLASSES {
        for input in invalid {
            assert_eq!(
                decode(&document(input, class), class),
                Err(Error::InvalidPackage)
            );
        }
    }
    Ok(())
}

#[test]
fn nested_boundaries_and_sparse_dimensions_are_checked_without_expanding_covered_cells()
-> Result<()> {
    let mut sparse = Table::new(1024, 4096)?;
    sparse.merge(0, 0, 1024, 4096)?;
    let source = write(&sparse, Strict)?;
    assert_eq!(source.matches("<w:tc>").count(), 1024);
    assert_eq!(decode(&source, Strict)?, sparse);
    assert_eq!(
        super::write(&Table::new(u32::MAX, u32::MAX)?, Strict, &mut |_| Ok(
            String::new()
        )),
        Err(Error::Limit)
    );
    let big =
        r#"<w:tr><w:tc><w:tcPr><w:gridSpan w:val="4294967295"/></w:tcPr><w:p/></w:tc></w:tr>"#;
    assert_eq!(decode(&document(big, Strict), Strict), Err(Error::Limit));

    let wrap = |child: &str| document(&format!("<w:tr><w:tc>{child}<w:p/></w:tc></w:tr>"), Strict);
    let mut xml = wrap("");
    for _ in 1..16 {
        xml = wrap(&xml);
    }
    let nested = decode(&xml, Strict)?;
    assert_eq!(decode(&write(&nested, Strict)?, Strict)?, nested);
    assert_eq!(decode(&wrap(&xml), Strict), Err(Error::Limit));
    let parts = package(&xml, Strict, &[])?;
    let mut budget = MAX_EXPANDED_BYTES;
    load(&parts, &mut budget)?;
    let spent = MAX_EXPANDED_BYTES - budget;
    assert!(matches!(load(&parts, &mut (spent - 1)), Err(Error::Limit)));
    let mut exact = spent;
    assert_eq!(plain(&load(&parts, &mut exact)?)?, nested);
    assert_eq!(exact, 0);
    // One table alone leaves the budget as it was when it does not fit.
    let tree = xml::parse(&xml)?;
    let (root, styles) = (tree.root_element(), Styles::new(None, Strict)?);
    let shape = shape(root, Strict.word())?.ok_or(Error::Unsupported)?;
    let mut budget = MAX_EXPANDED_BYTES;
    styles.read(root, &shape, &mut budget)?;
    let spent = MAX_EXPANDED_BYTES - budget;
    let mut low = spent - 1;
    assert_eq!(styles.read(root, &shape, &mut low), Err(Error::Limit));
    assert_eq!(low, spent - 1);
    Ok(())
}

const UNEVEN: &str = r#"<w:style w:type="table" w:styleId="T0">
    <w:tblPr><w:tblBorders><w:top w:val="single" w:sz="24" w:color="16345A"/><w:left w:val="single" w:sz="24" w:color="16345A"/>
    <w:bottom w:val="single" w:sz="24" w:color="16345A"/><w:right w:val="single" w:sz="24" w:color="16345A"/>
    <w:insideH w:val="dotted" w:sz="4" w:color="16345A"/><w:insideV w:val="dashed" w:sz="4" w:color="16345A"/></w:tblBorders></w:tblPr>
    <w:tblStylePr w:type="firstCol"><w:tcPr><w:shd w:val="clear" w:fill="111111"/></w:tcPr></w:tblStylePr>
    <w:tblStylePr w:type="lastCol"><w:tcPr><w:shd w:val="clear" w:fill="222222"/></w:tcPr></w:tblStylePr></w:style>"#;

/// A row with these cells and gaps in grid columns.
fn uneven(gaps: &str, cells: &[&str]) -> String {
    let cells: String = cells
        .iter()
        .map(|text| format!("<w:tc><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:tc>"))
        .collect();
    format!("<w:tr><w:trPr>{gaps}</w:trPr>{cells}</w:tr>")
}

#[test]
fn uneven_rows_have_the_look_and_the_widths_that_word_gives_them() -> Result<()> {
    let class = Transitional;
    let before = |n: u32| format!(r#"<w:gridBefore w:val="{n}"/>"#);
    let after = r#"<w:gridAfter w:val="1"/>"#;
    let wide = format!(r#"{}<w:wBefore w:w="3000" w:type="dxa"/>"#, before(1));
    let rows = [
        uneven("", &["a", "b", "c", "d"]),
        uneven(&wide, &["e", "f", "g"]),
        uneven(after, &["h", "i", "j"]),
        uneven("", &["k", "l"]),
        uneven(&format!("{}{after}", before(2)), &["m"]),
    ]
    .concat();
    let grid = r#"<w:tblGrid><w:gridCol w:w="1000"/><w:gridCol w:w="2000"/><w:gridCol w:w="2400"/><w:gridCol w:w="1200"/></w:tblGrid>"#;
    let properties = r#"<w:tblStyle w:val="T0"/><w:tblLayout w:type="fixed"/>
        <w:tblLook w:firstRow="0" w:lastRow="0" w:firstColumn="1" w:lastColumn="1" w:noHBand="1" w:noVBand="1"/>"#;
    let source = format!("<w:tblPr>{properties}</w:tblPr>{grid}{rows}");
    let styles = format!(
        r#"<w:styles xmlns:w="{}">{UNEVEN}</w:styles>"#,
        class.word()
    );
    let parts = package(&document(&source, class), class, &[("styles", &styles)])?;
    let table = open(&parts)?;
    assert_eq!((table.rows(), table.columns()), (5, 4));
    let layout = table.document_layout().unwrap();
    // Checked with Word 16.0.20625: the first and the last cell of a row, not of the grid.
    for (text, at, fill, left, right) in [
        ("a", (0, 0), Some(0x11), true, false),
        ("c", (0, 2), None, false, false),
        ("d", (0, 3), Some(0x22), false, true),
        ("e", (1, 1), Some(0x11), true, false),
        ("g", (1, 3), Some(0x22), false, true),
        ("h", (2, 0), Some(0x11), true, false),
        ("j", (2, 2), Some(0x22), false, true),
        ("l", (3, 1), Some(0x22), false, true),
        ("m", (4, 2), Some(0x11), true, true),
    ] {
        assert_eq!(table.cell(at.0, at.1).unwrap().text, text);
        let cell = &layout.cells[&at];
        assert_eq!(cell.fill, fill.map(|n: u8| [n; 3]), "{text}");
        let style = |outer| {
            if outer {
                BorderStyle::Single
            } else {
                BorderStyle::Dashed
            }
        };
        assert_eq!(cell.borders[3].unwrap().style, style(left), "{text}");
        assert_eq!(cell.borders[1].unwrap().style, style(right), "{text}");
        let level = |outer| {
            if outer {
                BorderStyle::Single
            } else {
                BorderStyle::Dotted
            }
        };
        assert_eq!(cell.borders[0].unwrap().style, level(at.0 == 0), "{text}");
        assert_eq!(cell.borders[2].unwrap().style, level(at.0 == 4), "{text}");
    }
    assert!(!table.is_anchor(1, 0) && !table.is_anchor(3, 2) && table.is_anchor(3, 1));
    // The width of a gap counts like that of a cell, so it widens the column for every row.
    let widths = table.column_widths(9000, &BTreeMap::new())?;
    assert_eq!(widths, [3000, 2000, 2400, 1200]);
    let (_, saved) = edit(&parts, |tx, model| {
        tx.replace(block(model, 4, 2), Object::Paragraph("n".into()))
    })?;
    assert_eq!(text(&saved)?, text(&parts)?.replace(">m<", ">n<"));

    // A gap that every row has is no column at all.
    let rows = [
        uneven(&before(1), &["a", "b", "c"]),
        uneven(&before(2), &["d", "e"]),
    ]
    .concat();
    let source = document(&format!("{grid}{rows}"), class);
    let table = decode(&source, class)?;
    assert_eq!(table.columns(), 3);
    let layout = table.document_layout().unwrap();
    assert_eq!(layout.widths, [2000, 2400, 1200]);
    assert_eq!((table.cell_columns(0), table.cell_columns(1)), (0..3, 1..3));
    assert_eq!(decode(&write(&table, class)?, class)?, table);
    let parts = package(&source, class, &[])?;
    let (_, saved) = edit(&parts, |tx, model| {
        tx.replace(block(model, 1, 2), Object::Paragraph("n".into()))
    })?;
    assert_eq!(text(&saved)?, text(&parts)?.replace(">e<", ">n<"));
    Ok(())
}

#[test]
fn rows_and_cells_in_content_controls_are_read_edited_in_place_and_keep_their_locks() -> Result<()>
{
    for class in CLASSES {
        let control = |lock: &str, inner: &str| {
            format!("<w:sdt><w:sdtPr>{lock}</w:sdtPr><w:sdtContent>{inner}</w:sdtContent></w:sdt>")
        };
        let locked = r#"<w:lock w:val="contentLocked"/>"#;
        let cell = "<w:tc><w:p><w:r><w:t>c</w:t></w:r></w:p></w:tc>";
        let rows = [
            uneven("", &["a", "b"]),
            format!(
                "<w:tr>{}{}</w:tr>",
                control("", cell),
                cell.replace(">c<", ">d<")
            ),
            control("", &control("", &uneven("", &["e", "f"]))),
            control(locked, &uneven("", &["g", "h"])),
        ]
        .concat();
        let parts = package(&document(&rows, class), class, &[])?;
        let table = open(&parts)?;
        assert_eq!((table.rows(), table.columns()), (4, 2));
        let read: String = table.cells().map(|(_, cell)| cell.text.as_str()).collect();
        assert_eq!(read, "abcdefgh");
        let (_, saved) = edit(&parts, |tx, model| {
            tx.replace(block(model, 1, 0), Object::Paragraph("1".into()))?;
            tx.replace(block(model, 2, 1), Object::Paragraph("2".into()))
        })?;
        let expected = text(&parts)?.replace(">c<", ">1<").replace(">f<", ">2<");
        assert_eq!(text(&saved)?, expected);
        let refused = edit(&parts, |tx, model| {
            tx.replace(block(model, 3, 0), Object::Paragraph("3".into()))
        });
        assert!(matches!(
            refused,
            Err(Error::Model(ModelError::Restricted { .. }))
        ));
        // A new row stands beside the controls, and a row inside of one cannot go alone.
        let (_, grown) = edit(&parts, |tx, model| {
            tx.insert_table_rows(model.order()[0], 1, 1, 0)
        })?;
        let first = uneven("", &["a", "b"]);
        let new = "<w:tr><w:trPr></w:trPr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr>";
        let expected = text(&parts)?.replace(&first, &format!("{first}{new}"));
        assert_eq!(text(&grown)?, expected);
        let gone = edit(&parts, |tx, model| {
            tx.delete_table_rows(model.order()[0], 2, 1)
        });
        assert!(matches!(gone, Err(Error::Unrepresentable)));
    }
    Ok(())
}

/// Copies the paragraph in the body, or the table with the same paragraph, and saves and reopens it.
/// Returns the references, lists and comments of the copy, or why there is none.
fn copied(parts: &Parts, whole: bool) -> Result<String> {
    let index = usize::from(whole);
    let (_, saved) = edit(parts, |tx, model| {
        tx.duplicate(model.order()[index]).map(drop)
    })?;
    let model = load(&saved, &mut MAX_EXPANDED_BYTES.clone())?;
    let last = *model.order().last().ok_or(Error::InvalidPackage)?;
    let paragraph = match model.object(last)? {
        Object::Table(table) => table.stories().next().ok_or(Error::InvalidPackage)?.1[0],
        _ => last,
    };
    let properties = model.paragraph_properties(paragraph)?;
    let references: Vec<_> = properties
        .references
        .iter()
        .map(|item| (&item.bytes, &item.kind))
        .collect();
    let noted = model.comments().filter(|(_, comment)| {
        matches!(comment.target, eoc_model::CommentTarget::Text { paragraph: on, .. } if on == paragraph)
    });
    Ok(format!(
        "{:?} {references:?} {:?} {}",
        model.object(paragraph)?,
        properties.flow.numbering,
        noted.count()
    ))
}

#[test]
fn a_paragraph_in_a_copied_table_ends_like_a_copied_paragraph_of_the_body() -> Result<()> {
    for class in CLASSES {
        let w = class.word();
        let run = |text: &str| format!("<w:r><w:t>{text}</w:t></w:r>");
        let note = |kind: &str| {
            format!(
                r#"<w:{kind}s xmlns:w="{w}"><w:{kind} w:id="1"><w:p>{}</w:p></w:{kind}></w:{kind}s>"#,
                run("n")
            )
        };
        let (footnotes, endnotes) = (note("footnote"), note("endnote"));
        let comments = format!(
            r#"<w:comments xmlns:w="{w}"><w:comment w:id="1" w:author="a" w:date="2026-01-01T00:00:00Z"><w:p>{}</w:p></w:comment></w:comments>"#,
            run("c")
        );
        let numbering = format!(
            r#"<w:numbering xmlns:w="{w}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
        );
        let related = [
            ("footnotes", footnotes.as_str()),
            ("endnotes", &endnotes),
            ("comments", &comments),
            ("numbering", &numbering),
        ];
        let text = run("A");
        for (kind, inner) in [
            ("plain", text.clone()),
            (
                "bookmark",
                format!(r#"<w:bookmarkStart w:id="1" w:name="B"/>{text}<w:bookmarkEnd w:id="1"/>"#),
            ),
            (
                "field",
                format!(r#"<w:fldSimple w:instr=" REF B ">{text}</w:fldSimple>"#),
            ),
            (
                "footnote",
                format!(r#"{text}<w:r><w:footnoteReference w:id="1"/></w:r>"#),
            ),
            (
                "endnote",
                format!(r#"{text}<w:r><w:endnoteReference w:id="1"/></w:r>"#),
            ),
            (
                "comment",
                format!(
                    r#"<w:commentRangeStart w:id="1"/>{text}<w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r>"#
                ),
            ),
            (
                "list",
                format!(
                    r#"<w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>{text}"#
                ),
            ),
        ] {
            // The marked paragraph stands in one place at a time, because its identifiers are unique.
            let result = [false, true].map(|whole| {
                let (body, cell) = if whole {
                    ("", inner.as_str())
                } else {
                    (inner.as_str(), "")
                };
                let table = document(
                    &format!("<w:tr><w:tc><w:p>{cell}</w:p></w:tc></w:tr>"),
                    class,
                );
                let parts = package(&format!("<w:p>{body}</w:p>{table}"), class, &related)?;
                copied(&parts, whole)
            });
            // Both are refused for the same reason, which names a comment by its own number.
            let end = |result: &Result<String>| match result {
                Err(Error::Model(ModelError::CommentInUse(_))) => "comment in use".to_owned(),
                other => format!("{other:?}"),
            };
            assert_eq!(end(&result[0]), end(&result[1]), "{kind}");
            let free = matches!(kind, "plain" | "list");
            assert_eq!(result[0].is_ok(), free, "{kind} {:?}", result[0]);
        }
    }
    Ok(())
}

/// A row as Word writes it, with revision ids, the look of its band and properties for each cell.
fn by_word(id: u32, cells: &[(&str, &str)]) -> String {
    let cells: String = cells
        .iter()
        .enumerate()
        .map(|(column, (settings, text))| {
            let run = match *text {
                "" => String::new(),
                text => format!("<w:r><w:t>{text}</w:t></w:r>"),
            };
            format!(
                r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/>{settings}</w:tcPr><w:p x:paraId="{id:04}{column:04}" x:textId="77777777" w:rsidR="{id:08}">{run}</w:p></w:tc>"#
            )
        })
        .collect();
    format!(
        r#"<w:tr w:rsidR="{id:08}" x:paraId="{id:08}" x:textId="77777777" w:rsidTr="{id:08}"><w:trPr><w:cnfStyle w:val="000000100000"/><w:cantSplit/></w:trPr>{cells}</w:tr>"#
    )
}

/// The recorded place in the table style, which Word and the reader count again.
const PLACE: &str = r#"<w:cnfStyle w:val="000000100000"/>"#;

const WORD_TABLE: &str = r#"<w:tblPr><w:tblStyle w:val="T0"/><w:tblW w:w="0" w:type="auto"/><w:tblLook w:val="04A0"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>"#;

fn fresh(cells: &[&str]) -> String {
    let cells: String = cells
        .iter()
        .map(|settings| {
            format!(
                r#"<w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/>{settings}</w:tcPr><w:p/></w:tc>"#
            )
        })
        .collect();
    format!("<w:tr><w:trPr><w:cantSplit/></w:trPr>{cells}</w:tr>")
}

#[test]
fn rows_come_and_go_in_a_table_of_word_and_leave_the_others_as_they_are() -> Result<()> {
    for class in CLASSES {
        let rows = [
            by_word(1, &[("", "a"), ("", "b")]),
            by_word(2, &[("", "c"), ("", "d")]),
            by_word(3, &[("", "e"), ("", "f")]),
        ];
        let whole = |rows: &[&str]| document(&format!("{WORD_TABLE}{}", rows.concat()), class);
        let [a, b, c] = rows.each_ref().map(String::as_str);
        let new = fresh(&["", ""]);
        let parts = package(&whole(&[a, b, c]), class, &[])?;
        for (at, like, expected) in [
            (0, 0, [&new, a, b, c]),
            (1, 0, [a, &new, b, c]),
            (3, 2, [a, b, c, &new]),
        ] {
            let (after, saved) = edit(&parts, |tx, model| {
                tx.insert_table_rows(model.order()[0], at, 1, like)
            })?;
            let source = text(&parts)?;
            let expected = source.replace(&whole(&[a, b, c]), &whole(&expected));
            assert_eq!(text(&saved)?, expected.replace(PLACE, ""));
            let again = plain(&load(&saved, &mut MAX_EXPANDED_BYTES.clone())?)?;
            assert_eq!(again.rows(), 4);
            assert_eq!(again, plain(after.model())?);
        }
        for (at, count, expected) in [
            (0, 1, [b, c].as_slice()),
            (1, 1, &[a, c]),
            (1, 2, &[a]),
            (2, 1, &[a, b]),
        ] {
            let (_, saved) = edit(&parts, |tx, model| {
                tx.delete_table_rows(model.order()[0], at, count)
            })?;
            let source = text(&parts)?;
            let expected = source.replace(&whole(&[a, b, c]), &whole(expected));
            assert_eq!(text(&saved)?, expected.replace(PLACE, ""));
        }
        // New text, a deleted row and a new row in one save.
        let (_, saved) = edit(&parts, |tx, model| {
            let table = model.order()[0];
            tx.replace(block(model, 2, 0), Object::Paragraph("1".into()))?;
            tx.delete_table_rows(table, 0, 1)?;
            tx.insert_table_rows(table, 1, 1, 0)
        })?;
        let changed = c.replace(">e<", ">1<");
        let expected = whole(&[b, &new, &changed]).replace(PLACE, "");
        assert!(text(&saved)?.contains(&expected), "{}", text(&saved)?);
    }
    Ok(())
}

#[test]
fn a_row_inside_a_merged_cell_continues_it_and_one_that_holds_half_a_mark_stays() -> Result<()> {
    let (start, on) = (r#"<w:vMerge w:val="restart"/>"#, "<w:vMerge/>");
    for class in CLASSES {
        let merged = [
            by_word(1, &[(start, "a"), ("", "b")]),
            by_word(2, &[(on, ""), ("", "c")]),
            by_word(3, &[(on, ""), ("", "d")]),
        ];
        let inner = format!("{WORD_TABLE}{}", merged.concat());
        let parts = package(&document(&inner, class), class, &[])?;
        let (_, saved) = edit(&parts, |tx, model| {
            tx.insert_table_rows(model.order()[0], 2, 1, 1)
        })?;
        let new = fresh(&[on, ""]);
        let expected = [&merged[0], &merged[1], &new, &merged[2]].map(String::as_str);
        let expected = expected.concat().replace(PLACE, "");
        assert!(text(&saved)?.contains(&expected), "{}", text(&saved)?);
        let (_, saved) = edit(&parts, |tx, model| {
            tx.delete_table_rows(model.order()[0], 2, 1)
        })?;
        assert!(!text(&saved)?.contains(">d<"));
        assert_eq!(open(&saved)?.cell(0, 0).map(|cell| cell.row_span), Some(2));

        let marked = [
            by_word(1, &[("", "a"), ("", "b")]),
            by_word(2, &[("", "c"), ("", "d")]),
        ]
        .concat()
        .replace(
            "<w:r><w:t>b<",
            r#"<w:bookmarkStart w:id="1" w:name="K"/><w:r><w:t>b<"#,
        )
        .replace(
            ">d</w:t></w:r>",
            r#">d</w:t></w:r><w:bookmarkEnd w:id="1"/>"#,
        );
        let inner = format!("{WORD_TABLE}{marked}");
        let parts = package(&document(&inner, class), class, &[])?;
        let gone = edit(&parts, |tx, model| {
            tx.delete_table_rows(model.order()[0], 1, 1)
        });
        assert!(gone.is_err());
    }
    Ok(())
}
