use super::*;
use eoc_doc::OverflowCause;
use eoc_model::{
    AnchorAlign, CellAddress, FloatingTable, PreferredWidth, RowLayout, VerticalAlign,
};
use std::collections::BTreeMap;

fn cell(text: &str) -> Cell {
    Cell {
        text: text.into(),
        ..Cell::default()
    }
}

fn snapshot(table: Table, paper: Section) -> Result<(eoc_model::Snapshot, ObjectId)> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(table))?;
    paragraph(&mut model, "X", paper)?;
    Ok((Document::new(model)?.snapshot()?, id))
}

fn table_text(pages: &[OutputPage], id: ObjectId, column: u32) -> String {
    pages
        .iter()
        .flat_map(|page| &page.lines)
        .filter(|line| {
            line.cell
                .is_some_and(|a| a.table == id && a.column == column)
                && line.path.is_empty()
        })
        .map(|line| &line.text[line.line.bytes.clone()])
        .collect()
}

#[test]
fn percentage_bases_and_partial_grids_respect_the_cell_and_table_preference() -> Result<()> {
    let mut table = Table::new(1, 3)?;
    let mut layout = TableLayout {
        fixed: true,
        widths: vec![300, 0, 200],
        ..TableLayout::default()
    };
    table.set_document_layout(layout.clone())?;
    assert_eq!(
        table.column_widths(1800, &BTreeMap::new())?,
        [300, 1300, 200]
    );
    layout.fixed = false;
    layout.widths.clear();
    layout.preferred_width = Some(PreferredWidth::Percent(3000));
    layout.cells.insert(
        (0, 0),
        CellLayout {
            preferred_width: Some(PreferredWidth::Percent(2500)),
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout.clone())?;
    assert_eq!(
        table.column_widths(2000, &BTreeMap::new())?,
        [600, 300, 300]
    );
    let widths = table.column_widths(2000, &BTreeMap::from([((0, 1), 750)]))?;
    assert_eq!(widths.iter().sum::<u32>(), 1200);
    assert!(widths[1] >= 750);
    assert!(widths.iter().all(|&n| n > 0));
    layout.widths = vec![0, 0, 0];
    layout.cells.clear();
    table.set_document_layout(layout)?;
    assert_eq!(table.column_widths(2000, &BTreeMap::new())?, [400; 3]);
    Ok(())
}

#[test]
fn auto_width_uses_real_unbroken_content_and_each_side_of_the_inner_margins() -> Result<()> {
    let mut table = Table::new(1, 2)?;
    table.set(0, 0, cell("AAAAA"))?;
    table.set(0, 1, cell("B"))?;
    let mut layout = TableLayout {
        margins: [Some(20), Some(40), Some(30), Some(60)],
        ..TableLayout::default()
    };
    layout.cells.insert(
        (0, 0),
        CellLayout {
            margins: [None, None, None, Some(0)],
            fill: Some([1, 2, 3]),
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    let (snap, id) = snapshot(table, section(4, 1200))?;
    let result = paginate(&snap, &mut fonts(), &options())?;
    let page = &result[0];
    let a = &page.lines[0];
    let b = &page.lines[1];
    assert_eq!(
        a.cell,
        Some(CellAddress {
            table: id,
            row: 0,
            column: 0
        })
    );
    assert_eq!(a.x, MARGIN);
    assert_eq!(a.baseline, MARGIN + 20 * EMU_PER_TWIP + ASCENT);
    assert_eq!(a.line.bytes, 0..5);
    assert!(page.rects[0].width >= a.line.advance + 40 * EMU_PER_TWIP);
    assert_eq!(page.rects[0].height, ROW + 50 * EMU_PER_TWIP);
    assert_eq!(b.x, MARGIN + page.rects[0].width + 60 * EMU_PER_TWIP);
    assert_eq!(b.baseline, a.baseline);
    Ok(())
}

#[test]
fn split_row_flows_each_column_at_its_own_line_boundaries_and_repeats_only_header_ink() -> Result<()>
{
    let mut table = Table::new(2, 2)?;
    table.set(
        0,
        0,
        Cell {
            column_span: 2,
            ..cell("H")
        },
    )?;
    table.set(1, 0, cell("A\nB\nC\nD\nE"))?;
    table.set(1, 1, cell("1\n2\n3"))?;
    let mut layout = TableLayout {
        header_rows: 1,
        ..TableLayout::default()
    };
    layout.cells.insert(
        (1, 1),
        CellLayout {
            format: Format {
                font_size_hundredths_pt: NonZeroU32::new(1800),
                ..Format::default()
            },
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    let (snap, id) = snapshot(table, section(3, 2000))?;
    let result = paginate(&snap, &mut fonts(), &options())?;
    assert_eq!(table_text(&result, id, 0), "HA\nB\nC\nD\nE");
    assert_eq!(table_text(&result, id, 1), "1\n2\n3");
    let headers: Vec<_> = result
        .iter()
        .flat_map(|p| &p.lines)
        .filter(|l| &*l.text == "H")
        .collect();
    assert_eq!(headers.len(), 3);
    assert_eq!(
        headers[0].cell,
        Some(CellAddress {
            table: id,
            row: 0,
            column: 0
        })
    );
    assert!(!headers[0].repeated);
    assert!(
        headers[1..]
            .iter()
            .all(|line| line.repeated && line.cell.is_none() && line.path.is_empty())
    );
    assert!(result.iter().all(|page| page.overflow.is_empty()));
    for page in &result[..3] {
        assert_eq!(page.lines[0].baseline, MARGIN + ASCENT);
        assert!(
            page.lines
                .iter()
                .all(|l| l.baseline - l.line.ascent + l.line.thickness <= page.height - MARGIN)
        );
    }
    Ok(())
}

#[test]
fn a_vertical_merge_can_span_more_than_one_page_without_repeating_its_anchor_text() -> Result<()> {
    let mut table = Table::new(5, 2)?;
    table.set(
        0,
        0,
        Cell {
            row_span: 5,
            ..cell("A\nB\nC\nD\nE")
        },
    )?;
    for n in 0..5 {
        table.set(n, 1, cell(&(n + 1).to_string()))?;
    }
    let (snap, id) = snapshot(table, section(2, 2000))?;
    let result = paginate(&snap, &mut fonts(), &options())?;
    assert_eq!(result.len(), 3);
    assert_eq!(table_text(&result, id, 0), "A\nB\nC\nD\nE");
    assert_eq!(table_text(&result, id, 1), "12345");
    let ranges: Vec<_> = result
        .iter()
        .flat_map(|p| &p.lines)
        .filter(|l| {
            l.cell
                == Some(CellAddress {
                    table: id,
                    row: 0,
                    column: 0,
                })
        })
        .map(|l| l.line.bytes.clone())
        .collect();
    assert_eq!(ranges, [0..2, 2..4, 4..6, 6..8, 8..9]);
    Ok(())
}

#[test]
fn fixed_row_and_oversized_keep_row_locate_hidden_utf8_without_mutating_the_original() -> Result<()>
{
    for exact in [false, true] {
        let mut table = Table::new(1, 1)?;
        let text = "A\n中\nB\nC";
        table.set(0, 0, cell(text))?;
        let mut layout = TableLayout::default();
        layout.rows.insert(
            0,
            RowLayout {
                exact,
                height: exact.then_some(ROW_TWIPS),
                keep_together: !exact,
                ..RowLayout::default()
            },
        );
        table.set_document_layout(layout)?;
        let (snap, id) = snapshot(table, section(2, 2000))?;
        let before = snap.model().object(id)?.clone();
        let mut opts = options();
        let clipped = paginate(&snap, &mut fonts(), &opts)?;
        let hidden = &clipped[0].overflow;
        assert_eq!(hidden.len(), 1);
        assert_eq!(
            hidden[0].cell,
            Some(CellAddress {
                table: id,
                row: 0,
                column: 0
            })
        );
        assert_eq!(
            hidden[0].cause,
            if exact {
                OverflowCause::FixedRow
            } else {
                OverflowCause::UnsplitRow
            }
        );
        assert_eq!(hidden[0].bytes.end, text.len());
        assert!(text.get(hidden[0].bytes.clone()).is_some());
        assert!(hidden[0].bytes.start > 0);
        opts.show_full_content = true;
        let full = paginate(&snap, &mut fonts(), &opts)?;
        assert!(full.len() >= 2);
        assert_eq!(table_text(&full, id, 0), text);
        assert!(full.iter().all(|page| page.overflow.is_empty()));
        assert_eq!(snap.model().object(id)?, &before);
    }
    Ok(())
}

fn nested_table(fixed: bool) -> Result<Table> {
    let mut grandchild = Table::new(1, 1)?;
    grandchild.set(0, 0, cell("E"))?;
    let mut first = Table::new(1, 1)?;
    first.set(0, 0, cell("C"))?;
    let mut inner = TableLayout {
        preferred_width: Some(PreferredWidth::Percent(2500)),
        ..TableLayout::default()
    };
    inner.cells.insert(
        (0, 0),
        CellLayout {
            fill: Some([3, 2, 1]),
            nested: vec![(0, grandchild)],
            ..CellLayout::default()
        },
    );
    first.set_document_layout(inner)?;
    let mut second = Table::new(1, 1)?;
    second.set(0, 0, cell("D"))?;
    let mut outer = Table::new(1, 1)?;
    outer.set(0, 0, cell("A\nB"))?;
    let mut layout = TableLayout {
        margins: [None, Some(100), None, Some(100)],
        ..TableLayout::default()
    };
    layout.cells.insert(
        (0, 0),
        CellLayout {
            nested: vec![(1, first), (1, second)],
            ..CellLayout::default()
        },
    );
    if fixed {
        layout.rows.insert(
            0,
            RowLayout {
                height: Some(ROW_TWIPS),
                exact: true,
                ..RowLayout::default()
            },
        );
    }
    outer.set_document_layout(layout)?;
    Ok(outer)
}

#[test]
fn nested_tables_keep_the_parent_paragraph_order_and_paths_through_page_breaks() -> Result<()> {
    let (snap, id) = snapshot(nested_table(false)?, section(2, 2000))?;
    let output = paginate(&snap, &mut fonts(), &options())?;
    assert_eq!(printed(&output, id), "A\nECDB");
    assert_eq!(table_text(&output, id, 0), "A\nB");
    let lines: Vec<_> = output
        .iter()
        .flat_map(|p| &p.lines)
        .filter(|l| l.object == id)
        .collect();
    assert_eq!(lines.len(), 5);
    assert!(lines.iter().all(|l| l.cell
        == Some(CellAddress {
            table: id,
            row: 0,
            column: 0
        })));
    assert_eq!(lines[1].path, [(0, 0, 0), (0, 0, 0)]);
    assert_eq!(lines[2].path, [(0, 0, 0)]);
    assert_eq!(lines[3].path, [(1, 0, 0)]);
    assert_eq!(lines[4].line.bytes, 2..3);
    let fill = output[0]
        .rects
        .iter()
        .find(|r| r.color == [3, 2, 1])
        .unwrap();
    assert_eq!(fill.x, MARGIN + 100 * EMU_PER_TWIP);
    assert_eq!(fill.width, 900 * EMU_PER_TWIP);
    assert!(output.iter().all(|page| page.overflow.is_empty()));
    Ok(())
}

#[test]
fn a_fixed_outer_cell_identifies_every_hidden_nested_source_even_at_the_same_coordinates()
-> Result<()> {
    let (snap, id) = snapshot(nested_table(true)?, section(2, 2000))?;
    let mut opts = options();
    let clipped = paginate(&snap, &mut fonts(), &opts)?;
    let hidden = &clipped[0].overflow;
    assert_eq!(hidden.len(), 4);
    assert_eq!(hidden[0].path, [(0, 0, 0), (0, 0, 0)]);
    assert_eq!(hidden[1].path, [(0, 0, 0)]);
    assert_eq!(hidden[2].path, [(1, 0, 0)]);
    assert!(hidden[3].path.is_empty());
    assert_eq!(hidden[3].bytes, 2..3);
    assert!(hidden.iter().all(|r| r.cause == OverflowCause::FixedRow
        && r.cell
            == Some(CellAddress {
                table: id,
                row: 0,
                column: 0
            })));
    opts.show_full_content = true;
    let full = paginate(&snap, &mut fonts(), &opts)?;
    assert_eq!(printed(&full, id), "A\nECDB");
    assert!(full.iter().all(|page| page.overflow.is_empty()));
    Ok(())
}

#[test]
fn a_minimum_height_can_bottom_align_text_and_a_keep_row_moves_as_a_unit() -> Result<()> {
    let mut table = Table::new(1, 1)?;
    table.set(0, 0, cell("A\nB"))?;
    let mut layout = TableLayout::default();
    layout.rows.insert(
        0,
        RowLayout {
            height: Some(800),
            keep_together: true,
            ..RowLayout::default()
        },
    );
    layout.cells.insert(
        (0, 0),
        CellLayout {
            vertical: VerticalAlign::Bottom,
            margins: [None, None, Some(40), None],
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    let mut model = Model::default();
    paragraph(&mut model, "C", section(3, 1800))?;
    let id = model.insert(Object::Table(table))?;
    let result = pages(model)?;
    assert_eq!(result.len(), 2);
    assert!(result[0].lines.iter().all(|line| line.object != id));
    assert_eq!(
        result[1].lines[0].baseline,
        MARGIN + 760 * EMU_PER_TWIP - 2 * ROW + ASCENT
    );
    assert_eq!(printed(&result, id), "A\nB");
    Ok(())
}

fn floating(style: FloatingTable) -> Result<Table> {
    let mut table = Table::new(1, 1)?;
    table.set(0, 0, cell("A"))?;
    table.set_document_layout(TableLayout {
        fixed: true,
        widths: vec![800],
        floating: Some(style),
        ..TableLayout::default()
    })?;
    Ok(table)
}

#[test]
fn floating_tables_exclude_text_including_clearance_and_resolve_nonoverlap() -> Result<()> {
    let mut model = Model::default();
    let style = FloatingTable {
        horizontal: HorizontalOrigin::Column,
        vertical: VerticalOrigin::Paragraph,
        distances: [0, 40, 0, 0],
        allow_overlap: false,
        ..FloatingTable::default()
    };
    let first = model.insert(Object::Table(floating(style)?))?;
    let second = model.insert(Object::Table(floating(style)?))?;
    let text = paragraph(&mut model, "B\nC\nD", section(4, 2000))?;
    let result = pages(model)?;
    let lines = &result[0].lines;
    assert_eq!(lines[0].object, first);
    assert_eq!(lines[1].object, second);
    assert_eq!(lines[0].baseline, MARGIN + ASCENT);
    assert_eq!(lines[1].baseline, MARGIN + ASCENT + ROW);
    let positions: Vec<_> = lines
        .iter()
        .filter(|l| l.object == text)
        .map(|l| l.x)
        .collect();
    assert_eq!(
        positions,
        [
            MARGIN + 840 * EMU_PER_TWIP,
            MARGIN + 840 * EMU_PER_TWIP,
            MARGIN
        ]
    );
    Ok(())
}

#[test]
fn a_floating_table_uses_the_even_pages_inside_margin_and_actual_y_offset() -> Result<()> {
    let mut model = Model::default();
    paragraph(&mut model, "A", section(3, 2000))?;
    let mut next = section(3, 2000);
    next.start = SectionBreak::NextPage;
    paragraph(&mut model, "B", next)?;
    let id = model.insert(Object::Table(floating(FloatingTable {
        horizontal: HorizontalOrigin::Margin,
        vertical: VerticalOrigin::Margin,
        align_x: Some(AnchorAlign::Inside),
        y: 70,
        ..FloatingTable::default()
    })?))?;
    let result = pages(model)?;
    let placed = result[1]
        .lines
        .iter()
        .find(|line| line.object == id)
        .unwrap();
    assert_eq!(placed.x, MARGIN + 1200 * EMU_PER_TWIP);
    assert_eq!(placed.baseline, MARGIN + 70 * EMU_PER_TWIP + ASCENT);
    Ok(())
}

#[test]
fn a_header_moves_with_the_first_whole_body_row_when_only_the_header_would_fit() -> Result<()> {
    let mut model = Model::default();
    paragraph(&mut model, "P", section(3, 1600))?;
    let mut table = Table::new(2, 1)?;
    table.set(0, 0, cell("H"))?;
    table.set(1, 0, cell("A\nB"))?;
    let mut layout = TableLayout {
        header_rows: 1,
        ..TableLayout::default()
    };
    layout.rows.insert(
        1,
        RowLayout {
            keep_together: true,
            ..RowLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    let id = model.insert(Object::Table(table))?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    assert!(output[0].lines.iter().all(|line| line.object != id));
    assert_eq!(table_text(&output, id, 0), "HA\nB");
    assert!(output[1].lines.iter().all(|line| !line.repeated));
    Ok(())
}

#[test]
fn a_header_crossed_by_a_vertical_merge_repeats_only_its_own_visible_lines() -> Result<()> {
    let mut table = Table::new(5, 2)?;
    table.set(
        0,
        0,
        Cell {
            row_span: 5,
            ..cell("J\nA\nB\nC\nD")
        },
    )?;
    for (index, value) in ["H", "1", "2", "3", "4"].into_iter().enumerate() {
        table.set(index as u32, 1, cell(value))?;
    }
    table.set_document_layout(TableLayout {
        header_rows: 1,
        ..TableLayout::default()
    })?;
    let (snap, id) = snapshot(table, section(3, 1800))?;
    let output = paginate(&snap, &mut fonts(), &options())?;
    assert_eq!(table_text(&output, id, 0), "J\nA\nB\nC\nD");
    assert_eq!(table_text(&output, id, 1), "H1234");
    let copies: Vec<_> = output
        .iter()
        .flat_map(|p| &p.lines)
        .filter(|l| l.repeated)
        .collect();
    assert_eq!(copies.len(), 2);
    assert_eq!(&copies[0].text[copies[0].line.bytes.clone()], "J\n");
    assert_eq!(&copies[1].text[copies[1].line.bytes.clone()], "H");
    assert!(copies.iter().all(|l| l.cell.is_none() && !l.clip));
    assert!(output.iter().all(|p| p.overflow.is_empty()));
    Ok(())
}

#[test]
fn page_anchored_table_can_use_the_bottom_margin_without_a_column_shift() -> Result<()> {
    let mut paper = section(5, 1800);
    paper.vertical_alignment = eoc_model::PageAlignment::Center;
    let (snap, id) = snapshot(
        floating(FloatingTable {
            horizontal: HorizontalOrigin::Page,
            vertical: VerticalOrigin::Page,
            x: 80,
            align_y: Some(AnchorAlign::End),
            ..FloatingTable::default()
        })?,
        paper,
    )?;
    let output = paginate(&snap, &mut fonts(), &options())?;
    assert_eq!(output.len(), 1);
    let line = output[0]
        .lines
        .iter()
        .find(|line| line.object == id)
        .unwrap();
    assert_eq!(line.x, 80 * EMU_PER_TWIP);
    assert_eq!(line.baseline, output[0].height - ROW + ASCENT);
    Ok(())
}

#[test]
fn top_padding_that_would_strand_the_first_line_is_carried_to_the_next_page() -> Result<()> {
    let mut model = Model::default();
    paragraph(&mut model, "P", section(2, 1600))?;
    let mut table = Table::new(1, 1)?;
    table.set(0, 0, cell("A"))?;
    let mut layout = TableLayout {
        margins: [Some(30), None, None, None],
        ..TableLayout::default()
    };
    layout.cells.insert(
        (0, 0),
        CellLayout {
            fill: Some([2, 3, 4]),
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    let id = model.insert(Object::Table(table))?;
    let output = pages(model)?;
    assert_eq!(output.len(), 2);
    assert!(output[0].rects.is_empty());
    assert_eq!(output[1].rects.len(), 1);
    assert_eq!(output[1].lines[0].object, id);
    assert_eq!(
        output[1].lines[0].baseline,
        MARGIN + 30 * EMU_PER_TWIP + ASCENT
    );
    Ok(())
}

#[test]
fn preferred_width_at_either_edge_or_across_columns_leaves_the_rest_for_flexible_cells()
-> Result<()> {
    for (column, expected) in [
        (0, [150, 525, 525]),
        (1, [525, 150, 525]),
        (2, [525, 525, 150]),
    ] {
        let mut table = Table::new(1, 3)?;
        let mut layout = TableLayout::default();
        layout.cells.insert(
            (0, column),
            CellLayout {
                preferred_width: Some(PreferredWidth::Twips(150)),
                ..CellLayout::default()
            },
        );
        table.set_document_layout(layout)?;
        assert_eq!(table.column_widths(1200, &BTreeMap::new())?, expected);
    }
    let mut table = Table::new(2, 3)?;
    table.merge(0, 1, 1, 2)?;
    let mut layout = TableLayout {
        widths: vec![200, 100, 300],
        ..TableLayout::default()
    };
    layout.cells.insert(
        (0, 1),
        CellLayout {
            preferred_width: Some(PreferredWidth::MillionthsOfPercent(33_333_333)),
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    assert_eq!(
        table.column_widths(1200, &BTreeMap::new())?,
        [800, 100, 300]
    );
    let minimum = BTreeMap::from([((1, 1), 300), ((1, 2), 200)]);
    let constrained = table.column_widths(1200, &minimum)?;
    assert_eq!(constrained.iter().sum::<u32>(), 1200);
    assert!(constrained[1] >= 300 && constrained[2] >= 200);
    Ok(())
}

#[test]
fn a_body_table_clears_the_bottom_wrap_distance_without_losing_an_extra_row() -> Result<()> {
    let mut model = Model::default();
    let first = model.insert(Object::Table(floating(FloatingTable {
        horizontal: HorizontalOrigin::Column,
        vertical: VerticalOrigin::Paragraph,
        distances: [0, 0, 80, 0],
        ..FloatingTable::default()
    })?))?;
    let mut body = Table::new(1, 1)?;
    body.set(0, 0, cell("B"))?;
    let second = model.insert(Object::Table(body))?;
    paragraph(&mut model, "C", section(4, 1800))?;
    let output = pages(model)?;
    assert_eq!(output.len(), 1);
    let lines = &output[0].lines;
    assert_eq!(lines[0].object, first);
    assert_eq!(lines[1].object, second);
    assert_eq!(lines[1].x, MARGIN);
    assert_eq!(
        lines[1].baseline - lines[0].baseline,
        ROW + 80 * EMU_PER_TWIP
    );
    assert_eq!(lines[2].baseline - lines[1].baseline, ROW);
    Ok(())
}

#[test]
fn an_oversized_nested_header_does_not_reserve_another_whole_page_on_continuation() -> Result<()> {
    let mut child = Table::new(2, 1)?;
    child.set(0, 0, cell("H\nI"))?;
    child.set(1, 0, cell("A"))?;
    child.set_document_layout(TableLayout {
        header_rows: 1,
        ..TableLayout::default()
    })?;
    let mut outer = Table::new(1, 1)?;
    outer.set(0, 0, cell("B"))?;
    outer.set_document_layout(TableLayout {
        cells: [(
            (0, 0),
            CellLayout {
                nested: vec![(0, child)],
                ..CellLayout::default()
            },
        )]
        .into(),
        ..TableLayout::default()
    })?;
    let (snap, id) = snapshot(outer, section(2, 1800))?;
    let output = paginate(&snap, &mut fonts(), &options())?;
    assert_eq!(output.len(), 3);
    assert_eq!(printed(&output[..1], id), "H\nI");
    assert_eq!(printed(&output[1..2], id), "AB");
    assert!(output.iter().all(|page| page.overflow.is_empty()));
    Ok(())
}

#[test]
fn a_nested_unsplittable_row_uses_the_space_left_by_the_outer_header() -> Result<()> {
    let mut child = Table::new(1, 1)?;
    child.set(0, 0, cell("A\nB\nC"))?;
    child.set_document_layout(TableLayout {
        rows: [(
            0,
            RowLayout {
                keep_together: true,
                ..RowLayout::default()
            },
        )]
        .into(),
        ..TableLayout::default()
    })?;
    let mut outer = Table::new(2, 1)?;
    outer.set(0, 0, cell("H"))?;
    outer.set(1, 0, cell("D"))?;
    outer.set_document_layout(TableLayout {
        header_rows: 1,
        cells: [(
            (1, 0),
            CellLayout {
                nested: vec![(0, child)],
                ..CellLayout::default()
            },
        )]
        .into(),
        ..TableLayout::default()
    })?;
    let (snap, id) = snapshot(outer, section(3, 1800))?;
    let mut opts = options();
    let clipped = paginate(&snap, &mut fonts(), &opts)?;
    assert_eq!(clipped[0].overflow.len(), 1);
    let hidden = &clipped[0].overflow[0];
    assert_eq!(hidden.cause, OverflowCause::UnsplitRow);
    assert_eq!(
        hidden.cell,
        Some(CellAddress {
            table: id,
            row: 1,
            column: 0
        })
    );
    assert_eq!(hidden.path, [(0, 0, 0)]);
    assert_eq!(hidden.bytes, 4..5);
    assert_eq!(table_text(&clipped, id, 0), "HD");
    opts.show_full_content = true;
    let full = paginate(&snap, &mut fonts(), &opts)?;
    assert!(full.iter().all(|page| page.overflow.is_empty()));
    let nested: String = full
        .iter()
        .flat_map(|p| &p.lines)
        .filter(|l| !l.path.is_empty())
        .map(|l| &l.text[l.line.bytes.clone()])
        .collect();
    assert_eq!(nested, "A\nB\nC");
    assert_eq!(table_text(&full, id, 0), "HD");
    Ok(())
}

/// Glyphs of "A" reach neither the font-wide ascent nor below the baseline.
fn ink(text: &str) -> Result<(i64, i64)> {
    let mut fonts = fonts();
    let layout = fonts.layout(
        text,
        &options().default_style,
        &[],
        &Paragraph::new(i64::MAX / 4, ROW),
    )?;
    Ok(fonts.line_ink(&layout.lines[0])?.unwrap())
}

fn exact_row(text: &str, row: u32, line: Option<u32>) -> Result<(Vec<OutputPage>, ObjectId)> {
    let mut table = Table::new(1, 1)?;
    table.set(0, 0, cell(text))?;
    let mut layout = TableLayout::default();
    layout.rows.insert(
        0,
        RowLayout {
            exact: true,
            height: Some(row),
            ..RowLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    let mut model = Model::default();
    model.set_word_settings(WordSettings {
        default_flow: ParagraphFlow {
            line: line.map(LineSpacing::Exact),
            ..ParagraphFlow::default()
        },
        ..WordSettings::default()
    })?;
    paragraph(&mut model, "", section(4, 2000))?;
    let id = model.insert(Object::Table(table))?;
    let snapshot = Document::new(model)?.snapshot()?;
    Ok((paginate(&snapshot, &mut fonts(), &options())?, id))
}

#[test]
fn a_row_reports_lost_glyphs_and_not_unused_font_metrics() -> Result<()> {
    let (above, below) = ink("A")?;
    assert!(above < ASCENT && below <= 0);
    let row = ROW_TWIPS - 40;
    assert!(ASCENT < i64::from(row) * EMU_PER_TWIP);
    for line in [None, Some(row)] {
        let (pages, id) = exact_row("A", row, line)?;
        assert_eq!(table_text(&pages, id, 0), "A");
        assert!(pages[0].overflow.is_empty(), "{line:?}");
        assert!(pages[0].lines.iter().any(|l| l.object == id && l.clip));
    }
    // A second line is lost whichever way the first one is measured.
    for line in [None, Some(row)] {
        let (pages, id) = exact_row("A\nB", row, line)?;
        let [hidden] = pages[0].overflow.as_slice() else {
            panic!("{:?}", pages[0].overflow);
        };
        assert_eq!((hidden.object, hidden.bytes.clone()), (id, 2..3));
        assert_eq!(hidden.cause, OverflowCause::FixedRow);
    }
    // Two 120 twip lines fit the row but cut through their own glyphs.
    let (pages, id) = exact_row("A\nB", 240, Some(120))?;
    assert_eq!(pages[0].overflow.len(), 2);
    for hidden in &pages[0].overflow {
        assert_eq!(hidden.cause, OverflowCause::ExactLine);
        assert_eq!(hidden.cell.unwrap().table, id);
    }
    Ok(())
}

#[test]
fn cell_lines_follow_the_normal_style_then_the_table_then_the_document() -> Result<()> {
    let height = |normal: Option<u32>, table: Option<u32>| -> Result<i64> {
        let mut grid = Table::new(1, 1)?;
        grid.set(0, 0, cell("A"))?;
        let mut layout = TableLayout::default();
        layout.cells.insert(
            (0, 0),
            CellLayout {
                line: table.map(LineSpacing::Exact),
                ..CellLayout::default()
            },
        );
        grid.set_document_layout(layout)?;
        let mut model = Model::default();
        let mut style = eoc_model::NamedStyle::new("a", eoc_model::StyleKind::Paragraph);
        style.flow.line = normal.map(LineSpacing::Exact);
        model.insert_named_style(style, Style::default())?;
        model.set_word_settings(WordSettings {
            normal_style: Some("a".into()),
            default_flow: ParagraphFlow {
                line: Some(LineSpacing::Exact(400)),
                ..ParagraphFlow::default()
            },
            ..WordSettings::default()
        })?;
        paragraph(&mut model, "", section(4, 2000))?;
        let id = model.insert(Object::Table(grid))?;
        let snapshot = Document::new(model)?.snapshot()?;
        let pages = paginate(&snapshot, &mut fonts(), &options())?;
        let line = pages[0].lines.iter().find(|l| l.object == id).unwrap();
        Ok(line.line.thickness / EMU_PER_TWIP)
    };
    assert_eq!(height(None, None)?, 400);
    assert_eq!(height(None, Some(500))?, 500);
    assert_eq!(height(Some(600), Some(500))?, 600);
    Ok(())
}

#[test]
fn rows_that_start_late_or_end_early_leave_their_place_empty() -> Result<()> {
    let line = CellBorder {
        width_eighth_pt: 8,
        style: BorderStyle::Single,
        color: [1, 2, 3],
    };
    let mut table = Table::new(3, 3)?;
    let mut layout = TableLayout {
        fixed: true,
        widths: vec![400; 3],
        ..TableLayout::default()
    };
    for (row, before, after) in [(1, 1, 0), (2, 0, 1)] {
        layout.rows.insert(
            row,
            RowLayout {
                before,
                after,
                ..RowLayout::default()
            },
        );
    }
    for row in 0..3 {
        for column in 0..3 {
            if !matches!((row, column), (1, 0) | (2, 2)) {
                table.set(row, column, cell("A"))?;
                layout.cells.insert(
                    (row, column),
                    CellLayout {
                        fill: Some([9; 3]),
                        borders: [Some(line); 4],
                        ..CellLayout::default()
                    },
                );
            }
        }
    }
    table.set_document_layout(layout)?;
    let (snap, id) = snapshot(table, section(20, 1800))?;
    let pages = paginate(&snap, &mut fonts(), &options())?;
    let places: Vec<_> = pages[0]
        .fragments
        .iter()
        .map(|part| (part.address.row, part.address.column))
        .collect();
    assert_eq!(
        places,
        [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 0), (2, 1)]
    );
    let text = [0, 1, 2].map(|column| table_text(&pages, id, column));
    assert_eq!(text, ["AA", "AAA", "AA"]);
    let at = |row, column| {
        let found = pages[0].fragments.iter();
        let mut found = found.filter(|f| (f.address.row, f.address.column) == (row, column));
        found.next().unwrap().bounds
    };
    assert_eq!(at(1, 1).left, at(0, 1).left);
    assert_eq!(at(1, 2).right, at(0, 2).right);
    // Nothing is painted in the gaps, apart from the borders of the cells around them.
    let middle = (at(0, 0).left + at(0, 0).right) / 2;
    let height = (at(1, 1).top + at(1, 1).bottom) / 2;
    let covers = |x: i64, y: i64| {
        let mut rects = pages[0].rects.iter();
        rects.any(|r| (r.x..r.x + r.width).contains(&x) && (r.y..r.y + r.height).contains(&y))
    };
    assert!(!covers(middle, height));
    assert!(covers((at(1, 1).left + at(1, 1).right) / 2, height));
    Ok(())
}
