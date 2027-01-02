//! Table cells that own their paragraphs, lists and tables. These tests need their layout.
use super::reader::File;
use super::{
    cell, change, fonts, heading, matches_preview, numbering, options, paragraph, picture, section,
};
use eoc_doc::OverflowCause;
use eoc_export::text::TextOptions;
use eoc_export::{DocumentOutput, OutputError, PageParity, PageSelection};
use eoc_io::{DocumentContent, DocumentPart, SplitCell};
use eoc_model::{
    CellAddress, Document, Drawing, EMU_PER_PT, FloatingTable, Model, Object, ObjectId,
    ParagraphFormat, Snapshot, Table, TableLayout,
};
use std::num::NonZeroU32;

fn filled(columns: u32, values: &[&str]) -> Table {
    let mut table = Table::new(values.len() as u32 / columns, columns).unwrap();
    for (index, text) in (0..).zip(values) {
        let value = cell(text, 1, 1);
        table.set(index / columns, index % columns, value).unwrap();
    }
    table
        .set_document_layout(TableLayout {
            header_rows: 1,
            ..TableLayout::default()
        })
        .unwrap();
    table
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn finish(model: Model) -> Snapshot {
    Document::new(model).unwrap().snapshot().unwrap()
}

#[test]
fn cells_hold_real_paragraphs_lists_headings_and_tables() {
    let mut model = Model::default();
    paragraph(&mut model, "Top");
    let values = ["Head", "Side", "One\nTwo", "Deep", "Three", "Last"];
    let table = model.insert(Object::Table(filled(2, &values))).unwrap();
    model.adopt_cells(table).unwrap();
    paragraph(&mut model, "End");
    let mut items = model.story(at(table, 1, 0)).unwrap().to_vec();
    // The next cell of this column continues the numbers but not the list element.
    items.extend(model.story(at(table, 2, 0)).unwrap());
    for id in items {
        change(&mut model, id, |p| {
            p.flow.numbering = Some(numbering("L", 0));
        });
    }
    let deep = model.story(at(table, 1, 1)).unwrap()[0];
    let format = ParagraphFormat {
        heading_level: NonZeroU32::new(2),
        alignment: None,
    };
    model.set_paragraph_format(deep, format).unwrap();
    let mut nested = Table::new(1, 1).unwrap();
    nested.set(0, 0, cell("N", 1, 1)).unwrap();
    let nested = model
        .insert_in_cell(at(table, 1, 1), 0, Object::Table(nested))
        .unwrap();
    model.adopt_cells(nested).unwrap();
    let snapshot = finish(model);
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let job = output.select(&PageSelection::default()).unwrap();
    let file = File::open(job.pdf(&mut || false).unwrap());
    let head = r#"TR[TH(Column)[P["Head"]] TH(Column)[P["Side"]]]"#;
    let list = r#"L(Decimal)[LI[Lbl["1. "] LBody[P["One"]]] LI[Lbl["2. "] LBody[P["Two"]]]]"#;
    let deep = r#"Table[TR[TD[P["N"]]]] H2["Deep"]"#;
    let last = r#"TR[TD[L(Decimal)[LI[Lbl["3. "] LBody[P["Three"]]]]] TD[P["Last"]]]"#;
    assert_eq!(
        file.structure(),
        [
            r#"P["Top"]"#.to_owned(),
            format!("Table[{head} TR[TD[{list}] TD[{deep}]] {last}]"),
            r#"P["End"]"#.to_owned(),
        ]
    );
    matches_preview(&file, 0, &output.preview()[0]);
}

fn long(adopt: bool) -> Snapshot {
    let mut model = Model::default();
    let id = heading(&mut model, "A", 1);
    change(&mut model, id, |p| {
        p.section = Some(Box::new(section(3440, 2094)));
    });
    let table = model
        .insert(Object::Table(filled(1, &["H", "1", "2", "3", "4", "5"])))
        .unwrap();
    if adopt {
        model.adopt_cells(table).unwrap();
    }
    finish(model)
}

#[test]
fn a_table_across_pages_has_each_cell_once_and_repeats_its_header_as_an_artifact() {
    let mut files = Vec::new();
    for snapshot in [long(false), long(true)] {
        let mut fonts = fonts();
        let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
        assert!(output.preview().len() > 1);
        let job = output.select(&PageSelection::default()).unwrap();
        let file = File::open(job.pdf(&mut || false).unwrap());
        for (index, page) in output.preview().iter().enumerate() {
            matches_preview(&file, index, page);
        }
        let artifacts: Vec<_> = file.pages.iter().map(|p| p.artifacts.clone()).collect();
        // A copy of the header is painted without text, so only the tags of the first one name it.
        let copied = |line: &eoc_doc::PrintedLine| line.repeated && line.text.starts_with('H');
        let later = &output.preview()[1..];
        assert!(later.iter().any(|page| page.lines.iter().any(copied)));
        assert_eq!(file.structure().concat().matches(r#"P["H"]"#).count(), 1);
        let text = job.text(&TextOptions::default(), &mut || false).unwrap();
        files.push((file.structure(), artifacts, text.bytes));
    }
    // Cells of one paragraph print and read the same in both forms.
    assert_eq!(files[0], files[1]);
}

#[test]
fn a_page_range_names_a_cell_of_blocks_that_continues_elsewhere() {
    let mut model = Model::default();
    let id = paragraph(&mut model, "A");
    change(&mut model, id, |p| {
        p.section = Some(Box::new(section(3440, 2094)));
    });
    let mut table = Table::new(1, 1).unwrap();
    table.set(0, 0, cell("1\n2\n3\n4\n5\n6", 1, 1)).unwrap();
    let table = model.insert(Object::Table(table)).unwrap();
    model.adopt_cells(table).unwrap();
    let snapshot = finish(model);
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let count = output.preview().len() as u32;
    assert!(count > 1);
    let last = PageSelection {
        ranges: std::iter::once(count..=count).collect(),
        parity: PageParity::All,
        allow_clipping: false,
        allow_omissions: false,
    };
    let range = output.range(&last).unwrap();
    assert_eq!(range.parts.len(), 1);
    let shown: Vec<_> = output.preview()[count as usize - 1]
        .lines
        .iter()
        .map(|line| line.object)
        .collect();
    let story = snapshot.model().story(at(table, 0, 0)).unwrap();
    let blocks: Vec<_> = story
        .iter()
        .filter(|id| shown.contains(id))
        .map(|&object| DocumentPart {
            object,
            content: DocumentContent::Paragraph(0..1),
            after_gap: false,
        })
        .collect();
    assert!(!blocks.is_empty() && blocks.len() < story.len());
    assert_eq!(range.parts[0].object, table);
    assert_eq!(
        range.parts[0].content,
        DocumentContent::Rows {
            rows: vec![0],
            split: vec![SplitCell {
                cell: at(table, 0, 0),
                bytes: None,
                blocks,
            }],
        }
    );
}

#[test]
fn pictures_in_a_cell_belong_to_their_paragraph_or_stand_beside_it() {
    let mut model = Model::default();
    let mut table = Table::new(1, 1).unwrap();
    table.set(0, 0, cell("AB", 1, 1)).unwrap();
    let table = model.insert(Object::Table(table)).unwrap();
    model.adopt_cells(table).unwrap();
    let holder = at(table, 0, 0);
    let owner = model.story(holder).unwrap()[0];
    let drawing = |alt: &str| {
        Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 20 * EMU_PER_PT as u64,
            height_emu: 10 * EMU_PER_PT as u64,
            shape: picture(alt),
        })
    };
    let inline = model.insert_in_cell(holder, 1, drawing("In")).unwrap();
    model.set_picture_anchor(inline, owner, 1).unwrap();
    model.insert_in_cell(holder, 2, drawing("Alone")).unwrap();
    let snapshot = finish(model);
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let job = output.select(&PageSelection::default()).unwrap();
    let file = File::open(job.pdf(&mut || false).unwrap());
    assert_eq!(
        file.structure(),
        [r#"Table[TR[TD[P["A" Figure(alt=In)[] "B"] Figure(alt=Alone)[]]]]"#]
    );
    let text = job.text(&TextOptions::default(), &mut || false).unwrap();
    assert_eq!(text.bytes, b"AB\r\n");
    assert_eq!(text.report.pictures, 2);
}

#[test]
fn a_table_that_cannot_be_drawn_stops_the_output_until_it_may_be_left_out() {
    let mut model = Model::default();
    paragraph(&mut model, "Top");
    let table = model
        .insert(Object::Table(filled(1, &["Head", "One"])))
        .unwrap();
    model.adopt_cells(table).unwrap();
    let mut inner = filled(1, &["Deep"]);
    let layout = TableLayout {
        floating: Some(FloatingTable::default()),
        ..TableLayout::default()
    };
    inner.set_document_layout(layout).unwrap();
    model
        .insert_in_cell(at(table, 1, 0), 0, Object::Table(inner))
        .unwrap();
    paragraph(&mut model, "End");
    let snapshot = finish(model);
    let mut fonts = fonts();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &options()).unwrap();
    let Err(OutputError::BodyOverflow {
        first, by_source, ..
    }) = output.select(&PageSelection::default())
    else {
        panic!("printed without the table");
    };
    let expected = (table, OverflowCause::UndrawnTable);
    assert_eq!((first.object, first.cause), expected);
    assert!(!by_source);
    let allowed = PageSelection {
        allow_clipping: true,
        ..PageSelection::default()
    };
    let job = output.select(&allowed).unwrap();
    let clipped: Vec<_> = job
        .clipped()
        .map(|(page, item)| (page, item.object))
        .collect();
    assert_eq!(clipped, [(1, table)]);
    let bytes = job.pdf(&mut || false).unwrap();
    assert!(bytes.starts_with(b"%PDF"));
}
