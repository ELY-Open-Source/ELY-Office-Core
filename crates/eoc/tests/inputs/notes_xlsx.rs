use super::*;
use edit::{Axis, Resize};
use eoc::model::{
    CellAddress, CellRange, CellValue, Comment, CommentId, CommentReply, CommentTarget,
};
use eoc::table::{edit, remap, workbook};

const SHEET: &str = "xl/worksheets/sheet1.xml";
const SHEET_RELS: &str = "xl/worksheets/_rels/sheet1.xml.rels";
const BOOK_RELS: &str = "xl/_rels/workbook.xml.rels";
const CONTENT: &str = "[Content_Types].xml";
const COMMENTS: &str = "xl/comments1.xml";
const DRAWING: &str = "xl/vmlDrawing1.vml";
const LEGACY: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.comments+xml";
const VML: &str = "application/vnd.openxmlformats-officedocument.vmlDrawing";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";
const X: &str = "urn:schemas-microsoft-com:office:excel";
const V: &str = "urn:schemas-microsoft-com:vml";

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

fn assert_note(s: &Snapshot, at: CellAddress, text: &str, shown: bool) -> Result<CommentId> {
    let model = s.model();
    let id = model.cell_comment(at).unwrap();
    assert_eq!(model.comment(id)?, &sample(at, text));
    assert_eq!(model.cell_note_visible(id)?, Some(shown));
    assert_eq!(model.comment_thread(id)?, &Default::default());
    Ok(id)
}

fn reopen(bytes: &[u8], class: Conformance) -> Result<Snapshot> {
    let (book, doc) = Package::open(bytes)?;
    assert_eq!(book.input(), Input::Document(Xlsx(class)));
    Ok(doc.snapshot()?)
}

fn exists(bytes: &[u8], name: &str) -> Result<bool> {
    Ok(ZipArchive::new(Cursor::new(bytes))?.by_name(name).is_ok())
}

fn create(class: Conformance) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(Xlsx(class))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    let initial = doc.edit(blank.version(), |tx| {
        edit::set_value(tx, at(sheet, 0, 0), CellValue::Number(3.0))?;
        edit::set_value(tx, at(sheet, 1, 0), CellValue::Number(1.0))?;
        let id = tx.insert_comment(sample(at(sheet, 0, 0), ORIGINAL))?;
        tx.set_note_visible(id, true)?;
        tx.insert_comment(sample(at(sheet, 1, 0), " _x000A_ & 3\n"))?;
        Ok(())
    })?;
    assert_note(&initial, at(sheet, 0, 0), ORIGINAL, true)?;
    let undone = doc.undo(initial.version())?;
    assert_eq!(undone.model().comments().count(), 0);
    let restored = doc.redo(undone.version())?;
    session.encode(&restored, SaveTarget::NewFile)
}

#[test]
fn native_parts_anchor_sort_resize_hide_and_remove_with_history() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = create(class)?;
        let notes = part(&bytes, COMMENTS)?;
        let types = part(&bytes, CONTENT)?;
        assert!(types.contains(LEGACY));
        assert!(notes.contains("1970-01-01T00:00:01.123Z"));
        assert_eq!(notes.matches("<author ").count(), 1);
        assert_eq!(notes.matches("<comment ").count(), 2);
        assert!(!notes.contains("commentPr"));
        assert_eq!(exists(&bytes, DRAWING)?, class == Transitional);
        if class == Transitional {
            assert!(types.contains(VML));
            let drawing = part(&bytes, DRAWING)?;
            assert_eq!(drawing.matches(r#"ObjectType="Note""#).count(), 2);
            assert_eq!(drawing.matches("<x:Visible/>").count(), 1);
            assert!(drawing.contains("<x:Anchor>1, 0, 0, 0, 3, 0, 4, 0</x:Anchor>"));
            assert!(part(&bytes, SHEET)?.contains("legacyDrawing"));
        } else {
            assert!(!part(&bytes, SHEET)?.contains("legacyDrawing"));
            assert!(notes.contains(r#"en:visible="1""#));
            // Excel finds the notes by the numbers of these boxes.
            let boxes = part(&bytes, "xl/drawings/drawing1.xml")?;
            for number in ["1025", "1026"] {
                assert!(notes.contains(&format!(r#"shapeId="{number}""#)));
                assert!(boxes.contains(&format!(r#"<xdr:cNvPr id="{number}""#)));
            }
        }
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let original = doc.snapshot()?;
        let sheet = original.model().order()[0];
        let first = assert_note(&original, at(sheet, 0, 0), ORIGINAL, true)?;
        let second = assert_note(&original, at(sheet, 1, 0), " _x000A_ & 3\n", false)?;
        let sorted = doc.edit(original.version(), |tx| {
            let range = CellRange {
                table: sheet,
                first_row: 0,
                first_column: 0,
                row_count: 2,
                column_count: 1,
            };
            remap::sort_rows(
                tx,
                range,
                &[remap::SortKey {
                    column: 0,
                    descending: false,
                }],
            )
        })?;
        assert_eq!(
            assert_note(&sorted, at(sheet, 1, 0), ORIGINAL, true)?,
            first
        );
        assert_eq!(
            assert_note(&sorted, at(sheet, 0, 0), " _x000A_ & 3\n", false)?,
            second
        );
        let swapped = reopen(&session.encode(&sorted, SaveTarget::NewFile)?, class)?;
        let tab = swapped.model().order()[0];
        assert_note(&swapped, at(tab, 1, 0), ORIGINAL, true)?;
        assert_note(&swapped, at(tab, 0, 0), " _x000A_ & 3\n", false)?;
        let edited = doc.edit(sorted.version(), |tx| {
            edit::resize(tx, sheet, Axis::Rows, 1, 3, Resize::Insert)?;
            edit::resize(tx, sheet, Axis::Columns, 0, 2, Resize::Insert)?;
            edit::resize(tx, sheet, Axis::Rows, 0, 1, Resize::Delete)?;
            tx.edit_note(first, REVISED.into())?;
            tx.set_note_visible(first, false)
        })?;
        assert_eq!(edited.model().comments().count(), 1);
        assert_eq!(
            assert_note(&edited, at(sheet, 3, 2), REVISED, false)?,
            first
        );
        let data = session.encode(&edited, SaveTarget::NewFile)?;
        let saved = reopen(&data, class)?;
        let tab = saved.model().order()[0];
        assert_note(&saved, at(tab, 3, 2), REVISED, false)?;
        assert_eq!(
            workbook::table(saved.model(), tab)?.value(3, 2),
            CellValue::Number(3.0)
        );
        assert!(part(&data, COMMENTS)?.contains(r#"ref="C4""#));
        if class == Transitional {
            let vml = part(&data, DRAWING)?;
            assert!(vml.contains("<x:Anchor>3, 0, 3, 0, 5, 0, 7, 0</x:Anchor>"));
            assert!(vml.contains("<x:Row>3</x:Row><x:Column>2</x:Column>"));
            assert!(!vml.contains("<x:Visible"));
        }
        let removed = doc.edit(edited.version(), |tx| {
            tx.remove_comment(first)?;
            Ok(())
        })?;
        let clean = session.encode(&removed, SaveTarget::NewFile)?;
        assert!(!exists(&clean, COMMENTS)?);
        assert!(!exists(&clean, DRAWING)?);
        assert!(!exists(&clean, SHEET_RELS)?);
        assert!(!part(&clean, SHEET)?.contains("legacyDrawing"));
        assert!(!part(&clean, CONTENT)?.contains(LEGACY));
        assert_eq!(reopen(&clean, class)?.model().comments().count(), 0);
        let undo = doc.undo(removed.version())?;
        assert_eq!(assert_note(&undo, at(sheet, 3, 2), REVISED, false)?, first);
        assert_eq!(session.encode(&undo, SaveTarget::NewFile)?, data);
    }
    Ok(())
}

#[test]
fn copied_notes_keep_independent_parts_across_reorder_and_rename() -> Result<()> {
    for class in [Strict, Transitional] {
        let data = create(class)?;
        let mut session = Session::default();
        let file = session.open_bytes(&data)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let state = doc.edit(start.version(), |tx| {
            let copy = workbook::copy_sheet(tx, sheet, "B")?;
            workbook::move_sheet(tx, copy, 0)?;
            workbook::rename_sheet(tx, sheet, "A")?;
            let note = tx.model().cell_comment(at(copy, 0, 0)).unwrap();
            tx.edit_note(note, REVISED.into())?;
            tx.set_note_visible(note, false)
        })?;
        let bytes = session.encode(&state, SaveTarget::NewFile)?;
        assert_eq!(part(&data, COMMENTS)?, part(&bytes, COMMENTS)?);
        assert!(exists(&bytes, "xl/comments2.xml")?);
        if class == Transitional {
            assert_eq!(part(&data, DRAWING)?, part(&bytes, DRAWING)?);
            assert!(exists(&bytes, "xl/vmlDrawing2.vml")?);
        } else {
            // Excel finds the notes of each sheet by the boxes in its own drawing.
            for drawing in ["xl/drawings/drawing1.xml", "xl/drawings/drawing2.xml"] {
                assert_eq!(part(&bytes, drawing)?.matches("<mc:Choice").count(), 2);
            }
        }
        let loaded = reopen(&bytes, class)?;
        let order = loaded.model().order();
        assert_eq!(loaded.model().sheet(order[0]).unwrap().name, "B");
        assert_eq!(loaded.model().sheet(order[1]).unwrap().name, "A");
        assert_note(&loaded, at(order[0], 0, 0), REVISED, false)?;
        assert_note(&loaded, at(order[1], 0, 0), ORIGINAL, true)?;
        assert_eq!(loaded.model().comments().count(), 4);
    }
    Ok(())
}

fn namespaces(class: Conformance) -> (&'static str, &'static str) {
    match class {
        Strict => (
            "http://purl.oclc.org/ooxml/spreadsheetml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    }
}

pub(super) fn native(
    class: Conformance,
    authors: &str,
    entries: &str,
    shapes: Option<&str>,
) -> Result<Vec<u8>> {
    let (book, doc) = Package::create(Xlsx(class))?;
    let bytes = book.encode(&doc.snapshot()?)?;
    let (ns, rel) = namespaces(class);
    let comments = format!(
        r#"<comments xmlns="{ns}"><authors>{authors}</authors><commentList>{entries}</commentList></comments>"#
    );
    let mut source = part(&bytes, SHEET)?;
    let mut types = part(&bytes, CONTENT)?.replace(
        "</Types>",
        &format!(r#"<Override PartName="/{COMMENTS}" ContentType="{LEGACY}"/></Types>"#),
    );
    let mut paths = vec![("r1", "comments", "../comments1.xml")];
    if shapes.is_some() {
        paths.push(("r2", "vmlDrawing", "../vmlDrawing1.vml"));
        source = source.replace(
            "</worksheet>",
            &format!(r#"<legacyDrawing xmlns:r="{rel}" r:id="r2"/></worksheet>"#),
        );
        types = types.replace(
            "</Types>",
            &format!(r#"<Default Extension="vml" ContentType="{VML}"/></Types>"#),
        );
    }
    let rels = links(rel, &paths);
    let mut changes = vec![
        (COMMENTS, comments.as_bytes()),
        (SHEET_RELS, rels.as_bytes()),
        (SHEET, source.as_bytes()),
        (CONTENT, types.as_bytes()),
    ];
    if let Some(shapes) = shapes {
        changes.push((DRAWING, shapes.as_bytes()));
    }
    with_parts(&bytes, &changes)
}

const THREAD: &str = "xl/threadedComments/threadedComment1.xml";
const PEOPLE: &str = "xl/persons/person.xml";
const THREAD_NS: &str = "http://schemas.microsoft.com/office/spreadsheetml/2018/threadedcomments";
const THREAD_REL: &str = "http://schemas.microsoft.com/office/2017/10/relationships";
const PERSON_A: &str = "{00000000-0000-4000-8000-000000000001}";
const PERSON_B: &str = "{00000000-0000-4000-8000-000000000002}";
const ROOT: &str = "{10000000-0000-4000-8000-000000000001}";
const REPLY: &str = "{10000000-0000-4000-8000-000000000002}";
const NESTED: &str = "{10000000-0000-4000-8000-000000000003}";

pub(super) fn threaded(class: Conformance) -> Result<Vec<u8>> {
    let authors = format!("<author>tc={ROOT}</author><author>EOC</author>");
    let entries = format!(
        r#"<comment ref="A1" authorId="0" xmlns:xr="http://schemas.microsoft.com/office/spreadsheetml/2014/revision" xr:uid="{ROOT}"><text><t>EOC</t></text></comment><comment ref="A2" authorId="1"><text><t>3</t></text></comment>"#
    );
    let data = native(class, &authors, &entries, None)?;
    let types = part(&data, CONTENT)?.replace("</Types>", &format!(r#"<Override PartName="/{THREAD}" ContentType="application/vnd.ms-excel.threadedcomments+xml"/><Override PartName="/{PEOPLE}" ContentType="application/vnd.ms-excel.person+xml"/></Types>"#));
    let people = format!(
        r#"<personList xmlns="{THREAD_NS}"><person displayName="A" id="{PERSON_A}" userId="1" providerId="EOC"/><person displayName="B" id="{PERSON_B}" userId="2" providerId="EOC"/></personList>"#
    );
    let comments = format!(
        r#"<ThreadedComments xmlns="{THREAD_NS}">
        <threadedComment id="{NESTED}" parentId="{REPLY}" personId="{PERSON_A}" ref="A1"><text>2</text></threadedComment>
        <threadedComment id="{ROOT}" personId="{PERSON_A}" ref="A1" dT="1970-01-01T00:00:02.1234567Z" done="1"><text>{ORIGINAL}</text></threadedComment>
        <threadedComment id="{REPLY}" parentId="{ROOT}" personId="{PERSON_B}" ref="A1" dT="1970-01-01T02:00:03+02:00"><text>{REVISED}</text><extLst><ext xmlns="urn:test" uri="1"/></extLst></threadedComment>
    </ThreadedComments>"#
    );
    let book_rels = part(&data, BOOK_RELS)?.replace("</Relationships>", &format!(r#"<Relationship Id="p1" Type="{THREAD_REL}/person" Target="persons/person.xml"/></Relationships>"#));
    let sheet_rels = part(&data, SHEET_RELS)?.replace("</k:Relationships>", &format!(r#"<k:Relationship Id="t1" Type="{THREAD_REL}/threadedComment" Target="../threadedComments/threadedComment1.xml"/></k:Relationships>"#));
    with_parts(
        &data,
        &[
            (CONTENT, types.as_bytes()),
            (SHEET_RELS, sheet_rels.as_bytes()),
            (BOOK_RELS, book_rels.as_bytes()),
            (THREAD, comments.as_bytes()),
            (PEOPLE, people.as_bytes()),
        ],
    )
}

fn assert_thread(s: &Snapshot, anchor: CellAddress) -> Result<CommentId> {
    let m = s.model();
    let key = m.cell_comment(anchor).unwrap();
    assert_eq!(m.cell_note_visible(key)?, None);
    assert_eq!(
        m.comment(key)?,
        &Comment {
            target: CommentTarget::Cell(anchor),
            author: "A".into(),
            created_unix_ms: 2123,
            text: ORIGINAL.into(),
        }
    );
    let thread = m.comment_thread(key)?;
    assert!(thread.resolved);
    assert_eq!(
        thread.replies,
        [
            CommentReply {
                author: "B".into(),
                created_unix_ms: 3000,
                text: REVISED.into(),
                parent: None
            },
            CommentReply {
                author: "A".into(),
                created_unix_ms: 0,
                text: "2".into(),
                parent: Some(0)
            },
        ]
    );
    Ok(key)
}

#[test]
fn thread_keeps_people_reply_order_precision_and_legacy_placeholder_on_move() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = threaded(class)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        assert_eq!(start.model().comments().count(), 2);
        let key = assert_thread(&start, at(sheet, 0, 0))?;
        let ordinary = start.model().cell_comment(at(sheet, 1, 0)).unwrap();
        assert_eq!(start.model().cell_note_visible(ordinary)?, Some(false));
        for operation in 0..2 {
            let result = doc.edit(start.version(), |tx| {
                edit::set_value(tx, at(sheet, 7, 0), CellValue::Number(9.0))?;
                match operation {
                    0 => tx.edit_note(key, REVISED.into()),
                    _ => tx.set_note_visible(key, true),
                }
            });
            assert!(matches!(result, Err(ModelError::ReadOnly)));
            assert_eq!(doc.snapshot()?.version(), start.version());
        }
        let other = doc.edit(start.version(), |tx| tx.edit_note(ordinary, "4".into()))?;
        let data = session.encode(&other, SaveTarget::NewFile)?;
        for path in [THREAD, PEOPLE, BOOK_RELS] {
            assert_eq!(part(&bytes, path)?, part(&data, path)?);
        }
        let changed = doc.edit(other.version(), |tx| {
            edit::resize(tx, sheet, Axis::Rows, 0, 2, Resize::Insert)?;
            edit::resize(tx, sheet, Axis::Columns, 0, 1, Resize::Insert)?;
            workbook::rename_sheet(tx, sheet, "B")
        })?;
        assert_eq!(assert_thread(&changed, at(sheet, 2, 1))?, key);
        let out = session.encode(&changed, SaveTarget::NewFile)?;
        assert_eq!(part(&out, PEOPLE)?, part(&bytes, PEOPLE)?);
        assert_eq!(
            part(&out, THREAD)?,
            part(&bytes, THREAD)?.replace(r#"ref="A1""#, r#"ref="B3""#)
        );
        let comments = part(&out, COMMENTS)?;
        assert!(comments.contains(r#"ref="B3""#));
        assert!(comments.contains(&format!(r#"xr:uid="{ROOT}""#)));
        assert!(comments.contains("<text><t>EOC</t></text>"));
        assert!(comments.contains(r#"ref="B4""#));
        assert!(!comments.contains(ORIGINAL));
        let reopened = reopen(&out, class)?;
        let sheet = reopened.model().order()[0];
        assert_thread(&reopened, at(sheet, 2, 1))?;
        let key = reopened.model().cell_comment(at(sheet, 3, 1)).unwrap();
        assert_eq!(reopened.model().comment(key)?.text, "4");
        assert_eq!(reopened.model().comments().count(), 2);
    }
    Ok(())
}

#[test]
fn a_legacy_address_wins_over_stale_thread_refs_and_orphans_are_not_flattened() -> Result<()> {
    let bytes = threaded(Transitional)?;
    let xml = part(&bytes, COMMENTS)?.replace(r#"ref="A1""#, r#"ref="D5""#);
    let data = with_parts(&bytes, &[(COMMENTS, xml.as_bytes())])?;
    let saved = reopen(&data, Transitional)?;
    let sheet = saved.model().order()[0];
    assert_thread(&saved, at(sheet, 4, 3))?;
    assert!(saved.model().cell_comment(at(sheet, 0, 0)).is_none());
    let source = part(&bytes, THREAD)?;
    let people = part(&bytes, PEOPLE)?;
    for (path, conflicting) in [
        (
            THREAD,
            source.replace(
                &format!(r#"parentId="{ROOT}""#),
                &format!(r#"parentId="{NESTED}""#),
            ),
        ),
        (THREAD, source.replace(NESTED, REPLY)),
        (PEOPLE, people.replace(PERSON_B, PERSON_A)),
        (PEOPLE, people.replace(PERSON_B, NESTED)),
        (
            SHEET_RELS,
            part(&bytes, SHEET_RELS)?.replace("threadedComment\"", "thread\""),
        ),
    ] {
        let bad = with_parts(&bytes, &[(path, conflicting.as_bytes())])?;
        assert!(matches!(
            Package::open(&bad),
            Err(Error::InvalidPackage | Error::InvalidXml | Error::Unsupported)
        ));
    }
    Ok(())
}

#[test]
fn strict_visibility_avoids_local_prefix_conflicts_and_updates_only_the_edited_rich_run()
-> Result<()> {
    let run = r#"<r><rPr><b/></rPr><t>EOC</t></r>"#;
    let entry = format!(
        r#"<comment ref="B2" authorId="0" xmlns:en="urn:test" xmlns:mc="urn:test2" xmlns:m="{MC}" m:Ignorable="en mc" en:id="3" mc:style="2"><text>{run}<r><rPr><i/></rPr><t>{ORIGINAL}</t></r></text></comment><comment ref="C2" authorId="0"><text><t/></text></comment>"#
    );
    let bytes = native(Strict, "<author/>", &entry, None)?;
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let start = doc.snapshot()?;
    let sheet = start.model().order()[0];
    let key = start.model().cell_comment(at(sheet, 1, 1)).unwrap();
    let blank = start.model().cell_comment(at(sheet, 1, 2)).unwrap();
    assert_eq!(start.model().comment(blank)?.text, "");
    assert_eq!(start.model().comment(key)?.author, "");
    assert_eq!(start.model().comment(key)?.created_unix_ms, 0);
    assert_eq!(start.model().comment(key)?.text, format!("EOC{ORIGINAL}"));
    assert_eq!(start.model().cell_note_visible(key)?, Some(false));
    let edited = doc.edit(start.version(), |tx| {
        tx.set_note_visible(key, true)?;
        tx.edit_note(key, format!("EOC{REVISED}"))
    })?;
    let output = session.encode(&edited, SaveTarget::NewFile)?;
    let xml = part(&output, COMMENTS)?;
    assert!(xml.contains(run));
    assert!(xml.contains(&format!("<r><rPr><i/></rPr><t>{REVISED}</t></r>")));
    assert!(xml.contains(r#"m:Ignorable="en mc en1""#));
    assert!(xml.contains(r#"en:id="3" mc:style="2""#));
    assert!(!xml.contains("created="));
    let saved = reopen(&output, Strict)?;
    let id = saved
        .model()
        .cell_comment(at(saved.model().order()[0], 1, 1))
        .unwrap();
    assert_eq!(saved.model().cell_note_visible(id)?, Some(true));
    assert_eq!(saved.model().comment(id)?.text, format!("EOC{REVISED}"));
    let across = doc.edit(edited.version(), |tx| tx.edit_note(key, "1".into()))?;
    let merged = session.encode(&across, SaveTarget::NewFile)?;
    assert!(part(&merged, COMMENTS)?.contains("<text><r><rPr><b/></rPr><t>1</t></r></text>"));
    let back = doc.undo(across.version())?;
    assert_eq!(session.encode(&back, SaveTarget::NewFile)?, output);
    Ok(())
}

#[test]
fn a_shared_vml_drawing_keeps_other_controls_and_relative_anchor_offsets() -> Result<()> {
    let control = r#"<v:shape id="_x0000_s1025"><x:ClientData ObjectType="Button"><x:Row>4</x:Row><x:Column>1</x:Column></x:ClientData></v:shape>"#;
    let drawing = format!(
        r#"<xml xmlns:v="{V}" xmlns:x="{X}">{control}<v:shape id="_x0000_s1031" style="width:90pt;height:40pt;visibility:visible"><x:ClientData ObjectType="Note"><x:Anchor>5, 8, 2, 3, 9, 17, 3, 5</x:Anchor><x:Row>2</x:Row><x:Column>4</x:Column></x:ClientData></v:shape></xml>"#
    );
    let entry =
        format!(r#"<comment ref="E3" authorId="0"><text><t>{ORIGINAL}</t></text></comment>"#);
    let bytes = native(Transitional, "<author>EOC</author>", &entry, Some(&drawing))?;
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let start = doc.snapshot()?;
    let sheet = start.model().order()[0];
    let key = start.model().cell_comment(at(sheet, 2, 4)).unwrap();
    assert_eq!(start.model().cell_note_visible(key)?, Some(true));
    let shifted = doc.edit(start.version(), |tx| {
        edit::resize(tx, sheet, Axis::Columns, 3, 1, Resize::Delete)?;
        edit::resize(tx, sheet, Axis::Rows, 0, 2, Resize::Insert)?;
        tx.set_note_visible(key, false)?;
        tx.insert_comment(sample(at(sheet, 0, 0), REVISED))?;
        Ok(())
    })?;
    let out = session.encode(&shifted, SaveTarget::NewFile)?;
    let xml = part(&out, DRAWING)?;
    assert_eq!(xml.matches(control).count(), 1);
    assert_eq!(xml.matches(r#"id="_x0000_s1025""#).count(), 1);
    assert!(xml.contains("<x:Anchor>4, 8, 4, 3, 8, 17, 5, 5</x:Anchor>"));
    assert!(xml.contains("width:90pt;height:40pt;visibility:hidden"));
    let saved = reopen(&out, Transitional)?;
    let anchor = at(saved.model().order()[0], 4, 3);
    let note = saved.model().cell_comment(anchor).unwrap();
    assert_eq!(saved.model().cell_note_visible(note)?, Some(false));
    let restored = doc.undo(shifted.version())?;
    let removed = doc.edit(restored.version(), |tx| {
        tx.remove_comment(key)?;
        Ok(())
    })?;
    let clean = session.encode(&removed, SaveTarget::NewFile)?;
    assert!(part(&clean, DRAWING)?.contains(control));
    assert!(!part(&clean, DRAWING)?.contains(r#"ObjectType="Note""#));
    assert!(part(&clean, SHEET)?.contains("legacyDrawing"));
    assert!(!exists(&clean, COMMENTS)?);
    assert_eq!(reopen(&clean, Transitional)?.model().comments().count(), 0);
    Ok(())
}

#[test]
fn value_transfer_to_a_new_sheet_carries_only_the_moved_note_and_undo_restores_it() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = create(class)?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let source = CellRange {
            table: sheet,
            first_row: 0,
            first_column: 0,
            row_count: 1,
            column_count: 1,
        };
        let moved = doc.edit(start.version(), |tx| {
            let other = workbook::add_sheet(tx, "A")?;
            remap::move_range(tx, source, at(other, 7, 3))
        })?;
        let out = session.encode(&moved, SaveTarget::NewFile)?;
        let state = reopen(&out, class)?;
        let tabs = state.model().order();
        assert_eq!(state.model().comments().count(), 2);
        assert!(state.model().cell_comment(at(tabs[0], 0, 0)).is_none());
        assert_note(&state, at(tabs[0], 1, 0), " _x000A_ & 3\n", false)?;
        assert_note(&state, at(tabs[1], 7, 3), ORIGINAL, true)?;
        assert_eq!(
            workbook::table(state.model(), tabs[1])?.value(7, 3),
            CellValue::Number(3.0)
        );
        let undo = doc.undo(moved.version())?;
        assert_eq!(undo.model().order(), &[sheet]);
        assert_note(&undo, at(sheet, 0, 0), ORIGINAL, true)?;
    }
    Ok(())
}

/// Excel finds the notes of a strict workbook by the numbers of these boxes.
#[test]
fn a_note_that_moves_to_another_strict_sheet_leaves_its_old_box_and_gets_one_there() -> Result<()> {
    let bytes = create(Strict)?;
    let mut session = Session::default();
    let file = session.open_bytes(&bytes)?;
    let doc = session.document(file)?;
    let start = doc.snapshot()?;
    let source = CellRange {
        table: start.model().order()[0],
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 1,
    };
    let moved = doc.edit(start.version(), |tx| {
        let other = workbook::add_sheet(tx, "A")?;
        remap::move_range(tx, source, at(other, 7, 3))
    })?;
    let out = session.encode(&moved, SaveTarget::NewFile)?;
    for number in [1, 2] {
        let notes = part(&out, &format!("xl/comments{number}.xml"))?;
        let boxes = part(&out, &format!("xl/drawings/drawing{number}.xml"))?;
        assert_eq!(notes.matches("<comment ").count(), 1, "{notes}");
        assert_eq!(boxes.matches("<xdr:cNvPr ").count(), 1, "{boxes}");
        let (_, rest) = notes.split_once(r#"shapeId=""#).unwrap();
        let (shape, _) = rest.split_once('"').unwrap();
        assert!(
            boxes.contains(&format!(r#"<xdr:cNvPr id="{shape}""#)),
            "{boxes}"
        );
    }
    Ok(())
}

#[test]
fn another_owner_blocks_shared_part_mutation_without_blocking_ordinary_edits() -> Result<()> {
    let original = create(Transitional)?;
    for path in [COMMENTS, DRAWING] {
        let links = part(&original, BOOK_RELS)?.replace(
            "</Relationships>",
            &format!(r#"<Relationship Id="r3" Type="urn:test" Target="/{path}"/></Relationships>"#),
        );
        let bytes = with_parts(&original, &[(BOOK_RELS, links.as_bytes())])?;
        let mut session = Session::default();
        let file = session.open_bytes(&bytes)?;
        let doc = session.document(file)?;
        let state = doc.snapshot()?;
        let sheet = state.model().order()[0];
        let id = assert_note(&state, at(sheet, 0, 0), ORIGINAL, true)?;
        let edited = doc.edit(state.version(), |tx| {
            edit::set_value(tx, at(sheet, 5, 7), CellValue::Number(7.0))
        })?;
        let unchanged = session.encode(&edited, SaveTarget::NewFile)?;
        assert_eq!(part(&unchanged, path)?, part(&bytes, path)?);
        assert_eq!(part(&unchanged, BOOK_RELS)?, links);
        let removed = doc.edit(edited.version(), |tx| {
            tx.remove_comment(id)?;
            Ok(())
        })?;
        assert!(matches!(
            session.encode(&removed, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        ));
        let back = doc.undo(removed.version())?;
        assert_eq!(session.encode(&back, SaveTarget::NewFile)?, unchanged);
    }
    Ok(())
}
