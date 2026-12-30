use std::num::NonZeroU64;

use eoc::model::{
    CalculatedValue, Cell, CellAddress, CellKind, CellRange, CellValue, Chart, ChartKind, Format,
    Model, ModelError, Object, Series, Snapshot, Style, Table,
};
use eoc::render::Viewport;
use eoc::{EditTarget, Layout, SemanticAction, SemanticId, Session};

fn check_value_source(
    session: &Session<'_>,
    snapshot: &Snapshot,
    cell: CellAddress,
    value: eoc::CellValue,
) -> Result<(), ModelError> {
    let layout = Layout {
        content_width_emu: NonZeroU64::new(5_334_000).unwrap(),
        content_height_emu: NonZeroU64::new(2_857_500).unwrap(),
    };
    let mut view = session.attach_view(snapshot.version().document, layout)?;
    let viewport = Viewport::new(320, 240, 1., 1.).unwrap();
    let frame = session.frame(&mut view, viewport, &[]).unwrap();
    let tree = session.semantics(&view, &frame, &[]).unwrap();
    assert_eq!(tree.frame.version, snapshot.version());
    let node = tree
        .nodes
        .iter()
        .find(|n| n.id == SemanticId::Target(EditTarget::Cell(cell)))
        .unwrap();
    assert_eq!(node.value, Some(value));
    assert!(node.actions.contains(&SemanticAction::ReplaceText));
    Ok(())
}

#[test]
fn format_changes_keep_calculated_values_even_for_sparse_cells() -> Result<(), ModelError> {
    let mut model = Model::default();
    let bold = model.insert_style(Style {
        parent: None,
        format: Format {
            bold: Some(true),
            ..Format::default()
        },
    })?;
    let source = model.insert(Object::Paragraph(String::new()))?;
    model.set_style(source, Some(bold))?;
    let mut grid = Table::new(2, 3).unwrap();
    grid.set(
        0,
        0,
        Cell {
            text: "=2+2".into(),
            column_span: 2,
            ..Cell::default()
        },
    )
    .unwrap();
    let table = model.insert(Object::Table(grid))?;
    let first = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    let blank = CellAddress {
        table,
        row: 1,
        column: 2,
    };
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let document = session.document(id)?;
    let calc = document.begin_calculation(document.snapshot()?.version())?;
    let saved = document.publish_calculation(
        calc,
        [
            (first, CalculatedValue::Number(4.0)),
            (blank, CalculatedValue::Number(9.0)),
        ],
    )?;
    document.mark_saved(&saved)?;
    let colored = session.paint_format(
        saved.version(),
        EditTarget::Object(source),
        &[EditTarget::Cell(first), EditTarget::Cell(blank)],
    )?;
    let undone = document.undo(colored.version())?;
    assert!(!document.is_modified()?);
    let redone = document.redo(undone.version())?;
    for snapshot in [&colored, &undone, &redone] {
        assert_eq!(snapshot.result(first), saved.result(first));
        assert_eq!(snapshot.result(blank), saved.result(blank));
        assert_eq!(snapshot.confirmed_result(first), saved.result(first));
        assert_eq!(snapshot.confirmed_result(blank), saved.result(blank));
        let Object::Table(grid) = snapshot.model().object(table)? else {
            return Err(ModelError::InvalidLocation);
        };
        assert_eq!(grid.cell_kind(blank.row, blank.column), CellKind::Blank);
        assert_eq!(grid.cell(0, 0).unwrap().column_span, 2);
    }
    let changed = document.edit(redone.version(), |tx| {
        tx.replace_utf8(EditTarget::Cell(first), &[(0..4, "=3+3")])
    })?;
    assert_eq!(changed.result(first), None);
    assert_eq!(changed.result(blank), saved.result(blank));
    assert_eq!(changed.confirmed_result(blank), None);
    Ok(())
}

#[test]
fn painting_and_clearing_styles_preserves_typed_cells_and_formula_sources() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let style = model.insert_style(Style {
        parent: None,
        format: Format {
            italic: Some(true),
            ..Format::default()
        },
    })?;
    let mut grid = Table::new(1, 6).unwrap();
    let values = [
        CellValue::Number(8.),
        CellValue::Boolean(true),
        CellValue::Text(String::new()),
        CellValue::Error("#N/A".into()),
        CellValue::Formula("=2+2".into()),
        CellValue::Blank,
    ];
    for (column, (value, text)) in values
        .iter()
        .zip(["8.00", "1", "", "#N/A", "3", ""])
        .enumerate()
    {
        grid.set_typed(
            0,
            column as u32,
            Cell {
                text: text.into(),
                ..Cell::default()
            },
            value.clone(),
        )
        .unwrap();
    }
    let table = model.insert(Object::Table(grid.clone()))?;
    let cell = |column| CellAddress {
        table,
        row: 0,
        column,
    };
    let formula = cell(4);
    let range = CellRange {
        table,
        first_row: 0,
        first_column: 4,
        row_count: 1,
        column_count: 1,
    };
    model.record_formula_cache(range, Some(CalculatedValue::Number(3.)))?;
    let chart = model.insert(Object::Chart(Chart::new(
        String::new(),
        vec![Series::new(String::new(), ChartKind::Column, range)],
    )))?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let doc = session.document(id)?;
    let round = doc.begin_calculation(doc.snapshot()?.version())?;
    let calculated = doc.publish_calculation(round, [(formula, CalculatedValue::Number(4.))])?;
    let targets = (0..6)
        .map(|c| EditTarget::Cell(cell(c)))
        .collect::<Vec<_>>();
    let painted = session.apply_style(calculated.version(), Some(style), &targets)?;
    check_value_source(
        &session,
        &painted,
        formula,
        eoc::CellValue::Calculated(CalculatedValue::Number(4.)),
    )?;
    let clear = session.apply_style(painted.version(), None, &targets)?;
    let undone = doc.undo(clear.version())?;
    let redone = doc.redo(undone.version())?;
    for (snapshot, expected) in [
        (&painted, Some(style)),
        (&clear, None),
        (&undone, Some(style)),
        (&redone, None),
    ] {
        let Object::Table(current) = snapshot.model().object(table)? else {
            return Err(ModelError::InvalidLocation);
        };
        for (column, value) in values.iter().enumerate() {
            let column = column as u32;
            assert_eq!(&current.value(0, column), value);
            let item = current.cell(0, column).unwrap();
            assert_eq!(item.style, expected);
            assert_eq!(item.text, grid.cell(0, column).unwrap().text);
        }
        assert_eq!(current.formula(0, 4), Some("=2+2"));
        assert_eq!(
            snapshot.model().formula_cache(formula),
            Some(&CalculatedValue::Number(3.))
        );
        assert_eq!(snapshot.result(formula), Some(&CalculatedValue::Number(4.)));
        assert_eq!(snapshot.confirmed_result(formula), snapshot.result(formula));
        assert_eq!(snapshot.chart_data(chart)?.series[0].values, [Some(4.)]);
    }
    check_value_source(
        &session,
        &redone,
        formula,
        eoc::CellValue::Calculated(CalculatedValue::Number(4.)),
    )?;
    let changed = doc.edit(redone.version(), |tx| {
        tx.replace_utf8(EditTarget::Cell(cell(0)), &[(0..4, "9.00")])
    })?;
    assert_eq!(changed.result(formula), redone.result(formula));
    assert_eq!(changed.confirmed_result(formula), None);
    assert_eq!(
        changed.chart_data(chart),
        Err(ModelError::UnconfirmedCell(formula))
    );
    check_value_source(
        &session,
        &changed,
        formula,
        eoc::CellValue::Cached(CalculatedValue::Number(3.)),
    )?;
    let overwritten = doc.edit(changed.version(), |tx| {
        tx.replace_utf8(EditTarget::Cell(formula), &[(0..1, "5")])
    })?;
    let restored = doc.undo(overwritten.version())?;
    let replaced = doc.redo(restored.version())?;
    for snapshot in [&overwritten, &replaced] {
        let Object::Table(current) = snapshot.model().object(table)? else {
            return Err(ModelError::InvalidLocation);
        };
        assert_eq!(current.value(0, 4), CellValue::Text("5".into()));
        assert_eq!(snapshot.model().formula_cache(formula), None);
        assert_eq!(snapshot.result(formula), None);
        assert_eq!(snapshot.chart_data(chart)?.series[0].values, [Some(5.)]);
    }
    assert_eq!(
        restored.model().formula_cache(formula),
        changed.model().formula_cache(formula)
    );
    let Object::Table(current) = restored.model().object(table)? else {
        return Err(ModelError::InvalidLocation);
    };
    assert_eq!(current.formula(0, 4), Some("=2+2"));
    assert_eq!(
        restored.chart_data(chart),
        Err(ModelError::UnconfirmedCell(formula))
    );
    Ok(())
}
