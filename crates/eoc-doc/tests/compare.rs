use eoc_doc::{DifferenceKind, ReviewView, Statistics, compare, statistics};
use eoc_model::{
    Cell, CellAddress, CellLayout, Comment, CommentReply, CommentTarget, CommentThread,
    DiagnosticKind, Document, Drawing, EditTarget, Format, Location, Model, ModelError, NamedStyle,
    Note, Object, ObjectId, ParagraphProperties, ReferenceKind, ReviewDecision, Shape, Snapshot,
    Style, StyleKind, Table, TableLayout, TextFormat, TextReference,
};

type Result<T> = std::result::Result<T, ModelError>;

fn paragraph(model: &mut Model, text: &str) -> Result<ObjectId> {
    model.insert(Object::Paragraph(text.into()))
}

fn snapshot(values: &[&str]) -> Result<Snapshot> {
    let mut model = Model::default();
    for value in values {
        paragraph(&mut model, value)?;
    }
    Document::new(model)?.snapshot()
}

fn cell(text: &str) -> Cell {
    Cell {
        text: text.into(),
        ..Cell::default()
    }
}

fn bold() -> Format {
    Format {
        bold: Some(true),
        ..Format::default()
    }
}

fn table(text: &str) -> Table {
    let mut outer = Table::new(2, 3).unwrap();
    outer
        .set(
            0,
            0,
            Cell {
                column_span: 2,
                ..cell("0\nA")
            },
        )
        .unwrap();
    let mut inner = Table::new(1, 1).unwrap();
    inner.set(0, 0, cell(text)).unwrap();
    let mut layout = TableLayout::default();
    layout.cells.insert(
        (0, 0),
        CellLayout {
            nested: vec![(1, inner)],
            ..CellLayout::default()
        },
    );
    outer.set_document_layout(layout).unwrap();
    outer
}

#[test]
fn statistics_count_graphemes_words_and_review_views_without_guessing_pages() -> Result<()> {
    let value = snapshot(&["e\u{301}\t👩‍💻\nA", "", "甲乙"])?;
    assert_eq!(
        statistics(&value, ReviewView::Final, None)?,
        Statistics {
            characters: 6,
            characters_without_spaces: 5,
            words: 4,
            paragraphs: 3,
            pages: None,
        }
    );
    assert_eq!(
        statistics(&value, ReviewView::Original, Some(0)),
        Err(ModelError::InvalidLocation)
    );
    let mut model = Model::default();
    let p = paragraph(&mut model, "X C")?;
    let doc = Document::new(model)?;
    let changed = doc.track_text(doc.snapshot()?.version(), p, 0..2, "A B ", "A", None)?;
    for (view, words) in [
        (ReviewView::Original, 2),
        (ReviewView::Final, 3),
        (ReviewView::Markup, 4),
    ] {
        assert_eq!(
            statistics(&changed, view, Some(8))?,
            Statistics {
                characters: 2 * words - 1,
                characters_without_spaces: words,
                words,
                paragraphs: 1,
                pages: Some(8),
            }
        );
    }
    assert_eq!(doc.snapshot()?.version(), changed.version());
    Ok(())
}

#[test]
fn cell_paragraphs_are_counted_once_alongside_text_boxes_and_notes_but_not_comments() -> Result<()>
{
    let mut model = Model::default();
    model.insert(Object::Table(table("XY")))?;
    model.insert(Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 100,
        height_emu: 50,
        shape: Shape::TextBox("3 4\n5".into()),
    }))?;
    let p = paragraph(&mut model, "6")?;
    model.set_paragraph_properties(
        p,
        ParagraphProperties {
            references: vec![TextReference {
                bytes: 1..1,
                kind: ReferenceKind::Footnote(Note {
                    citation: None,
                    body: "7 8".into(),
                    format: Default::default(),
                }),
            }],
            ..ParagraphProperties::default()
        },
    )?;
    model.record_comment(
        Comment {
            target: CommentTarget::Text {
                paragraph: p,
                bytes: 0..1,
            },
            author: "A".into(),
            text: "9".into(),
            created_unix_ms: 0,
        },
        CommentThread::default(),
    )?;
    let value = Document::new(model)?.snapshot()?;
    assert_eq!(
        statistics(&value, ReviewView::Markup, None)?,
        Statistics {
            characters: 12,
            characters_without_spaces: 10,
            words: 9,
            paragraphs: 11,
            pages: None,
        }
    );
    Ok(())
}

#[test]
fn separate_documents_compare_as_delete_insert_with_two_sided_stops_and_no_source_edits()
-> Result<()> {
    let mut first = Model::default();
    let p = paragraph(&mut first, "a x b")?;
    let doc = Document::new(first)?;
    let old = doc.snapshot()?;
    let new = snapshot(&["a y b"])?;
    let diffs = compare(&old, &new)?;
    assert_eq!(diffs.len(), 2);
    assert_eq!(diffs[0].kind, DifferenceKind::Deletion);
    assert_eq!(diffs[1].kind, DifferenceKind::Insertion);
    let removed = diffs[0].before.as_ref().unwrap();
    let added = diffs[1].after.as_ref().unwrap();
    assert_eq!(removed.text(&old)?, Some("x"));
    assert_eq!(added.text(&new)?, Some("y"));
    assert_eq!(removed.text(&new), Err(ModelError::WrongDocument));
    assert_eq!(diffs[0].after.as_ref().unwrap().text(&new)?, Some(""));
    assert_eq!(diffs[1].before.as_ref().unwrap().text(&old)?, Some(""));
    assert_eq!(doc.snapshot()?.version(), old.version());
    assert!(!doc.is_modified()?);
    assert_eq!(
        doc.undo(old.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    let (start, end) = removed.anchors(&old)?.unwrap();
    let edited = doc.edit(old.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(p), &[(0..0, "甲")])
    })?;
    assert_eq!(
        edited.resolve_utf8(&start)?..edited.resolve_utf8(&end)?,
        5..6
    );
    assert!(matches!(
        removed.text(&edited),
        Err(ModelError::StaleRevision { .. })
    ));
    assert_eq!(removed.text(&old)?, Some("x"));
    assert_eq!(added.text(&new)?, Some("y"));
    Ok(())
}

#[test]
fn disjoint_changes_never_split_combining_or_joined_graphemes() -> Result<()> {
    let before = snapshot(&["Ae\u{301}B👩‍💻C"])?;
    let after = snapshot(&["Ae\u{300}B👩‍🏫C"])?;
    let changes = compare(&before, &after)?;
    assert_eq!(changes.len(), 4);
    for (index, (old, new)) in [("e\u{301}", "e\u{300}"), ("👩‍💻", "👩‍🏫")]
        .into_iter()
        .enumerate()
    {
        let left = changes[2 * index].before.as_ref().unwrap();
        let right = changes[2 * index + 1].after.as_ref().unwrap();
        assert_eq!(left.text(&before)?, Some(old));
        assert_eq!(right.text(&after)?, Some(new));
        assert!(left.anchors(&before)?.is_some());
        assert!(right.anchors(&after)?.is_some());
    }
    Ok(())
}

#[test]
fn formatting_tracks_the_original_cluster_across_insertions_and_imported_subcluster_styles()
-> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "Ae\u{301}B")?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let edited = doc.edit(old.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(p), &[(0..0, "甲")])?;
        tx.set_text_format(p, 4..7, bold())
    })?;
    let changes = compare(&old, &edited)?;
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0].kind, DifferenceKind::Insertion);
    assert_eq!(changes[1].kind, DifferenceKind::Formatting);
    assert_eq!(changes[1].before.as_ref().unwrap().bytes, Some(1..4));
    assert_eq!(changes[1].after.as_ref().unwrap().bytes, Some(4..7));
    let mut other = Model::default();
    let q = paragraph(&mut other, "Ae\u{301}B")?;
    other.record_text_formats(
        q,
        &[TextFormat {
            bytes: 2..4,
            format: bold(),
        }],
    )?;
    let split = Document::new(other)?.snapshot()?;
    let change = compare(&old, &split)?;
    assert_eq!(change.len(), 1);
    assert_eq!(change[0].kind, DifferenceKind::Formatting);
    assert_eq!(change[0].after.as_ref().unwrap().bytes, Some(1..4));
    Ok(())
}

#[test]
fn inserting_an_object_or_moving_it_does_not_rewrite_the_rest_of_the_document() -> Result<()> {
    let old = snapshot(&["A", "B", "C"])?;
    let new = snapshot(&["A", "X", "B", "C"])?;
    let inserted = compare(&old, &new)?;
    assert_eq!(inserted.len(), 1);
    assert!(inserted[0].before.is_none());
    assert_eq!(inserted[0].after.as_ref().unwrap().text(&new)?, Some("X"));
    let deleted = compare(&new, &old)?;
    assert_eq!(deleted.len(), 1);
    assert!(deleted[0].after.is_none());
    assert_eq!(deleted[0].before.as_ref().unwrap().text(&new)?, Some("X"));
    let mut model = Model::default();
    let first = paragraph(&mut model, "A")?;
    paragraph(&mut model, "B")?;
    paragraph(&mut model, "C")?;
    let doc = Document::new(model)?;
    let initial = doc.snapshot()?;
    let moved = doc.edit(initial.version(), |tx| tx.move_to(first, 2))?;
    let changes = compare(&initial, &moved)?;
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, DifferenceKind::Structure);
    assert_eq!(
        changes[0].before.as_ref().unwrap().target,
        EditTarget::Object(first)
    );
    assert_eq!(
        changes[0].after.as_ref().unwrap().target,
        EditTarget::Object(first)
    );
    assert!(compare(&initial, &old)?.is_empty());
    Ok(())
}

#[test]
fn independent_style_and_comment_ids_do_not_create_false_changes_but_reply_state_is_locatable()
-> Result<()> {
    let build = || -> Result<_> {
        let mut model = Model::default();
        let p = paragraph(&mut model, "A甲B")?;
        let style = model.insert_named_style(
            NamedStyle::new("B", StyleKind::Paragraph),
            Style {
                format: bold(),
                ..Style::default()
            },
        )?;
        model.set_style(p, Some(style))?;
        let note = model.record_comment(
            Comment {
                target: CommentTarget::Text {
                    paragraph: p,
                    bytes: 1..4,
                },
                author: "A".into(),
                text: "1".into(),
                created_unix_ms: 0,
            },
            CommentThread::default(),
        )?;
        Ok((Document::new(model)?, note))
    };
    let (first, left_note) = build()?;
    let (doc, right_note) = build()?;
    let before = first.snapshot()?;
    let pending = doc.snapshot()?;
    assert_ne!(left_note, right_note);
    assert!(compare(&before, &pending)?.is_empty());
    let edited = doc.edit(pending.version(), |tx| {
        tx.reply_to_comment(
            right_note,
            CommentReply {
                author: "B".into(),
                created_unix_ms: 1,
                text: "2".into(),
                parent: None,
            },
        )?;
        tx.set_comment_resolved(right_note, true)
    })?;
    let changes = compare(&before, &edited)?;
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, DifferenceKind::Comment);
    let left = changes[0].before.as_ref().unwrap();
    let right = changes[0].after.as_ref().unwrap();
    assert_eq!(left.comment, Some(left_note));
    assert_eq!(right.comment, Some(right_note));
    assert_eq!(left.text(&before)?, Some("甲"));
    assert_eq!(right.text(&edited)?, Some("甲"));
    let (start, end) = right.anchors(&edited)?.unwrap();
    assert_eq!(
        edited.resolve_utf8(&start)?..edited.resolve_utf8(&end)?,
        1..4
    );
    let deleted = doc.edit(edited.version(), |tx| {
        tx.remove_comment(right_note).map(|_| ())
    })?;
    let removed = compare(&edited, &deleted)?;
    assert_eq!(removed.len(), 1);
    assert_eq!(
        removed[0].before.as_ref().unwrap().comment,
        Some(right_note)
    );
    assert!(removed[0].after.is_none());
    Ok(())
}

#[test]
fn accepting_a_mark_changes_review_metadata_without_replacing_text() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "A")?;
    let doc = Document::new(model)?;
    let tracked = doc.track_text(doc.snapshot()?.version(), p, 1..1, "B", "A", None)?;
    let key = tracked.model().revisions(p)?[0].id;
    let accepted = doc.review(tracked.version(), None, ReviewDecision::Accept)?;
    let diffs = compare(&tracked, &accepted)?;
    assert_eq!(diffs.len(), 1);
    assert_eq!(diffs[0].kind, DifferenceKind::Revision);
    let site = diffs[0].before.as_ref().unwrap();
    assert_eq!(site.revision, Some(key));
    assert_eq!(site.text(&tracked)?, Some("B"));
    assert!(diffs[0].after.is_none());
    assert!(compare(&tracked, &doc.undo(accepted.version())?)?.is_empty());
    Ok(())
}

#[test]
fn nested_and_sparse_tables_keep_exact_cell_targets_without_expanding_empty_grids() -> Result<()> {
    let mut model = Model::default();
    let nested = model.insert(Object::Table(table("XY")))?;
    let mut sparse = Table::new(1_048_576, 16_384).unwrap();
    sparse.set(1_048_575, 16_383, cell("A")).unwrap();
    let large = model.insert(Object::Table(sparse))?;
    let target = EditTarget::Cell(CellAddress {
        table: large,
        row: 1_048_575,
        column: 16_383,
    });
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    assert_eq!(
        statistics(&old, ReviewView::Final, None)?.paragraphs,
        17_179_869_184 + 7
    );
    let new = doc.edit(old.version(), |tx| {
        tx.replace(nested, Object::Table(table("X甲")))?;
        tx.replace_utf8(target, &[(0..1, "B")])
    })?;
    let diffs = compare(&old, &new)?;
    assert_eq!(diffs.len(), 4);
    let inner = diffs[1].after.as_ref().unwrap();
    assert_eq!(
        inner.target,
        EditTarget::Cell(CellAddress {
            table: nested,
            row: 0,
            column: 0
        })
    );
    assert_eq!(inner.nested, [(0, 0, 0)]);
    assert_eq!(inner.text(&new)?, Some("甲"));
    assert!(inner.anchors(&new)?.is_none());
    let last = diffs[3].after.as_ref().unwrap();
    assert_eq!(last.target, target);
    assert_eq!(last.text(&new)?, Some("B"));
    assert!(last.anchors(&new)?.is_some());
    Ok(())
}

#[test]
fn large_repeated_paragraphs_keep_a_shared_middle_and_an_isolated_inserted_block() -> Result<()> {
    let middle = "AB".repeat(80_000);
    let a = format!("0{middle}1");
    let b = format!("2{middle}3");
    let left = snapshot(&[&a])?;
    let right = snapshot(&[&b])?;
    let diffs = compare(&left, &right)?;
    assert_eq!(diffs.len(), 4);
    assert_eq!(diffs[0].before.as_ref().unwrap().text(&left)?, Some("0"));
    assert_eq!(diffs[3].after.as_ref().unwrap().text(&right)?, Some("3"));
    let old = vec!["A"; 10_000];
    let mut new = old.clone();
    new.insert(5_000, "B");
    let changes = compare(&snapshot(&old)?, &snapshot(&new)?)?;
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, DifferenceKind::Insertion);
    Ok(())
}

#[test]
fn incomplete_inputs_block_statistics_and_both_directions_of_comparison() -> Result<()> {
    let mut model = Model::default();
    paragraph(&mut model, "A")?;
    model.report(DiagnosticKind::Loading, Location::Document)?;
    let loading = Document::new(model)?.snapshot()?;
    let full = snapshot(&["A"])?;
    assert!(statistics(&loading, ReviewView::Final, None).is_err());
    assert!(compare(&loading, &full).is_err());
    assert!(compare(&full, &loading).is_err());
    Ok(())
}
