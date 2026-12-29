use eoc::model::{
    CalculatedValue, Cell, CellAddress, Format, Model, ModelError, Object, Style, Table,
};
use eoc::{EditTarget, Session};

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
    }
    let changed = document.edit(redone.version(), |tx| {
        tx.replace_utf8(EditTarget::Cell(first), &[(0..4, "=3+3")])
    })?;
    assert_eq!(changed.result(first), None);
    assert_eq!(changed.result(blank), saved.result(blank));
    Ok(())
}
