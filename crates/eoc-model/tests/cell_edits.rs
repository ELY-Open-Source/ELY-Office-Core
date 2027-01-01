//! Merging, splitting, inserting and deleting cells of blocks. Every result was read from
//! Word 16.0.20625 after the same step.
use eoc_model::{
    Alignment, BorderStyle, Cell, CellAddress, CellBorder, CellLayout, Document, Model, ModelError,
    Object, ObjectId, ParagraphFormat, PreferredWidth, RowLayout, Snapshot, Table, TableLayout,
    Transaction,
};

type Result<T = ()> = std::result::Result<T, ModelError>;

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

/// A table with these texts in reading order. "|" separates paragraphs, "^" centres one.
fn table(rows: u32, columns: u32, texts: &[&str]) -> Result<(Model, ObjectId)> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(Table::new(rows, columns)?))?;
    model.adopt_cells(id)?;
    for (index, text) in (0..).zip(texts) {
        fill(&mut model, at(id, index / columns, index % columns), text)?;
    }
    Ok((model, id))
}

fn fill(model: &mut Model, cell: CellAddress, text: &str) -> Result {
    for (index, line) in text.split('|').enumerate() {
        let id = match model.story(cell)?.get(index) {
            Some(&id) => id,
            None => model.insert_in_cell(cell, index, Object::Paragraph(String::new()))?,
        };
        model.replace(id, Object::Paragraph(line.trim_start_matches('^').into()))?;
        if line.starts_with('^') {
            let alignment = Some(Alignment::Center);
            let format = ParagraphFormat {
                alignment,
                ..ParagraphFormat::default()
            };
            model.set_paragraph_format(id, format)?;
        }
    }
    Ok(())
}

/// Rows of cells in the form that `table` takes. "#" stands for a nested table.
fn read(model: &Model, id: ObjectId) -> Vec<Vec<String>> {
    let Object::Table(table) = model.object(id).unwrap() else {
        panic!("not a table");
    };
    let mut rows = vec![Vec::new(); table.rows() as usize];
    for ((row, _), story) in table.stories() {
        let lines = story
            .iter()
            .map(|&block| match model.object(block).unwrap() {
                Object::Paragraph(text) => {
                    let centred = model.paragraph_format(block).unwrap().alignment.is_some();
                    format!("{}{text}", if centred { "^" } else { "" })
                }
                _ => "#".into(),
            });
        rows[row as usize].push(lines.collect::<Vec<_>>().join("|"));
    }
    rows
}

fn edited(
    model: Model,
    change: impl FnOnce(&mut Transaction<'_>) -> Result,
) -> Result<(Document, Snapshot)> {
    let document = Document::new(model)?;
    let before = document.snapshot()?;
    let after = document.edit(before.version(), change)?;
    let back = document.undo(after.version())?;
    assert!(back.model().walk().eq(before.model().walk()));
    let after = document.redo(back.version())?;
    Ok((document, after))
}

fn nest(model: &mut Model, cell: CellAddress) -> Result {
    let inner = model.insert_in_cell(cell, 0, Object::Table(Table::new(1, 1)?))?;
    model.adopt_cells(inner)
}

#[test]
fn merging_drops_the_empty_paragraphs_that_word_drops() -> Result {
    for (columns, texts, expected) in [
        (2, &["A", ""][..], "A"),
        (2, &["", "B"], "B"),
        (2, &["", ""], ""),
        (3, &["", "", ""], ""),
        (3, &["A", "", "C"], "A|C"),
        (3, &["", "", "C"], "C"),
        (2, &["A", "^"], "^A"),
        (2, &["^", "B"], "B"),
        (2, &["^", ""], ""),
        (2, &["", "^"], "^"),
        (2, &["A|", "B"], "A|B"),
        (2, &["|", "B"], "|B"),
        (2, &["A", "|"], "A||"),
    ] {
        let (model, id) = table(1, columns, texts)?;
        let (_, after) = edited(model, |tx| tx.merge_cells(at(id, 0, 0), 1, columns))?;
        assert_eq!(read(after.model(), id), [[expected]], "{texts:?}");
    }
    let (model, id) = table(2, 2, &["A", "B", "C", "D"])?;
    let (_, after) = edited(model, |tx| tx.merge_cells(at(id, 0, 0), 2, 2))?;
    assert_eq!(read(after.model(), id), [vec!["A|B|C|D"], vec![]]);
    for (nested, expected) in [(0, "#||B"), (1, "B|#|")] {
        let (mut model, id) = table(1, 2, &["", ""])?;
        fill(&mut model, at(id, 0, 1 - nested), "B")?;
        nest(&mut model, at(id, 0, nested))?;
        let (_, after) = edited(model, |tx| tx.merge_cells(at(id, 0, 0), 1, 2))?;
        assert_eq!(read(after.model(), id), [[expected]]);
    }
    Ok(())
}

#[test]
fn splitting_spreads_the_paragraphs_over_the_columns_and_keeps_rows_empty() -> Result {
    for (columns, text, expected) in [
        (3, "1|2", &["1", "2", ""][..]),
        (2, "1|2|3", &["1|2", "3"]),
        (3, "1|2|3", &["1", "2", "3"]),
        (2, "1|2|3|4", &["1|2", "3|4"]),
        (3, "1|2|3|4", &["1|2", "3", "4"]),
        (2, "1|2|3|4|5", &["1|2|3", "4|5"]),
        (3, "1|2|3|4|5", &["1|2", "3|4", "5"]),
        (4, "1|2|3|4|5", &["1|2", "3", "4", "5"]),
        (3, "1|2|3|4|5|6|7", &["1|2|3", "4|5", "6|7"]),
        (4, "1|2|3|4|5|6|7", &["1|2", "3|4", "5|6", "7"]),
        (2, "A||B", &["A|", "B"]),
        (2, "A|", &["A", ""]),
        (2, "A|||B", &["A|", "|B"]),
        (2, "^A", &["^A", "^"]),
        (3, "A|^B", &["A", "^B", "^"]),
    ] {
        let (mut model, id) = table(1, columns, &[])?;
        model.merge_cells(at(id, 0, 0), 1, columns)?;
        fill(&mut model, at(id, 0, 0), text)?;
        let (_, after) = edited(model, |tx| tx.split_cell(at(id, 0, 0)))?;
        assert_eq!(read(after.model(), id), [expected], "{text} into {columns}");
    }
    let (mut model, id) = table(2, 2, &["A", "B", "C", "D"])?;
    model.merge_cells(at(id, 0, 0), 2, 2)?;
    let (_, after) = edited(model, |tx| tx.split_cell(at(id, 0, 0)))?;
    assert_eq!(read(after.model(), id), [["A|B", "C|D"], ["", ""]]);
    let (mut model, id) = table(2, 1, &["^A", ""])?;
    model.merge_cells(at(id, 0, 0), 2, 1)?;
    fill(&mut model, at(id, 0, 0), "^A|^B|^C")?;
    let (_, after) = edited(model, |tx| tx.split_cell(at(id, 0, 0)))?;
    assert_eq!(read(after.model(), id), [["^A|^B|^C"], ["^"]]);
    let (mut model, id) = table(1, 2, &[])?;
    model.merge_cells(at(id, 0, 0), 1, 2)?;
    nest(&mut model, at(id, 0, 0))?;
    fill_last(&mut model, at(id, 0, 0), "B")?;
    let (_, after) = edited(model, |tx| tx.split_cell(at(id, 0, 0)))?;
    assert_eq!(read(after.model(), id), [["#|B", ""]]);
    Ok(())
}

fn fill_last(model: &mut Model, cell: CellAddress, text: &str) -> Result {
    let last = *model.story(cell)?.last().unwrap();
    model
        .replace(last, Object::Paragraph(text.into()))
        .map(drop)
}

/// Cells whose fill, borders and width tell which one a cell of the result comes from.
fn looks(rows: u32, widths: &[u32]) -> Result<(Model, ObjectId)> {
    let texts: Vec<String> = (1..=rows)
        .flat_map(|row| (1..=widths.len()).map(move |column| format!("{row}{column}")))
        .collect();
    let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
    let (mut model, id) = table(rows, widths.len() as u32, &texts)?;
    let Object::Table(mut table) = model.object(id)?.clone() else {
        panic!("not a table");
    };
    let mut layout = TableLayout {
        widths: widths.to_vec(),
        ..table.document_layout().unwrap().clone()
    };
    for (&(row, column), cell) in &mut layout.cells {
        let tone = (16 * (row + 1) + column + 1) as u8;
        *cell = CellLayout {
            preferred_width: Some(PreferredWidth::Twips(widths[column as usize])),
            fill: Some([tone; 3]),
            borders: [Some(CellBorder {
                width_eighth_pt: 4,
                style: BorderStyle::Single,
                color: [tone; 3],
            }); 4],
            margins: [Some(20), None, None, None],
            story: std::mem::take(&mut cell.story),
            ..CellLayout::default()
        };
    }
    table.set_document_layout(layout)?;
    model.replace(id, Object::Table(table))?;
    Ok((model, id))
}

fn grid(snapshot: &Snapshot, id: ObjectId) -> &Table {
    match snapshot.model().object(id).unwrap() {
        Object::Table(table) => table,
        _ => panic!("not a table"),
    }
}

/// Fill, then the tones of the top, right, bottom and left border.
fn tones(table: &Table, row: u32, column: u32) -> (u8, [u8; 4]) {
    let cell = &table.document_layout().unwrap().cells[&(row, column)];
    let border = |edge: Option<CellBorder>| edge.map_or(0, |edge| edge.color[0]);
    (
        cell.fill.map_or(0, |fill| fill[0]),
        cell.borders.map(border),
    )
}

fn width(table: &Table, row: u32, column: u32) -> Option<PreferredWidth> {
    table.document_layout().unwrap().cells[&(row, column)].preferred_width
}

#[test]
fn a_merged_cell_looks_like_its_first_cell_between_the_outer_borders() -> Result {
    let (model, id) = looks(2, &[1200, 1800, 2400])?;
    let (_, after) = edited(model, |tx| tx.merge_cells(at(id, 0, 0), 2, 2))?;
    let merged = grid(&after, id);
    assert_eq!(tones(merged, 0, 0), (0x11, [0x11, 0x12, 0x21, 0x11]));
    assert_eq!(width(merged, 0, 0), Some(PreferredWidth::Twips(3000)));
    assert_eq!(read(after.model(), id)[0], ["11|12|21|22", "13"]);

    // Splitting makes equal columns, also where the grid had others.
    let (mut model, id) = looks(2, &[1200, 1800, 2400])?;
    model.merge_cells(at(id, 0, 0), 2, 2)?;
    let (_, after) = edited(model, |tx| tx.split_cell(at(id, 0, 0)))?;
    let split = grid(&after, id);
    assert_eq!(split.document_layout().unwrap().widths, [1500, 1500, 2400]);
    assert_eq!(
        read(after.model(), id),
        [["11|12", "21|22", "13"], ["", "", "23"]]
    );
    for column in 0..2 {
        assert_eq!(tones(split, 0, column), (0x11, [0x11, 0x12, 0, 0x11]));
        assert_eq!(tones(split, 1, column), (0x11, [0, 0x12, 0x21, 0x11]));
        assert_eq!(width(split, 0, column), Some(PreferredWidth::Twips(1500)));
    }
    Ok(())
}

#[test]
fn a_deleted_row_takes_the_content_that_starts_in_it() -> Result {
    let tall = || -> Result<(Model, ObjectId)> {
        let (mut model, id) = table(3, 2, &["11", "12", "21", "22", "31", "32"])?;
        model.merge_cells(at(id, 0, 0), 2, 1)?;
        Ok((model, id))
    };
    let (model, id) = tall()?;
    let (_, after) = edited(model, |tx| tx.edit_table(id, |t| t.delete_rows(0, 1)))?;
    assert_eq!(read(after.model(), id), [["", "22"], ["31", "32"]]);
    let (model, id) = tall()?;
    let (_, after) = edited(model, |tx| tx.edit_table(id, |t| t.delete_rows(1, 1)))?;
    assert_eq!(read(after.model(), id), [["11|21", "12"], ["31", "32"]]);
    Ok(())
}

#[test]
fn a_deleted_column_takes_every_cell_it_touches_and_rows_close_up() -> Result {
    for column in [1, 2] {
        let (mut model, id) = looks(2, &[1200, 1800, 2400, 900])?;
        model.merge_cells(at(id, 0, 1), 1, 2)?;
        let change = |t: &mut Table| t.delete_columns(column, 1);
        let (_, after) = edited(model, |tx| tx.edit_table(id, change))?;
        let other = if column == 1 { "23" } else { "22" };
        assert_eq!(
            read(after.model(), id),
            [vec!["11", "14"], vec!["21", other, "24"]]
        );
        let table = grid(&after, id);
        let layout = table.document_layout().unwrap();
        // The cell moves up to 1200 and keeps its 900, so the row below spans two columns there.
        let rest = if column == 1 { 1500 } else { 900 };
        assert_eq!(layout.widths, [1200, 900, rest, 900]);
        assert_eq!(table.cell_columns(0), 0..2);
        assert_eq!(
            layout.rows[&0].gaps[1],
            Some(PreferredWidth::Twips(rest + 900))
        );
        assert_eq!(table.cell(1, 1).unwrap().column_span, 2);
    }
    let (mut model, id) = table(
        3,
        4,
        &[
            "11", "12", "13", "14", "21", "22", "23", "24", "31", "32", "33", "34",
        ],
    )?;
    model.merge_cells(at(id, 1, 1), 1, 2)?;
    let (_, after) = edited(model, |tx| tx.edit_table(id, |t| t.delete_columns(0, 1)))?;
    assert_eq!(
        read(after.model(), id),
        [
            vec!["12", "13", "14"],
            vec!["22|23", "24"],
            vec!["32", "33", "34"]
        ]
    );
    assert_eq!(grid(&after, id).cell_columns(1), 0..3);
    Ok(())
}

#[test]
fn new_rows_and_columns_take_the_look_of_the_cells_beside_them() -> Result {
    let (model, id) = looks(1, &[1200, 1800])?;
    let (_, after) = edited(model, |tx| tx.edit_table(id, |t| t.insert_rows(1, 1)))?;
    let grown = grid(&after, id);
    for column in 0..2 {
        assert_eq!(tones(grown, 1, column), tones(grown, 0, column));
        assert_eq!(width(grown, 1, column), width(grown, 0, column));
    }
    for (place, widths, texts, fill) in [
        (1, [1200, 1800, 1800], ["11", "", "12"], 0x12),
        (0, [1200, 1200, 1800], ["", "11", "12"], 0x11),
        (2, [1200, 1800, 1800], ["11", "12", ""], 0x12),
    ] {
        let (model, id) = looks(1, &[1200, 1800])?;
        let (_, after) = edited(model, |tx| {
            tx.edit_table(id, |t| t.insert_columns(place, 1))
        })?;
        let table = grid(&after, id);
        assert_eq!(table.document_layout().unwrap().widths, widths);
        assert_eq!(read(after.model(), id), [texts]);
        assert_eq!(tones(table, 0, place).0, fill);
    }
    // Inside a wide cell the new cell follows it, and the rows below get theirs in place.
    let (mut model, id) = looks(2, &[1000; 4])?;
    model.merge_cells(at(id, 1, 1), 1, 2)?;
    let (_, after) = edited(model, |tx| tx.edit_table(id, |t| t.insert_columns(2, 1)))?;
    assert_eq!(
        read(after.model(), id),
        [
            vec!["11", "12", "", "13", "14"],
            vec!["21", "22|23", "", "24"]
        ]
    );
    // A cell that spans the place of a new row covers it.
    let (mut model, id) = table(2, 2, &["11", "12", "21", "22"])?;
    model.merge_cells(at(id, 0, 0), 2, 1)?;
    let (_, after) = edited(model, |tx| tx.edit_table(id, |t| t.insert_rows(1, 1)))?;
    assert_eq!(
        grid(&after, id).cell(0, 0).map(|cell: &Cell| cell.row_span),
        Some(3)
    );
    assert_eq!(
        read(after.model(), id),
        [vec!["11|21", "12"], vec![""], vec!["22"]]
    );
    Ok(())
}

#[test]
fn new_rows_copy_the_row_they_are_made_from_and_new_cells_its_first_paragraph_marks() -> Result {
    let row = RowLayout {
        height: Some(600),
        keep_together: true,
        ..RowLayout::default()
    };
    let headed = || -> Result<(Model, ObjectId)> {
        let (mut model, id) = table(2, 2, &["^A|B", "C", "", "^"])?;
        let Object::Table(mut table) = model.object(id)?.clone() else {
            panic!("not a table");
        };
        let mut layout = table.document_layout().unwrap().clone();
        layout.header_rows = 1;
        layout.rows.insert(0, row);
        table.set_document_layout(layout)?;
        model.replace(id, Object::Table(table))?;
        Ok((model, id))
    };
    for (at, like, texts, headers) in [
        (1, 0, [["^A|B", "C"], ["^", ""], ["", "^"]], 2),
        (0, 0, [["^", ""], ["^A|B", "C"], ["", "^"]], 2),
        (1, 1, [["^A|B", "C"], ["", "^"], ["", "^"]], 1),
        (2, 1, [["^A|B", "C"], ["", "^"], ["", "^"]], 1),
    ] {
        let (model, id) = headed()?;
        let (_, after) = edited(model, |tx| tx.insert_table_rows(id, at, 1, like))?;
        assert_eq!(read(after.model(), id), texts, "{at} like {like}");
        let layout = grid(&after, id).document_layout().unwrap();
        assert_eq!(layout.header_rows, headers);
        assert_eq!(layout.rows.get(&at) == Some(&row), like == 0);
    }
    for (at, texts) in [
        (0, ["^", "^A|B", "C"]),
        (1, ["^A|B", "", "C"]),
        (2, ["^A|B", "C", ""]),
    ] {
        let (model, id) = headed()?;
        let (_, after) = edited(model, |tx| tx.insert_table_columns(id, at, 1))?;
        assert_eq!(read(after.model(), id)[0], texts, "{at}");
    }
    for rows in [true, false] {
        let (model, id) = headed()?;
        let (_, after) = edited(model, |tx| {
            if rows {
                tx.delete_table_rows(id, 0, 2)
            } else {
                tx.delete_table_columns(id, 0, 2)
            }
        })?;
        assert_eq!(after.model().walk().count(), 0);
    }
    Ok(())
}
