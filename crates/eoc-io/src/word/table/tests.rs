use super::*;
use Conformance::{Strict, Transitional};
use eoc_model::{BorderStyle, CellBorder, VerticalAlign};

const CLASSES: [Conformance; 2] = [Strict, Transitional];

fn document(inner: &str, class: Conformance) -> String {
    format!(r#"<w:tbl xmlns:w="{}">{inner}</w:tbl>"#, class.word())
}

fn decode(source: &str, class: Conformance) -> Result<Table> {
    let doc = xml::parse(source)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    read(doc.root_element(), class, &mut remaining)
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
            horizontal: Some(Alignment::Center),
            vertical: VerticalAlign::Bottom,
            direction: CellDirection::RightToLeft,
            fill: Some([0x47, 0xB2, 0xAB]),
            borders: [
                Some(edge(BorderStyle::Single, 8)),
                Some(edge(BorderStyle::Dotted, 4)),
                Some(edge(BorderStyle::Double, 12)),
                Some(edge(BorderStyle::Dashed, 6)),
            ],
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
        let text = write(&source, class)?;
        let w = class.word();
        let doc = xml::parse(&text)?;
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
        assert_eq!(descendants("bidi").count(), 3);
        let first = descendants("tc").next().unwrap();
        let blocks = first
            .children()
            .filter(Node::is_element)
            .map(|n| n.tag_name().name())
            .collect::<Vec<_>>();
        assert_eq!(blocks, ["tcPr", "tbl", "p", "tbl", "tbl", "p", "p", "tbl"]);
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
        let mut copy = decode(&text, class)?;
        assert_eq!(copy, source);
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
        let text = document(
            r#"<w:tr><w:tc><w:p/></w:tc><w:tc><w:p/></w:tc></w:tr>"#,
            class,
        );
        assert_eq!(decode(&text, class)?, Table::new(1, 2)?);
        let inferred = document(
            r#"<w:tr>
            <w:tc><w:tcPr><w:tcW w:w="1in"/></w:tcPr><w:p/></w:tc>
            <w:tc><w:tcPr><w:tcW w:w="720" w:type="dxa"/></w:tcPr><w:p/></w:tc></w:tr>"#,
            class,
        );
        let table = decode(&inferred, class)?;
        assert_eq!(table.document_layout().unwrap().widths, [1440, 720]);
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
    for class in CLASSES {
        let merged = decode(&document(&format!("{borders}{rows}"), class), class)?;
        assert_eq!(merged.cell(0, 0).unwrap().row_span, 2);
        assert_eq!(merged.document_layout(), None);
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
    assert_eq!(merged.document_layout(), None);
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
fn unmodelled_content_returns_the_original_to_the_parent_without_charging_the_budget() -> Result<()>
{
    let continuation = r#"<w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p/></w:tc></w:tr>
        <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:t>2</w:t></w:r></w:p></w:tc></w:tr>"#;
    let unknown = [
        r#"<w:tblPr><w:tblStyle w:val="N"/></w:tblPr><w:tr><w:tc><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:hyperlink><w:r><w:t>X</w:t></w:r></w:hyperlink></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>A</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:br w:type="page"/></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p/><w:p><w:pPr><w:bidi/></w:pPr></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:shd w:val="clear" w:themeFill="accent2"/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcBorders><w:top w:val="single" w:sz="8" w:color="auto"/></w:tcBorders></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p/></w:tc></w:tr><w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:p/></w:tc></w:tr>"#,
        r#"<w:tblGrid><w:gridCol w:w="100"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="200"/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcW w:type="pct" w:w="50%"/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc xmlns:x="urn:x" x:k="1"><w:p/></w:tc></w:tr>"#,
        continuation,
    ];
    for class in CLASSES {
        for input in unknown {
            let source = document(input, class);
            let tree = xml::parse(&source)?;
            let mut budget = 64 * 1024;
            assert_eq!(
                read(tree.root_element(), class, &mut budget),
                Err(Error::Unsupported)
            );
            assert_eq!(budget, 64 * 1024);
        }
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
        write(&Table::new(u32::MAX, u32::MAX)?, Strict),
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
    let tree = xml::parse(&xml)?;
    let mut budget = MAX_EXPANDED_BYTES;
    read(tree.root_element(), Strict, &mut budget)?;
    let spent = MAX_EXPANDED_BYTES - budget;
    let mut low = spent - 1;
    assert_eq!(
        read(tree.root_element(), Strict, &mut low),
        Err(Error::Limit)
    );
    assert_eq!(low, spent - 1);
    let mut exact = spent;
    assert_eq!(read(tree.root_element(), Strict, &mut exact)?, nested);
    assert_eq!(exact, 0);
    Ok(())
}
