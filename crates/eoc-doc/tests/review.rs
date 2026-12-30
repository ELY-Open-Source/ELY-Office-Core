use std::ops::Range;

use eoc_doc::{ReviewSpan, ReviewText, ReviewView, review_text};
use eoc_model::{
    Affinity, Document, Format, Model, ModelError, Object, ReviewDecision, RevisionId, TextFormat,
};

type Result<T> = std::result::Result<T, ModelError>;

fn run(bytes: Range<usize>, format: Format) -> TextFormat {
    TextFormat { bytes, format }
}

fn span(bytes: Range<usize>, source: Range<usize>, revision: Option<RevisionId>) -> ReviewSpan {
    ReviewSpan {
        bytes,
        source,
        revision,
    }
}

#[test]
fn replacement_projects_deleted_and_inserted_text_and_maps_both_sides_of_hidden_ranges()
-> Result<()> {
    let mut model = Model::default();
    let p = model.insert(Object::Paragraph("A甲B".into()))?;
    let bold = Format {
        bold: Some(true),
        ..Format::default()
    };
    model.set_text_format(p, 1..4, bold.clone())?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let pending = doc.track_text(old.version(), p, 1..4, "XY", "A", Some(12))?;
    let marks = pending.model().revisions(p)?;
    let deletion = Some(marks[0].id);
    let insertion = Some(marks[1].id);
    let original = review_text(pending.model(), p, ReviewView::Original)?;
    assert_eq!(original.text, "A甲B");
    assert_eq!(original.formats, old.model().text_formats(p)?);
    assert_eq!(
        original.spans,
        [
            span(0..1, 0..1, None),
            span(1..4, 1..1, deletion),
            span(4..4, 1..3, insertion),
            span(4..5, 3..4, None),
        ]
    );
    assert_eq!(original.source_byte(4, Affinity::Before)?, 1);
    assert_eq!(original.source_byte(4, Affinity::After)?, 3);
    assert_eq!(
        original.source_byte(2, Affinity::Before),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(
        original.source_byte(6, Affinity::After),
        Err(ModelError::InvalidLocation)
    );
    let final_text = review_text(pending.model(), p, ReviewView::Final)?;
    assert_eq!(final_text.text, "AXYB");
    assert_eq!(final_text.formats, pending.model().text_formats(p)?);
    assert_eq!(final_text.spans[1], span(1..1, 1..1, deletion));
    assert_eq!(final_text.spans[2], span(1..3, 1..3, insertion));
    let markup = review_text(pending.model(), p, ReviewView::Markup)?;
    assert_eq!(markup.text, "A甲XYB");
    assert_eq!(markup.formats, [run(1..6, bold)]);
    assert_eq!(markup.spans[1], span(1..4, 1..1, deletion));
    assert_eq!(markup.spans[2], span(4..6, 1..3, insertion));
    assert_eq!(markup.source_byte(5, Affinity::After)?, 2);
    assert_eq!(doc.snapshot()?.version(), pending.version());
    Ok(())
}

#[test]
fn formatting_projection_clips_current_runs_and_restores_imported_splits_inside_a_cluster()
-> Result<()> {
    let mut model = Model::default();
    let p = model.insert(Object::Paragraph("Ae\u{301}B".into()))?;
    let italic = Format {
        italic: Some(true),
        ..Format::default()
    };
    let color = Format {
        color_rgb: Some([1, 2, 3]),
        ..Format::default()
    };
    model.record_text_formats(p, &[run(0..2, italic.clone()), run(2..5, color.clone())])?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let next = doc.track_format(old.version(), p, 1..4, Format::default(), "B", None)?;
    let original = review_text(next.model(), p, ReviewView::Original)?;
    let final_text = review_text(next.model(), p, ReviewView::Final)?;
    let markup = review_text(next.model(), p, ReviewView::Markup)?;
    assert_eq!(original.formats, old.model().text_formats(p)?);
    assert_eq!(original.text, final_text.text);
    assert_eq!(markup.text, final_text.text);
    assert_eq!(markup.formats, [run(0..1, italic), run(4..5, color)]);
    assert_eq!(markup.formats, final_text.formats);
    let key = next.model().revisions(p)?[0].id;
    assert_eq!(markup.spans[1], span(1..4, 1..4, Some(key)));
    let restored = doc.review(next.version(), Some(key), ReviewDecision::Reject)?;
    let explicit = review_text(restored.model(), p, ReviewView::Final)?;
    assert_eq!(original.text, explicit.text);
    assert_eq!(original.formats, explicit.formats);
    assert_eq!(explicit.spans, [span(0..5, 0..5, None)]);
    Ok(())
}

#[test]
fn cross_paragraph_move_shares_one_id_in_both_views_even_when_a_paragraph_is_empty() -> Result<()> {
    let mut model = Model::default();
    let source = model.insert(Object::Paragraph("甲X".into()))?;
    let target = model.insert(Object::Paragraph(String::new()))?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let moved = doc.track_move(old.version(), source, 0..4, (target, 0), "B", None)?;
    let key = Some(moved.model().revisions(source)?[0].id);
    let old_source = review_text(moved.model(), source, ReviewView::Original)?;
    let old_target = review_text(moved.model(), target, ReviewView::Original)?;
    assert_eq!(old_source.text, "甲X");
    assert_eq!(old_source.source_byte(3, Affinity::After)?, 0);
    assert_eq!(old_source.spans, [span(0..4, 0..0, key)]);
    assert!(old_target.text.is_empty());
    assert_eq!(old_target.spans, [span(0..0, 0..4, key)]);
    assert_eq!(old_target.source_byte(0, Affinity::Before)?, 0);
    assert_eq!(old_target.source_byte(0, Affinity::After)?, 4);
    let final_source = review_text(moved.model(), source, ReviewView::Final)?;
    let final_target = review_text(moved.model(), target, ReviewView::Final)?;
    assert!(final_source.text.is_empty());
    assert_eq!(final_source.spans, [span(0..0, 0..0, key)]);
    assert_eq!(final_target.text, "甲X");
    assert_eq!(final_target.spans, [span(0..4, 0..4, key)]);
    assert_eq!(
        review_text(moved.model(), source, ReviewView::Markup)?,
        old_source
    );
    assert_eq!(
        review_text(moved.model(), target, ReviewView::Markup)?,
        final_target
    );
    assert_eq!(
        review_text(old.model(), target, ReviewView::Markup)?,
        ReviewText::default()
    );
    assert_eq!(ReviewText::default().source_byte(0, Affinity::After)?, 0);
    Ok(())
}

#[test]
fn original_projection_equals_bulk_rejection_for_multiple_replacements_moves_and_format_changes()
-> Result<()> {
    let mut model = Model::default();
    let p = model.insert(Object::Paragraph("0123456789".into()))?;
    let q = model.insert(Object::Paragraph("AB".into()))?;
    let bold = Format {
        bold: Some(true),
        ..Format::default()
    };
    model.set_text_format(p, 1..7, bold.clone())?;
    model.set_text_format(q, 0..2, bold.clone())?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let a = doc.track_text(old.version(), p, 1..3, "甲", "A", None)?;
    let b = doc.track_text(a.version(), p, 5..6, "", "A", None)?;
    let c = doc.track_move(b.version(), p, 6..8, (q, 1), "B", None)?;
    let d = doc.track_format(c.version(), p, 7..8, bold, "B", None)?;
    let restored = doc.review(d.version(), None, ReviewDecision::Reject)?;
    for id in [p, q] {
        let original = review_text(d.model(), id, ReviewView::Original)?;
        let expected = review_text(old.model(), id, ReviewView::Final)?;
        assert_eq!(original.text, expected.text);
        assert_eq!(original.formats, expected.formats);
        assert_eq!(
            review_text(restored.model(), id, ReviewView::Markup)?,
            expected
        );
    }
    Ok(())
}
