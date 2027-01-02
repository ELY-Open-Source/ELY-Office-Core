use eoc_model::{
    CalculatedValue, Cell, CellAddress, CellKind, CellRange, CellValue, Document, Model,
    ModelError, Object, ObjectId, Table, TableError, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_render::{DeviceRect, EMU_PER_LOGICAL_PX, RenderError};
use eoc_table::edit::{self, Axis, Resize};
use eoc_table::format::{DateSystem, FormatColor, Locale, ValueKind};
use eoc_table::grid::{GridLayout, GridView};
use eoc_table::workbook::{self, new_workbook, table};
use eoc_text::{Fonts, Paragraph, TextStyle};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn range(table: ObjectId, column: u32, count: u32) -> CellRange {
    CellRange {
        table,
        first_row: 0,
        first_column: column,
        row_count: 1,
        column_count: count,
    }
}

fn index(layout: &GridLayout<'_>, address: CellAddress) -> usize {
    layout
        .visible()
        .iter()
        .position(|cell| cell.address == address)
        .unwrap()
}

#[test]
fn sparse_formats_follow_the_surviving_anchor_and_do_not_overwrite_covered_cells()
-> Result<(), TableError> {
    let mut sheet = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS)?;
    let (r, c) = (WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1);
    sheet.set_number_format(r, c, None)?;
    assert_eq!(sheet.allocated_blocks(), 0);
    sheet.set_number_format(r, c, Some("0.00".into()))?;
    assert_eq!(sheet.allocated_blocks(), 1);
    assert_eq!(sheet.cell_kind(r, c), CellKind::Blank);
    assert_eq!(
        sheet
            .occupied(0..WORKSHEET_ROWS, 0..WORKSHEET_COLUMNS)
            .count(),
        0
    );
    assert_eq!(sheet.formatted_cells().collect::<Vec<_>>(), [(r, c)]);
    assert_eq!(
        sheet.number_formats().collect::<Vec<_>>(),
        [((r, c), "0.00")]
    );
    let original = sheet.clone();
    assert!(matches!(
        sheet.merge(r - 1, c - 1, 2, 2),
        Err(TableError::ContentLoss { .. })
    ));
    assert!(
        sheet
            .set_number_format(r, c, Some("0".repeat(255)))
            .is_err()
    );
    assert!(sheet.set_number_format(r, c, Some("".into())).is_err());
    assert!(sheet.set_number_format(r + 1, c, Some("0".into())).is_err());
    assert_eq!(sheet, original);
    sheet.remove(r, c);
    assert_eq!(sheet.number_formats().count(), 0);
    assert_eq!(sheet.allocated_blocks(), 0);
    sheet.set_value(2, 3, CellValue::Number(0.75))?;
    sheet.set_number_format(2, 3, Some("0.0%".into()))?;
    sheet.merge(2, 3, 3, 3)?;
    assert_eq!(sheet.number_format(2, 3), Some("0.0%"));
    assert!(matches!(
        sheet.set_number_format(3, 4, Some("0".into())),
        Err(TableError::InvalidCell { .. })
    ));
    sheet.insert_rows(0, 64)?;
    sheet.insert_columns(0, 2)?;
    assert_eq!(sheet.number_format(66, 5), Some("0.0%"));
    sheet.delete_rows(65, 2)?;
    sheet.delete_columns(5, 1)?;
    assert_eq!(sheet.number_format(65, 5), Some("0.0%"));
    assert_eq!(sheet.value(65, 5), CellValue::Number(0.75));
    sheet.split(65, 5)?;
    sheet.set_value(65, 5, CellValue::Boolean(true))?;
    assert_eq!(
        sheet.number_formats().collect::<Vec<_>>(),
        [((65, 5), "0.0%")]
    );
    sheet.set_number_format(65, 5, None)?;
    assert!(sheet.number_formats().next().is_none());
    assert_eq!(sheet.value(65, 5), CellValue::Boolean(true));
    Ok(())
}

#[test]
fn format_only_edits_are_local_undoable_copyable_and_protected() -> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let a = at(id, 0, 0);
    let values = doc.edit(initial.version(), |tx| {
        edit::set_value(tx, a, CellValue::Number(1.25))?;
        edit::set_value(tx, at(id, 0, 1), CellValue::Text("EOC".into()))?;
        edit::set_number_format(tx, at(id, 0, 1), Some("@".into()))
    })?;
    let computed = doc.publish_calculation(
        doc.begin_calculation(values.version())?,
        [(a, CalculatedValue::Number(2.5))],
    )?;
    let styled = doc.edit(computed.version(), |tx| {
        edit::set_number_format(tx, a, Some("0.0%".into()))
    })?;
    assert_eq!(styled.changes().cells.iter().collect::<Vec<_>>(), [a]);
    assert_eq!(styled.result(a), computed.result(a));
    assert_eq!(table(computed.model(), id)?.number_format(0, 0), None);
    assert_eq!(
        table(styled.model(), id)?.value(0, 0),
        CellValue::Number(1.25)
    );
    let invalid = doc.edit(styled.version(), |tx| {
        edit::set_number_format(tx, at(id, 0, 1), None)?;
        edit::set_number_format(tx, a, Some("[Color57]0".into()))
    });
    assert!(matches!(invalid, Err(ModelError::InvalidCell(cell)) if cell == a));
    assert_eq!(doc.snapshot()?.version(), styled.version());
    let copied = doc.edit(styled.version(), |tx| {
        edit::fill(tx, range(id, 0, 1), range(id, 1, 2), 2)?;
        edit::fill(tx, range(id, 3, 1), range(id, 2, 1), 1)?;
        workbook::copy_sheet(tx, id, "S2")?;
        Ok(())
    })?;
    let second = copied.model().sheet_by_name("S2").unwrap();
    for sheet in [id, second] {
        let data = table(copied.model(), sheet)?;
        assert_eq!(
            data.number_formats().collect::<Vec<_>>(),
            [((0, 0), "0.0%"), ((0, 1), "0.0%")]
        );
        assert_eq!(data.value(0, 1), CellValue::Number(1.25));
    }
    let shifted = doc.edit(copied.version(), |tx| {
        edit::resize(tx, id, Axis::Columns, 0, 1, Resize::Insert)
    })?;
    assert_eq!(
        table(shifted.model(), id)?.number_format(0, 2),
        Some("0.0%")
    );
    assert_eq!(table(shifted.model(), second)?.number_format(0, 2), None);
    let restored = doc.undo(shifted.version())?;
    assert_eq!(table(restored.model(), id)?, table(copied.model(), id)?);
    let again = doc.redo(restored.version())?;
    assert_eq!(table(again.model(), id)?, table(shifted.model(), id)?);
    let locked = doc.edit(again.version(), |tx| {
        workbook::protect_sheet(tx, second, true)
    })?;
    assert!(matches!(
        doc.edit(locked.version(), |tx| edit::set_number_format(
            tx,
            at(second, 0, 0),
            None
        )),
        Err(ModelError::Restricted { .. })
    ));
    assert_eq!(doc.snapshot()?.version(), locked.version());
    Ok(())
}

#[test]
fn each_frame_reads_its_own_cached_values_spill_members_locale_and_epoch() -> Result<(), RenderError>
{
    let mut sheet = Table::new(1, 6).unwrap();
    sheet
        .set_value(0, 0, CellValue::Formula("=1/8".into()))
        .unwrap();
    sheet.set_number_format(0, 0, Some("0.00%".into())).unwrap();
    sheet
        .set_number_format(0, 1, Some("#,##0.00".into()))
        .unwrap();
    sheet.set_value(0, 3, CellValue::Number(0.)).unwrap();
    sheet
        .set_number_format(0, 3, Some("yyyy-mm-dd".into()))
        .unwrap();
    sheet
        .set_typed(
            0,
            4,
            Cell {
                text: "3".into(),
                ..Cell::default()
            },
            CellValue::Formula("=1+2".into()),
        )
        .unwrap();
    sheet
        .set_value(0, 5, CellValue::Formula("=3+4".into()))
        .unwrap();
    let mut model = Model::default();
    let id = model.insert(Object::Table(sheet))?;
    model.record_formula_cache(range(id, 0, 1), Some(CalculatedValue::Number(0.125)))?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let view = GridView::new(384, 20, 1., 1.)?;
    let before = view.layout(&old, id)?;
    let mut round = doc.begin_calculation(old.version())?;
    round.set_spill(range(id, 0, 3))?;
    let calculated = doc.publish_calculation(
        round,
        [
            (at(id, 0, 0), CalculatedValue::Number(0.75)),
            (at(id, 0, 1), CalculatedValue::Number(12345.67)),
            (at(id, 0, 2), CalculatedValue::Text("00123".into())),
            (at(id, 0, 3), CalculatedValue::Number(1.)),
        ],
    )?;
    let mut german = view.clone();
    german.locale = Locale::DeDe;
    german.date_system_override = Some(DateSystem::Excel1904);
    let local = german.layout(&calculated, id)?;
    let en = view.layout(&calculated, id)?;
    for (layout, expected) in [
        (&before, ["12.50%", "", "", "1900-01-00", "3", ""]),
        (
            &local,
            ["75,00%", "12.345,67", "00123", "1904-01-02", "3", ""],
        ),
        (&en, ["75.00%", "12,345.67", "00123", "1900-01-01", "3", ""]),
    ] {
        for (c, text) in expected.into_iter().enumerate() {
            assert_eq!(
                layout.formatted(index(layout, at(id, 0, c as u32)))?.text,
                text
            );
        }
        assert_eq!(
            layout.formatted(layout.visible().len()),
            Err(RenderError::InvalidGrid)
        );
    }
    assert_eq!(
        before.formatted(index(&before, at(id, 0, 2)))?.kind,
        ValueKind::Blank
    );
    assert_eq!(
        local.formatted(index(&local, at(id, 0, 2)))?.kind,
        ValueKind::Text
    );
    let fresh = doc.publish_calculation(
        doc.begin_calculation(calculated.version())?,
        [(at(id, 0, 0), CalculatedValue::Error("#N/A".into()))],
    )?;
    let visible = view.layout(&fresh, id)?;
    assert_eq!(visible.formatted(0)?.text, "#N/A");
    assert_eq!(visible.formatted(1)?.kind, ValueKind::Blank);
    assert_eq!(visible.formatted(2)?.kind, ValueKind::Blank);
    assert_eq!(local.formatted(2)?.text, "00123");
    Ok(())
}

#[test]
fn measured_fill_spacing_color_and_clipping_use_real_glyphs() -> Result<(), RenderError> {
    let mut fonts = Fonts::default();
    fonts.add_embedded(
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
            .as_slice()
            .into(),
    )?;
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        size_emu: 12 * EMU_PER_LOGICAL_PX,
        ..TextStyle::default()
    };
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let pos = at(id, 0, 0);
    let input = doc.edit(initial.version(), |tx| {
        edit::set_value(tx, pos, CellValue::Number(3.0))
    })?;
    let snapshot = doc.edit(input.version(), |tx| {
        edit::set_number_format(tx, pos, Some("[Red]0*._)".into()))
    })?;
    let view = GridView::new(64, 20, 1., 1.)?;
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 64,
        height: 20,
    };
    let limit = 64 * 20 * 4;
    let frame = view.layout(&snapshot, id)?;
    assert_eq!(frame.formatted(0)?.text, "3 ");
    let (value, text) = frame.formatted_text(0, &mut fonts, &style)?.unwrap();
    assert_eq!(value.color, Some(FormatColor::Red));
    assert!(value.text.starts_with("3...") && value.text.ends_with(' '));
    assert_eq!(text.lines.len(), 1);
    assert_eq!(text.lines[0].bytes, 0..value.text.len());
    let line = &text.lines[0];
    let available = 60 * EMU_PER_LOGICAL_PX;
    let p = Paragraph::new(available, style.size_emu * 2);
    let measure = |fonts: &mut Fonts, text| -> Result<i64, RenderError> {
        Ok(fonts.layout(text, &style, &[], &p)?.lines[0].advance)
    };
    assert_eq!(
        line.clusters.last().unwrap().advance,
        measure(&mut fonts, ")")?
    );
    assert!(line.advance <= available);
    assert!(line.advance + measure(&mut fonts, ".")? > available);
    let pixels = frame.paint(&mut fonts, &style, area, limit)?;
    assert!(
        pixels
            .pixels()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|&[r, g, b, _]| r > 220 && g < 90 && b < 90)
    );
    let raw = view
        .layout(&input, id)?
        .paint(&mut fonts, &style, area, limit)?;
    assert_ne!(raw.pixels(), pixels.pixels());
    let restored = doc.undo(snapshot.version())?;
    assert_eq!(
        view.layout(&restored, id)?
            .paint(&mut fonts, &style, area, limit)?
            .pixels(),
        raw.pixels()
    );
    assert_eq!(
        frame.paint(&mut fonts, &style, area, limit)?.pixels(),
        pixels.pixels()
    );
    Ok(())
}

#[test]
fn a_number_without_a_date_fills_its_cell_with_hash_signs_and_leaves_the_sheet()
-> Result<(), RenderError> {
    let doc = new_workbook()?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| {
        for (row, number) in [(0, -0.4321), (1, 3e6), (2, 45_678.)] {
            edit::set_value(tx, at(id, row, 0), eoc_model::CellValue::Number(number))?;
            edit::set_number_format(tx, at(id, row, 0), Some("yyyy-mm-dd".into()))?;
        }
        Ok(())
    })?;
    let view = GridView::new(128, 80, 1., 1.)?;
    let layout = view.layout(&state, id)?;
    for row in 0..2 {
        let value = layout.formatted(index(&layout, at(id, row, 0)))?;
        assert_eq!((value.text.as_str(), value.fill), ("", Some((0, '#'))));
    }
    let date = layout.formatted(index(&layout, at(id, 2, 0)))?;
    assert_eq!(date.text, "2025-01-21");
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into())?;
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 128,
        height: 80,
    };
    let tile = layout.paint(&mut fonts, &style, area, 1 << 20)?;
    let inked = |rows: std::ops::Range<usize>| {
        let pixels = tile.pixels().as_chunks::<4>().0;
        let cell = rows.flat_map(|y| &pixels[y * 128 + 2..][..60]);
        cell.filter(|pixel| pixel[0] < 100).count()
    };
    assert!(inked(2..18) > 20 && inked(22..38) > 20);
    Ok(())
}
