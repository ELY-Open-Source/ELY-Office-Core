use super::*;
use Conformance::{Strict, Transitional};
use eoc_model::{Alignment, BorderStyle, CellBorder, PreferredWidth, VerticalAlign};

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
fn cell_run_languages_can_only_be_rebuilt_when_all_declarations_are_represented() -> Result<()> {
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
        assert_eq!(
            decode(&document(&other, class), class),
            Err(Error::Unsupported)
        );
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
            horizontal: Some(Alignment::Center),
            line: Some(eoc_model::LineSpacing::Exact(300)),
            vertical: VerticalAlign::Bottom,
            direction: CellDirection::RightToLeft,
            fill: Some([0x47, 0xB2, 0xAB]),
            borders: [
                Some(edge(BorderStyle::Single, 8)),
                Some(edge(BorderStyle::Dotted, 4)),
                Some(edge(BorderStyle::Double, 12)),
                Some(edge(BorderStyle::Dashed, 6)),
            ],
            story: Vec::new(),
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
        r#"<w:tr><w:tc><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>A</w:t></w:r><w:r><w:t>1</w:t></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p><w:r><w:br w:type="page"/></w:r></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p/><w:p><w:pPr><w:bidi/></w:pPr></w:p></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:shd w:val="clear" w:themeFill="accent2"/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcBorders><w:top w:val="single" w:sz="8" w:color="auto"/></w:tcBorders></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:p/></w:tc></w:tr><w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:p/></w:tc></w:tr>"#,
        r#"<w:tblGrid><w:gridCol w:w="100"/><w:gridCol/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcW w:w="200"/></w:tcPr><w:p/></w:tc></w:tr>"#,
        r#"<w:tr><w:tc><w:tcPr><w:tcW w:type="pct" w:w="50.0000001%"/></w:tcPr><w:p/></w:tc></w:tr>"#,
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
fn theme_references_override_cached_colours_and_preserve_unselected_properties() -> Result<()> {
    use eoc_model::{Theme, ThemeColor};
    let theme = Theme {
        major: "EOC".into(),
        minor: "EOC".into(),
        colors: BTreeMap::from([(ThemeColor::Accent1, [0x4F, 0x81, 0xBD])]),
    };
    for class in CLASSES {
        let w = class.word();
        let styles = format!(
            r#"<w:styles xmlns:w="{w}">
            <w:style w:type="table" w:default="1" w:styleId="T0">
            <w:rPr><w:rFonts w:asciiTheme="minorAscii"/><w:color w:val="000000" w:themeColor="accent1" w:themeTint="99" w:themeShade="00"/></w:rPr>
            <w:tblPr><w:tblBorders><w:top w:val="single" w:sz="8" w:color="112233" w:themeColor="accent1" w:themeShade="00"/></w:tblBorders></w:tblPr>
            <w:tcPr><w:shd w:val="clear" w:fill="FF0000" w:themeFill="accent1"/></w:tcPr>
            </w:style></w:styles>"#
        );
        let styles_xml = xml::parse(&styles)?;
        let catalog = Styles::new(Some(styles_xml.root_element()), class)?.with_theme(Some(&theme));
        let input = document(
            r#"<w:tr><w:tc><w:p><w:r><w:t>1</w:t></w:r></w:p></w:tc></w:tr>"#,
            class,
        );
        let xml = xml::parse(&input)?;
        let mut remaining = MAX_EXPANDED_BYTES;
        let table = catalog.read(xml.root_element(), &mut remaining)?;
        let layout = &table.document_layout().unwrap().cells[&(0, 0)];
        assert_eq!(layout.fill, Some([0x4F, 0x81, 0xBD]));
        assert_eq!(layout.borders[0].unwrap().color, [0; 3]);
        assert_eq!(layout.format.color_rgb, Some([0x95, 0xB3, 0xD7]));
        assert_eq!(layout.format.font_family.as_deref(), Some("EOC"));
        let mut changed = table.clone();
        changed.set(0, 0, cell("2"))?;
        let output = update(xml.root_element(), &table, &changed, class)?;
        assert_eq!(output, input.replace(">1<", ">2<"));
        assert_eq!(
            catalog.read(xml::parse(&output)?.root_element(), &mut remaining)?,
            changed
        );
        let malformed = styles.replace(r#"themeTint="99""#, r#"themeTint="9""#);
        let bad = xml::parse(&malformed)?;
        let catalog = Styles::new(Some(bad.root_element()), class)?.with_theme(Some(&theme));
        assert_eq!(
            catalog.read(xml.root_element(), &mut remaining),
            Err(Error::InvalidPackage)
        );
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
        let doc = xml::parse(&styles)?;
        let catalog = Styles::new(Some(doc.root_element()), class)?;
        let table = document(
            r#"<w:tblPr><w:tblStyle w:val="T0"/></w:tblPr>
            <w:tr><w:tc><w:tcPr><w:cnfStyle w:firstRow="1"/></w:tcPr><w:p><w:r><w:t>0</w:t></w:r></w:p></w:tc>
            <w:tc><w:p/></w:tc></w:tr>"#,
            class,
        );
        let input = xml::parse(&table)?;
        let mut remaining = MAX_EXPANDED_BYTES;
        let before = catalog.read(input.root_element(), &mut remaining)?;
        let mut changed = before.clone();
        let mut layout = changed.document_layout().unwrap().clone();
        for column in [0, 1] {
            changed.set(0, column, cell("形式"))?;
            let style = layout.cells.get_mut(&(0, column)).unwrap();
            style.vertical = VerticalAlign::Bottom;
            style.horizontal = Some(Alignment::End);
            style.format.bold = Some(false);
            style.fill = None;
            style.borders[2] = None;
            style.borders[1] = Some(edge(BorderStyle::Dashed, 8));
        }
        changed.set_document_layout(layout)?;
        let raw = update(input.root_element(), &before, &changed, class)?;
        assert_eq!(raw.matches("bCs").count(), 2);
        assert!(!raw.contains("010203") && !raw.contains("777777"));
        let copy = xml::parse(&raw)?;
        let after = catalog.read(copy.root_element(), &mut remaining)?;
        assert_eq!(after, changed);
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
