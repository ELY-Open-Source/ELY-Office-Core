//! What a new paragraph takes over, against the answers of Word in tests/fixtures/paragraphs.
use std::io::{Cursor, Read, Write};

use eoc::desk::{Basis, Clipboard, Command, Desk, Operation, Request};
use eoc::model::{
    Format, Model, Object, ObjectId, ParagraphFlow, ParagraphFormat, ParagraphPlace, Snapshot,
    TextFormat,
};
use eoc::{SaveTarget, Session};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const KINDS: &[u8] = include_bytes!("../../../tests/fixtures/paragraphs/kinds.docx");
const MARKS: &[u8] = include_bytes!("../../../tests/fixtures/paragraphs/marks.docx");
const ANSWERS: &str = include_str!("../../../tests/fixtures/paragraphs/answers.tsv");
const MAIN: &str = "word/document.xml";

fn main_part(bytes: &[u8]) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut part = archive.by_name(MAIN).unwrap();
    part.read_to_string(&mut text).unwrap();
    text
}

fn with_main(bytes: &[u8], text: &str) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut part = archive.by_index(index).unwrap();
        let mut data = Vec::new();
        part.read_to_end(&mut data).unwrap();
        let name = part.name().unwrap().into_owned();
        out.start_file(name.as_str(), SimpleFileOptions::default())
            .unwrap();
        let data = if name == MAIN { text.as_bytes() } else { &data };
        out.write_all(data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// The file with the paragraph of Word put in by hand.
fn expected(bytes: &[u8], at: usize, paragraph: &str) -> Vec<u8> {
    let text = main_part(bytes);
    let doc = roxmltree::Document::parse(&text).unwrap();
    let body = doc.root_element().first_element_child().unwrap();
    let place = body
        .children()
        .filter(|n| n.is_element())
        .nth(at)
        .unwrap()
        .range()
        .start;
    with_main(
        bytes,
        &format!("{}{paragraph}{}", &text[..place], &text[place..]),
    )
}

type Facts = (
    String,
    Option<String>,
    ParagraphFormat,
    ParagraphFlow,
    Format,
    Vec<TextFormat>,
    Vec<String>,
);

fn facts(model: &Model, id: ObjectId) -> Facts {
    let key = |style| model.named_style(style).unwrap().unwrap().key.clone();
    let Object::Paragraph(text) = model.object(id).unwrap() else {
        panic!("only paragraphs")
    };
    let properties = model.paragraph_properties(id).unwrap();
    (
        text.clone(),
        model.object_style(id).unwrap().map(key),
        model.paragraph_format(id).unwrap(),
        properties.flow.clone(),
        properties.mark.clone(),
        model.text_formats(id).unwrap().to_vec(),
        properties.characters.iter().map(|c| key(c.style)).collect(),
    )
}

fn all(snapshot: &Snapshot) -> Vec<Facts> {
    let model = snapshot.model();
    model.order().iter().map(|&id| facts(model, id)).collect()
}

fn open(bytes: &[u8]) -> (Session<'static>, Snapshot) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (session, snapshot)
}

#[test]
fn every_kind_of_paragraph_passes_on_what_it_does_in_word() {
    let mut count = 0;
    for line in ANSWERS.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let &[set, how, number, paragraph, run] = fields.as_slice() else {
            panic!("{line}")
        };
        let bytes = if set == "kinds" { KINDS } else { MARKS };
        let number: usize = number.parse().unwrap();
        let (session, before) = open(bytes);
        let id = before.version().document;
        let target = before.model().order()[number];
        let place = match how {
            "before" => ParagraphPlace::Before(target),
            "enter-end" => ParagraphPlace::After(target),
            _ => ParagraphPlace::End,
        };
        let doc = session.document(id).unwrap();
        let edited = doc
            .edit(before.version(), |tx| {
                tx.insert_paragraph("NEW".into(), place).map(drop)
            })
            .unwrap();
        let word = format!("<w:p>{paragraph}<w:r>{run}<w:t>NEW</w:t></w:r></w:p>");
        let at = if how == "before" { number } else { number + 1 };
        let (_, wanted) = open(&expected(bytes, at, &word));
        assert_eq!(all(&edited), all(&wanted), "in the model: {line}");
        let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
        assert_eq!(all(&open(&saved).1), all(&wanted), "in the file: {line}");
        let restored = doc.undo(edited.version()).unwrap();
        assert_eq!(all(&restored), all(&before));
        count += 1;
    }
    assert_eq!(count, 48);
}

#[test]
fn hosts_insert_before_after_and_at_the_end() {
    let (session, before) = open(MARKS);
    let id = before.version().document;
    let order = before.model().order();
    let (mut desk, mut clipboard) = (Desk::default(), Clipboard::default());
    let text = || "NEW".to_owned();
    for (operation, at, style) in [
        (
            Operation::InsertParagraph {
                before: Some(order[0]),
                text: text(),
            },
            0,
            Some("Heading1"),
        ),
        (
            Operation::InsertParagraphAfter {
                after: order[0],
                text: text(),
            },
            2,
            Some("Normal"),
        ),
        (
            Operation::InsertParagraph {
                before: None,
                text: text(),
            },
            12,
            Some("Normal"),
        ),
    ] {
        let now = session.document(id).unwrap().snapshot().unwrap();
        let request = Request {
            basis: Basis::revision(now.version().revision),
            view: None,
            command: Command::Transaction(vec![operation]),
        };
        desk.apply(&session, id, &mut clipboard, &request, &|| false)
            .unwrap();
        let now = session.document(id).unwrap().snapshot().unwrap();
        let (found, key, ..) = facts(now.model(), now.model().order()[at]);
        assert_eq!((found.as_str(), key.as_deref()), ("NEW", style));
    }
}

/// Word leaves an empty list item and a table where they are, and the text goes on behind the table without a format.
#[test]
fn a_paragraph_beside_something_else_takes_no_format_from_it() {
    let (session, before) = open(KINDS);
    let doc = session.document(before.version().document).unwrap();
    let target = before.model().order()[1];
    let edited = doc
        .edit(before.version(), |tx| {
            let table = tx.insert(Object::Table(eoc::model::Table::new(1, 1).unwrap()))?;
            tx.move_to(table, 2)?;
            tx.insert_paragraph("behind".into(), ParagraphPlace::After(table))?;
            tx.insert_paragraph("in front".into(), ParagraphPlace::Before(table))
                .map(drop)
        })
        .unwrap();
    let model = edited.model();
    let order = model.order();
    assert!(matches!(model.object(order[3]), Ok(Object::Table(_))));
    let front = facts(model, order[2]);
    let source = facts(model, target);
    assert_eq!((front.0.as_str(), &front.3), ("in front", &source.3));
    let behind = facts(model, order[4]);
    assert_eq!(
        (behind.0.as_str(), behind.1, behind.3),
        ("behind", None, ParagraphFlow::default())
    );
}

#[test]
fn a_deleted_paragraph_takes_its_link_with_it_and_every_other_one_can_go() {
    for bytes in [KINDS, MARKS] {
        let (session, before) = open(bytes);
        let doc = session.document(before.version().document).unwrap();
        let count = before.model().order().len();
        let linked = main_part(bytes).contains("<w:hyperlink");
        assert_eq!(linked, bytes == MARKS);
        for index in 0..count {
            let now = doc.snapshot().unwrap();
            let target = now.model().order()[index];
            let edited = doc
                .edit(now.version(), |tx| tx.remove(target).map(drop))
                .unwrap();
            let saved = session
                .encode(&edited, SaveTarget::NewFile)
                .unwrap_or_else(|error| panic!("paragraph {index}: {error:?}"));
            let mut wanted = all(&before);
            wanted.remove(index);
            assert_eq!(all(&open(&saved).1), wanted, "paragraph {index}");
            if linked {
                let kept = main_part(&saved).contains("<w:hyperlink");
                assert_eq!(kept, index != 2);
            }
            doc.undo(edited.version()).unwrap();
        }
    }
}
