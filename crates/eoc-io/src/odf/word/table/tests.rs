use super::*;

use crate::odf::{self, CONTENT, text::FO};
use crate::xml::{Edits, parse};
use crate::{DocumentApp, OdfVersion};
use eoc_model::{
    Alignment, BorderStyle, CellBorder, CellDirection, CellLayout, RowLayout, VerticalAlign,
};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn blank(version: OdfVersion) -> Result<String> {
    Ok(odf::blank(DocumentApp::Doc, version)?
        .text(CONTENT)?
        .to_owned())
}

fn first<'a, 'i>(root: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    root.descendants()
        .find(|n| n.has_tag_name((TABLE, "table")))
        .ok_or(Error::InvalidXml)
}

fn save(source: &str, table: &Table) -> Result<String> {
    let doc = parse(source)?;
    let root = doc.root_element();
    let mut writer = Writer::new(root)?;
    let original = first(root).ok();
    let xml = writer.write(table, original)?;
    let mut edits = Edits::default();
    let old = original
        .or_else(|| root.descendants().find(|n| n.has_tag_name((TEXT, "p"))))
        .ok_or(Error::InvalidXml)?;
    edits.replace(old.range(), xml);
    let body = edits.apply(source)?;
    let parsed = parse(&body)?;
    let mut changes = Edits::default();
    writer.finish(parsed.root_element(), &mut changes)?;
    changes.apply(&body)
}

fn load(source: &str) -> Result<Table> {
    let doc = parse(source)?;
    let mut budget = MAX_EXPANDED_BYTES;
    read(first(doc.root_element())?, None, &mut budget)
}

fn plain(value: &str) -> Cell {
    Cell {
        text: value.to_owned(),
        ..Cell::default()
    }
}

fn grid_with(value: &str) -> Result<Table> {
    let mut grid = Table::new(1, 1)?;
    grid.set(0, 0, plain(value))?;
    grid.set_document_layout(TableLayout::default())?;
    Ok(grid)
}

#[test]
fn automatic_columns_without_widths_are_not_assigned_a_name() -> Result<()> {
    let table = grid_with("形式")?;
    for version in VERSIONS {
        let source = blank(version)?;
        let xml = save(&source, &table)?;
        assert!(!xml.contains("table:name="));
        assert!(xml.contains(r#"style:use-optimal-column-width="true""#));
        assert_eq!(load(&xml)?, table);
        assert_eq!(save(&xml, &table)?, xml);
    }
    Ok(())
}

#[test]
fn a_cell_keeps_its_line_height_through_a_paragraph_style() -> Result<()> {
    use eoc_model::LineSpacing::{AtLeast, Auto, Exact};
    for (line, attribute) in [
        (Exact(400), r#"fo:line-height="20.00pt""#),
        (AtLeast(300), r#"style:line-height-at-least="15.00pt""#),
        (Auto(360), r#"fo:line-height="150%""#),
    ] {
        let mut table = grid_with("1")?;
        let mut layout = TableLayout::default();
        layout.cells.insert(
            (0, 0),
            CellLayout {
                line: Some(line),
                ..CellLayout::default()
            },
        );
        table.set_document_layout(layout)?;
        for version in VERSIONS {
            let xml = save(&blank(version)?, &table)?;
            assert!(xml.contains(attribute));
            assert_eq!(load(&xml)?, table);
        }
    }
    Ok(())
}

#[test]
fn bottom_to_top_uses_the_version_14_writing_mode_only() -> Result<()> {
    let mut table = grid_with("1")?;
    let mut layout = TableLayout::default();
    layout.cells.insert(
        (0, 0),
        CellLayout {
            direction: CellDirection::BottomToTop,
            horizontal: Some(Alignment::Justify),
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    for version in VERSIONS {
        let out = save(&blank(version)?, &table);
        if matches!(version, OdfVersion::V1_2 | OdfVersion::V1_3) {
            assert_eq!(out, Err(Error::Unrepresentable));
        } else {
            let xml = out?;
            assert!(xml.contains(r#"style:writing-mode="sideways-lr""#));
            assert_eq!(load(&xml)?, table);
            assert_eq!(
                load(&xml.replace(r#"office:version="1.4""#, r#"office:version="1.3""#)),
                Err(Error::Unsupported)
            );
        }
    }
    Ok(())
}

fn wrapped(contents: &str) -> String {
    format!(
        "<table:table><table:table-row><table:table-cell>{contents}</table:table-cell></table:table-row></table:table>"
    )
}

#[test]
fn reject_lossy_or_damaged_grids_without_charging_the_next_object() -> Result<()> {
    let source = blank(OdfVersion::V1_4)?;
    let sample = wrapped("<text:p>1</text:p>");
    for (from, to, error) in [
        (
            "<table:table>",
            r#"<table:table xml:id="EOC">"#,
            Error::Unsupported,
        ),
        (
            "<table:table>",
            r#"<table:table table:protected="true">"#,
            Error::Unsupported,
        ),
        (
            "<table:table-cell>",
            r#"<table:table-cell table:formula="1">"#,
            Error::Unsupported,
        ),
        (
            "<table:table-cell>",
            r#"<table:table-cell office:value-type="float" office:value="1">"#,
            Error::Unsupported,
        ),
        (
            "<table:table-cell>",
            r#"<table:table-cell table:number-columns-spanned="2">"#,
            Error::InvalidXml,
        ),
        (
            "<table:table-cell>",
            r#"<table:table-cell table:number-rows-spanned="2">"#,
            Error::InvalidXml,
        ),
        (
            "<table:table-row>",
            r#"<table:table-row table:number-rows-repeated="0">"#,
            Error::InvalidXml,
        ),
        (
            "<table:table-row>",
            r#"<table:table-row table:number-rows-repeated="1048577">"#,
            Error::Limit,
        ),
        (
            "<table:table-row>",
            "<table:table-row><table:covered-table-cell/>",
            Error::InvalidXml,
        ),
        (
            "<text:p>1</text:p>",
            "<text:p>1<text:line-break/>2</text:p>",
            Error::Unsupported,
        ),
        (
            "<text:p>1</text:p>",
            "<text:p><text:span>1</text:span></text:p>",
            Error::Unsupported,
        ),
        (
            "<text:p>1</text:p>",
            r#"<text:p><text:s text:c="999999999"/></text:p>"#,
            Error::Limit,
        ),
    ] {
        let input = source.replace("<text:p/>", &sample.replace(from, to));
        let doc = parse(&input)?;
        let mut budget = 1_048_576;
        assert_eq!(
            read(first(doc.root_element())?, None, &mut budget),
            Err(error),
            "{to}"
        );
        assert_eq!(budget, 1_048_576);
    }
    let expanded = sample
        .replace(
            "<table:table-row>",
            r#"<table:table-row table:number-rows-repeated="10000">"#,
        )
        .replace(
            "<table:table-cell>",
            r#"<table:table-cell table:number-columns-repeated="10000">"#,
        );
    assert_eq!(
        load(&source.replace("<text:p/>", &expanded)),
        Err(Error::Limit)
    );
    let conflict = r#"<table:table><table:table-row><table:table-cell table:number-columns-spanned="2"/><table:table-cell/></table:table-row></table:table>"#;
    assert_eq!(
        load(&source.replace("<text:p/>", conflict)),
        Err(Error::InvalidXml)
    );
    Ok(())
}

#[test]
fn nesting_includes_outer_level_and_repetitions_charge_for_each_descendant() -> Result<()> {
    let source = blank(OdfVersion::V1_2)?;
    let mut contents = String::from("<text:p>1</text:p>");
    for _ in 0..LEVELS {
        contents = wrapped(&contents);
    }
    let table = load(&source.replace("<text:p/>", &contents))?;
    let output = save(&source, &table)?;
    assert_eq!(output.matches("<text:p>").count(), 1);
    assert_eq!(load(&output)?, table);
    assert_eq!(
        load(&source.replace("<text:p/>", &wrapped(&contents))),
        Err(Error::Limit)
    );
    let repeated = contents.replacen(
        "<table:table-row>",
        r#"<table:table-row table:number-rows-repeated="1000000">"#,
        1,
    );
    assert_eq!(
        load(&source.replace("<text:p/>", &repeated)),
        Err(Error::Limit)
    );
    Ok(())
}

fn formatted() -> Result<Table> {
    let mut table = Table::new(3, 4)?;
    table.set(0, 0, plain("形式"))?;
    table.set(1, 0, plain(" 1\t2  \n形势"))?;
    table.merge(1, 0, 2, 2)?;
    let mut layout = TableLayout {
        fixed: true,
        widths: vec![1440, 1440, 577, 2331],
        alignment: Some(Alignment::End),
        indent: Some(-77),
        header_rows: 1,
        ..TableLayout::default()
    };
    layout.rows.insert(
        0,
        RowLayout {
            height: Some(201),
            exact: true,
            keep_together: true,
            ..RowLayout::default()
        },
    );
    layout.rows.insert(
        1,
        RowLayout {
            height: Some(299),
            ..RowLayout::default()
        },
    );
    let mut borders = [None; 4];
    for (index, style) in [
        BorderStyle::Single,
        BorderStyle::Dotted,
        BorderStyle::Dashed,
        BorderStyle::Double,
    ]
    .into_iter()
    .enumerate()
    {
        borders[index] = Some(CellBorder {
            width_eighth_pt: (index + 3) as u16,
            style,
            color: [1, 2, index as u8],
        });
    }
    layout.cells.insert(
        (1, 0),
        CellLayout {
            format: Default::default(),
            horizontal: Some(Alignment::Center),
            vertical: VerticalAlign::Center,
            direction: CellDirection::RightToLeft,
            fill: Some([0, 12, 250]),
            borders,
            nested: vec![
                (0, grid_with("1")?),
                (1, grid_with("形式")?),
                (1, grid_with("2")?),
                (2, grid_with("EOC")?),
            ],
            ..CellLayout::default()
        },
    );
    layout.cells.insert(
        (2, 2),
        CellLayout {
            horizontal: Some(Alignment::End),
            vertical: VerticalAlign::Bottom,
            direction: CellDirection::TopToBottom,
            fill: Some([17, 18, 19]),
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    Ok(table)
}

#[test]
fn nested_tables_keep_paragraph_order_and_merged_edges_after_split() -> Result<()> {
    for version in VERSIONS {
        let mut table = formatted()?;
        let xml = save(&blank(version)?, &table)?;
        assert!(xml.contains("<table:table-header-rows>"));
        assert!(xml.contains(r#"table:number-rows-spanned="2""#));
        assert!(xml.contains(r#"table:number-columns-spanned="2""#));
        assert_eq!(xml.matches("<table:covered-table-cell/>").count(), 3);
        assert!(xml.contains(r#"style:row-height="10.05pt""#));
        assert!(xml.contains(r#"style:min-row-height="14.95pt""#));
        assert!(xml.contains(r#"fo:keep-together="always""#));
        assert!(xml.contains(r##"fo:border-left="0.750pt double #010203""##));
        let saved = load(&xml)?;
        assert_eq!(saved, table);
        assert!(saved.cell(2, 2).is_none());
        let tree = parse(&xml)?;
        let node = first(tree.root_element())?;
        let anchor = node
            .descendants()
            .find(|n| n.has_attribute((TABLE, ROW_SPAN)))
            .ok_or(Error::InvalidXml)?;
        let order: Vec<_> = anchor
            .children()
            .filter(Node::is_element)
            .map(|c| c.tag_name().name())
            .collect();
        assert_eq!(order, ["table", "p", "table", "table", "p", "table"]);
        table.split(1, 0)?;
        let mut layout = table.document_layout().unwrap().clone();
        layout.fixed = false;
        table.set_document_layout(layout)?;
        let split = save(&xml, &table)?;
        assert!(!split.contains("covered-table-cell"));
        assert_eq!(load(&split)?, table);
        assert_eq!(save(&split, &table)?, split);
    }
    Ok(())
}

#[test]
fn styles_in_both_parts_and_repeated_cells_keep_names_and_local_overrides() -> Result<()> {
    let common = format!(
        r##"<o:document-styles xmlns:o="{OFFICE}" xmlns:s="{STYLE}" xmlns:f="{FO}">
    <o:styles><s:style s:name="EOC" s:family="table-cell"><s:table-cell-properties
    f:border="1pt solid #112233" s:vertical-align="bottom"/></s:style></o:styles></o:document-styles>"##
    );
    let automatic = format!(
        r##"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}">
    <s:style s:family="table-cell" s:name="EOC0" s:parent-style-name="EOC">
    <s:table-cell-properties f:border-right="none" f:background-color="#fF01AB"/></s:style>
    </office:automatic-styles>"##
    );
    let xml = blank(OdfVersion::V1_3)?.replace("<office:body>", &format!("{automatic}<office:body>"))
        .replace("<text:p/>", r#"<t:table xmlns:t="urn:oasis:names:tc:opendocument:xmlns:table:1.0" t:name="A&amp;B">
        <t:table-columns><t:table-column t:number-columns-repeated="2"/></t:table-columns>
        <t:table-rows><t:table-row t:number-rows-repeated="2">
        <t:table-cell t:style-name="EOC0" t:number-columns-repeated="2"><text:p>1</text:p></t:table-cell>
        </t:table-row></t:table-rows></t:table>"#);
    let tree = parse(&xml)?;
    let sheet = parse(&common)?;
    let mut budget = MAX_EXPANDED_BYTES;
    let mut table = read(
        first(tree.root_element())?,
        Some(sheet.root_element()),
        &mut budget,
    )?;
    assert_eq!(table.cells().count(), 4);
    let layout = table.document_layout().unwrap();
    assert_eq!(layout.cells.len(), 4);
    let style = &layout.cells[&(1, 1)];
    assert_eq!(style.fill, Some([255, 1, 171]));
    assert_eq!(style.vertical, VerticalAlign::Bottom);
    assert!(style.borders[1].is_none());
    assert_eq!(style.borders[0].unwrap().width_eighth_pt, 8);
    table.set(0, 1, plain("2"))?;
    let out = save(&xml, &table)?;
    assert!(out.contains(r#"table:name="A&amp;B""#));
    assert!(out.contains(r#"s:parent-style-name="EOC""#));
    assert!(!out.contains(r#"style:name="EOC0""#));
    assert_eq!(load(&out)?, table);
    Ok(())
}

#[test]
fn cell_padding_and_the_place_of_a_table_are_kept_and_other_places_are_refused() -> Result<()> {
    let styles = format!(
        r##"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="{FO}"><s:style s:name="T" s:family="table">
<s:table-properties s:width="100pt" t:align="left" f:margin-top="0pt" f:margin-bottom="0cm" xmlns:t="{TABLE}"/></s:style>
<s:style s:name="C" s:family="table-column"><s:table-column-properties s:column-width="100pt"/></s:style>
<s:style s:name="D" s:family="table-cell"><s:table-cell-properties f:padding="0pt" f:padding-left="5.4pt"/></s:style>
</office:automatic-styles><office:body>"##
    );
    let body = r#"<table:table table:style-name="T"><table:table-column table:style-name="C"/><table:table-row><table:table-cell table:style-name="D"><text:p>1</text:p></table:table-cell></table:table-row></table:table>"#;
    for version in VERSIONS {
        let xml = blank(version)?
            .replace("<office:body>", &styles)
            .replace("<text:p/>", body);
        let mut table = load(&xml)?;
        let layout = table.document_layout().unwrap();
        assert_eq!(layout.cell_margins(0, 0), [0, 0, 0, 108]);
        assert_eq!(
            layout.cells[&(0, 0)].margins,
            [Some(0), Some(0), Some(0), Some(108)]
        );
        table.set(0, 0, plain("2"))?;
        let mut layout = table.document_layout().cloned().unwrap();
        layout.right_to_left = true;
        table.set_document_layout(layout)?;
        let saved = save(&xml, &table)?;
        assert!(saved.contains(r#"style:writing-mode="rl-tb""#));
        assert!(saved.contains(r#"fo:padding-left="5.40pt""#));
        assert!(saved.contains(r#"table:align="left""#));
        assert_eq!(load(&saved)?, table);
        let left = r#"margin-top="0pt""#;
        for (from, to, alignment, indent) in [
            (
                r#"align="left""#,
                r#"align="center""#,
                Some(Alignment::Center),
                None,
            ),
            (
                r#"align="left""#,
                r#"align="right""#,
                Some(Alignment::End),
                None,
            ),
            (left, r#"margin-left="-5pt""#, None, Some(-100)),
        ] {
            let mut table = load(&xml.replace(from, to))?;
            let layout = table.document_layout().unwrap();
            assert_eq!(
                (layout.alignment, layout.indent),
                (alignment, indent),
                "{to}"
            );
            table.set(0, 0, plain("2"))?;
            assert_eq!(load(&save(&xml.replace(from, to), &table)?)?, table, "{to}");
        }
        for (from, to) in [
            (r#"align="left""#, r#"align="margins""#),
            (r#"margin-top="0pt""#, r#"margin-top="1pt""#),
            (r#"padding="0pt""#, r#"padding="-1pt""#),
        ] {
            assert_eq!(
                load(&xml.replace(from, to)),
                Err(Error::Unsupported),
                "{to}"
            );
        }
    }
    Ok(())
}
