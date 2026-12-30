use super::*;
use edit::{Axis, Resize};
use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Comment, CommentId, CommentTarget,
    WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc::table::{edit, remap, workbook};

const FILE: &str = "content.xml";
const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const DC: &str = "http://purl.org/dc/elements/1.1/";
const LOEXT: &str = "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0";
const TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";

fn ods() -> impl Iterator<Item = FileFormat> {
    formats().filter(|format| matches!(format, Ods(_)))
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn sample(address: CellAddress, text: &str) -> Comment {
    Comment {
        target: CommentTarget::Cell(address),
        author: "EOC".into(),
        created_unix_ms: 1123,
        text: text.into(),
    }
}

pub(super) fn fixture(format: FileFormat, rows: &str) -> Result<Vec<u8>> {
    let (package, doc) = Package::create(format)?;
    let blank = package.encode(&doc.snapshot()?)?;
    let original = part(&blank, FILE)?;
    let xml = original.replace(
        "<table:table-row><table:table-cell/></table:table-row>",
        rows,
    );
    assert_ne!(xml, original);
    with_parts(&blank, &[(FILE, xml.as_bytes())])
}

fn note(
    snapshot: &Snapshot,
    address: CellAddress,
    expected: &str,
    visible: bool,
) -> Result<CommentId> {
    let model = snapshot.model();
    let key = model.cell_comment(address).unwrap();
    assert_eq!(model.comment(key)?, &sample(address, expected));
    assert_eq!(model.cell_note_visible(key)?, Some(visible));
    assert_eq!(model.comment_thread(key)?, &Default::default());
    Ok(key)
}

fn reopened(bytes: &[u8], format: FileFormat) -> Result<Snapshot> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    assert_eq!(session.input(id)?, Input::Document(format));
    Ok(session.document(id)?.snapshot()?)
}

#[test]
fn empty_and_distant_cells_keep_values_separate_from_note_history() -> Result<()> {
    for format in ods() {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let first = at(sheet, 0, 0);
        let last = at(sheet, WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1);
        let inserted = doc.edit(start.version(), |tx| {
            edit::set_value(tx, first, CellValue::Number(17.0))?;
            tx.insert_comment(sample(first, "形式"))?;
            let id = tx.insert_comment(sample(last, "  形势\t1\n2 & 3"))?;
            tx.set_note_visible(id, true)
        })?;
        let key = note(&inserted, first, "形式", false)?;
        note(&inserted, last, "  形势\t1\n2 & 3", true)?;
        let rolled = doc.undo(inserted.version())?;
        assert_eq!(rolled.model().comments().count(), 0);
        let restored = doc.redo(rolled.version())?;
        assert_eq!(note(&restored, first, "形式", false)?, key);
        let bytes = session.encode(&restored, SaveTarget::NewFile)?;
        let xml = part(&bytes, FILE)?;
        assert_eq!(xml.matches("<office:annotation ").count(), 2);
        assert!(xml.matches("<table:table-row").count() < 6);
        assert!(xml.matches("<table:table-cell").count() < 9);
        let copy = session.open_bytes(&bytes)?;
        let doc = session.document(copy)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let first = at(sheet, 0, 0);
        let last = at(sheet, WORKSHEET_ROWS - 1, WORKSHEET_COLUMNS - 1);
        let a = note(&before, first, "形式", false)?;
        let b = note(&before, last, "  形势\t1\n2 & 3", true)?;
        let table = workbook::table(before.model(), sheet)?;
        assert_eq!(table.value(0, 0), CellValue::Number(17.0));
        assert_eq!(table.value(last.row, last.column), CellValue::Blank);
        let edited = doc.edit(before.version(), |tx| {
            tx.edit_note(a, "形势".into())?;
            tx.set_note_visible(a, true)?;
            tx.remove_comment(b)?;
            edit::set_value(tx, first, CellValue::Blank)
        })?;
        let undo = doc.undo(edited.version())?;
        note(&undo, last, "  形势\t1\n2 & 3", true)?;
        let redo = doc.redo(undo.version())?;
        let out = session.encode(&redo, SaveTarget::NewFile)?;
        let saved = reopened(&out, format)?;
        let sheet = saved.model().order()[0];
        assert_eq!(saved.model().comments().count(), 1);
        note(&saved, at(sheet, 0, 0), "形势", true)?;
        assert_eq!(
            workbook::table(saved.model(), sheet)?.value(0, 0),
            CellValue::Blank
        );
        assert_eq!(part(&out, FILE)?.matches("<office:annotation ").count(), 1);
    }
    Ok(())
}

const NOTE: &str = r#"<a:annotation a:name="A" xml:id="ec1"><d:creator>EOC</d:creator><d:date>1970-01-01T02:00:01.123+02:00</d:date><t:p><t:span t:style-name="A1">形式</t:span></t:p><t:p>1</t:p></a:annotation>"#;

fn ordered(format: FileFormat) -> Result<Vec<u8>> {
    fixture(
        format,
        &format!(
            r#"<table:table-row><table:table-cell xmlns:a="{OFFICE}" xmlns:d="{DC}" xmlns:t="{TEXT}" office:value-type="float" office:value="2">{NOTE}<text:p>2</text:p></table:table-cell></table:table-row><table:table-row><table:table-cell office:value-type="float" office:value="1"><text:p>1</text:p></table:table-cell></table:table-row>"#
        ),
    )
}

#[test]
fn annotation_moves_with_sorted_values_resize_and_local_namespace_bindings() -> Result<()> {
    for format in ods() {
        let input = ordered(format)?;
        let mut session = Session::default();
        let file = session.open_bytes(&input)?;
        let doc = session.document(file)?;
        let initial = doc.snapshot()?;
        let sheet = initial.model().order()[0];
        let key = note(&initial, at(sheet, 0, 0), "形式\n1", false)?;
        let range = CellRange {
            table: sheet,
            first_row: 0,
            first_column: 0,
            row_count: 2,
            column_count: 1,
        };
        let sorted = doc.edit(initial.version(), |tx| {
            remap::sort_rows(
                tx,
                range,
                &[remap::SortKey {
                    column: 0,
                    descending: false,
                }],
            )
        })?;
        assert_eq!(note(&sorted, at(sheet, 1, 0), "形式\n1", false)?, key);
        let bytes = session.encode(&sorted, SaveTarget::NewFile)?;
        let xml = part(&bytes, FILE)?;
        assert!(xml.contains(r#"<t:span t:style-name="A1">形式</t:span>"#));
        assert_eq!(xml.matches(r#"xml:id="ec1""#).count(), 1);
        let loaded = reopened(&bytes, format)?;
        let tab = loaded.model().order()[0];
        note(&loaded, at(tab, 1, 0), "形式\n1", false)?;
        assert_eq!(
            workbook::table(loaded.model(), tab)?.value(1, 0),
            CellValue::Number(2.0)
        );
        let shifted = doc.edit(sorted.version(), |tx| {
            edit::resize(tx, sheet, Axis::Rows, 1, 2, Resize::Insert)?;
            edit::resize(tx, sheet, Axis::Columns, 0, 3, Resize::Insert)?;
            edit::resize(tx, sheet, Axis::Rows, 0, 1, Resize::Delete)?;
            edit::resize(tx, sheet, Axis::Columns, 1, 1, Resize::Delete)?;
            tx.edit_note(key, "形势\n1".into())?;
            tx.set_note_visible(key, true)
        })?;
        assert_eq!(note(&shifted, at(sheet, 2, 2), "形势\n1", true)?, key);
        let saved = session.encode(&shifted, SaveTarget::NewFile)?;
        let xml = part(&saved, FILE)?;
        assert!(xml.contains(r#"<t:span t:style-name="A1">形势</t:span>"#));
        assert!(xml.contains(r#"<d:date>1970-01-01T02:00:01.123+02:00</d:date>"#));
        let loaded = reopened(&saved, format)?;
        let tab = loaded.model().order()[0];
        note(&loaded, at(tab, 2, 2), "形势\n1", true)?;
        assert_eq!(
            workbook::table(loaded.model(), tab)?.value(2, 2),
            CellValue::Number(2.0)
        );
    }
    Ok(())
}

#[test]
fn cached_formula_does_not_read_or_replace_the_note_paragraph() -> Result<()> {
    use eoc::table::{
        calculation::{Calculator, Command},
        eval::Context,
    };

    let annotation =
        r#"<office:annotation office:display="1"><text:p>形势</text:p></office:annotation>"#;
    for format in ods() {
        let data = fixture(
            format,
            &format!(
                r#"<table:table-row><table:table-cell xmlns:of="urn:oasis:names:tc:opendocument:xmlns:of:1.2" table:formula="of:=&quot;EOC&quot;" office:value-type="string">{annotation}<text:p>1</text:p></table:table-cell></table:table-row>"#
            ),
        )?;
        let mut session = Session::default();
        let file = session.open_bytes(&data)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let addr = at(before.model().order()[0], 0, 0);
        let id = before.model().cell_comment(addr).unwrap();
        let original = before.model().comment(id)?;
        assert!(original.author.is_empty());
        assert_eq!(original.created_unix_ms, 0);
        assert_eq!(original.text, "形势");
        assert_eq!(before.model().cell_note_visible(id)?, Some(true));
        assert_eq!(
            before.model().formula_cache(addr),
            Some(&CalculatedValue::Text("1".into()))
        );
        let state = Calculator::default()
            .calculate(
                doc,
                before.version(),
                Command::Full,
                Context {
                    now: 45_000.0,
                    seed: 0,
                    cell_limit: 8,
                },
            )
            .unwrap()
            .snapshot;
        let bytes = session.encode(&state, SaveTarget::NewFile)?;
        assert!(part(&bytes, FILE)?.contains(annotation));
        let after = reopened(&bytes, format)?;
        let addr = at(after.model().order()[0], 0, 0);
        assert_eq!(
            after.model().formula_cache(addr),
            Some(&CalculatedValue::Text("EOC".into()))
        );
        let saved = after
            .model()
            .comment(after.model().cell_comment(addr).unwrap())?;
        assert_eq!(saved.text, "形势");
        assert!(saved.author.is_empty());
        assert_eq!(saved.created_unix_ms, 0);
    }
    Ok(())
}

#[test]
fn source_notes_preserve_raw_markup_and_cannot_lose_other_targets() -> Result<()> {
    for format in ods() {
        let original = ordered(format)?;
        let rdf = r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="./content.xml#ec1"/></rdf:RDF>"#;
        let data = with_parts(&original, &[("meta.rdf", rdf.as_bytes())])?;
        let mut session = Session::default();
        let file = session.open_bytes(&data)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let addr = at(before.model().order()[0], 0, 0);
        let id = note(&before, addr, "形式\n1", false)?;
        let updated = doc.edit(before.version(), |tx| {
            edit::set_value(tx, addr, CellValue::Number(19.0))
        })?;
        let saved = session.encode(&updated, SaveTarget::NewFile)?;
        assert!(part(&saved, FILE)?.contains(NOTE));
        assert_eq!(part(&saved, "meta.rdf")?, rdf);
        let deleted = doc.edit(updated.version(), |tx| {
            tx.remove_comment(id)?;
            Ok(())
        })?;
        assert!(matches!(
            session.encode(&deleted, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        ));
        let undo = doc.undo(deleted.version())?;
        assert_eq!(note(&undo, addr, "形式\n1", false)?, id);
        assert_eq!(
            part(&session.encode(&undo, SaveTarget::NewFile)?, FILE)?,
            part(&saved, FILE)?
        );
    }
    Ok(())
}

#[test]
fn extended_replies_and_unknown_annotations_remain_read_only_and_intact() -> Result<()> {
    let format = Ods(OdfVersion::V1_4Extended);
    let root = format!(
        r#"<office:annotation xmlns:l="{LOEXT}" office:name="N" l:resolved="true"><text:p>1</text:p></office:annotation><office:annotation xmlns:l="{LOEXT}" l:parent-name="N" office:name="R"><text:p>2</text:p></office:annotation><office:annotation xmlns:l="{LOEXT}" l:parent-name="R"><text:p>3</text:p></office:annotation>"#
    );
    let opaque = r#"<office:annotation xmlns:x="urn:test:notes" x:thread="1"><text:p>4</text:p><x:reply>5</x:reply></office:annotation>"#;
    let data = fixture(
        format,
        &format!(
            r#"<table:table-row><table:table-cell>{root}</table:table-cell><table:table-cell>{opaque}</table:table-cell><table:table-cell/></table:table-row>"#
        ),
    )?;
    let mut session = Session::default();
    let file = session.open_bytes(&data)?;
    let doc = session.document(file)?;
    let before = doc.snapshot()?;
    let model = before.model();
    let sheet = model.order()[0];
    assert_eq!(model.comments().count(), 1);
    let id = model.cell_comment(at(sheet, 0, 0)).unwrap();
    assert_eq!(model.cell_note_visible(id)?, None);
    assert_eq!(model.comment(id)?.text, "1");
    let thread = model.comment_thread(id)?;
    assert!(thread.resolved);
    assert_eq!(thread.replies.len(), 2);
    assert_eq!(thread.replies[0].parent, None);
    assert_eq!(thread.replies[1].parent, Some(0));
    assert_eq!(thread.replies[1].text, "3");
    assert!(
        doc.edit(before.version(), |tx| tx.edit_note(id, "4".into()))
            .is_err()
    );
    assert!(
        doc.edit(before.version(), |tx| tx.set_note_visible(id, true))
            .is_err()
    );
    assert!(
        doc.edit(before.version(), |tx| {
            tx.remove_comment(id)?;
            Ok(())
        })
        .is_err()
    );
    assert!(
        doc.edit(before.version(), |tx| {
            edit::set_value(tx, at(sheet, 0, 1), CellValue::Number(5.0))
        })
        .is_err()
    );
    assert_eq!(doc.snapshot()?.version(), before.version());
    let other = doc.edit(before.version(), |tx| {
        edit::set_value(tx, at(sheet, 0, 2), CellValue::Number(6.0))
    })?;
    let bytes = session.encode(&other, SaveTarget::NewFile)?;
    let xml = part(&bytes, FILE)?;
    assert!(xml.contains(&root));
    assert!(xml.contains(opaque));
    let after = reopened(&bytes, format)?;
    let addr = at(after.model().order()[0], 0, 0);
    assert_eq!(
        after
            .model()
            .comment_thread(after.model().cell_comment(addr).unwrap())?,
        thread
    );
    Ok(())
}

#[test]
fn repeated_blank_tracks_split_only_at_note_positions_and_copies_are_independent() -> Result<()> {
    for format in ods() {
        let data = fixture(
            format,
            r#"<table:table-row table:number-rows-repeated="1048576"><table:table-cell table:number-columns-repeated="16384"/></table:table-row>"#,
        )?;
        let mut session = Session::default();
        let file = session.open_bytes(&data)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let changed = doc.edit(before.version(), |tx| {
            tx.insert_comment(sample(at(sheet, 333_333, 8192), "形式"))?;
            Ok(())
        })?;
        let bytes = session.encode(&changed, SaveTarget::NewFile)?;
        let xml = part(&bytes, FILE)?;
        assert_eq!(xml.matches("<table:table-row ").count(), 3);
        assert_eq!(xml.matches("<table:table-cell ").count(), 5);
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let sheet = before.model().order()[0];
        let initial = note(&before, at(sheet, 333_333, 8192), "形式", false)?;
        let copied = doc.edit(before.version(), |tx| {
            let copy = workbook::copy_sheet(tx, sheet, "EOC")?;
            let id = tx.model().cell_comment(at(copy, 333_333, 8192)).unwrap();
            assert_ne!(id, initial);
            tx.edit_note(id, "形势".into())?;
            tx.set_note_visible(id, true)?;
            workbook::move_sheet(tx, copy, 0)
        })?;
        let output = session.encode(&copied, SaveTarget::NewFile)?;
        let after = reopened(&output, format)?;
        assert_eq!(after.model().comments().count(), 2);
        let order = after.model().order();
        note(&after, at(order[0], 333_333, 8192), "形势", true)?;
        note(&after, at(order[1], 333_333, 8192), "形式", false)?;
    }
    Ok(())
}

#[test]
fn empty_paragraphs_and_whitespace_creators_are_distinct_from_opaque_annotations() -> Result<()> {
    let empty = format!(
        r#"<office:annotation><d:creator xmlns:d="{DC}">  </d:creator><text:p/></office:annotation>"#
    );
    let spaced = r#"<office:annotation><text:p><text:s text:c="2"/></text:p></office:annotation>"#;
    let opaque = "<office:annotation/>";
    for format in ods() {
        let data = fixture(
            format,
            &format!(
                "<table:table-row><table:table-cell>{empty}</table:table-cell><table:table-cell>{spaced}</table:table-cell><table:table-cell>{opaque}</table:table-cell></table:table-row>"
            ),
        )?;
        let mut session = Session::default();
        let file = session.open_bytes(&data)?;
        let doc = session.document(file)?;
        let before = doc.snapshot()?;
        let table = before.model().order()[0];
        assert_eq!(before.model().comments().count(), 2);
        let key = before.model().cell_comment(at(table, 0, 0)).unwrap();
        let original = before.model().comment(key)?;
        assert_eq!(original.author, "  ");
        assert_eq!(original.text, "");
        assert_eq!(original.created_unix_ms, 0);
        assert!(before.model().cell_comment(at(table, 0, 2)).is_none());
        assert!(
            doc.edit(before.version(), |tx| {
                tx.insert_comment(sample(at(table, 0, 2), "EOC"))?;
                Ok(())
            })
            .is_err()
        );
        let changed = doc.edit(before.version(), |tx| tx.set_note_visible(key, true))?;
        let bytes = session.encode(&changed, SaveTarget::NewFile)?;
        let xml = part(&bytes, FILE)?;
        assert!(xml.contains(spaced));
        assert!(xml.contains(opaque));
        assert!(xml.contains(r#">  </d:creator><text:p/>"#));
        let saved = reopened(&bytes, format)?;
        let model = saved.model();
        let table = model.order()[0];
        let key = model.cell_comment(at(table, 0, 0)).unwrap();
        assert_eq!(model.cell_note_visible(key)?, Some(true));
        assert_eq!(model.comment(key)?.author, "  ");
        assert_eq!(model.comment(key)?.text, "");
        let key = model.cell_comment(at(table, 0, 1)).unwrap();
        assert_eq!(model.comment(key)?.text, "  ");
    }
    Ok(())
}
