//! Acceptance flow A03: change one amount in a contract with review marks, notes and a long table.

use std::io::{Cursor, Read, Write};

use eoc::doc::{PrintOptions, ReviewView, paginate, review_text};
use eoc::model::{
    CommentTarget, EditTarget, Model, ModelError, Object, ObjectId, ReferenceKind,
    ReviewDecision::{Accept, Reject},
    Revision, RevisionKind, Shape, Snapshot,
};
use eoc::text::{Fonts, TextStyle};
use eoc::{FileError, SavePlan, SaveTarget, Session, Source};

type Result<T = ()> = std::result::Result<T, FileError>;

const CONTRACT: &[u8] = include_bytes!("../../../tests/fixtures/contract.docx");
const BODY: &str = "word/document.xml";
const TIME: i64 = 1_798_675_200_000;

/// The paragraph and bytes that the bookmark covers.
fn payment(model: &Model) -> Result<(ObjectId, std::ops::Range<usize>)> {
    for &id in model.order() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        for reference in &model.paragraph_properties(id)?.references {
            if reference.kind == ReferenceKind::Bookmark("Payment".into()) {
                return Ok((id, reference.bytes.clone()));
            }
        }
    }
    panic!("bookmark Payment")
}

fn text(model: &Model, id: ObjectId) -> Result<&str> {
    Ok(EditTarget::Object(id).text(model)?)
}

fn marks(revisions: &[Revision]) -> Vec<(String, Option<i64>, RevisionKind)> {
    revisions
        .iter()
        .map(|r| (r.author.clone(), r.created_unix_ms, r.kind.clone()))
        .collect()
}

/// Everything in the contract except the paragraph that holds the amount.
fn untouched(snapshot: &Snapshot) -> Result<Vec<String>> {
    let model = snapshot.model();
    let (target, _) = payment(model)?;
    let mut seen = Vec::new();
    for (at, &id) in model.order().iter().enumerate() {
        let kind = match model.object(id)? {
            Object::Paragraph(_) if id == target => "target".to_owned(),
            Object::Paragraph(value) => {
                let properties = model.paragraph_properties(id)?;
                format!(
                    "{value} {:?} {:?} {:?} {:?}",
                    properties.section,
                    properties.references,
                    model.text_formats(id)?,
                    marks(model.revisions(id)?)
                )
            }
            Object::Table(_) => {
                let table = model.plain_table(id)?;
                let cells: Vec<_> = table
                    .cells()
                    .map(|(at, cell)| (at, cell.text.clone()))
                    .collect();
                format!("{cells:?} {:?}", table.document_layout())
            }
            Object::Drawing(drawing) => {
                let Shape::Picture(picture) = &drawing.shape else {
                    panic!("{:?}", drawing.shape)
                };
                format!(
                    "{:?} {:?} {:?}",
                    (drawing.width_emu, drawing.height_emu),
                    picture.data.bytes().to_vec(),
                    model.picture_layout(id)?
                )
            }
            other => format!("{other:?}"),
        };
        seen.push(format!("{at} {kind}"));
    }
    Ok(seen)
}

fn open(bytes: &[u8]) -> Result<(Session<'static>, Snapshot)> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let snapshot = session.document(id)?.snapshot()?;
    Ok((session, snapshot))
}

fn part<'a>(session: &'a Session<'_>, snapshot: &Snapshot, name: &str) -> Result<&'a str> {
    let bytes = session.part(snapshot.version().document, name)?;
    Ok(std::str::from_utf8(bytes).unwrap())
}

#[test]
fn a03_a_tracked_amount_changes_nothing_else_in_the_saved_contract() -> Result {
    let (session, before) = open(CONTRACT)?;
    let doc = session.document(before.version().document)?;
    let (target, bytes) = payment(before.model())?;
    assert_eq!(&text(before.model(), target)?[bytes.clone()], "1250.00");
    let old = marks(before.model().revisions(target)?);
    assert!(old.is_empty());

    let edited = doc.track_text(
        before.version(),
        target,
        bytes.clone(),
        "1380.50",
        "u1",
        Some(TIME),
    )?;
    assert_eq!(untouched(&edited)?, untouched(&before)?);
    let SavePlan::Write(saved) = session.prepare_save(&edited, SaveTarget::NewFile)? else {
        panic!("expected a written file")
    };

    let (copy, reopened) = open(&saved)?;
    let names = |session: &Session<'_>, at: &Snapshot| -> Result<Vec<String>> {
        Ok(session
            .parts(at.version().document)?
            .map(|part| part.name.to_owned())
            .collect())
    };
    assert_eq!(names(&copy, &reopened)?, names(&session, &before)?);
    for name in names(&session, &before)? {
        if name != BODY {
            assert_eq!(
                copy.part(reopened.version().document, &name)?,
                session.part(before.version().document, &name)?,
                "{name}"
            );
        }
    }

    // The body keeps its source bytes on both sides of the paragraph with the amount.
    let (source, written) = (
        part(&session, &before, BODY)?,
        part(&copy, &reopened, BODY)?,
    );
    let mark = source.find(r#"<w:bookmarkStart w:id="4""#).unwrap();
    let start = source[..mark].rfind("<w:p>").unwrap();
    let end = mark + source[mark..].find("</w:p>").unwrap();
    assert!(written.starts_with(&source[..start]));
    assert!(written.ends_with(&source[end..]));
    let changed = &written[start..written.len() - (source.len() - end)];
    assert_eq!(changed.matches("<w:del ").count(), 1, "{changed}");
    assert_eq!(changed.matches("<w:ins ").count(), 1, "{changed}");
    assert_eq!(changed.matches("1250.00").count(), 1, "{changed}");
    assert_eq!(changed.matches("1380.50").count(), 1, "{changed}");

    assert_eq!(untouched(&reopened)?, untouched(&before)?);
    let model = reopened.model();
    let (target, bytes) = payment(model)?;
    assert_eq!(&text(model, target)?[bytes], "1380.50");
    let [removed, added] = model.revisions(target)? else {
        panic!("{:?}", model.revisions(target)?)
    };
    assert!(matches!(&removed.kind, RevisionKind::Deletion { text, .. } if text == "1250.00"));
    assert_eq!(added.kind, RevisionKind::Insertion);
    for mark in [removed, added] {
        assert_eq!(
            (mark.author.as_str(), mark.created_unix_ms),
            ("u1", Some(TIME))
        );
    }
    let comments: Vec<_> = model.comments().collect();
    let [(_, comment)] = comments.as_slice() else {
        panic!("{comments:?}")
    };
    let source_comment = before.model().comments().next().unwrap().1;
    assert_eq!(
        (&comment.author, comment.created_unix_ms, &comment.text),
        (
            &source_comment.author,
            source_comment.created_unix_ms,
            &source_comment.text
        )
    );
    let CommentTarget::Text { paragraph, bytes } = &comment.target else {
        panic!("{comment:?}")
    };
    assert_eq!(*paragraph, target);
    assert_eq!(&text(model, target)?[bytes.clone()], "本期应付金额");
    let notes = |model: &Model, id| -> Result<Vec<String>> {
        Ok(model
            .paragraph_properties(id)?
            .references
            .iter()
            .filter_map(|r| match &r.kind {
                ReferenceKind::Footnote(note) => Some(note.body.clone()),
                _ => None,
            })
            .collect())
    };
    assert_eq!(
        notes(model, target)?,
        notes(before.model(), payment(before.model())?.0)?
    );
    assert_eq!(notes(model, target)?.len(), 1);
    Ok(())
}

#[test]
fn a03_the_new_marks_can_be_decided_without_the_older_ones() -> Result {
    let (session, before) = open(CONTRACT)?;
    let doc = session.document(before.version().document)?;
    let (target, bytes) = payment(before.model())?;
    let edited = doc.track_text(before.version(), target, bytes, "1380.50", "u1", None)?;
    let SavePlan::Write(saved) = session.prepare_save(&edited, SaveTarget::NewFile)? else {
        panic!("expected a written file")
    };
    for (decision, amount) in [(Accept, "1380.50"), (Reject, "1250.00")] {
        let (copy, opened) = open(&saved)?;
        let doc = copy.document(opened.version().document)?;
        let (target, _) = payment(opened.model())?;
        let ids: Vec<_> = opened
            .model()
            .revisions(target)?
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids.len(), 2);
        let current = doc.review_selected(opened.version(), &ids, decision)?;
        let (target, bytes) = payment(current.model())?;
        assert_eq!(&text(current.model(), target)?[bytes], amount);
        assert!(current.model().revisions(target)?.is_empty());
        assert_eq!(untouched(&current)?, untouched(&before)?);
        let SavePlan::Write(bytes) = copy.prepare_save(&current, SaveTarget::NewFile)? else {
            panic!("expected a written file")
        };
        let (_, last) = open(&bytes)?;
        assert_eq!(untouched(&last)?, untouched(&before)?);
        let (target, bytes) = payment(last.model())?;
        for view in [ReviewView::Original, ReviewView::Final] {
            let shown = review_text(last.model(), target, view)?;
            assert_eq!(&shown.text[bytes.clone()], amount);
        }
    }
    Ok(())
}

#[test]
fn a03_the_amount_moves_no_page_and_the_table_still_repeats_its_header() -> Result {
    let (session, before) = open(CONTRACT)?;
    let doc = session.document(before.version().document)?;
    let (target, bytes) = payment(before.model())?;
    let edited = doc.track_text(before.version(), target, bytes, "1380.50", "u1", None)?;
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Hans".into(), "EOC-Latn".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    let pages = |snapshot: &Snapshot| {
        let mut fonts = Fonts::default();
        for face in [
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
            include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
        ] {
            fonts.add_embedded(face.into()).unwrap();
        }
        paginate(snapshot, &mut fonts, &options).unwrap()
    };
    let shown = |snapshot: &Snapshot| -> Vec<Vec<String>> {
        pages(snapshot)
            .iter()
            .map(|page| {
                page.lines
                    .iter()
                    .map(|line| line.text[line.line.bytes.clone()].to_owned())
                    .collect()
            })
            .collect()
    };
    let (old, new) = (shown(&before), shown(&edited));
    assert!(old.len() >= 3, "{}", old.len());
    let replaced: Vec<Vec<String>> = new
        .iter()
        .map(|page| {
            page.iter()
                .map(|line| line.replace("1380.50", "1250.00"))
                .collect()
        })
        .collect();
    assert_eq!(replaced, old);
    assert_eq!(new.concat().concat().matches("1380.50").count(), 1);
    assert_eq!(new.concat().concat().matches("1250.00").count(), 1);
    let heads = new
        .iter()
        .filter(|page| page.iter().any(|line| line == "交付事项"))
        .count();
    let rows = new
        .iter()
        .filter(|page| page.iter().any(|line| line == "标准交付项"))
        .count();
    assert!(rows >= 2 && heads == rows, "{heads} {rows}");
    assert!(
        new.iter()
            .all(|page| page.iter().any(|line| line == "服务合同样本"))
    );
    Ok(())
}

/// The same contract declared as a macro-enabled document, which the kernel only opens for reading.
fn read_only_contract() -> Result<Vec<u8>> {
    let mut source = zip::ZipArchive::new(Cursor::new(CONTRACT))?;
    let mut copy = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..source.len() {
        let mut entry = source.by_index(index)?;
        let name = entry.name()?.into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        if name == "[Content_Types].xml" {
            let types = String::from_utf8(bytes).unwrap();
            let main =
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
            assert!(types.contains(main));
            bytes = types
                .replace(
                    main,
                    "application/vnd.ms-word.document.macroEnabled.main+xml",
                )
                .into_bytes();
        }
        copy.start_file(name, zip::write::SimpleFileOptions::default())?;
        copy.write_all(&bytes)?;
    }
    Ok(copy.finish()?.into_inner())
}

#[test]
fn a03_a_read_only_contract_refuses_the_change_and_keeps_file_history_and_save_point() -> Result {
    let bytes = read_only_contract()?;
    let folder = std::env::temp_dir().join(format!("eoc-a03-{}", std::process::id()));
    std::fs::create_dir_all(&folder)?;
    let path = folder.join("contract.docm");
    std::fs::write(&path, &bytes)?;
    let result = (|| -> Result {
        let file = std::fs::File::open(&path)?;
        let mut session = Session::default();
        let id = session.open(Source {
            file: &file,
            credential: None,
        })?;
        let doc = session.document(id)?;
        assert!(doc.is_read_only());
        let at = doc.snapshot()?;
        let (target, range) = payment(at.model())?;
        let saved = doc.saved_revision()?;
        assert_eq!(
            doc.track_text(at.version(), target, range, "1380.50", "u1", None)
                .err(),
            Some(ModelError::ReadOnly)
        );
        assert_eq!(doc.snapshot()?.version(), at.version());
        assert_eq!(doc.saved_revision()?, saved);
        assert!(!doc.can_undo(at.version())? && !doc.is_modified()?);
        assert_eq!(std::fs::read(&path)?, bytes);
        Ok(())
    })();
    std::fs::remove_dir_all(&folder)?;
    result
}
