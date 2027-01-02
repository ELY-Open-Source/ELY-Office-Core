use eoc::model::{
    Alignment, BorderStyle, Cell, CellAddress, CellBorder, CellDirection, CellLayout, EditTarget,
    Model, Object, ObjectId, ParagraphFormat, RowLayout, Snapshot, Table, TableLayout,
    VerticalAlign,
};
use eoc::{Conformance, FileFormat, OdfVersion};
use eoc_io::{Error, Package, Result};

const FORMATS: [FileFormat; 6] = [
    FileFormat::Docx(Conformance::Strict),
    FileFormat::Docx(Conformance::Transitional),
    FileFormat::Odt(OdfVersion::V1_2),
    FileFormat::Odt(OdfVersion::V1_3),
    FileFormat::Odt(OdfVersion::V1_4),
    FileFormat::Odt(OdfVersion::V1_4Extended),
];

fn text(value: &str) -> Cell {
    Cell {
        text: value.to_owned(),
        ..Default::default()
    }
}

fn nested() -> Result<Table> {
    let mut grid = Table::new(3, 3)?;
    grid.set(
        0,
        0,
        Cell {
            column_span: 2,
            ..text("A & B")
        },
    )?;
    grid.set(0, 2, text("C"))?;
    grid.set(
        1,
        0,
        Cell {
            row_span: 2,
            ..text("初版往返校验文本")
        },
    )?;
    grid.set(1, 1, text("1\n2"))?;
    grid.set(2, 2, text("3"))?;
    let mut inner = Table::new(1, 2)?;
    inner.set(0, 0, text("4"))?;
    inner.set(0, 1, text("<5>"))?;
    let line = CellBorder {
        width_eighth_pt: 8,
        style: BorderStyle::Single,
        color: [0x23, 0x45, 0x67],
    };
    grid.set_document_layout(TableLayout {
        fixed: true,
        widths: vec![1440, 2160, 1800],
        header_rows: 1,
        rows: [
            (
                0,
                RowLayout {
                    height: Some(480),
                    exact: true,
                    keep_together: true,
                    ..RowLayout::default()
                },
            ),
            (
                1,
                RowLayout {
                    height: Some(360),
                    exact: false,
                    keep_together: false,
                    ..RowLayout::default()
                },
            ),
        ]
        .into(),
        cells: [
            (
                (0, 0),
                CellLayout {
                    horizontal: Some(Alignment::Center),
                    vertical: VerticalAlign::Center,
                    fill: Some([0x11, 0x22, 0x33]),
                    borders: [Some(line); 4],
                    ..Default::default()
                },
            ),
            (
                (0, 2),
                CellLayout {
                    vertical: VerticalAlign::Bottom,
                    direction: CellDirection::TopToBottom,
                    ..Default::default()
                },
            ),
            (
                (1, 1),
                CellLayout {
                    nested: vec![(1, inner)],
                    ..Default::default()
                },
            ),
        ]
        .into(),
        ..TableLayout::default()
    })?;
    Ok(grid)
}

/// The table with the text of its cells in one piece.
fn table_at(snapshot: &Snapshot, index: usize) -> Result<Table> {
    let model = snapshot.model();
    Ok(model.plain_table(model.order()[index])?)
}

/// The block at this place in a cell. None for a cell that holds plain text.
fn block(model: &Model, table: ObjectId, at: (u32, u32), index: usize) -> Result<Option<ObjectId>> {
    let (row, column) = at;
    let story = model.story(CellAddress { table, row, column })?;
    Ok(story.get(index).copied())
}

fn verify(snapshot: &Snapshot, expected: &Table, tail: &str) -> Result<()> {
    let model = snapshot.model();
    let &[first, _, last] = model.order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(model.object(first)?, &Object::Paragraph("A".into()));
    assert_eq!(
        model.paragraph_format(first)?.alignment,
        Some(Alignment::Center)
    );
    assert_eq!(&table_at(snapshot, 1)?, expected);
    assert_eq!(model.object(last)?, &Object::Paragraph(tail.into()));
    assert_eq!(
        model.paragraph_format(last)?.alignment,
        Some(Alignment::End)
    );
    Ok(())
}

fn create(format: FileFormat, grid: Table) -> Result<Vec<u8>> {
    let (package, document) = Package::create(format)?;
    let before = document.snapshot()?;
    let first = before.model().order()[0];
    let snapshot = document.edit(before.version(), |tx| {
        tx.replace(first, Object::Paragraph("A".into()))?;
        tx.set_paragraph_format(
            first,
            ParagraphFormat {
                alignment: Some(Alignment::Center),
                ..Default::default()
            },
        )?;
        tx.insert(Object::Table(grid))?;
        let last = tx.insert(Object::Paragraph("B".into()))?;
        tx.set_paragraph_format(
            last,
            ParagraphFormat {
                alignment: Some(Alignment::End),
                ..Default::default()
            },
        )
    })?;
    package.encode(&snapshot)
}

#[test]
fn table_is_one_body_unit_and_does_not_shift_paragraph_properties() -> Result<()> {
    let grid = nested()?;
    for format in FORMATS {
        let bytes = create(format, grid.clone())?;
        let (mut package, document) = Package::open_first_bytes(&bytes, 1)?;
        assert_eq!(package.load_progress().body.total, 3, "{format:?}");
        let first = document.snapshot()?;
        assert_eq!(first.model().order().len(), 1);
        let batch = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
        package.publish_load(&document, batch)?;
        let second = document.snapshot()?;
        assert_eq!(second.model().order().len(), 2);
        assert_eq!(table_at(&second, 1)?, grid, "{format:?}");
        assert!(matches!(package.encode(&second), Err(Error::Incomplete)));
        let batch = package.prepare_load(1)?.ok_or(Error::Incomplete)?;
        package.publish_load(&document, batch)?;
        let all = document.snapshot()?;
        verify(&all, &grid, "B")?;
        let last = all.model().order()[2];
        let revised = document.edit(all.version(), |tx| {
            tx.replace(last, Object::Paragraph("修订后往返校验文本".into()))
        })?;
        let output = package.encode(&revised)?;
        let reopened = Package::open(&output)?.1.snapshot()?;
        verify(&reopened, &grid, "修订后往返校验文本")?;
        assert_eq!(first.model().order().len(), 1);
        assert_eq!(second.model().order().len(), 2);
    }
    Ok(())
}

#[test]
fn layout_only_changes_nested_text_and_history_survive_save() -> Result<()> {
    let initial = nested()?;
    for format in FORMATS {
        let (package, document) = Package::open(&create(format, initial.clone())?)?;
        let before = document.snapshot()?;
        let table = before.model().order()[1];
        let mut edited = initial.clone();
        let mut layout = initial.document_layout().unwrap().clone();
        layout.header_rows = 0;
        layout.fixed = false;
        layout.cells.get_mut(&(1, 1)).unwrap().nested[0]
            .1
            .set(0, 0, text("6"))?;
        edited.set_document_layout(layout)?;
        let inner = block(before.model(), table, (1, 1), 1)?;
        let after = if let Some(inner) = inner {
            let line = block(before.model(), inner, (0, 0), 0)?.ok_or(Error::InvalidPackage)?;
            let Object::Table(mut real) = before.model().object(table)?.clone() else {
                return Err(Error::InvalidPackage);
            };
            let mut layout = real.document_layout().unwrap().clone();
            layout.header_rows = 0;
            layout.fixed = false;
            real.set_document_layout(layout)?;
            document.edit(before.version(), |tx| {
                tx.replace(table, Object::Table(real))?;
                tx.replace(line, Object::Paragraph("6".into()))
            })?
        } else {
            document.edit(before.version(), |tx| {
                tx.replace(table, Object::Table(edited.clone()))
            })?
        };
        assert!(after.changes().invalidated.contains(&table));
        assert!(after.changes().cells.is_empty());
        verify(
            &Package::open(&package.encode(&after)?)?.1.snapshot()?,
            &edited,
            "B",
        )?;
        let undone = document.undo(after.version())?;
        verify(&undone, &initial, "B")?;
        let redone = document.redo(undone.version())?;
        verify(&redone, &edited, "B")?;
        let mut split = edited.clone();
        split.split(1, 0)?;
        split.set(2, 0, text("7"))?;
        let next = document.edit(redone.version(), |tx| {
            if inner.is_none() {
                return tx.replace(table, Object::Table(split.clone()));
            }
            tx.edit_table(table, |table| table.split(1, 0))?;
            let story = tx.model().story(CellAddress {
                table,
                row: 2,
                column: 0,
            })?;
            let line = story[0];
            tx.replace(line, Object::Paragraph("7".into()))
        })?;
        verify(
            &Package::open(&package.encode(&next)?)?.1.snapshot()?,
            &split,
            "B",
        )?;
    }
    Ok(())
}

#[test]
fn bare_table_moves_copies_and_converts_without_losing_cells() -> Result<()> {
    let mut grid = Table::new(2, 2)?;
    grid.set(0, 0, text("1"))?;
    grid.set(0, 1, text("2"))?;
    grid.merge(0, 0, 1, 2)?;
    for format in FORMATS {
        let (package, document) = Package::open(&create(format, grid.clone())?)?;
        let before = document.snapshot()?;
        let id = before.model().order()[1];
        let moved = document.edit(before.version(), |tx| {
            tx.move_to(id, 0)?;
            let other = tx.duplicate(id)?;
            tx.move_to(other, 3)
        })?;
        let moved_bytes = package.encode(&moved)?;
        let (package, reopened) = Package::open(&moved_bytes)?;
        let current = reopened.snapshot()?;
        assert_eq!(table_at(&current, 0)?, grid);
        assert_eq!(table_at(&current, 3)?, grid);
        let trailing = current.model().order()[3];
        let reduced = reopened.edit(current.version(), |tx| tx.remove(trailing).map(drop))?;
        let target = match format {
            FileFormat::Docx(_) => FileFormat::Odt(OdfVersion::V1_4),
            _ => FileFormat::Docx(Conformance::Strict),
        };
        let conversion = package.plan_conversion(&reduced, target)?;
        let bytes = conversion.encode_confirmed()?;
        let result = Package::open(&bytes)?.1.snapshot()?;
        let model = result.model();
        assert_eq!(model.order().len(), 3);
        if !matches!(format, FileFormat::Docx(_)) {
            assert_eq!(table_at(&result, 0)?, grid);
            continue;
        }
        // ODT gets the size of all text in a style of its paragraphs, so its cells are not plain text.
        let id = model.order()[0];
        let Object::Table(table) = model.object(id)? else {
            panic!()
        };
        // ODT has no margins of its own, so the ones that Word takes for granted are stated.
        for cell in table.document_layout().unwrap().cells.values() {
            assert_eq!(cell.margins, [0, 10, 0, 10].map(Some));
        }
        for (row, column) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
            assert_eq!(table.is_anchor(row, column), grid.is_anchor(row, column));
            if !grid.is_anchor(row, column) {
                continue;
            }
            let mut lines = Vec::new();
            for index in 0.. {
                let Some(line) = block(model, id, (row, column), index)? else {
                    break;
                };
                lines.push(EditTarget::Object(line).text(model)?);
            }
            let expected = grid.cell(row, column).map_or("", |cell| cell.text.as_str());
            assert_eq!(lines.join("\n"), expected);
        }
    }
    Ok(())
}

#[test]
fn document_cell_layout_cannot_be_dropped_by_spreadsheet_encoding() -> Result<()> {
    for format in [
        FileFormat::Xlsx(Conformance::Strict),
        FileFormat::Ods(OdfVersion::V1_4),
    ] {
        let (package, document) = Package::create(format)?;
        let initial = document.snapshot()?;
        let sheet = initial.model().order()[0];
        let grid = nested()?;
        let changed = document.edit(initial.version(), |tx| {
            tx.replace(sheet, Object::Table(grid))
        })?;
        assert!(matches!(
            package.encode(&changed),
            Err(Error::Unrepresentable)
        ));
        assert!(!package.encode(&initial)?.is_empty());
    }
    Ok(())
}
