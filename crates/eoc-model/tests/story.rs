//! Cells of text documents own their paragraphs, tables and pictures as ordinary objects.
use std::collections::BTreeMap;
use std::num::NonZeroU32;

use eoc_model::{
    Affinity, Alignment, Capability, Cell, CellAddress, CellLayout, CellRange, Chart, ChartKind,
    Crop, DiagnosticKind, Document, Drawing, EditTarget, Format, LineSpacing, Location, Model,
    ModelError, Object, ObjectId, ParagraphFlow, ParagraphProperties, Picture, PictureData, Place,
    Section, Series, Shape, SheetProtection, SheetVisibility, Snapshot, Style, Table, TableLayout,
    Transaction, WordSettings, Worksheet,
};

fn text(value: &str) -> Object {
    Object::Paragraph(value.into())
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn plain(rows: u32, columns: u32, values: &[&str]) -> Table {
    let mut table = Table::new(rows, columns).unwrap();
    for (index, value) in (0..).zip(values) {
        let cell = Cell {
            text: (*value).into(),
            ..Cell::default()
        };
        table.set(index / columns, index % columns, cell).unwrap();
    }
    table
}

/// A body of "0", a two by two table with "A" to "D", and "1".
fn sample() -> (Document, ObjectId) {
    let mut model = Model::default();
    model.insert(text("0")).unwrap();
    let id = model
        .insert(Object::Table(plain(2, 2, &["A", "B", "C", "D"])))
        .unwrap();
    model.insert(text("1")).unwrap();
    model.adopt_cells(id).unwrap();
    (Document::new(model).unwrap(), id)
}

fn read(model: &Model) -> String {
    model
        .walk()
        .map(|id| match model.object(id).unwrap() {
            Object::Paragraph(text) => format!("{text}."),
            Object::Table(_) => "#".into(),
            _ => "*".into(),
        })
        .collect()
}

fn cells(model: &Model, id: ObjectId) -> Vec<((u32, u32), Vec<String>)> {
    let Object::Table(table) = model.object(id).unwrap() else {
        panic!("not a table");
    };
    table
        .stories()
        .map(|(at, story)| {
            let texts = story.iter().map(|&id| match model.object(id).unwrap() {
                Object::Paragraph(text) => text.clone(),
                _ => "#".into(),
            });
            (at, texts.collect())
        })
        .collect()
}

fn first(snapshot: &Snapshot, id: ObjectId, row: u32, column: u32) -> ObjectId {
    snapshot.model().story(at(id, row, column)).unwrap()[0]
}

/// Every block is in the body or in one cell, and its place leads back to it.
fn consistent(model: &Model) {
    let blocks: Vec<_> = model.walk().collect();
    for &id in &blocks {
        match model.place(id).unwrap() {
            Place::Body(index) => assert_eq!(model.order()[index], id),
            Place::ChartData(_) => panic!("chart data is not visible"),
            Place::Story { story, index } => {
                assert_eq!(model.story(story).unwrap()[index], id);
                assert_eq!(model.story_of(id), Some(story));
            }
        }
    }
    let mut unique = blocks.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), blocks.len());
}

fn picture() -> Object {
    let data = PictureData::new(vec![0].into(), 1, 1).unwrap();
    Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 12700,
        height_emu: 12700,
        shape: Shape::Picture(Picture {
            data,
            crop: Crop::default(),
            alt_text: String::new(),
        }),
    })
}

#[test]
fn plain_cells_become_blocks_with_their_styles_fonts_and_nested_tables() -> Result<(), ModelError> {
    let mut model = Model::default();
    let style = model.insert_style(Style::default())?;
    let mut table = plain(2, 2, &["AB\nCD", "", "", "E"]);
    let merged = Cell {
        text: "E".into(),
        style: Some(style),
        column_span: 2,
        ..Cell::default()
    };
    table.remove(1, 1);
    table.set(1, 0, merged).unwrap();
    let cell = CellLayout {
        nested: vec![(1, plain(1, 1, &["N"])), (2, plain(1, 1, &["M"]))],
        fill: Some([1, 2, 3]),
        ..CellLayout::default()
    };
    let layout = TableLayout {
        cells: BTreeMap::from([((0, 0), cell)]),
        ..TableLayout::default()
    };
    table.set_document_layout(layout).unwrap();
    let id = model.insert(Object::Table(table))?;
    model.record_cell_font(at(id, 0, 0), 1..4, "F")?;
    // A family for the whole text of a cell is stored apart from the others.
    model.record_cell_font(at(id, 1, 0), 0..1, "G")?;
    model.adopt_cells(id)?;
    assert_eq!(read(&model), "#AB.#N.CD.#M...E.");
    consistent(&model);
    let Object::Table(table) = model.object(id)? else {
        panic!("not a table");
    };
    assert!(table.cells().all(|(_, cell)| cell.text.is_empty()));
    assert_eq!(table.cell(1, 0).unwrap().column_span, 2);
    let layout = &table.document_layout().unwrap().cells[&(0, 0)];
    assert_eq!(layout.fill, Some([1, 2, 3]));
    assert!(layout.nested.is_empty());
    let story = model.story(at(id, 0, 0))?.to_vec();
    assert_eq!(story.len(), 5);
    assert_eq!(
        model.object_style(model.story(at(id, 1, 0))?[0])?,
        Some(style)
    );
    let last = model.story(at(id, 1, 0))?[0];
    // The recorded family covered "B", the line feed and "C".
    let document = Document::new(model)?;
    let found: Vec<_> = document
        .snapshot()?
        .diagnostics(&BTreeMap::new())?
        .into_iter()
        .filter_map(|issue| match issue.location {
            Location::Text {
                object,
                bytes,
                family,
            } => Some((object, bytes, family.to_string())),
            _ => None,
        })
        .collect();
    for expected in [
        (story[0], 1..2, "F"),
        (story[2], 0..1, "F"),
        (last, 0..1, "G"),
    ] {
        let (object, bytes, family) = expected;
        assert!(found.contains(&(object, bytes, family.into())), "{found:?}");
    }
    Ok(())
}

#[test]
fn typing_in_a_cell_keeps_anchors_invalidates_the_table_and_undoes() -> Result<(), ModelError> {
    let (doc, id) = sample();
    let base = doc.snapshot()?;
    let block = first(&base, id, 1, 0);
    let target = EditTarget::Object(block);
    let caret = base.anchor_utf8(target, 1, Affinity::After)?;
    let typed = doc.edit(base.version(), |tx| {
        tx.replace_utf8(target, &[(0..0, "xy")])
    })?;
    assert_eq!(typed.resolve_utf8(&caret)?, 3);
    assert_eq!(typed.changes().updated.iter().collect::<Vec<_>>(), [&block]);
    assert!(typed.changes().invalidated.contains(&id));
    let grown = doc.edit(typed.version(), |tx| {
        tx.edit_table(id, |t| t.insert_rows(0, 1))
    })?;
    consistent(grown.model());
    assert_eq!(grown.model().cell_of(block), Some(at(id, 2, 0)));
    assert_eq!(grown.resolve_utf8(&caret)?, 3);
    assert_eq!(read(grown.model()), "0.#..A.B.xyC.D.1.");
    let back = doc.undo(doc.undo(grown.version())?.version())?;
    assert_eq!(read(back.model()), "0.#A.B.C.D.1.");
    assert_eq!(
        back.model().place(block)?,
        Place::Story {
            story: at(id, 1, 0).into(),
            index: 0
        }
    );
    Ok(())
}

#[test]
fn text_beside_blocks_and_lost_or_repeated_blocks_are_refused() -> Result<(), ModelError> {
    let (doc, id) = sample();
    let base = doc.snapshot()?;
    let cell = at(id, 0, 1);
    let invalid = Err(ModelError::InvalidCell(cell));
    assert_eq!(EditTarget::Cell(cell).text(base.model()), invalid);
    let Object::Table(table) = base.model().object(id)?.clone() else {
        panic!("not a table");
    };
    let typed = Cell {
        text: "x".into(),
        ..Cell::default()
    };
    assert!(table.clone().set(0, 1, typed).is_err());
    let replace = |next: Table| doc.edit(base.version(), |tx| tx.replace(id, Object::Table(next)));
    let change = |apply: &dyn Fn(&mut TableLayout)| {
        let mut next = table.clone();
        let mut layout = next.document_layout().unwrap().clone();
        apply(&mut layout);
        next.set_document_layout(layout).unwrap();
        next
    };
    let lost = Some(ModelError::CellContent(cell));
    let dropped = change(&|layout| drop(layout.cells.remove(&(0, 1))));
    assert_eq!(replace(dropped).err(), lost);
    let other = first(&base, id, 0, 0);
    let twice = change(&|layout| layout.cells.get_mut(&(0, 1)).unwrap().story.push(other));
    assert_eq!(replace(twice).err(), lost);
    assert_eq!(
        replace(plain(2, 2, &[])).err(),
        Some(ModelError::CellContent(at(id, 0, 0)))
    );
    let gone = doc.edit(base.version(), |tx| tx.replace(id, text("x")));
    assert_eq!(gone.err(), Some(ModelError::CellContent(at(id, 0, 0))));
    let copied = doc.edit(base.version(), |tx| {
        tx.insert(Object::Table(table.clone())).map(drop)
    });
    assert_eq!(copied.err(), Some(ModelError::InvalidLocation));
    let only = first(&base, id, 0, 1);
    let emptied = doc.edit(base.version(), |tx| tx.remove(only).map(drop));
    assert_eq!(emptied.err(), lost);
    // A layout change that keeps the blocks is an ordinary replacement.
    let filled = change(&|layout| layout.cells.get_mut(&(0, 1)).unwrap().fill = Some([9; 3]));
    assert_eq!(read(replace(filled)?.model()), read(base.model()));
    Ok(())
}

#[test]
fn a_partly_filled_table_cannot_be_published() -> Result<(), ModelError> {
    let (doc, _) = sample();
    let base = doc.snapshot()?;
    let edit = |cells: u32| {
        let mut table = None;
        let result = doc.edit(base.version(), |tx| {
            let id = tx.insert(Object::Table(Table::new(1, 2).unwrap()))?;
            table = Some(id);
            (0..cells)
                .try_for_each(|column| tx.insert_in_cell(at(id, 0, column), 0, text("x")).map(drop))
        });
        (table.unwrap(), result)
    };
    let (id, half) = edit(1);
    assert_eq!(half.err(), Some(ModelError::CellContent(at(id, 0, 1))));
    assert_eq!(edit(2).1?.model().walk().count(), 10);
    let mut model = Model::default();
    let id = model.insert(Object::Table(Table::new(1, 2).unwrap()))?;
    model.insert_in_cell(at(id, 0, 1), 0, text("x"))?;
    assert_eq!(
        Document::new(model).err(),
        Some(ModelError::CellContent(at(id, 0, 0)))
    );
    Ok(())
}

#[test]
fn deleting_rows_takes_their_blocks_and_merging_joins_the_stories() -> Result<(), ModelError> {
    let (doc, id) = sample();
    let base = doc.snapshot()?;
    let gone = first(&base, id, 0, 0);
    let less = doc.edit(base.version(), |tx| {
        tx.edit_table(id, |t| t.delete_rows(0, 1))
    })?;
    consistent(less.model());
    assert_eq!(read(less.model()), "0.#C.D.1.");
    assert_eq!(
        less.model().object(gone),
        Err(ModelError::MissingObject(gone))
    );
    assert!(less.changes().removed.contains(&gone));
    let back = doc.undo(less.version())?;
    assert_eq!(read(back.model()), read(base.model()));

    let blank = first(&back, id, 0, 1);
    let blanked = doc.edit(back.version(), |tx| tx.replace(blank, text("")))?;
    let merged = doc.edit(blanked.version(), |tx| tx.merge_cells(at(id, 0, 0), 2, 2))?;
    consistent(merged.model());
    let joined = vec![((0, 0), vec!["A".to_owned(), "C".into(), "D".into()])];
    assert_eq!(cells(merged.model(), id), joined);
    let split = doc.edit(merged.version(), |tx| tx.split_cell(at(id, 0, 0)))?;
    consistent(split.model());
    assert_eq!(read(split.model()), "0.#A.C.D...1.");
    assert_eq!(cells(split.model(), id)[1], ((0, 1), vec!["D".to_owned()]));
    let removed = doc.edit(split.version(), |tx| tx.remove(id).map(drop))?;
    assert_eq!(read(removed.model()), "0.1.");
    assert_eq!(
        read(doc.undo(removed.version())?.model()),
        read(split.model())
    );
    Ok(())
}

#[test]
fn merging_empty_cells_leaves_one_empty_paragraph() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(Table::new(2, 2).unwrap()))?;
    model.adopt_cells(id)?;
    model.merge_cells(at(id, 0, 0), 2, 2)?;
    consistent(&model);
    assert_eq!(read(&model), "#.");
    Ok(())
}

#[test]
fn blocks_move_between_the_body_and_cells_with_their_pictures() -> Result<(), ModelError> {
    let (doc, id) = sample();
    let base = doc.snapshot()?;
    let (head, tail) = (base.model().order()[0], base.model().order()[2]);
    let with = doc.edit(base.version(), |tx| {
        let image = tx.insert(picture())?;
        tx.move_to(image, 1)?;
        tx.set_picture_anchor(image, head, 1)
    })?;
    assert_eq!(read(with.model()), "0.*#A.B.C.D.1.");
    let inside = Place::Story {
        story: at(id, 0, 1).into(),
        index: 1,
    };
    let moved = doc.edit(with.version(), |tx| tx.move_block(head, inside))?;
    consistent(moved.model());
    assert_eq!(read(moved.model()), "#A.B.0.*C.D.1.");
    assert!(moved.changes().reordered.contains(&head));
    assert!(!moved.changes().reordered.contains(&tail));
    let out = doc.edit(moved.version(), |tx| tx.move_block(head, Place::Body(2)))?;
    consistent(out.model());
    assert_eq!(read(out.model()), "#A.B.C.D.1.0.*");
    let last = first(&out, id, 0, 0);
    let emptied = doc.edit(out.version(), |tx| tx.move_block(last, Place::Body(0)));
    assert_eq!(emptied.err(), Some(ModelError::CellContent(at(id, 0, 0))));
    let cycle = doc.edit(out.version(), |tx| tx.move_block(id, inside));
    assert_eq!(cycle.err(), Some(ModelError::SelfReference(id)));
    let listed = doc.edit(out.version(), |tx| tx.move_to(last, 0));
    assert_eq!(listed.err(), Some(ModelError::InvalidLocation));
    Ok(())
}

#[test]
fn sixteen_levels_fit_and_a_seventeenth_is_refused() -> Result<(), ModelError> {
    let mut model = Model::default();
    let mut cell = None;
    let cellular = || Object::Table(Table::new(1, 1).unwrap());
    for _ in 0..16 {
        let id = match cell {
            None => model.insert(cellular())?,
            Some(cell) => model.insert_in_cell(cell, 0, cellular())?,
        };
        let inner = at(id, 0, 0);
        model.insert_in_cell(inner, 0, text("x"))?;
        cell = Some(inner);
    }
    let deepest = cell.unwrap();
    let refused = model.insert_in_cell(deepest, 0, cellular());
    assert_eq!(refused, Err(ModelError::ResourceLimit));
    let other = model.insert(cellular())?;
    model.adopt_cells(other)?;
    let inside = Place::Story {
        story: deepest.into(),
        index: 1,
    };
    assert_eq!(
        model.move_block(other, inside),
        Err(ModelError::ResourceLimit)
    );
    consistent(&model);
    assert_eq!(model.walk().count(), 34);
    let last = model.insert_in_cell(deepest, 0, text("y"))?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let replaced = doc.edit(base.version(), |tx| tx.replace(last, cellular()));
    assert_eq!(replaced.err(), Some(ModelError::ResourceLimit));
    Ok(())
}

#[test]
fn a_cell_ends_with_a_paragraph_or_a_block_that_stands_for_one() -> Result<(), ModelError> {
    let (doc, id) = sample();
    let base = doc.snapshot()?;
    let cell = at(id, 0, 0);
    let refused = Some(ModelError::CellContent(cell));
    let block = first(&base, id, 0, 0);
    let inner = Object::Table(plain(1, 1, &["N"]));
    let appended = doc.edit(base.version(), |tx| {
        tx.insert_in_cell(cell, 1, inner.clone()).map(drop)
    });
    assert_eq!(appended.err(), refused);
    // Replacing the block changes no list, yet the cell would end with a table.
    let replaced = doc.edit(base.version(), |tx| tx.replace(block, inner.clone()));
    assert_eq!(replaced.err(), refused);
    let alone = doc.edit(base.version(), |tx| tx.replace(block, picture()))?;
    assert_eq!(read(alone.model()), "0.#*B.C.D.1.");
    let before = doc.undo(alone.version())?;
    let nested = doc.edit(before.version(), |tx| {
        tx.insert_in_cell(cell, 0, inner.clone()).map(drop)
    })?;
    let bare = doc.edit(nested.version(), |tx| tx.remove(block).map(drop));
    assert_eq!(bare.err(), refused);
    assert_eq!(doc.snapshot()?.version(), nested.version());
    Ok(())
}

#[test]
fn a_copied_table_owns_copies_of_everything_in_it() -> Result<(), ModelError> {
    let (doc, id) = sample();
    let base = doc.snapshot()?;
    let owner = first(&base, id, 1, 1);
    let mut copy = None;
    let next = doc.edit(base.version(), |tx| {
        let image = tx.insert_in_cell(at(id, 1, 1), 1, picture())?;
        tx.set_picture_anchor(image, owner, 0)?;
        let child = tx.insert_in_cell(at(id, 0, 0), 0, Object::Table(plain(1, 1, &["N"])))?;
        tx.adopt_cells(child)?;
        copy = Some(tx.duplicate(id)?);
        Ok(())
    })?;
    let model = next.model();
    consistent(model);
    assert_eq!(read(model), "0.##N.A.B.C.D.*1.##N.A.B.C.D.*");
    let story = model.story(at(copy.unwrap(), 1, 1))?;
    assert_eq!(model.picture_anchor(story[1])?, Some((story[0], 0)));
    assert_eq!(model.copy_source(story[0]), Some(owner));
    assert_eq!(model.dependents(owner)?.count(), 1);
    Ok(())
}

#[test]
fn a_protected_paragraph_locks_itself_and_a_protected_table_locks_its_cells()
-> Result<(), ModelError> {
    let build = |whole: bool| -> Result<_, ModelError> {
        let mut model = Model::default();
        let id = model.insert(Object::Table(plain(1, 2, &["A", "B"])))?;
        model.adopt_cells(id)?;
        let (a, b) = (model.story(at(id, 0, 0))?[0], model.story(at(id, 0, 1))?[0]);
        let locked = if whole { id } else { a };
        model.report(DiagnosticKind::ProtectedRegion, Location::Object(locked))?;
        Ok((Document::new(model)?, id, a, b))
    };
    let (doc, id, a, b) = build(false)?;
    let base = doc.snapshot()?;
    assert_eq!(base.model().capability(a)?, Capability::ReadOnly);
    assert_eq!(base.model().capability(b)?, Capability::Editable);
    assert_eq!(base.model().capability(id)?, Capability::Editable);
    let edit = |target| doc.edit(base.version(), |tx| tx.replace(target, text("x")));
    assert!(matches!(edit(a), Err(ModelError::Restricted { object, .. }) if object == Some(a)));
    let next = edit(b)?;
    let deleted = doc.edit(next.version(), |tx| {
        tx.edit_table(id, |t| t.delete_columns(0, 1))
    });
    assert!(matches!(deleted, Err(ModelError::Restricted { object, .. }) if object == Some(a)));

    let (doc, id, a, b) = build(true)?;
    let base = doc.snapshot()?;
    for target in [id, a, b] {
        assert_eq!(base.model().capability(target)?, Capability::ReadOnly);
    }
    let refused = doc.edit(base.version(), |tx| tx.replace(b, text("x")));
    assert!(matches!(refused, Err(ModelError::Restricted { object, .. }) if object == Some(id)));
    Ok(())
}

#[test]
fn sections_sheets_and_plain_text_cells_take_no_blocks() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(plain(1, 1, &["A"])))?;
    let cell = at(id, 0, 0);
    let refused = model.insert_in_cell(cell, 0, text("x"));
    assert_eq!(refused, Err(ModelError::InvalidCell(cell)));
    model.adopt_cells(id)?;
    let beyond = model.insert_in_cell(cell, 2, text("x"));
    assert_eq!(
        beyond,
        Err(ModelError::InvalidPosition { index: 2, len: 1 })
    );
    let section = ParagraphProperties {
        section: Some(Box::new(Section::default())),
        ..ParagraphProperties::default()
    };
    let block = model.story(cell)?[0];
    let divided = model.set_paragraph_properties(block, section);
    assert_eq!(divided, Err(ModelError::InvalidLocation));
    let sheet = |name: &str| Worksheet {
        name: name.into(),
        visibility: SheetVisibility::default(),
        protection: SheetProtection::default(),
    };
    assert_eq!(
        model.set_sheet(id, sheet("1")),
        Err(ModelError::InvalidLocation)
    );
    let grid = model.insert(Object::Table(plain(1, 1, &["A"])))?;
    model.set_sheet(grid, sheet("1"))?;
    assert_eq!(model.adopt_cells(grid), Err(ModelError::InvalidLocation));
    Ok(())
}

#[test]
fn a_later_part_of_a_document_brings_its_cells() -> Result<(), ModelError> {
    let mut start = Model::default();
    start.report(DiagnosticKind::Loading, Location::Document)?;
    start.insert(text("0"))?;
    let (doc, mut loader) = Document::begin_load(start, false)?;
    let mut chunk = Model::default();
    let id = chunk.insert(Object::Table(plain(1, 2, &["A", "B"])))?;
    chunk.adopt_cells(id)?;
    loader.append(&doc, chunk)?;
    let snapshot = doc.snapshot()?;
    consistent(snapshot.model());
    assert_eq!(read(snapshot.model()), "0.#A.B.");
    let mut broken = Model::default();
    let id = broken.insert(Object::Table(Table::new(1, 2).unwrap()))?;
    broken.insert_in_cell(at(id, 0, 0), 0, text("x"))?;
    let refused = loader.append(&doc, broken);
    assert_eq!(refused.err(), Some(ModelError::CellContent(at(id, 0, 1))));
    Ok(())
}

/// A chart in the first cell of a table, which reads and owns a table of two numbers.
fn charted() -> Result<(Document, [ObjectId; 3]), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(plain(1, 1, &["A"])))?;
    model.adopt_cells(id)?;
    let data = model.insert(Object::Table(plain(3, 2, &["", "N", "a", "1", "b", "2"])))?;
    let range = |first_column| CellRange {
        table: data,
        first_row: 1,
        first_column,
        row_count: 2,
        column_count: 1,
    };
    let mut series = Series::new("N".into(), ChartKind::Line, range(1));
    series.categories = Some(range(0));
    series.name_cell = Some(at(data, 0, 1));
    let chart = Object::Chart(Chart::new("T".into(), vec![series]));
    let chart = model.insert_in_cell(at(id, 0, 0), 1, chart)?;
    model.own_chart_data(chart, data)?;
    Ok((Document::new(model)?, [id, chart, data]))
}

#[test]
fn the_data_table_of_a_chart_is_hidden_and_follows_copy_delete_and_undo() -> Result<(), ModelError>
{
    let (doc, [id, chart, data]) = charted()?;
    let base = doc.snapshot()?;
    consistent(base.model());
    assert_eq!(read(base.model()), "#A.*");
    assert_eq!(base.model().order(), [id]);
    assert_eq!(base.model().place(data)?, Place::ChartData(chart));
    let values = base.chart_data(chart)?.series[0].values.clone();
    assert_eq!(values, [Some(1.), Some(2.)]);

    let mut copies = [None; 2];
    let next = doc.edit(base.version(), |tx| {
        copies = [Some(tx.duplicate(id)?), Some(tx.duplicate(chart)?)];
        Ok(())
    })?;
    let model = next.model();
    consistent(model);
    assert_eq!(read(model), "#A.*#A.**");
    let inner = model.story(at(copies[0].unwrap(), 0, 0))?[1];
    let mut tables = vec![data];
    for copy in [inner, copies[1].unwrap()] {
        let table = model.chart_data_table(copy).unwrap();
        assert!(!tables.contains(&table));
        tables.push(table);
        assert!(
            model
                .object(copy)?
                .relations()
                .all(|link| link.target() == table)
        );
        assert_eq!(model.dependents(table)?.collect::<Vec<_>>(), [copy]);
    }
    assert_eq!(model.dependents(data)?.collect::<Vec<_>>(), [chart]);
    let typed = doc.edit(next.version(), |tx| {
        tx.replace_utf8(EditTarget::Cell(at(tables[1], 1, 1)), &[(0..1, "7")])
    })?;
    assert!(typed.changes().invalidated.contains(&inner));
    assert!(!typed.changes().invalidated.contains(&chart));
    assert_eq!(
        typed.chart_data(inner)?.series[0].values,
        [Some(7.), Some(2.)]
    );
    assert_eq!(typed.chart_data(chart)?.series[0].values, values);

    let removed = doc.edit(typed.version(), |tx| tx.remove(id).map(drop))?;
    for gone in [id, chart, data] {
        assert_eq!(
            removed.model().object(gone),
            Err(ModelError::MissingObject(gone))
        );
    }
    assert_eq!(removed.model().chart_data_table(inner), Some(tables[1]));
    let back = doc.undo(removed.version())?;
    assert_eq!(back.model().place(data)?, Place::ChartData(chart));
    assert_eq!(back.chart_data(chart)?.series[0].values, values);
    Ok(())
}

#[test]
fn a_chart_keeps_its_data_table_to_itself() -> Result<(), ModelError> {
    let (doc, [id, chart, data]) = charted()?;
    let base = doc.snapshot()?;
    let refused = |apply: &dyn Fn(&mut Transaction<'_>) -> Result<(), ModelError>| {
        doc.edit(base.version(), |tx| apply(tx)).err()
    };
    let used = Some(ModelError::ObjectInUse {
        target: data,
        source: chart,
    });
    assert_eq!(refused(&|tx| tx.remove(data).map(drop)), used);
    let invalid = Some(ModelError::InvalidLocation);
    assert_eq!(refused(&|tx| tx.move_block(data, Place::Body(0))), invalid);
    assert_eq!(refused(&|tx| tx.adopt_cells(data)), invalid);
    assert_eq!(refused(&|tx| tx.replace(chart, text("x"))), invalid);
    assert_eq!(refused(&|tx| tx.own_chart_data(chart, id)), invalid);
    let reader = base.model().object(chart)?.clone();
    let second = refused(&|tx| tx.insert(reader.clone()).map(drop));
    assert!(matches!(second, Some(ModelError::WrongTarget(link)) if link.target() == data));

    // Moving an existing table to its chart is a change of its own that undo takes back.
    let mut made = None;
    let plotted = doc.edit(base.version(), |tx| {
        let table = tx.insert(Object::Table(plain(1, 1, &["3"])))?;
        let values = CellRange {
            table,
            first_row: 0,
            first_column: 0,
            row_count: 1,
            column_count: 1,
        };
        let series = Series::new("M".into(), ChartKind::Line, values);
        let chart = tx.insert(Object::Chart(Chart::new("U".into(), vec![series])))?;
        made = Some((chart, table));
        Ok(())
    })?;
    let (other, table) = made.unwrap();
    assert_eq!(read(plotted.model()), "#A.*#*");
    let owned = doc.edit(plotted.version(), |tx| tx.own_chart_data(other, table))?;
    assert_eq!(read(owned.model()), "#A.**");
    assert!(owned.changes().reordered.contains(&table));
    assert!(!owned.changes().reordered.contains(&other));
    assert_eq!(read(doc.undo(owned.version())?.model()), "#A.*#*");
    Ok(())
}

#[test]
fn a_table_style_stands_between_the_document_defaults_and_the_paragraph_style()
-> Result<(), ModelError> {
    let size = |value| Format {
        font_size_hundredths_pt: NonZeroU32::new(value),
        ..Format::default()
    };
    let spaced = |before, after| ParagraphFlow {
        before,
        after,
        ..ParagraphFlow::default()
    };
    let mut model = Model::default();
    model.set_word_settings(WordSettings {
        default_format: size(1100),
        default_flow: ParagraphFlow {
            line: Some(LineSpacing::Auto(278)),
            ..spaced(Some(40), Some(160))
        },
        ..WordSettings::default()
    })?;
    let outside = model.insert(text("0"))?;
    let id = model.insert(Object::Table(plain(1, 1, &["A"])))?;
    model.adopt_cells(id)?;
    let block = model.story(at(id, 0, 0))?[0];
    let cell = CellLayout {
        story: vec![block],
        format: size(900),
        horizontal: Some(Alignment::Center),
        line: Some(LineSpacing::Auto(240)),
        flow: Some(Box::new(spaced(None, Some(0)))),
        ..CellLayout::default()
    };
    let layout = TableLayout {
        cells: BTreeMap::from([((0, 0), cell)]),
        ..TableLayout::default()
    };
    let Object::Table(mut table) = model.object(id)?.clone() else {
        panic!("not a table");
    };
    table.set_document_layout(layout).unwrap();
    model.replace(id, Object::Table(table))?;
    let (format, flow) = model.resolved_paragraph(block)?;
    assert_eq!(format.alignment, Some(Alignment::Center));
    assert_eq!((flow.before, flow.after), (Some(40), Some(0)));
    assert_eq!(flow.line, Some(LineSpacing::Auto(240)));
    assert_eq!(model.block_format(block)?, size(900));
    assert_eq!(model.mark_format(block)?, size(900));
    let (format, flow) = model.resolved_paragraph(outside)?;
    assert_eq!((format.alignment, flow.after), (None, Some(160)));
    assert_eq!(model.block_format(outside)?, size(1100));
    // The style and then the direct properties of the paragraph win over the table.
    let style = model.insert_style(Style {
        format: size(1400),
        ..Style::default()
    })?;
    model.set_style(block, Some(style))?;
    assert_eq!(model.block_format(block)?, size(1400));
    let direct = ParagraphProperties {
        flow: spaced(None, Some(200)),
        ..ParagraphProperties::default()
    };
    model.set_paragraph_properties(block, direct)?;
    let (_, flow) = model.resolved_paragraph(block)?;
    assert_eq!((flow.before, flow.after), (Some(40), Some(200)));
    Ok(())
}

#[test]
fn a_table_of_simple_paragraphs_can_be_read_as_plain_cells_and_others_name_the_cell()
-> Result<(), ModelError> {
    let mut table = plain(2, 2, &["A\n\nB", "", "C", "D\n"]);
    table.remove(0, 1);
    let mut layout = TableLayout::default();
    let own = CellLayout {
        horizontal: Some(Alignment::Center),
        line: Some(LineSpacing::Exact(300)),
        direction: eoc_model::CellDirection::RightToLeft,
        format: Format {
            bold: Some(true),
            ..Format::default()
        },
        nested: vec![(0, plain(1, 1, &["1"])), (2, plain(1, 1, &["2"]))],
        ..CellLayout::default()
    };
    layout.cells.insert((0, 0), own.clone());
    layout.cells.insert(
        (0, 1),
        CellLayout {
            nested: Vec::new(),
            ..own
        },
    );
    table.set_document_layout(layout)?;
    let mut model = Model::default();
    let id = model.insert(Object::Table(table.clone()))?;
    assert_eq!(model.plain_table(id)?, table);
    model.adopt_cells(id)?;
    assert_ne!(model.object(id)?, &Object::Table(table.clone()));
    assert_eq!(model.plain_table(id)?, table);
    let first = model.story(at(id, 1, 0))?[0];
    let bold = Format {
        bold: Some(true),
        ..Format::default()
    };
    model.replace(first, text("CC"))?;
    model.set_text_format(first, 0..1, bold)?;
    assert_eq!(
        model.plain_table(id),
        Err(ModelError::CellContent(at(id, 1, 0)))
    );
    Ok(())
}

#[test]
fn settling_cells_keeps_every_resolved_property_without_the_table_style() -> Result<(), ModelError>
{
    let (document, id) = sample();
    let before = document.snapshot()?;
    let [first, second] =
        [(0, 0), (1, 1)].map(|(r, c)| before.model().story(at(id, r, c)).unwrap()[0]);
    let styled = document.edit(before.version(), |tx| {
        let Object::Table(mut table) = tx.model().object(id)?.clone() else {
            return Err(ModelError::InvalidLocation);
        };
        let mut layout = table.document_layout().cloned().unwrap_or_default();
        for cell in layout.cells.values_mut() {
            cell.horizontal = Some(Alignment::Center);
            cell.flow = Some(Box::new(ParagraphFlow {
                line: Some(LineSpacing::Exact(300)),
                ..ParagraphFlow::default()
            }));
            cell.format.italic = Some(true);
            cell.format.bold = Some(true);
        }
        table.set_document_layout(layout)?;
        tx.replace(id, Object::Table(table))?;
        let plain = Format {
            bold: Some(false),
            ..Format::default()
        };
        tx.set_text_format(first, 0..1, plain)
    })?;
    let settled = document.edit(styled.version(), |tx| tx.settle_cells(id))?;
    let (old, new) = (styled.model(), settled.model());
    for block in [first, second] {
        let target = EditTarget::Object(block);
        assert_eq!(new.layout_formats(target)?, old.layout_formats(target)?);
        assert_eq!(
            new.resolved_paragraph(block)?,
            old.resolved_paragraph(block)?
        );
        assert_eq!(new.text_formats(block)?, old.layout_formats(target)?);
    }
    assert_eq!(
        new.layout_formats(EditTarget::Object(first))?[0]
            .format
            .bold,
        Some(false)
    );
    let has = |model: &Model| match model.object(id) {
        Ok(Object::Table(table)) => table.has_text_defaults(),
        _ => panic!("not a table"),
    };
    assert!(has(old) && !has(new));
    Ok(())
}
