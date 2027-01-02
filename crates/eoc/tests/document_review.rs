use eoc::doc::{ReviewView, review_text};
use eoc::model::{
    Comment, CommentReply, CommentTarget, EditTarget, Format, FormatLoss, Model, ModelError,
    Object,
    ReviewDecision::{Accept, Reject},
    RevisionKind,
};
use eoc::{Conformance, FileFormat, OdfVersion};
use eoc_io::{ConversionSubject, Error, Package, Result};

const STRICT: FileFormat = FileFormat::Docx(Conformance::Strict);
const TRANSITIONAL: FileFormat = FileFormat::Docx(Conformance::Transitional);
const EXTENDED: FileFormat = FileFormat::Odt(OdfVersion::V1_4Extended);
const FORMATS: [FileFormat; 6] = [
    STRICT,
    TRANSITIONAL,
    FileFormat::Odt(OdfVersion::V1_2),
    FileFormat::Odt(OdfVersion::V1_3),
    FileFormat::Odt(OdfVersion::V1_4),
    EXTENDED,
];
const TIME: i64 = 1_700_000_000_123;

fn amount(model: &Model, expected: &str, pending: bool) -> Result<()> {
    let &[id] = model.order() else { panic!() };
    assert_eq!(EditTarget::Object(id).text(model)?, expected);
    let roots = model.comments().collect::<Vec<_>>();
    let &[(comment_id, comment)] = roots.as_slice() else {
        panic!()
    };
    assert_eq!(
        comment,
        &Comment {
            author: "u1".into(),
            created_unix_ms: TIME - 1,
            text: "形势".into(),
            target: CommentTarget::Text {
                paragraph: id,
                bytes: 0..6
            },
        }
    );
    assert!(model.comment_thread(comment_id)?.replies.is_empty());
    let changes = model.revisions(id)?;
    if !pending {
        assert!(changes.is_empty());
        for view in [ReviewView::Markup, ReviewView::Original, ReviewView::Final] {
            assert_eq!(review_text(model, id, view)?.text, expected);
        }
        return Ok(());
    }
    let [removed, added] = changes else {
        panic!("{changes:?}")
    };
    assert_eq!(removed.bytes, 7..7);
    assert_eq!(
        removed.kind,
        RevisionKind::Deletion {
            text: "1250.00".into(),
            formats: Vec::new()
        }
    );
    assert_eq!(added.bytes, 7..14);
    assert_eq!(added.kind, RevisionKind::Insertion);
    assert!(
        changes
            .iter()
            .all(|r| r.author == "u2" && r.created_unix_ms == Some(TIME))
    );
    assert_eq!(
        review_text(model, id, ReviewView::Original)?.text,
        "形式 1250.00"
    );
    assert_eq!(
        review_text(model, id, ReviewView::Final)?.text,
        "形式 1380.50"
    );
    let markup = review_text(model, id, ReviewView::Markup)?;
    assert_eq!(markup.text, "形式 1250.001380.50");
    assert_eq!(
        markup
            .spans
            .iter()
            .filter_map(|s| s.revision)
            .collect::<Vec<_>>(),
        [removed.id, added.id]
    );
    Ok(())
}

#[test]
fn a_comment_and_a_replacement_survive_both_native_and_converted_review_cycles() -> Result<()> {
    for format in FORMATS {
        let (file, document) = Package::create(format)?;
        let blank = document.snapshot()?;
        let first = blank.model().order()[0];
        let initial = document.edit(blank.version(), |tx| {
            tx.replace(first, Object::Paragraph("形式 1250.00".into()))?;
            tx.insert_comment(Comment {
                target: CommentTarget::Text {
                    paragraph: first,
                    bytes: 0..6,
                },
                author: "u1".into(),
                created_unix_ms: TIME - 1,
                text: "形势".into(),
            })?;
            Ok(())
        })?;
        let change =
            document.track_text(initial.version(), first, 7..14, "1380.50", "u2", Some(TIME))?;
        let other = if matches!(format, FileFormat::Odt(_)) {
            STRICT
        } else {
            FileFormat::Odt(OdfVersion::V1_4)
        };
        amount(change.model(), "形式 1380.50", true)?;
        for bytes in [
            file.encode(&change)?,
            file.plan_conversion(&change, other)?.encode()?,
        ] {
            let (opened, doc) = Package::open(&bytes)?;
            let read = doc.snapshot()?;
            amount(read.model(), "形式 1380.50", true)?;
            let id = read.model().order()[0];
            let removed = read.model().revisions(id)?[0].id;
            let partial = doc.review(read.version(), Some(removed), Accept)?;
            assert_eq!(partial.model().revisions(id)?.len(), 1);
            let (_, copy) = Package::open(&opened.encode(&partial)?)?;
            let again = copy.snapshot()?;
            let new_id = again.model().order()[0];
            assert_eq!(
                again.model().revisions(new_id)?[0].kind,
                RevisionKind::Insertion
            );
            assert_eq!(again.model().comments().count(), 1);
            let restored = doc.undo(partial.version())?;
            let rejected = doc.review(restored.version(), None, Reject)?;
            let (_, copy) = Package::open(&opened.encode(&rejected)?)?;
            amount(copy.snapshot()?.model(), "形式 1250.00", false)?;
            let pending = doc.undo(rejected.version())?;
            amount(pending.model(), "形式 1380.50", true)?;
            let redone = doc.redo(pending.version())?;
            assert_eq!(redone.content_id(), rejected.content_id());
            let pending = doc.undo(redone.version())?;
            let accepted = doc.review(pending.version(), None, Accept)?;
            let (_, copy) = Package::open(&opened.encode(&accepted)?)?;
            amount(copy.snapshot()?.model(), "形式 1380.50", false)?;
        }
        assert_eq!(document.snapshot()?.version(), change.version());
    }
    Ok(())
}

fn reply(parent: Option<usize>, n: i64) -> CommentReply {
    CommentReply {
        author: format!("u{n}"),
        created_unix_ms: TIME + n,
        text: "形式".into(),
        parent,
    }
}

#[test]
fn replies_and_resolution_stay_attached_after_conversion_and_cannot_be_dropped_silently()
-> Result<()> {
    for format in FORMATS {
        let (file, doc) = Package::create(format)?;
        let original = doc.snapshot()?;
        let p = original.model().order()[0];
        let revised = doc.edit(original.version(), |tx| {
            tx.replace(p, Object::Paragraph("A形势B".into()))?;
            let id = tx.insert_comment(Comment {
                target: CommentTarget::Text {
                    paragraph: p,
                    bytes: 1..7,
                },
                author: "EOC".into(),
                created_unix_ms: TIME,
                text: "形势".into(),
            })?;
            assert_eq!(tx.reply_to_comment(id, reply(None, 1))?, 0);
            assert_eq!(tx.reply_to_comment(id, reply(Some(0), 2))?, 1);
            assert_eq!(tx.reply_to_comment(id, reply(None, 3))?, 2);
            tx.set_comment_resolved(id, true)
        });
        if ![STRICT, TRANSITIONAL, EXTENDED].contains(&format) {
            assert_eq!(revised.err(), Some(FormatLoss::Reply.into()));
            assert_eq!(doc.snapshot()?.version(), original.version());
            continue;
        }
        let revised = revised?;
        let id = revised.model().comments().next().unwrap().0;
        let thread = revised.model().comment_thread(id)?;
        let target = if format == EXTENDED {
            TRANSITIONAL
        } else {
            EXTENDED
        };
        let bytes = file.plan_conversion(&revised, target)?.encode()?;
        let (copy, opened) = Package::open(&bytes)?;
        let saved = opened.snapshot()?;
        let (root, comment) = saved.model().comments().next().unwrap();
        assert_eq!(
            comment.target,
            CommentTarget::Text {
                paragraph: saved.model().order()[0],
                bytes: 1..7
            }
        );
        assert_eq!(saved.model().comment_thread(root)?, thread);
        let resumed = opened.edit(saved.version(), |tx| tx.set_comment_resolved(root, false))?;
        let (_, again) = Package::open(&copy.encode(&resumed)?)?;
        let state = again.snapshot()?;
        let id = state.model().comments().next().unwrap().0;
        let current = state.model().comment_thread(id)?;
        assert!(!current.resolved);
        assert_eq!(current.replies, thread.replies);
        assert!(saved.model().comment_thread(root)?.resolved);
    }
    Ok(())
}

#[test]
fn destination_before_source_keeps_movement_identity_private_to_each_open_document() -> Result<()> {
    for format in [STRICT, TRANSITIONAL] {
        let (file, doc) = Package::create(format)?;
        let blank = doc.snapshot()?;
        let first = blank.model().order()[0];
        let initial = doc.edit(blank.version(), |tx| {
            tx.replace(first, Object::Paragraph("A".into()))?;
            tx.insert(Object::Paragraph("B".into()))?;
            tx.insert(Object::Paragraph("C形式D".into()))?;
            Ok(())
        })?;
        let last = initial.model().order()[2];
        let moved = doc.track_move(initial.version(), last, 1..7, (first, 1), "u1", Some(TIME))?;
        let bytes = file.encode(&moved)?;
        let (mut pkg, opened) = Package::open_first_bytes(&bytes, 1)?;
        let (_, other) = Package::open(&bytes)?;
        let foreign = other.snapshot()?;
        let foreign_key = foreign.model().revisions(foreign.model().order()[0])?[0].id;
        let partial = opened.snapshot()?;
        let first = partial.model().order()[0];
        let key = partial.model().revisions(first)?[0].id;
        assert_ne!(key, foreign_key);
        assert!(opened.review(partial.version(), None, Reject).is_err());
        assert_eq!(pkg.encode(&partial).err(), Some(Error::Incomplete));
        assert_eq!(partial.version(), opened.snapshot()?.version());
        for count in 2..=3 {
            let batch = pkg.prepare_load(1)?.unwrap();
            pkg.publish_load(&opened, batch)?;
            assert_eq!(opened.snapshot()?.model().order().len(), count);
        }
        let full = opened.snapshot()?;
        let last = full.model().order()[2];
        assert_eq!(full.model().revisions(last)?[0].id, key);
        assert_eq!(
            opened
                .review(full.version(), Some(foreign_key), Reject)
                .err(),
            Some(ModelError::InvalidLocation)
        );
        let rejected = opened.review(full.version(), Some(key), Reject)?;
        assert_eq!(EditTarget::Object(first).text(rejected.model())?, "A");
        assert_eq!(EditTarget::Object(last).text(rejected.model())?, "C形式D");
        let restored = opened.undo(rejected.version())?;
        let accepted = opened.review(restored.version(), Some(key), Accept)?;
        let (_, copy) = Package::open(&pkg.encode(&accepted)?)?;
        let final_doc = copy.snapshot()?;
        let model = final_doc.model();
        assert_eq!(EditTarget::Object(model.order()[0]).text(model)?, "A形式");
        assert_eq!(EditTarget::Object(model.order()[2]).text(model)?, "CD");
        assert!(
            model
                .order()
                .iter()
                .all(|&id| model.revisions(id).unwrap().is_empty())
        );
    }
    Ok(())
}

#[test]
fn a_change_of_format_is_named_as_lost_and_stays_open_in_the_original() -> Result<()> {
    for format in [STRICT, TRANSITIONAL] {
        let (file, doc) = Package::create(format)?;
        let base = doc.snapshot()?;
        let p = base.model().order()[0];
        let text = doc.edit(base.version(), |tx| {
            tx.replace(p, Object::Paragraph("A形势B".into()))
        })?;
        let marked = doc.track_format(
            text.version(),
            p,
            1..7,
            Format {
                italic: Some(true),
                ..Default::default()
            },
            "u1",
            Some(TIME),
        )?;
        let plan = file.plan_conversion(&marked, EXTENDED)?;
        let lost = plan.differences().iter().any(|change| {
            change.subject
                == ConversionSubject::Layout {
                    object: Some(p),
                    setting: "tracked-format",
                }
        });
        assert!(lost);
        assert_eq!(plan.encode().err(), Some(Error::ConfirmationRequired));
        let (_, copy) = Package::open(&plan.encode_confirmed()?)?;
        let taken = copy.snapshot()?;
        let only = taken.model().order()[0];
        assert!(taken.model().revisions(only)?.is_empty());
        assert_eq!(
            taken.model().text_formats(only)?,
            marked.model().text_formats(p)?
        );
        assert_eq!(doc.snapshot()?.content_id(), marked.content_id());
        let unchanged = doc.review(marked.version(), None, Reject)?;
        assert_eq!(unchanged.model().text_formats(p)?, []);
        let (_, copy) = Package::open(&file.plan_conversion(&unchanged, EXTENDED)?.encode()?)?;
        let restored = copy.snapshot()?;
        assert_eq!(
            EditTarget::Object(restored.model().order()[0]).text(restored.model())?,
            "A形势B"
        );
    }
    Ok(())
}
