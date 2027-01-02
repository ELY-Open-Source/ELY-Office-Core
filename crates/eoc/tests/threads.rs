//! Threaded comments on cells: new ones, answers to those of Excel, and the notes that stand for them.
#[path = "support/workbook.rs"]
mod support;

use eoc::model::{
    CellAddress, CellRange, CellValue, Comment, CommentId, CommentReply, CommentTarget, Model,
    ModelError, ObjectId, Transaction,
};
use eoc::table::{
    edit::{Axis, Resize, resize, set_value},
    remap, workbook,
};
use eoc::{
    Conformance::{self, Strict, Transitional},
    FileFormat, OdfVersion, SaveTarget, Session,
};
use support::{Files, open, parts, save, sheet, text};

const THREADS: &[u8] = include_bytes!("../../../tests/fixtures/threads/threads.xlsx");
const STRICT: &[u8] = include_bytes!("../../../tests/fixtures/threads/strict_threads.xlsx");
const STRICT_NOTES: &[u8] = include_bytes!("../../../tests/fixtures/threads/strict_notes.xlsx");
const MESSAGES: &str = "xl/threadedComments/threadedComment1.xml";
const PEOPLE: &str = "xl/persons/person.xml";

type Thread = (String, String, bool, Vec<(String, String)>);

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn message(cell: CellAddress, text: &str) -> Comment {
    Comment {
        target: CommentTarget::Cell(cell),
        author: "Ada <ada@example.com>".into(),
        created_unix_ms: 1_714_000_000_123,
        text: text.into(),
    }
}

fn answer(text: &str) -> CommentReply {
    CommentReply {
        author: "Ben".into(),
        created_unix_ms: 1_714_000_060_500,
        text: text.into(),
        parent: None,
    }
}

fn key(model: &Model, cell: CellAddress) -> CommentId {
    model.cell_comment(cell).unwrap()
}

fn thread(model: &Model, cell: CellAddress) -> Thread {
    let id = key(model, cell);
    assert_eq!(model.cell_note_visible(id).unwrap(), None);
    let root = model.comment(id).unwrap();
    let thread = model.comment_thread(id).unwrap();
    let replies = thread.replies.iter();
    (
        root.author.clone(),
        root.text.clone(),
        thread.resolved,
        replies
            .map(|r| (r.author.clone(), r.text.clone()))
            .collect(),
    )
}

fn expected(author: &str, text: &str, resolved: bool, replies: &[(&str, &str)]) -> Thread {
    let replies = replies.iter().map(|(a, t)| ((*a).into(), (*t).into()));
    (author.into(), text.into(), resolved, replies.collect())
}

fn blank(class: Conformance) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(FileFormat::Xlsx(class)).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    session.encode(&snapshot, SaveTarget::NewFile).unwrap()
}

fn same(before: &Files, after: &Files, names: &[&str]) {
    for name in names {
        assert_eq!(before[*name], after[*name], "{name}");
    }
}

#[test]
fn threads_and_notes_of_excel_open_with_their_replies_and_state() {
    let doc = open(THREADS);
    let model = doc.model();
    let data = sheet(model, "Data");
    let replies = [
        ("EOC", "First answer"),
        ("EOC", "Second answer\nwith two lines"),
    ];
    assert_eq!(
        thread(model, at(data, 0, 0)),
        expected("EOC", "First question", false, &replies)
    );
    assert_eq!(
        thread(model, at(data, 2, 1)),
        expected("EOC", "  Spaces & <signs> ", false, &[])
    );
    assert_eq!(
        thread(model, at(data, 3, 3)),
        expected("EOC", "Settled", true, &[])
    );
    let note = key(model, at(data, 1, 2));
    assert_eq!(model.cell_note_visible(note).unwrap(), Some(true));
    assert_eq!(model.comments().count(), 5);

    let doc = open(STRICT);
    let model = doc.model();
    assert_eq!(
        thread(model, at(model.order()[0], 0, 0)),
        expected("EOC", "Strict question", false, &[("EOC", "Strict answer")])
    );
    let doc = open(STRICT_NOTES);
    let model = doc.model();
    for (cell, text, shown) in [((0, 0), "Hidden note", false), ((4, 2), "Shown note", true)] {
        let note = key(model, at(model.order()[0], cell.0, cell.1));
        assert_eq!(model.comment(note).unwrap().text, text);
        assert_eq!(model.cell_note_visible(note).unwrap(), Some(shown));
    }
}

#[test]
fn a_new_thread_is_saved_with_its_people_and_the_note_for_older_versions() {
    for class in [Transitional, Strict] {
        let (_, saved) = save(&blank(class), |tx| {
            let id = tx.model().order()[0];
            let first = tx.insert_cell_thread(message(at(id, 0, 0), "Is this <right> & done?"))?;
            tx.reply_to_comment(first, answer("Yes"))?;
            tx.reply_to_comment(first, answer(" It is\n"))?;
            let second = tx.insert_cell_thread(message(at(id, 4, 2), "Closed"))?;
            tx.set_comment_resolved(second, true)?;
            tx.insert_comment(message(at(id, 1, 1), "An ordinary note"))
                .map(drop)
        });
        let doc = open(&saved);
        let model = doc.model();
        let id = model.order()[0];
        let ada = "Ada <ada@example.com>";
        let replies = [("Ben", "Yes"), ("Ben", " It is\n")];
        assert_eq!(
            thread(model, at(id, 0, 0)),
            expected(ada, "Is this <right> & done?", false, &replies)
        );
        assert_eq!(
            thread(model, at(id, 4, 2)),
            expected(ada, "Closed", true, &[])
        );
        let root = model.comment(key(model, at(id, 0, 0))).unwrap();
        assert_eq!(root.created_unix_ms, 1_714_000_000_120);
        assert_eq!(model.comments().count(), 3);

        let files = parts(&saved);
        let messages = text(&files, MESSAGES);
        assert_eq!(messages.matches("<threadedComment ").count(), 4);
        assert_eq!(messages.matches(r#" done="1""#).count(), 1);
        assert!(messages.contains(r#"dT="2024-04-24T23:06:40.12""#));
        let root = messages.split(r#" id=""#).nth(1).unwrap()[..38].to_owned();
        assert_eq!(
            messages.matches(&format!(r#"parentId="{root}""#)).count(),
            2
        );
        let people = text(&files, "xl/persons/person1.xml");
        assert_eq!(people.matches("<person ").count(), 2);
        assert_eq!(people.matches(r#"providerId="None""#).count(), 2);
        let notes = text(&files, "xl/comments1.xml");
        assert!(
            notes.contains(&format!("<author>tc={root}</author>"))
                || notes.contains(&format!(">tc={root}</author>"))
        );
        assert!(notes.contains(&format!(r#"xr:uid="{root}""#)));
        assert!(notes.contains(
            "Comment:\n    Is this &lt;right&gt; &amp; done?\nReply:\n    Yes\nReply:\n     It is\n"
        ));
        let (name, mark) = match class {
            Transitional => ("xl/vmlDrawing1.vml", r#"ObjectType="Note""#),
            Strict => ("xl/drawings/drawing1.xml", "<xdr:cNvPr "),
        };
        assert_eq!(text(&files, name).matches(mark).count(), 3);
        assert!(workbook::table(model, id).unwrap().drawings().is_empty());
    }
}

#[test]
fn saving_twice_gives_the_same_ids() {
    let source = blank(Transitional);
    let mut session = Session::default();
    let id = session.open_bytes(&source).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let after = doc
        .edit(base.version(), |tx| {
            let id = tx.model().order()[0];
            for row in 0..3 {
                tx.insert_cell_thread(message(at(id, row, 0), "Same"))?;
            }
            Ok(())
        })
        .unwrap();
    let first = session.encode(&after, SaveTarget::NewFile).unwrap();
    assert_eq!(first, session.encode(&after, SaveTarget::NewFile).unwrap());
    let files = parts(&first);
    let ids: std::collections::BTreeSet<_> = text(&files, MESSAGES)
        .split(r#" id=""#)
        .skip(1)
        .map(|rest| rest[..38].to_owned())
        .collect();
    assert_eq!(ids.len(), 3);
}

#[test]
fn threads_of_excel_are_answered_settled_changed_and_removed() {
    for source in [THREADS, STRICT] {
        let (_, saved) = save(source, |tx| {
            let id = sheet(tx.model(), "Data");
            let first = key(tx.model(), at(id, 0, 0));
            tx.reply_to_comment(first, answer("A new answer"))?;
            tx.set_comment_resolved(first, true)?;
            tx.edit_comment(first, "A better question".into())
        });
        let doc = open(&saved);
        let model = doc.model();
        let original = open(source);
        let original = original.model();
        let mut wanted = thread(original, at(sheet(original, "Data"), 0, 0));
        wanted.1 = "A better question".into();
        wanted.2 = true;
        wanted.3.push(("Ben".into(), "A new answer".into()));
        assert_eq!(thread(model, at(sheet(model, "Data"), 0, 0)), wanted);
        let (before, after) = (parts(source), parts(&saved));
        let people = text(&after, PEOPLE);
        assert!(people.contains(r#"providerId="Windows Live""#));
        assert_eq!(people.matches("<person ").count(), 2);
        let notes = text(&after, "xl/comments1.xml");
        assert!(notes.contains("A better question"));
        assert!(notes.contains("Reply:\n    A new answer</t>"));
        assert!(before.keys().eq(after.keys()));
    }

    let (_, saved) = save(THREADS, |tx| {
        let id = sheet(tx.model(), "Data");
        for cell in [(0, 0), (2, 1), (3, 3)] {
            let thread = key(tx.model(), at(id, cell.0, cell.1));
            tx.remove_comment(thread)?;
        }
        Ok(())
    });
    let (before, after) = (parts(THREADS), parts(&saved));
    assert!(!after.contains_key(MESSAGES));
    assert!(!text(&after, "xl/comments1.xml").contains("Settled"));
    assert!(text(&after, "xl/comments1.xml").contains("A note"));
    same(
        &before,
        &after,
        &[
            PEOPLE,
            "xl/comments2.xml",
            "xl/threadedComments/threadedComment2.xml",
            "xl/drawings/vmlDrawing2.vml",
            "xl/worksheets/sheet2.xml",
        ],
    );
    assert_eq!(open(&saved).model().comments().count(), 2);
}

#[test]
fn threads_follow_their_cells_and_go_with_them() {
    let (_, saved) = save(THREADS, |tx| {
        let id = sheet(tx.model(), "Data");
        resize(tx, id, Axis::Rows, 2, 1, Resize::Delete)?;
        resize(tx, id, Axis::Rows, 0, 2, Resize::Insert)
    });
    let doc = open(&saved);
    let model = doc.model();
    let id = sheet(model, "Data");
    assert_eq!(thread(model, at(id, 2, 0)).1, "First question");
    assert_eq!(thread(model, at(id, 4, 3)).1, "Settled");
    assert_eq!(model.cell_comments(id).count(), 3);
    let files = parts(&saved);
    assert_eq!(text(&files, MESSAGES).matches(r#"ref="A3""#).count(), 3);
    assert!(!text(&files, MESSAGES).contains("signs"));
}

#[test]
fn a_copied_sheet_and_copied_cells_get_threads_of_their_own() {
    let (_, saved) = save(THREADS, |tx| {
        let id = sheet(tx.model(), "Data");
        let copy = workbook::copy_sheet(tx, id, "Copy")?;
        let first = key(tx.model(), at(copy, 0, 0));
        tx.reply_to_comment(first, answer("Only on the copy"))?;
        let range = CellRange {
            table: id,
            first_row: 0,
            first_column: 0,
            row_count: 1,
            column_count: 1,
        };
        remap::copy_range(tx, range, at(id, 9, 0)).map(drop)
    });
    let doc = open(&saved);
    let model = doc.model();
    let (data, copy) = (sheet(model, "Data"), sheet(model, "Copy"));
    assert_eq!(thread(model, at(data, 0, 0)).3.len(), 2);
    assert_eq!(thread(model, at(copy, 0, 0)).3.len(), 3);
    assert_eq!(thread(model, at(data, 9, 0)), thread(model, at(data, 0, 0)));
    let files = parts(&saved);
    let mut ids = std::collections::BTreeSet::new();
    for (name, bytes) in files
        .iter()
        .filter(|(name, _)| name.starts_with("xl/threadedComments/threaded"))
    {
        let xml = std::str::from_utf8(bytes).unwrap();
        for id in xml.split(r#" id=""#).skip(1) {
            assert!(ids.insert(id[..38].to_owned()), "{name}");
        }
    }
    assert_eq!(ids.len(), 5 + 1 + 6 + 3);
}

#[test]
fn threads_move_to_another_sheet_with_their_cells() {
    let (_, saved) = save(THREADS, |tx| {
        let (from, to) = (sheet(tx.model(), "Data"), sheet(tx.model(), "Second"));
        let range = CellRange {
            table: from,
            first_row: 0,
            first_column: 0,
            row_count: 1,
            column_count: 2,
        };
        remap::move_range(tx, range, at(to, 5, 5)).map(drop)
    });
    let doc = open(&saved);
    let model = doc.model();
    let (data, second) = (sheet(model, "Data"), sheet(model, "Second"));
    assert!(model.cell_comment(at(data, 0, 0)).is_none());
    assert_eq!(thread(model, at(second, 5, 5)).3.len(), 2);
    assert_eq!(model.cell_comments(data).count(), 3);
}

#[test]
fn notes_of_excel_keep_their_format_and_box_when_cells_are_copied_or_moved() {
    for copy in [true, false] {
        let (_, saved) = save(THREADS, |tx| {
            let (from, to) = (sheet(tx.model(), "Data"), sheet(tx.model(), "Second"));
            let range = CellRange {
                table: from,
                first_row: 1,
                first_column: 2,
                row_count: 1,
                column_count: 1,
            };
            if copy {
                remap::copy_range(tx, range, at(to, 6, 4))?;
            } else {
                remap::move_range(tx, range, at(to, 6, 4))?;
            }
            let note = key(tx.model(), at(to, 6, 4));
            tx.edit_note(note, "The note".into())?;
            tx.set_note_visible(note, false)
        });
        let doc = open(&saved);
        let model = doc.model();
        let note = key(model, at(sheet(model, "Second"), 6, 4));
        assert_eq!(model.comment(note).unwrap().text, "The note");
        assert_eq!(model.cell_note_visible(note).unwrap(), Some(false));
        let files = parts(&saved);
        assert_eq!(text(&files, "xl/comments1.xml").contains("A note"), copy);
        let notes = text(&files, "xl/comments2.xml");
        assert!(notes.contains(r#"<rFont val="Tahoma"/>"#));
        let shapes = text(&files, "xl/drawings/vmlDrawing2.vml");
        assert_eq!(shapes.matches("infoBackground [80]").count(), 4);
        assert!(shapes.contains("<x:Row>6</x:Row>"));
    }
}

#[test]
fn text_across_differently_formatted_runs_takes_the_format_of_the_first() {
    let note = |text: &str| {
        let (_, saved) = save(THREADS, |tx| {
            let id = key(tx.model(), at(sheet(tx.model(), "Data"), 1, 2));
            tx.edit_note(id, text.into())
        });
        let doc = open(&saved);
        let id = key(doc.model(), at(sheet(doc.model(), "Data"), 1, 2));
        doc.model().comment(id).unwrap().text.clone()
    };
    for text in ["B", "A noted thing", "Another", "x A note y"] {
        assert_eq!(note(text), text);
    }
}

#[test]
fn a_format_without_threads_refuses_a_new_one() {
    let mut session = Session::default();
    let id = session.create(FileFormat::Ods(OdfVersion::V1_4)).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let cell = at(base.model().order()[0], 0, 0);
    let refused = doc.edit(base.version(), |tx| {
        tx.insert_cell_thread(message(cell, "No")).map(drop)
    });
    assert_eq!(refused.err(), Some(ModelError::InvalidLocation));

    let refuse = |edit: &dyn Fn(&mut Transaction<'_>, CommentId) -> Result<(), ModelError>| {
        let mut session = Session::default();
        let id = session.open_bytes(THREADS).unwrap();
        let doc = session.document(id).unwrap();
        let base = doc.snapshot().unwrap();
        let first = key(base.model(), at(sheet(base.model(), "Data"), 0, 0));
        doc.edit(base.version(), |tx| edit(tx, first)).err()
    };
    let invalid = Some(ModelError::InvalidComment);
    let long = "a".repeat(32_768);
    assert_eq!(
        refuse(&|tx, id| tx.reply_to_comment(id, answer(&long)).map(drop)),
        invalid
    );
    let nested = CommentReply {
        parent: Some(0),
        ..answer("Nested")
    };
    assert_eq!(
        refuse(&|tx, id| tx.reply_to_comment(id, nested.clone()).map(drop)),
        invalid
    );
    assert_eq!(refuse(&|tx, id| tx.edit_comment(id, " ".into())), invalid);
}

#[test]
fn strict_notes_of_excel_are_moved_shown_and_removed() {
    let (_, saved) = save(STRICT_NOTES, |tx| {
        let id = tx.model().order()[0];
        let hidden = key(tx.model(), at(id, 0, 0));
        tx.set_note_visible(hidden, true)?;
        tx.edit_note(hidden, "Hidden note, changed".into())?;
        let shown = key(tx.model(), at(id, 4, 2));
        tx.remove_comment(shown)?;
        tx.insert_comment(message(at(id, 9, 1), "New"))?;
        resize(tx, id, Axis::Rows, 0, 3, Resize::Insert)?;
        set_value(tx, at(id, 0, 0), CellValue::Number(1.0))
    });
    let doc = open(&saved);
    let model = doc.model();
    let id = model.order()[0];
    let moved = key(model, at(id, 3, 0));
    assert_eq!(model.comment(moved).unwrap().text, "Hidden note, changed");
    assert_eq!(model.cell_note_visible(moved).unwrap(), Some(true));
    assert!(model.cell_comment(at(id, 12, 1)).is_some());
    assert_eq!(model.comments().count(), 2);
    let files = parts(&saved);
    let grid = text(&files, "xl/worksheets/sheet1.xml");
    assert_eq!(grid.matches("legacyDrawing").count(), 1);
    let notes = text(&files, "xl/comments1.xml");
    assert!(notes.contains("<xdr:row>3</xdr:row>"));
    assert!(notes.contains("<xdr:row>7</xdr:row>"));
    let boxes = text(&files, "xl/drawings/drawing1.xml");
    assert_eq!(boxes.matches("<xdr:cNvPr ").count(), 2);
    assert!(boxes.contains("<xdr:row>7</xdr:row>"));
    assert!(workbook::table(model, id).unwrap().drawings().is_empty());
}
