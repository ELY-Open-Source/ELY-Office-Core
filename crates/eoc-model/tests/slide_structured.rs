use eoc_model::{
    CellAddress, CellRange, CellValue, Chart, ChartKind, Document, Model, ModelError, Object,
    ObjectId, Series, SlideObjectSettings, SlideRect, Table,
};

const RECT: SlideRect = SlideRect {
    left_emu: -350,
    top_emu: 700,
    width_emu: 4000,
    height_emu: 8000,
};

fn source(first: f64) -> Result<Table, ModelError> {
    let mut table = Table::new(3, 2).map_err(|_| ModelError::InvalidLocation)?;
    for (row, col, value) in [
        (0, 0, CellValue::Text("ABC".into())),
        (1, 0, CellValue::Text("A".into())),
        (2, 0, CellValue::Text("B".into())),
        (1, 1, CellValue::Number(first)),
        (2, 1, CellValue::Number(2.5)),
    ] {
        table
            .set_value(row, col, value)
            .map_err(|_| ModelError::InvalidLocation)?;
    }
    Ok(table)
}

fn chart(table: ObjectId) -> Object {
    let region = CellRange {
        table,
        first_row: 1,
        first_column: 1,
        row_count: 2,
        column_count: 1,
    };
    let mut series = Series::new("ABC".into(), ChartKind::Column, region);
    series.categories = Some(CellRange {
        first_column: 0,
        ..region
    });
    series.name_cell = Some(CellAddress {
        table,
        row: 0,
        column: 0,
    });
    Object::Chart(Chart::new("123".into(), vec![series]))
}

#[test]
fn tables_have_an_explicit_frame_and_keep_their_page_when_an_earlier_page_changes()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let second = model.begin_slide()?;
    let tail = model.insert_slide_structure(second, RECT, Object::Table(source(4.5)?))?;
    let document = Document::new(model)?;
    let start = document.snapshot()?;
    let inserted = document.edit(start.version(), |edit| {
        edit.insert_slide_structure(first, RECT, Object::Table(source(1.0)?))?;
        Ok(())
    })?;
    let id = inserted.model().order()[0];
    assert_eq!(inserted.model().order(), [id, tail]);
    assert_eq!(inserted.model().slide_of(id)?, Some(first));
    assert_eq!(inserted.model().slide_of(tail)?, Some(second));
    let moved = SlideRect {
        left_emu: 55,
        ..RECT
    };
    let changed = document.edit(inserted.version(), |tx| tx.set_slide_frame(id, moved))?;
    assert!(changed.changes().updated.contains(&id));
    assert!(changed.changes().invalidated.contains(&id));
    assert_eq!(changed.model().slide_frame(id)?, Some(moved));
    assert_eq!(inserted.model().slide_frame(id)?, Some(RECT));
    let undo = document.undo(changed.version())?;
    assert_eq!(undo.model().slide_frame(id)?, Some(RECT));
    let redo = document.redo(undo.version())?;
    assert_eq!(redo.model().slide_frame(id)?, Some(moved));
    let failed = document.edit(redo.version(), |tx| {
        tx.set_slide_frame(id, RECT)?;
        tx.set_slide_frame(
            tail,
            SlideRect {
                height_emu: 0,
                ..RECT
            },
        )
    });
    assert!(matches!(failed, Err(ModelError::InvalidLocation)));
    assert_eq!(document.snapshot()?.version(), redo.version());
    assert_eq!(document.snapshot()?.model().slide_frame(id)?, Some(moved));
    Ok(())
}

#[test]
fn copied_chart_binds_values_categories_and_name_to_its_own_hidden_sheet() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let data = model.insert(Object::Table(source(1.25)?))?;
    let id = model.insert_slide_structure(page, RECT, chart(data))?;
    assert_eq!(model.slide_frame(data)?, None);
    let document = Document::new(model)?;
    let start = document.snapshot()?;
    let copy = document.edit(start.version(), |edit| {
        edit.duplicate_slide(page).map(|_| ())
    })?;
    let &[data0, id0, data1, id1] = copy.model().order() else {
        return Err(ModelError::InvalidLocation);
    };
    assert_eq!((data0, id0), (data, id));
    assert_ne!(data0, data1);
    assert_eq!(copy.model().slide_frame(data1)?, None);
    assert_eq!(copy.model().slide_frame(id1)?, Some(RECT));
    assert_eq!(copy.model().object(id1)?, &chart(data1));
    let changed = document.edit(copy.version(), |tx| {
        tx.replace(data1, Object::Table(source(42.0)?))
    })?;
    assert!(changed.changes().invalidated.contains(&id1));
    assert!(!changed.changes().invalidated.contains(&id0));
    assert_eq!(
        changed.chart_data(id0)?.series[0].values,
        [Some(1.25), Some(2.5)]
    );
    assert_eq!(
        changed.chart_data(id1)?.series[0].values,
        [Some(42.0), Some(2.5)]
    );
    assert_eq!(
        copy.chart_data(id1)?.series[0].values,
        [Some(1.25), Some(2.5)]
    );
    Ok(())
}

#[test]
fn invalid_members_bounds_and_movement_locks_are_checked_before_mutation() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let page = model.begin_slide()?;
    assert_eq!(
        model.insert_slide_structure(page, RECT, Object::Paragraph("ABC".into())),
        Err(ModelError::InvalidLocation)
    );
    let invalid = SlideRect {
        left_emu: i64::MAX,
        ..RECT
    };
    assert_eq!(
        model.insert_slide_structure(page, invalid, Object::Table(source(1.0)?)),
        Err(ModelError::InvalidLocation)
    );
    assert!(model.order().is_empty());
    let id = model.insert_slide_structure(page, RECT, Object::Table(source(1.0)?))?;
    model.set_slide_object_settings(
        id,
        SlideObjectSettings {
            lock_position: true,
            ..SlideObjectSettings::default()
        },
    )?;
    let larger = SlideRect {
        height_emu: RECT.height_emu + 1,
        ..RECT
    };
    model.set_slide_frame(id, larger)?;
    assert_eq!(
        model.set_slide_frame(
            id,
            SlideRect {
                top_emu: 0,
                ..larger
            }
        ),
        Err(ModelError::ReadOnly)
    );
    assert_eq!(model.slide_frame(id)?, Some(larger));
    let mut sheet = Model::default();
    let plain = sheet.insert(Object::Table(source(1.0)?))?;
    assert_eq!(
        sheet.set_slide_frame(plain, RECT),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(sheet.slide_frame(plain)?, None);
    Ok(())
}
