use std::ops::Range;

use eoc_model::{
    Affinity, Comment, CommentTarget, CommentThread, ContentControl, Document, EditTarget, Format,
    Model, ModelError, Object, ObjectId, ParagraphProperties, PriorParagraph, ReferenceKind,
    RemovedPart, ReviewDecision, Revision, RevisionId, RevisionKind, Snapshot, TextFormat,
    TextReference,
};

type Result<T> = std::result::Result<T, ModelError>;

fn paragraph(model: &mut Model, text: &str) -> Result<ObjectId> {
    model.insert(Object::Paragraph(text.into()))
}

fn text(snapshot: &Snapshot, id: ObjectId) -> Result<&str> {
    EditTarget::Object(id).text(snapshot.model())
}

fn bold() -> Format {
    Format {
        bold: Some(true),
        ..Format::default()
    }
}

fn italic() -> Format {
    Format {
        italic: Some(true),
        ..Format::default()
    }
}

fn run(bytes: Range<usize>, format: Format) -> TextFormat {
    TextFormat { bytes, format }
}

fn mark(id: RevisionId, bytes: Range<usize>, kind: RevisionKind) -> Revision {
    Revision {
        id,
        bytes,
        end: false,
        removed: Vec::new(),
        author: "A".into(),
        created_unix_ms: Some(10),
        kind,
    }
}

#[test]
fn input_rejects_invalid_ranges_metadata_and_relative_runs_without_installing_any_marks()
-> Result<()> {
    let mut model = Model::default();
    let id = paragraph(&mut model, "e\u{301}甲X")?;
    let key = RevisionId::new()?;
    let other = RevisionId::new()?;
    let first = mark(key, 0..3, RevisionKind::Insertion);
    let second = mark(other, 3..6, RevisionKind::Insertion);
    for invalid in [
        vec![mark(key, 0..1, RevisionKind::Insertion)],
        vec![mark(key, 3..4, RevisionKind::Insertion)],
        vec![mark(key, 3..3, RevisionKind::Insertion)],
        vec![mark(key, 6..8, RevisionKind::MoveTo)],
        vec![Revision {
            author: " ".into(),
            ..first.clone()
        }],
        vec![Revision {
            created_unix_ms: Some(i64::MAX),
            ..first.clone()
        }],
        vec![mark(
            key,
            3..6,
            RevisionKind::Deletion {
                text: "X".into(),
                formats: vec![],
            },
        )],
        vec![mark(
            key,
            3..3,
            RevisionKind::Deletion {
                text: String::new(),
                formats: vec![],
            },
        )],
        vec![mark(
            key,
            3..6,
            RevisionKind::formatting(vec![run(0..1, bold())]),
        )],
        vec![mark(
            key,
            3..3,
            RevisionKind::Deletion {
                text: "AB".into(),
                formats: vec![run(0..2, bold()), run(1..2, italic())],
            },
        )],
        vec![second.clone(), first.clone()],
        vec![mark(key, 0..6, RevisionKind::Insertion), second.clone()],
        vec![
            first.clone(),
            Revision {
                id: key,
                ..second.clone()
            },
        ],
    ] {
        assert_eq!(
            model.record_revisions(id, invalid),
            Err(ModelError::InvalidLocation)
        );
        assert!(model.revisions(id)?.is_empty());
    }
    model.record_revisions(id, vec![first, second])?;
    assert_eq!(
        model.record_revisions(id, vec![]),
        Err(ModelError::InvalidLocation)
    );
    model.validate_revisions()
}

#[test]
fn loaded_move_endpoints_must_agree_across_paragraphs_and_complete_only_once() -> Result<()> {
    let key = RevisionId::new()?;
    let target = mark(key, 0..1, RevisionKind::MoveTo);
    // Text that arrived can be edited, so it may be another one than the text that left.
    for (value, endpoint, extra) in [
        ("B", target.clone(), false),
        (
            "A",
            Revision {
                author: "B".into(),
                ..target.clone()
            },
            false,
        ),
        (
            "A",
            Revision {
                created_unix_ms: None,
                ..target.clone()
            },
            false,
        ),
        ("A", mark(key, 0..1, RevisionKind::Insertion), false),
        ("A", target.clone(), true),
        ("A", target.clone(), false),
    ] {
        let mut model = Model::default();
        let source = paragraph(&mut model, "")?;
        let destination = paragraph(&mut model, value)?;
        model.record_revisions(
            source,
            vec![mark(
                key,
                0..0,
                RevisionKind::MoveFrom {
                    text: "A".into(),
                    formats: vec![],
                },
            )],
        )?;
        assert_eq!(model.validate_revisions(), Err(ModelError::InvalidLocation));
        let valid = endpoint == target && !extra;
        model.record_revisions(destination, vec![endpoint])?;
        if extra {
            let duplicate = paragraph(&mut model, value)?;
            model.record_revisions(duplicate, vec![target.clone()])?;
        }
        assert_eq!(model.validate_revisions().is_ok(), valid);
        assert_eq!(Document::new(model).is_ok(), valid);
    }
    Ok(())
}

#[test]
fn replacement_can_be_split_across_two_decisions_with_real_undo_redo_and_stale_checks() -> Result<()>
{
    let mut model = Model::default();
    let p = paragraph(&mut model, "A甲B")?;
    model.set_text_format(p, 1..4, bold())?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let pending = doc.track_text(old.version(), p, 1..4, "YZ", "A", Some(33))?;
    assert_eq!(text(&pending, p)?, "AYZB");
    let marks = pending.model().revisions(p)?;
    assert_eq!(marks.len(), 2);
    assert_eq!(marks[0].bytes, 1..1);
    assert_eq!(
        marks[0].kind,
        RevisionKind::Deletion {
            text: "甲".into(),
            formats: vec![run(0..3, bold())],
        }
    );
    assert_eq!(marks[1].bytes, 1..3);
    assert_eq!(marks[1].kind, RevisionKind::Insertion);
    assert_ne!(marks[0].id, marks[1].id);
    assert!(
        marks
            .iter()
            .all(|r| r.author == "A" && r.created_unix_ms == Some(33))
    );
    assert!(matches!(
        doc.review(old.version(), None, ReviewDecision::Accept),
        Err(ModelError::StaleRevision { .. })
    ));
    let partial = doc.review(pending.version(), Some(marks[0].id), ReviewDecision::Reject)?;
    assert_eq!(text(&partial, p)?, "A甲YZB");
    assert_eq!(partial.model().revisions(p)?[0].bytes, 4..6);
    assert_eq!(
        doc.review(partial.version(), Some(marks[0].id), ReviewDecision::Accept)
            .err(),
        Some(ModelError::InvalidLocation)
    );
    let restored = doc.review(partial.version(), Some(marks[1].id), ReviewDecision::Reject)?;
    assert_eq!(text(&restored, p)?, text(&old, p)?);
    assert_eq!(
        restored.model().text_formats(p)?,
        old.model().text_formats(p)?
    );
    assert!(restored.model().revisions(p)?.is_empty());
    let undone = doc.undo(restored.version())?;
    assert_eq!(undone.content_id(), partial.content_id());
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.content_id(), restored.content_id());
    assert_eq!(pending.model().revisions(p)?, marks);
    assert_eq!(text(&old, p)?, "A甲B");
    Ok(())
}

#[test]
fn collapsed_deletions_keep_source_order_when_rejecting_one_or_all_at_a_shared_stop() -> Result<()>
{
    let mut model = Model::default();
    let p = paragraph(&mut model, "A甲BC")?;
    model.set_text_format(p, 1..4, bold())?;
    model.set_text_format(p, 4..5, italic())?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let b = doc.track_text(old.version(), p, 4..5, "", "A", None)?;
    let both = doc.track_text(b.version(), p, 1..4, "", "B", None)?;
    let with_insert = doc.track_text(both.version(), p, 1..1, "X", "A", None)?;
    let marks = with_insert.model().revisions(p)?;
    assert_eq!(marks.len(), 3);
    assert_eq!(marks[1].id, b.model().revisions(p)?[0].id);
    let original = doc.review(with_insert.version(), None, ReviewDecision::Reject)?;
    assert_eq!(text(&original, p)?, "A甲BC");
    assert_eq!(
        original.model().text_formats(p)?,
        old.model().text_formats(p)?
    );
    let undo = doc.undo(original.version())?;
    let first = doc.review(undo.version(), Some(marks[1].id), ReviewDecision::Reject)?;
    assert_eq!(text(&first, p)?, "ABXC");
    assert_eq!(first.model().revisions(p)?[0].bytes, 1..1);
    assert_eq!(first.model().revisions(p)?[1].bytes, 2..3);
    let accepted = doc.review(first.version(), None, ReviewDecision::Accept)?;
    assert_eq!(text(&accepted, p)?, "ABXC");
    assert_eq!(
        accepted.model().text_formats(p)?,
        first.model().text_formats(p)?
    );
    assert!(accepted.model().revisions(p)?.is_empty());
    assert!(accepted.changes().updated.contains(&p));
    Ok(())
}

#[test]
fn same_paragraph_moves_use_original_coordinates_and_round_trip_both_directions() -> Result<()> {
    for (at, value, from, to) in [(0, "甲ABC", 4, 0), (6, "ABC甲", 1, 3)] {
        let mut model = Model::default();
        let p = paragraph(&mut model, "A甲BC")?;
        model.set_text_format(p, 1..4, italic())?;
        let doc = Document::new(model)?;
        let old = doc.snapshot()?;
        for invalid in [1, 2, 4, 8] {
            assert_eq!(
                doc.track_move(old.version(), p, 1..4, (p, invalid), "A", None)
                    .err(),
                Some(ModelError::InvalidLocation)
            );
        }
        let next = doc.track_move(old.version(), p, 1..4, (p, at), "A", None)?;
        let marks = next.model().revisions(p)?;
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0].id, marks[1].id);
        assert!(marks.iter().any(|r| r.bytes == (from..from) && matches!(r.kind, RevisionKind::MoveFrom { .. })));
        assert!(
            marks
                .iter()
                .any(|r| r.bytes == (to..to + 3) && r.kind == RevisionKind::MoveTo)
        );
        assert_eq!(text(&next, p)?, value);
        assert_eq!(next.model().text_formats(p)?, [run(to..to + 3, italic())]);
        let restored = doc.review(next.version(), Some(marks[0].id), ReviewDecision::Reject)?;
        assert_eq!(text(&restored, p)?, "A甲BC");
        assert_eq!(
            restored.model().text_formats(p)?,
            old.model().text_formats(p)?
        );
        assert!(restored.model().revisions(p)?.is_empty());
    }
    Ok(())
}

#[test]
fn cross_paragraph_move_preserves_direct_splits_inside_a_grapheme_and_clears_inherited_overrides()
-> Result<()> {
    let mut model = Model::default();
    let a = paragraph(&mut model, "Xe\u{301}Y")?;
    let b = paragraph(&mut model, "AB")?;
    model.record_text_formats(a, &[run(2..4, italic())])?;
    model.set_text_format(b, 0..2, bold())?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    assert_eq!(
        doc.track_move(old.version(), a, 1..4, (b, 3), "A", None)
            .err(),
        Some(ModelError::InvalidLocation)
    );
    assert_eq!(doc.snapshot()?.content_id(), old.content_id());
    let moved = doc.track_move(old.version(), a, 1..4, (b, 1), "A", Some(0))?;
    let key = moved.model().revisions(a)?[0].id;
    assert_eq!(moved.model().revisions(b)?[0].id, key);
    assert_eq!(text(&moved, a)?, "XY");
    assert_eq!(text(&moved, b)?, "Ae\u{301}B");
    assert_eq!(
        moved.model().text_formats(b)?,
        [run(0..1, bold()), run(2..4, italic()), run(4..5, bold())]
    );
    moved.model().validate_revisions()?;
    let accepted = doc.review(moved.version(), Some(key), ReviewDecision::Accept)?;
    for id in [a, b] {
        assert!(accepted.model().revisions(id)?.is_empty());
        assert_eq!(text(&accepted, id)?, text(&moved, id)?);
        assert_eq!(
            accepted.model().text_formats(id)?,
            moved.model().text_formats(id)?
        );
    }
    let undone = doc.undo(accepted.version())?;
    let restored = doc.review(undone.version(), Some(key), ReviewDecision::Reject)?;
    for id in [a, b] {
        assert!(restored.model().revisions(id)?.is_empty());
        assert_eq!(text(&restored, id)?, text(&old, id)?);
        assert_eq!(
            restored.model().text_formats(id)?,
            old.model().text_formats(id)?
        );
    }
    Ok(())
}

#[test]
fn same_text_move_rebases_existing_revisions_and_cannot_relocate_them_implicitly() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "AA")?;
    let doc = Document::new(model)?;
    let pending = doc.track_text(doc.snapshot()?.version(), p, 1..1, "A", "B", None)?;
    let earlier = pending.model().revisions(p)?[0].id;
    assert_eq!(
        doc.track_move(pending.version(), p, 1..2, (p, 3), "A", None)
            .err(),
        Some(ModelError::InvalidLocation)
    );
    let moved = doc.track_move(pending.version(), p, 0..1, (p, 3), "A", None)?;
    assert_eq!(text(&moved, p)?, "AAA");
    let marks = moved.model().revisions(p)?;
    assert_eq!(marks.len(), 3);
    assert_eq!(marks[1].id, earlier);
    assert_eq!(marks[1].bytes, 0..1);
    let restored = doc.review(moved.version(), Some(marks[0].id), ReviewDecision::Reject)?;
    assert_eq!(
        restored.model().revisions(p)?,
        pending.model().revisions(p)?
    );
    Ok(())
}

#[test]
fn rejecting_format_changes_restores_gaps_and_subgrapheme_runs_after_neighboring_edits()
-> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "Ae\u{301}BC")?;
    model.record_text_formats(
        p,
        &[run(0..1, bold()), run(2..4, italic()), run(5..6, bold())],
    )?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let pending = doc.track_format(old.version(), p, 1..5, bold(), "A", None)?;
    let key = pending.model().revisions(p)?[0].id;
    assert_eq!(
        pending.model().revisions(p)?[0].kind,
        RevisionKind::formatting(vec![run(1..3, italic())])
    );
    // As in Word, a second author takes over the part they format, with the first format as the old one.
    let second = doc.track_format(pending.version(), p, 4..5, italic(), "B", None)?;
    let list: Vec<_> = (second.model().revisions(p)?.iter())
        .map(|r| (r.bytes.clone(), r.author.as_str(), r.kind.clone()))
        .collect();
    assert_eq!(
        list,
        [
            (
                1..4,
                "A",
                RevisionKind::formatting(vec![run(1..3, italic())])
            ),
            (4..5, "B", RevisionKind::formatting(Vec::new())),
        ]
    );
    let pending = doc.undo(second.version())?;
    assert_eq!(pending.model().revisions(p)?.len(), 1);
    assert_eq!(pending.model().revisions(p)?[0].id, key);
    let edited = doc.edit(pending.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(p), &[(1..1, "甲"), (5..5, "X")])?;
        tx.set_text_format(p, 8..9, Format::default())
    })?;
    assert_eq!(edited.model().revisions(p)?[0].bytes, 4..8);
    let restored = doc.review(edited.version(), Some(key), ReviewDecision::Reject)?;
    assert_eq!(text(&restored, p)?, "A甲e\u{301}BXC");
    assert_eq!(
        restored.model().text_formats(p)?,
        [run(0..4, bold()), run(5..7, italic()), run(9..10, bold())]
    );
    assert_eq!(old.model().text_formats(p)?[1].bytes, 2..4);
    Ok(())
}

#[test]
fn ordinary_edits_divide_marks_and_reject_structural_loss_and_broken_graphemes() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "AB")?;
    let doc = Document::new(model)?;
    let pending = doc.track_text(doc.snapshot()?.version(), p, 1..1, "XY", "A", None)?;
    let anchor = pending.anchor_utf8(EditTarget::Object(p), 1, Affinity::After)?;
    let expected = pending.version();
    // Text typed without tracking inside an insertion is no part of it. Deleting only shortens it.
    let preview = |apply: &dyn Fn(&mut eoc_model::Transaction<'_>) -> Result<()>| -> Result<Vec<Range<usize>>> {
        let next = pending.preview_edit(|tx| apply(tx))?;
        let list = next.model().revisions(p)?;
        Ok(list.iter().map(|r| r.bytes.clone()).collect())
    };
    let typed = preview(&|tx| tx.replace_utf8(EditTarget::Object(p), &[(2..2, "Z")]))?;
    assert_eq!(typed, [1..2, 3..4]);
    let shorter = preview(&|tx| tx.replace(p, Object::Paragraph("AXB".into())))?;
    assert_eq!(shorter, std::slice::from_ref(&(1..2)));
    let bolder = preview(&|tx| tx.set_text_format(p, 0..2, bold()))?;
    assert_eq!(bolder, std::slice::from_ref(&(1..3)));
    for err in [
        doc.edit(expected, |tx| {
            tx.replace_utf8(EditTarget::Object(p), &[(3..3, "\u{301}")])
        }),
        doc.edit(expected, |tx| tx.duplicate(p).map(|_| ())),
    ] {
        assert_eq!(err.err(), Some(ModelError::InvalidLocation));
    }
    // A paragraph goes with its open changes, as in Word.
    let gone = pending.preview_edit(|tx| tx.remove(p).map(drop))?;
    gone.model().validate_revisions()?;
    assert!(gone.model().object(p).is_err());
    assert_eq!(doc.snapshot()?.version(), expected);
    let updated = doc.edit(expected, |tx| {
        tx.replace(p, Object::Paragraph("甲AXYB".into()))
    })?;
    assert_eq!(updated.model().revisions(p)?[0].bytes, 4..6);
    assert_eq!(updated.resolve_utf8(&anchor)?, 4);
    let restored = doc.review(updated.version(), None, ReviewDecision::Reject)?;
    assert_eq!(text(&restored, p)?, "甲AB");
    Ok(())
}

#[test]
fn rejected_text_takes_its_comment_along_and_undo_brings_both_back() -> Result<()> {
    let mut model = Model::default();
    let a = paragraph(&mut model, "A")?;
    let b = paragraph(&mut model, "XB")?;
    for id in [a, b] {
        model.record_revisions(
            id,
            vec![mark(RevisionId::new()?, 0..1, RevisionKind::Insertion)],
        )?;
    }
    let note = model.record_comment(
        Comment {
            target: CommentTarget::Text {
                paragraph: b,
                bytes: 0..1,
            },
            author: "A".into(),
            created_unix_ms: 0,
            text: "B".into(),
        },
        CommentThread::default(),
    )?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let rejected = doc.review(old.version(), None, ReviewDecision::Reject)?;
    assert_eq!(text(&rejected, a)?, "");
    assert_eq!(text(&rejected, b)?, "B");
    assert_eq!(rejected.model().comments().count(), 0);
    let now = doc.undo(rejected.version())?;
    assert_eq!(text(&now, a)?, "A");
    assert_eq!(now.model().revisions(a)?.len(), 1);
    assert_eq!(now.model().comment(note)?, old.model().comment(note)?);
    let accepted = doc.review(now.version(), None, ReviewDecision::Accept)?;
    assert_eq!(accepted.model().comment(note)?, old.model().comment(note)?);
    Ok(())
}

#[test]
fn locked_content_and_bad_author_cannot_publish_changes_or_remove_existing_marks() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "AB")?;
    model.set_paragraph_properties(
        p,
        ParagraphProperties {
            controls: vec![ContentControl {
                bytes: 1..2,
                tag: "A".into(),
                alias: None,
                lock_content: true,
                lock_control: false,
            }],
            ..ParagraphProperties::default()
        },
    )?;
    model.record_revisions(
        p,
        vec![mark(RevisionId::new()?, 1..2, RevisionKind::Insertion)],
    )?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    for decision in [ReviewDecision::Accept, ReviewDecision::Reject] {
        assert!(matches!(
            doc.review(old.version(), None, decision),
            Err(ModelError::Restricted { .. })
        ));
    }
    assert_eq!(
        doc.track_text(old.version(), p, 0..1, "X", " ", None).err(),
        Some(ModelError::InvalidLocation)
    );
    assert_eq!(doc.snapshot()?.version(), old.version());
    Ok(())
}

#[test]
fn rejecting_insertions_shrinks_existing_styles_marks_and_controls_without_erasing_them()
-> Result<()> {
    use eoc_model::{CharacterStyle, NamedStyle, Style, StyleKind};

    let mut model = Model::default();
    let p = paragraph(&mut model, "AB")?;
    let style =
        model.insert_named_style(NamedStyle::new("A", StyleKind::Character), Style::default())?;
    model.set_paragraph_properties(
        p,
        ParagraphProperties {
            characters: vec![CharacterStyle { bytes: 0..2, style }],
            controls: vec![ContentControl {
                bytes: 0..2,
                tag: "A".into(),
                alias: None,
                lock_content: false,
                lock_control: false,
            }],
            references: vec![TextReference {
                bytes: 0..2,
                kind: ReferenceKind::Bookmark("A".into()),
            }],
            ..ParagraphProperties::default()
        },
    )?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let pending = doc.track_text(old.version(), p, 1..1, "甲", "A", None)?;
    let props = pending.model().paragraph_properties(p)?;
    assert_eq!(props.characters[0].bytes, 0..5);
    assert_eq!(props.controls[0].bytes, 0..5);
    assert_eq!(props.references[0].bytes, 0..5);
    let restored = doc.review(pending.version(), None, ReviewDecision::Reject)?;
    assert_eq!(
        restored.model().paragraph_properties(p)?,
        old.model().paragraph_properties(p)?
    );
    assert_eq!(text(&restored, p)?, "AB");
    assert_eq!(
        doc.track_text(restored.version(), p, 0..2, "", "B", None)
            .err(),
        Some(ModelError::InvalidLocation)
    );
    assert_eq!(doc.snapshot()?.version(), restored.version());
    Ok(())
}

#[test]
fn no_op_tracking_keeps_content_identity_and_does_not_create_an_undo_step() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "AB")?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let same = doc.track_text(old.version(), p, 0..2, "AB", "A", None)?;
    let cleared = doc.track_format(same.version(), p, 0..2, Format::default(), "B", None)?;
    let empty = doc.review(cleared.version(), None, ReviewDecision::Accept)?;
    assert_eq!(empty.content_id(), old.content_id());
    assert!(empty.model().revisions(p)?.is_empty());
    assert_eq!(
        doc.undo(empty.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(())
}

fn bookmark(bytes: Range<usize>, key: &str) -> TextReference {
    TextReference {
        bytes,
        kind: ReferenceKind::Bookmark(key.into()),
    }
}

#[test]
fn payment_replacement_preserves_the_reply_anchor_author_and_two_unrelated_revisions() -> Result<()>
{
    use eoc_model::CommentReply;

    let mut model = Model::default();
    let p = paragraph(&mut model, "A:1250.00:B")?;
    let target = paragraph(&mut model, "contract_target")?;
    model.set_paragraph_properties(
        p,
        ParagraphProperties {
            references: vec![bookmark(2..9, "Payment")],
            ..ParagraphProperties::default()
        },
    )?;
    let first = mark(RevisionId::new()?, 0..1, RevisionKind::Insertion);
    let last = mark(RevisionId::new()?, 10..11, RevisionKind::Insertion);
    model.record_revisions(p, vec![first.clone(), last.clone()])?;
    let note = model.record_comment(
        Comment {
            target: CommentTarget::Text {
                paragraph: target,
                bytes: 0.."contract_target".len(),
            },
            author: "A".into(),
            created_unix_ms: 0,
            text: "3".into(),
        },
        CommentThread::default(),
    )?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let reply = CommentReply {
        author: "u1".into(),
        created_unix_ms: 1,
        text: "形式".into(),
        parent: None,
    };
    let mut foreign = Model::default();
    let other = paragraph(&mut foreign, "X")?;
    let missing = foreign.record_comment(
        Comment {
            target: CommentTarget::Text {
                paragraph: other,
                bytes: 0..1,
            },
            ..old.model().comment(note)?.clone()
        },
        CommentThread::default(),
    )?;
    assert_eq!(
        doc.edit(old.version(), |tx| {
            tx.reply_to_comment(missing, reply.clone()).map(|_| ())
        })
        .err(),
        Some(ModelError::MissingComment(missing))
    );
    assert_eq!(doc.snapshot()?.version(), old.version());
    assert!(
        doc.snapshot()?
            .model()
            .comment_thread(note)?
            .replies
            .is_empty()
    );
    assert_eq!(
        doc.undo(old.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    let replied = doc.edit(old.version(), |tx| {
        assert_eq!(tx.reply_to_comment(note, reply.clone())?, 0);
        Ok(())
    })?;
    let changed = doc.track_text(replied.version(), p, 2..9, "1380.50", "u1", Some(2))?;
    assert_eq!(changed.model().comment(note)?, old.model().comment(note)?);
    assert_eq!(changed.model().comment_thread(note)?.replies, [reply]);
    let marks = changed.model().revisions(p)?;
    assert_eq!(marks.len(), 4);
    assert_eq!(marks[0], first);
    assert_eq!(marks[3], last);
    assert_eq!(
        marks[1].kind,
        RevisionKind::Deletion {
            text: "1250.00".into(),
            formats: vec![]
        }
    );
    assert_eq!(marks[2].kind, RevisionKind::Insertion);
    assert!(
        marks[1..3]
            .iter()
            .all(|r| r.author == "u1" && r.created_unix_ms == Some(2))
    );
    let payment = &changed.model().paragraph_properties(p)?.references[0];
    assert_eq!(payment, &bookmark(2..9, "Payment"));
    assert_eq!(&text(&changed, p)?[payment.bytes.clone()], "1380.50");
    let accepted = doc.review(changed.version(), Some(marks[1].id), ReviewDecision::Accept)?;
    let accepted = doc.review(
        accepted.version(),
        Some(marks[2].id),
        ReviewDecision::Accept,
    )?;
    assert_eq!(accepted.model().revisions(p)?, [first, last]);
    assert_eq!(
        accepted.model().paragraph_properties(p)?.references[0],
        *payment
    );
    let undo = doc.undo(accepted.version())?;
    let pending = doc.undo(undo.version())?;
    assert_eq!(pending.content_id(), changed.content_id());
    let rejected = doc.review(pending.version(), None, ReviewDecision::Reject)?;
    assert_eq!(text(&rejected, p)?, ":1250.00:");
    assert_eq!(
        rejected.model().paragraph_properties(p)?.references,
        [bookmark(1..8, "Payment")]
    );
    assert_eq!(
        rejected.model().comment_thread(note)?,
        replied.model().comment_thread(note)?
    );
    let undo = doc.undo(rejected.version())?;
    let original = doc.undo(undo.version())?;
    assert_eq!(original.content_id(), replied.content_id());
    assert_eq!(original.model().revisions(p)?, old.model().revisions(p)?);
    assert_eq!(
        original.model().paragraph_properties(p)?,
        old.model().paragraph_properties(p)?
    );
    Ok(())
}

#[test]
fn replacing_an_entire_bookmark_reverses_atomically_even_at_byte_zero_with_unequal_utf8_lengths()
-> Result<()> {
    for (prefix, value, replacement, suffix) in [
        ("", "1250.00", "甲乙", ""),
        ("a", "甲", "1380.50", "b"),
        ("中", "XY", "甲乙", "Z"),
    ] {
        let mut model = Model::default();
        let p = paragraph(&mut model, &format!("{prefix}{value}{suffix}"))?;
        let start = prefix.len();
        let bytes = start..start + value.len();
        model.set_paragraph_properties(
            p,
            ParagraphProperties {
                references: vec![bookmark(bytes.clone(), "Payment")],
                ..ParagraphProperties::default()
            },
        )?;
        model.set_text_format(p, bytes.clone(), bold())?;
        let doc = Document::new(model)?;
        let old = doc.snapshot()?;
        let changed = doc.track_text(old.version(), p, bytes, replacement, "A", None)?;
        let expected = bookmark(start..start + replacement.len(), "Payment");
        assert_eq!(
            changed
                .model()
                .paragraph_properties(p)?
                .references
                .as_slice(),
            std::slice::from_ref(&expected)
        );
        assert_eq!(&text(&changed, p)?[expected.bytes], replacement);
        for mark in changed.model().revisions(p)? {
            assert_eq!(
                doc.review(changed.version(), Some(mark.id), ReviewDecision::Reject)
                    .err(),
                Some(ModelError::InvalidLocation)
            );
            assert_eq!(doc.snapshot()?.version(), changed.version());
        }
        let restored = doc.review(changed.version(), None, ReviewDecision::Reject)?;
        assert_eq!(text(&restored, p)?, text(&old, p)?);
        assert_eq!(
            restored.model().paragraph_properties(p)?,
            old.model().paragraph_properties(p)?
        );
        assert_eq!(
            restored.model().text_formats(p)?,
            old.model().text_formats(p)?
        );
        let undone = doc.undo(restored.version())?;
        assert_eq!(undone.content_id(), changed.content_id());
        let accepted = doc.review(undone.version(), None, ReviewDecision::Accept)?;
        assert_eq!(
            accepted.model().paragraph_properties(p)?,
            changed.model().paragraph_properties(p)?
        );
        assert_eq!(text(&accepted, p)?, text(&changed, p)?);
        assert!(accepted.model().revisions(p)?.is_empty());
    }
    Ok(())
}

#[test]
fn internal_replacement_keeps_both_enclosing_bookmarks_when_rejecting_in_either_order() -> Result<()>
{
    for first in [0, 1] {
        let mut model = Model::default();
        let p = paragraph(&mut model, "0A甲B1")?;
        let left = mark(RevisionId::new()?, 0..1, RevisionKind::Insertion);
        let right = mark(RevisionId::new()?, 6..7, RevisionKind::Insertion);
        model.record_revisions(p, vec![left.clone(), right.clone()])?;
        model.set_paragraph_properties(
            p,
            ParagraphProperties {
                references: vec![bookmark(0..7, "A"), bookmark(1..6, "Payment")],
                ..ParagraphProperties::default()
            },
        )?;
        let doc = Document::new(model)?;
        let old = doc.snapshot()?;
        let changed = doc.track_text(old.version(), p, 2..5, "1380.50", "u1", None)?;
        assert_eq!(
            changed.model().paragraph_properties(p)?.references,
            [bookmark(0..11, "A"), bookmark(1..10, "Payment")]
        );
        let marks = changed.model().revisions(p)?;
        assert_eq!(marks[0], left);
        assert_eq!(marks[3].id, right.id);
        assert_eq!(marks[3].bytes, 10..11);
        let partial = doc.review(
            changed.version(),
            Some(marks[1 + first].id),
            ReviewDecision::Reject,
        )?;
        let inner = &partial.model().paragraph_properties(p)?.references[1].bytes;
        assert_eq!(
            &text(&partial, p)?[inner.clone()],
            if first == 0 { "A甲1380.50B" } else { "AB" }
        );
        let restored = doc.review(
            partial.version(),
            Some(marks[2 - first].id),
            ReviewDecision::Reject,
        )?;
        assert_eq!(text(&restored, p)?, "0A甲B1");
        assert_eq!(restored.model().revisions(p)?, [left, right]);
        assert_eq!(
            restored.model().paragraph_properties(p)?,
            old.model().paragraph_properties(p)?
        );
    }
    Ok(())
}

#[test]
fn crossing_nested_and_embedded_metadata_are_never_dropped_by_a_bookmarked_replacement()
-> Result<()> {
    use eoc_model::{CharacterStyle, NamedStyle, Style, StyleKind};

    for case in 0..6 {
        let mut model = Model::default();
        let p = paragraph(&mut model, "ABCD")?;
        let mut props = ParagraphProperties {
            references: vec![bookmark(1..3, "Payment")],
            ..ParagraphProperties::default()
        };
        match case {
            0 => {}
            1 => props.references.push(bookmark(2..3, "B")),
            2 => props.references.push(bookmark(2..2, "B")),
            3 => props.controls.push(ContentControl {
                bytes: 1..3,
                tag: "B".into(),
                alias: None,
                lock_content: false,
                lock_control: false,
            }),
            4 => {
                let style = model.insert_named_style(
                    NamedStyle::new("B", StyleKind::Character),
                    Style::default(),
                )?;
                props.characters.push(CharacterStyle { bytes: 1..3, style });
            }
            _ => props.references.push(TextReference {
                bytes: 1..3,
                kind: ReferenceKind::Hyperlink("#B".into()),
            }),
        }
        model.set_paragraph_properties(p, props.clone())?;
        let other = paragraph(&mut model, "X")?;
        let doc = Document::new(model)?;
        let old = doc.snapshot()?;
        let version = old.version();
        for (bytes, value) in [(0..2, "Y"), (2..4, "Y"), (0..4, "Y"), (1..3, "")] {
            assert_eq!(
                doc.track_text(version, p, bytes, value, "A", None).err(),
                Some(ModelError::InvalidLocation)
            );
        }
        if case != 0 {
            assert_eq!(
                doc.track_text(version, p, 1..3, "Y", "A", None).err(),
                Some(ModelError::InvalidLocation)
            );
        }
        assert_eq!(
            doc.track_move(version, p, 1..3, (other, 0), "A", None)
                .err(),
            Some(ModelError::InvalidLocation)
        );
        assert_eq!(
            doc.track_move(version, other, 0..1, (p, 2), "A", None)
                .err(),
            Some(ModelError::InvalidLocation)
        );
        let current = doc.snapshot()?;
        assert_eq!(current.version(), version);
        assert_eq!(current.model().paragraph_properties(p)?, &props);
        assert_eq!(text(&current, p)?, "ABCD");
        assert_eq!(text(&current, other)?, "X");
    }
    Ok(())
}

#[test]
fn a_loaded_bookmark_edge_with_unpaired_or_competing_deletions_is_not_guessed() -> Result<()> {
    for count in [1, 2] {
        let mut model = Model::default();
        let p = paragraph(&mut model, "AXB")?;
        model.set_paragraph_properties(
            p,
            ParagraphProperties {
                references: vec![bookmark(1..2, "Payment")],
                ..ParagraphProperties::default()
            },
        )?;
        let mut marks = Vec::new();
        for _ in 0..count {
            marks.push(mark(
                RevisionId::new()?,
                1..1,
                RevisionKind::Deletion {
                    text: "甲".into(),
                    formats: vec![],
                },
            ));
        }
        if count == 2 {
            marks.push(mark(RevisionId::new()?, 1..2, RevisionKind::Insertion));
        }
        model.record_revisions(p, marks.clone())?;
        let doc = Document::new(model)?;
        let old = doc.snapshot()?;
        if count == 1 {
            assert_eq!(
                doc.track_text(old.version(), p, 1..2, "B", "A", None).err(),
                Some(ModelError::InvalidLocation)
            );
        }
        assert_eq!(
            doc.review(old.version(), None, ReviewDecision::Reject)
                .err(),
            Some(ModelError::InvalidLocation)
        );
        let current = doc.snapshot()?;
        assert_eq!(current.version(), old.version());
        assert_eq!(current.model().revisions(p)?, marks);
        assert_eq!(
            current.model().paragraph_properties(p)?.references,
            [bookmark(1..2, "Payment")]
        );
    }
    Ok(())
}

#[test]
fn selected_marks_are_decided_together_and_leave_older_marks_in_the_same_paragraph() -> Result<()> {
    for (decision, expected) in [(ReviewDecision::Accept, "9"), (ReviewDecision::Reject, "B")] {
        let mut model = Model::default();
        let p = paragraph(&mut model, "AXB")?;
        model.set_paragraph_properties(
            p,
            ParagraphProperties {
                references: vec![bookmark(2..3, "Payment")],
                ..ParagraphProperties::default()
            },
        )?;
        let older = mark(RevisionId::new()?, 1..2, RevisionKind::Insertion);
        model.record_revisions(p, vec![older.clone()])?;
        let doc = Document::new(model)?;
        let edited = doc.track_text(doc.snapshot()?.version(), p, 2..3, "9", "A", None)?;
        let pair: Vec<_> = edited.model().revisions(p)?[1..]
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(pair.len(), 2);
        for refused in [
            vec![],
            vec![RevisionId::new()?],
            vec![pair[0], RevisionId::new()?],
        ] {
            assert_eq!(
                doc.review_selected(edited.version(), &refused, decision)
                    .err(),
                Some(ModelError::InvalidLocation)
            );
            assert_eq!(doc.snapshot()?.version(), edited.version());
        }
        let decided = doc.review_selected(edited.version(), &pair, decision)?;
        assert_eq!(text(&decided, p)?, format!("AX{expected}"));
        assert_eq!(decided.model().revisions(p)?, [older]);
        assert_eq!(
            decided.model().paragraph_properties(p)?.references,
            [bookmark(2..3, "Payment")]
        );
        let undone = doc.undo(decided.version())?;
        assert_eq!(undone.content_id(), edited.content_id());
    }
    Ok(())
}

/// The first paragraph of tests/fixtures/review/format-and-text.docx: bold over "Fi[rs]t", then
/// italic over "o" and the first two letters of the inserted "abc".
fn overlapping() -> Result<(Document, ObjectId, [RevisionId; 4])> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "Fit oabcne")?;
    model.record_text_formats(p, &[run(0..3, bold()), run(4..7, italic())])?;
    let keys = [
        RevisionId::new()?,
        RevisionId::new()?,
        RevisionId::new()?,
        RevisionId::new()?,
    ];
    let removed = RemovedPart {
        revision: keys[1],
        bytes: 0..2,
        previous: Vec::new(),
    };
    let deletion = RevisionKind::Deletion {
        text: "rs".into(),
        formats: vec![run(0..2, bold())],
    };
    model.record_revisions(
        p,
        vec![
            Revision {
                removed: vec![removed],
                ..mark(keys[0], 0..3, RevisionKind::formatting(Vec::new()))
            },
            mark(keys[1], 2..2, deletion),
            mark(keys[2], 4..7, RevisionKind::formatting(Vec::new())),
            mark(keys[3], 5..8, RevisionKind::Insertion),
        ],
    )?;
    Ok((Document::new(model)?, p, keys))
}

#[test]
fn overlapping_changes_are_decided_one_by_one_as_word_does() -> Result<()> {
    use ReviewDecision::{Accept, Reject};
    let (b, i) = (bold(), italic());
    let before = [(0, 0..3), (1, 2..2), (2, 4..7), (3, 5..8)];
    let without = |index: usize| {
        let mut left = before.to_vec();
        left.retain(|(i, _)| *i != index);
        left
    };
    let plain = "Fit oabcne";
    let both = vec![run(0..3, b.clone()), run(4..7, i.clone())];
    for (index, decision, expected, left, formats) in [
        (0, Accept, plain, without(0), both.clone()),
        (1, Accept, plain, without(1), both.clone()),
        (2, Accept, plain, without(2), both.clone()),
        (3, Accept, plain, without(3), both.clone()),
        (0, Reject, plain, without(0), vec![run(4..7, i.clone())]),
        (
            1,
            Reject,
            "First oabcne",
            vec![(0, 0..5), (2, 6..9), (3, 7..10)],
            vec![run(0..5, b.clone()), run(6..9, i.clone())],
        ),
        (2, Reject, plain, without(2), vec![run(0..3, b.clone())]),
        (
            3,
            Reject,
            "Fit one",
            vec![(0, 0..3), (1, 2..2), (2, 4..5)],
            vec![run(0..3, b.clone()), run(4..5, i.clone())],
        ),
    ] {
        let (doc, p, keys) = overlapping()?;
        let start = doc.snapshot()?;
        let next = doc.review(start.version(), Some(keys[index]), decision)?;
        let model = next.model();
        assert_eq!(text(&next, p)?, expected, "{index} {decision:?}");
        assert_eq!(model.text_formats(p)?, formats, "{index} {decision:?}");
        let found: Vec<_> = model
            .revisions(p)?
            .iter()
            .map(|r| {
                (
                    keys.iter().position(|key| *key == r.id).unwrap(),
                    r.bytes.clone(),
                )
            })
            .collect();
        assert_eq!(found, left, "{index} {decision:?}");
        assert_eq!(model.decided_revisions(p)?, [(keys[index], decision)]);
        for revision in model.revisions(p)? {
            match &revision.kind {
                // The deleted text lost its bold together with the text around it.
                RevisionKind::Deletion { formats, .. } => {
                    let gone = index == 0 && decision == Reject;
                    assert_eq!(formats.is_empty(), gone);
                }
                RevisionKind::Formatting { .. } if revision.id == keys[0] => {
                    assert_eq!(revision.removed.len(), usize::from(index != 1));
                }
                _ => {}
            }
        }
        // What is left can still be rejected as a whole.
        let plain = doc.review(next.version(), None, Reject)?;
        assert!(plain.model().revisions(p)?.is_empty());
        let kept = match (index, decision) {
            (1, Accept) => "Fit one",
            (3, Accept) => "First oabcne",
            _ => "First one",
        };
        assert_eq!(text(&plain, p)?, kept);
        let formats = match (index, decision) {
            (0, Accept) => vec![run(0..5, b.clone())],
            (2, Accept) => vec![run(6..7, i.clone())],
            _ => Vec::new(),
        };
        assert_eq!(
            plain.model().text_formats(p)?,
            formats,
            "{index} {decision:?}"
        );
    }
    Ok(())
}

#[test]
fn a_changed_paragraph_and_its_mark_wait_while_text_is_typed() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "AB")?;
    let centred = eoc_model::ParagraphFormat {
        alignment: Some(eoc_model::Alignment::Center),
        ..Default::default()
    };
    model.set_paragraph_format(p, centred)?;
    let mut props = ParagraphProperties {
        mark: bold(),
        ..Default::default()
    };
    props.flow.start = Some(720);
    model.set_paragraph_properties(p, props)?;
    let previous = Box::<PriorParagraph>::default();
    let only_mark = RevisionKind::Formatting {
        previous: Vec::new(),
        mark: Some(italic()),
    };
    let changes = vec![
        mark(
            RevisionId::new()?,
            0..0,
            RevisionKind::Paragraph { previous },
        ),
        mark(RevisionId::new()?, 2..2, only_mark),
    ];
    model.record_revisions(p, changes)?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let typed = doc.edit(start.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(p), &[(0..0, "1"), (2..2, "2")])
    })?;
    let tracked = doc.track_text(typed.version(), p, 4..4, "3", "B", None)?;
    let ranges: Vec<_> = (tracked.model().revisions(p)?.iter())
        .map(|r| r.bytes.clone())
        .collect();
    assert_eq!(ranges, [0..0, 4..5, 5..5]);
    let accepted = doc.review(tracked.version(), None, ReviewDecision::Accept)?;
    assert_eq!(accepted.model().paragraph_format(p)?, centred);
    assert_eq!(accepted.model().paragraph_properties(p)?.mark, bold());
    let undone = doc.undo(accepted.version())?;
    let rejected = doc.review(undone.version(), None, ReviewDecision::Reject)?;
    assert_eq!(text(&rejected, p)?, "1AB2");
    assert_eq!(rejected.model().paragraph_format(p)?, Default::default());
    let props = rejected.model().paragraph_properties(p)?;
    assert_eq!((&props.mark, props.flow.start), (&italic(), None));
    Ok(())
}

#[test]
fn a_typing_run_over_a_mixed_selection_is_one_step_that_undo_takes_back_with_every_id() -> Result<()>
{
    let mut model = Model::default();
    let p = paragraph(&mut model, "one added words fox jumps")?;
    model.record_revisions(
        p,
        vec![Revision {
            author: "F".into(),
            ..mark(RevisionId::new()?, 4..15, RevisionKind::Insertion)
        }],
    )?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let own = doc.track_text(start.version(), p, 16..16, "my ", "m", None)?;
    let before = own.model().revisions(p)?.to_vec();
    assert_eq!(before.len(), 2);
    // From "words" of the other author over the plain space and my text into "fox".
    let mut typing = eoc_model::Typing::default();
    let mut now = own.clone();
    for (bytes, letter) in [(10..20, "x"), (11..11, "y"), (12..12, "z")] {
        now = doc.track_type(now.version(), p, bytes, letter, ("m", None), &mut typing)?;
    }
    assert_eq!(text(&now, p)?, "one added xyzox jumps");
    let list: Vec<_> = (now.model().revisions(p)?.iter())
        .map(|r| (r.bytes.clone(), r.author.as_str(), r.kind.removed_text()))
        .collect();
    assert_eq!(
        list,
        [
            (4..10, "F", None),
            (10..10, "m", Some("words f")),
            (10..13, "m", None),
        ]
    );
    let held = &now.model().revisions(p)?[0].removed;
    assert_eq!((held.len(), held[0].bytes.clone()), (1, 0..5));
    let undone = doc.undo(now.version())?;
    assert_eq!(undone.model().revisions(p)?, before);
    assert_eq!(undone.content_id(), own.content_id());
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.model().revisions(p)?, now.model().revisions(p)?);
    let rejected = doc.review(redone.version(), None, ReviewDecision::Reject)?;
    assert_eq!(text(&rejected, p)?, "one  fox jumps");
    Ok(())
}

#[test]
fn one_pass_over_all_formats_reaches_every_earlier_format_of_a_change() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "ABCD")?;
    let deletion = RevisionId::new()?;
    let part = RemovedPart {
        revision: deletion,
        bytes: 0..2,
        previous: vec![run(0..2, italic())],
    };
    let changed = RevisionKind::Formatting {
        previous: vec![run(0..4, italic())],
        mark: Some(italic()),
    };
    let removed = RevisionKind::Deletion {
        text: "xy".into(),
        formats: vec![run(0..2, italic())],
    };
    model.record_revisions(
        p,
        vec![
            Revision {
                removed: vec![part],
                ..mark(RevisionId::new()?, 0..4, changed)
            },
            mark(deletion, 2..2, removed),
        ],
    )?;
    model.change_formats(|_, format| {
        if *format == italic() {
            *format = bold();
        }
    });
    let changes = model.revisions(p)?;
    assert_eq!(changes.len(), 2);
    for change in changes {
        match &change.kind {
            RevisionKind::Formatting { previous, mark } => {
                assert_eq!(*previous, [run(0..4, bold())]);
                assert_eq!(change.removed[0].previous, [run(0..2, bold())]);
                assert_eq!(*mark, Some(bold()));
            }
            RevisionKind::Deletion { formats, .. } => assert_eq!(*formats, [run(0..2, bold())]),
            other => panic!("{other:?}"),
        }
    }
    Ok(())
}
