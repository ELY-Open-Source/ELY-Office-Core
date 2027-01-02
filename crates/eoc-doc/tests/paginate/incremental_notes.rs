use super::*;
use eoc_doc::Pagination;
use eoc_model::{EditTarget, EndnotePosition, Note, Snapshot};

fn compare(
    engine: &mut Pagination,
    faces: &mut Fonts,
    snapshot: &Snapshot,
    opts: &PrintOptions,
) -> Result<Vec<OutputPage>> {
    let full = paginate(snapshot, &mut fonts(), opts)?;
    let total = full.len() as u32;
    for target in [1, 5.min(total)] {
        let partial = engine.through(snapshot, faces, opts, target)?;
        assert_eq!(partial, engine.progress());
        assert!(partial.confirmed >= target && partial.confirmed <= total);
        for physical in 1..=partial.confirmed {
            assert_eq!(
                engine.page(snapshot, physical)?,
                &full[physical as usize - 1]
            );
        }
        if let Some(complete) = partial.total {
            assert_eq!(complete, total);
            assert_eq!(partial.confirmed, total);
        } else {
            assert_eq!(
                engine.complete(snapshot, faces, opts),
                Err(PaginationError::IncompleteLayout)
            );
            assert_eq!(
                engine.page(snapshot, partial.confirmed + 1),
                Err(PaginationError::UnconfirmedPage(partial.confirmed + 1))
            );
        }
    }
    let actual = engine.finish(snapshot, faces, opts)?;
    assert_eq!(actual.len(), full.len());
    for (page, expected) in actual.iter().zip(&full) {
        assert_eq!(page, expected);
    }
    let progress = engine.progress();
    assert_eq!(progress.confirmed, total);
    assert_eq!(progress.total, Some(total));
    Ok(full)
}

fn history(
    doc: &Document,
    before: &Snapshot,
    edited: &Snapshot,
    opts: &PrintOptions,
) -> Result<(Vec<OutputPage>, Vec<OutputPage>)> {
    let mut engine = Pagination::default();
    let mut faces = fonts();
    let original = compare(&mut engine, &mut faces, before, opts)?;
    let changed = compare(&mut engine, &mut faces, edited, opts)?;
    assert_ne!(changed, original);
    assert!(engine.progress().reused_prefix > 0);
    assert_eq!(
        engine.progress().previous_total,
        Some(original.len() as u32)
    );
    let undone = doc.undo(edited.version())?;
    assert_eq!(compare(&mut engine, &mut faces, &undone, opts)?, original);
    let restored = doc.redo(undone.version())?;
    assert_eq!(compare(&mut engine, &mut faces, &restored, opts)?, changed);
    Ok((original, changed))
}

fn prefix() -> Result<Model> {
    let mut model = Model::default();
    for digit in ["1", "2", "3", "4"] {
        paragraph(&mut model, digit, section(4, 3000))?;
    }
    Ok(model)
}

fn columns(rows: u32) -> Section {
    let mut paper = section(rows, 3000);
    paper.columns = vec![
        Column {
            width: 1400,
            gap_after: 200,
        },
        Column {
            width: 1400,
            gap_after: 0,
        },
    ];
    paper
}

fn no_balance(model: &mut Model) -> Result<()> {
    let mut settings = WordSettings::default();
    settings
        .compatibility
        .insert("noColumnBalance".into(), true);
    model.set_word_settings(settings)?;
    Ok(())
}

fn note(at: usize, body: &str, foot: bool) -> TextReference {
    let item = Note {
        citation: None,
        body: body.into(),
        format: Default::default(),
    };
    TextReference {
        bytes: at..at,
        kind: if foot {
            ReferenceKind::Footnote(item)
        } else {
            ReferenceKind::Endnote(item)
        },
    }
}

#[test]
fn shared_footnote_continuations_reflow_after_both_body_columns_and_survive_history() -> Result<()>
{
    let mut model = prefix()?;
    no_balance(&mut model)?;
    let mut paper = columns(4);
    paper.notes.footnote_columns = Some(1);
    let p = paragraph(&mut model, "A\nB\nC\nD", paper)?;
    let mut props = model.paragraph_properties(p)?.clone();
    props.breaks.push((3, Break::Column));
    props.references.push(note(3, "F\nG\nH", true));
    model.set_paragraph_properties(p, props.clone())?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    props.references[0] = note(3, "F\nG\nH\nI\nJ\nK\nL", true);
    let edited = doc.edit(before.version(), |tx| tx.set_paragraph_properties(p, props))?;
    let (original, changed) = history(&doc, &before, &edited, &options())?;
    assert_eq!(original.len(), 6);
    assert!(changed.len() > original.len());
    assert_eq!(changed[4].lines[4].x, MARGIN + 1600 * EMU_PER_TWIP);
    assert_eq!(changed[5].rects[0].width, 3000 * EMU_PER_TWIP);
    assert!(printed(&changed, p).ends_with("1 F\nG\nH\nI\nJ\nK\nL"));
    Ok(())
}

#[test]
fn unchanged_citations_do_not_splice_old_document_endnotes_across_matching_pages() -> Result<()> {
    let mut model = prefix()?;
    no_balance(&mut model)?;
    let mut paper = section(1, 3000);
    paper.notes.endnote_position = Some(EndnotePosition::DocumentEnd);
    let p = paragraph(&mut model, "A", paper)?;
    let mut props = model.paragraph_properties(p)?.clone();
    props.references.push(note(1, "E\nF\nG\nH\nI", false));
    model.set_paragraph_properties(p, props.clone())?;
    for text in ["B", "C", "D", "E", "F", "G"] {
        model.insert(Object::Paragraph(text.into()))?;
    }
    let mut last = columns(4);
    last.notes.endnote_position = Some(EndnotePosition::DocumentEnd);
    paragraph(&mut model, "Z", last)?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    props.references[0] = note(1, "E\nF\nG\nH\nX", false);
    let edited = doc.edit(before.version(), |tx| tx.set_paragraph_properties(p, props))?;
    let (original, changed) = history(&doc, &before, &edited, &options())?;
    assert_eq!(original.len(), changed.len());
    assert!(printed(&original, p).ends_with("E\nF\nG\nH\nI"));
    assert!(printed(&changed, p).ends_with("E\nF\nG\nH\nX"));
    assert!(
        changed
            .iter()
            .flat_map(|page| &page.lines)
            .any(|line| line.object == p && line.x == MARGIN + 1600 * EMU_PER_TWIP)
    );
    Ok(())
}

#[test]
fn enlarging_the_kept_follower_moves_its_predecessor_and_footnote_from_the_previous_sheet()
-> Result<()> {
    let mut model = prefix()?;
    paragraph(&mut model, "A\nB", section(6, 3000))?;
    let prior = model.insert(Object::Paragraph("C".into()))?;
    let mut props = model.paragraph_properties(prior)?.clone();
    props.flow.keep_next = Some(true);
    props.references.push(note(1, "F", true));
    model.set_paragraph_properties(prior, props)?;
    let next = model.insert(Object::Paragraph("D".into()))?;
    properties(
        &mut model,
        next,
        ParagraphFlow {
            keep_lines: Some(true),
            ..ParagraphFlow::default()
        },
    )?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let edited = doc.edit(before.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(next), &[(1..1, "\nE\nG")])
    })?;
    let (original, changed) = history(&doc, &before, &edited, &options())?;
    assert_eq!((original.len(), changed.len()), (5, 6));
    assert_eq!(original[4].rects.len(), 1);
    assert!(changed[4].rects.is_empty());
    assert_eq!(changed[5].lines[0].object, prior);
    assert_eq!(changed[5].rects.len(), 1);
    assert_eq!(printed(&changed[5..], prior), "C11 F");
    assert_eq!(printed(&changed[5..], next), "D\nE\nG");
    Ok(())
}

#[test]
fn continuous_balanced_columns_resize_the_rule_and_the_tail_on_the_shared_page() -> Result<()> {
    let mut model = prefix()?;
    let first = paragraph(&mut model, "A", section(8, 3000))?;
    let mut paper = columns(8);
    paper.start = SectionBreak::Continuous;
    paper.separator = true;
    let middle = paragraph(&mut model, "B\nC\nD\nE", paper)?;
    let mut tail = section(8, 3000);
    tail.start = SectionBreak::Continuous;
    let last = paragraph(&mut model, "F", tail)?;
    paragraph(&mut model, "G", section(4, 3000))?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let edited = doc.edit(before.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(middle), &[(7..7, "\nH\nI")])
    })?;
    let (original, changed) = history(&doc, &before, &edited, &options())?;
    for (page, rows) in [(&original[4], 2), (&changed[4], 3)] {
        assert_eq!(page.section, Some(first));
        assert_eq!(page.rects.len(), 1);
        assert_eq!(page.rects[0].y, MARGIN + ROW);
        assert_eq!(page.rects[0].height, rows * ROW);
        let tail = page.lines.last().unwrap();
        assert_eq!(tail.object, last);
        assert_eq!(tail.baseline, MARGIN + (1 + rows) * ROW + ASCENT);
        assert!(
            page.flow
                .iter()
                .any(|line| line.section == Some(middle) && line.column == 1)
        );
    }
    Ok(())
}

/// What follows the columns decides whether they end level, so a change there lays them out again.
#[test]
fn a_changed_start_of_the_next_section_levels_the_columns_before_it() -> Result<()> {
    let mut model = prefix()?;
    model.set_word_settings(WordSettings::default())?;
    let text = paragraph(&mut model, "B\nC\nD\nE", columns(8))?;
    let mut tail = section(8, 3000);
    tail.start = SectionBreak::NextPage;
    let last = paragraph(&mut model, "F", tail.clone())?;
    tail.start = SectionBreak::Continuous;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let edited = doc.edit(before.version(), |tx| {
        let mut props = tx.model().paragraph_properties(last)?.clone();
        props.section = Some(Box::new(tail));
        tx.set_paragraph_properties(last, props)
    })?;
    let (original, changed) = history(&doc, &before, &edited, &options())?;
    for (pages, left) in [(&original, 4), (&changed, 2)] {
        let lines = pages[4].lines.iter().filter(|line| line.object == text);
        assert_eq!(lines.filter(|line| line.x == MARGIN).count(), left);
    }
    Ok(())
}

#[test]
fn growing_the_final_column_group_keeps_full_pages_and_rebalances_the_last_sheet() -> Result<()> {
    let mut model = prefix()?;
    let value = "A\nB\nC\nD\nE\nF\nG\nH\nI\nJ\nK\nL\nM";
    let p = paragraph(&mut model, value, columns(4))?;
    properties(
        &mut model,
        p,
        ParagraphFlow {
            widow_control: Some(false),
            ..ParagraphFlow::default()
        },
    )?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let edited = doc.edit(before.version(), |tx| {
        tx.replace_utf8(
            EditTarget::Object(p),
            &[(value.len()..value.len(), "\nN\nO")],
        )
    })?;
    let (original, changed) = history(&doc, &before, &edited, &options())?;
    for (pages, remaining) in [(&original, 5usize), (&changed, 7usize)] {
        assert_eq!(pages.len(), 6);
        assert_eq!(pages[4].lines.len(), 8);
        assert_eq!(pages[4].lines[4].x, MARGIN + 1600 * EMU_PER_TWIP);
        assert_eq!(pages[5].lines.len(), remaining);
        assert_eq!(
            pages[5]
                .lines
                .iter()
                .take_while(|line| line.x == MARGIN)
                .count(),
            remaining.div_ceil(2)
        );
    }
    assert_eq!(printed(&changed, p), format!("{value}\nN\nO"));
    Ok(())
}

#[test]
fn floating_picture_reanchoring_updates_both_exclusion_areas_in_both_directions() -> Result<()> {
    let mut model = prefix()?;
    let old = paragraph(&mut model, "A", section(3, 3000))?;
    for value in ["B", "C"] {
        paragraph(&mut model, value, section(3, 3000))?;
    }
    let new = paragraph(&mut model, "D", section(3, 3000))?;
    for value in ["E", "F", "G"] {
        paragraph(&mut model, value, section(3, 3000))?;
    }
    let image = model.insert(Object::Drawing(picture()))?;
    model.set_picture_layout(
        image,
        PictureLayout {
            wrap: WrapMode::Square,
            horizontal: HorizontalOrigin::Column,
            vertical: VerticalOrigin::Paragraph,
            ..PictureLayout::default()
        },
    )?;
    model.set_picture_anchor(image, old, 0)?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let edited = doc.edit(before.version(), |tx| tx.set_picture_anchor(image, new, 0))?;
    let (original, changed) = history(&doc, &before, &edited, &options())?;
    for (pages, occupied, clear) in [(&original, 4, 7), (&changed, 7, 4)] {
        assert_eq!(pages[occupied].images.len(), 1);
        assert_eq!(pages[occupied].images[0].object, image);
        assert_eq!(pages[occupied].lines[0].x, MARGIN + ROW);
        assert!(pages[clear].images.is_empty());
        assert_eq!(pages[clear].lines[0].x, MARGIN);
        assert_eq!(pages.iter().map(|page| page.images.len()).sum::<usize>(), 1);
    }
    Ok(())
}

#[test]
fn comment_switching_and_replies_recompute_the_margin_and_stacked_anchor_rectangles() -> Result<()>
{
    let mut model = prefix()?;
    let p = paragraph(&mut model, &"A".repeat(18), section(6, 3000))?;
    let id = model.record_comment(
        Comment {
            target: CommentTarget::Text {
                paragraph: p,
                bytes: 17..18,
            },
            author: "A".into(),
            created_unix_ms: 0,
            text: "C".into(),
        },
        CommentThread::default(),
    )?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let edited = doc.edit(before.version(), |tx| {
        tx.reply_to_comment(
            id,
            CommentReply {
                author: "B".into(),
                created_unix_ms: 1,
                text: "R".into(),
                parent: None,
            },
        )?;
        Ok(())
    })?;
    let mut visible = options();
    visible.comments = true;
    let (original, changed) = history(&doc, &before, &edited, &visible)?;
    assert_eq!(original[4].balloons.len(), 1);
    assert_eq!(changed[4].balloons.len(), 2);
    let root = &changed[4].balloons[0];
    let reply = &changed[4].balloons[1];
    assert_eq!((root.comment, root.reply, root.anchor_page), (id, None, 5));
    assert_eq!(
        (reply.comment, reply.reply, reply.anchor_page),
        (id, Some(0), 5)
    );
    assert!(root.bounds.bottom <= reply.bounds.top);
    let mut engine = Pagination::default();
    let mut faces = fonts();
    let restored = doc.snapshot()?;
    let plain = compare(&mut engine, &mut faces, &restored, &options())?;
    assert!(plain[4].review_area.is_none() && plain[4].balloons.is_empty());
    assert_eq!(
        compare(&mut engine, &mut faces, &restored, &visible)?,
        changed
    );
    assert_eq!(
        compare(&mut engine, &mut faces, &restored, &options())?,
        plain
    );
    Ok(())
}

#[test]
fn editing_beyond_an_unfinished_viewport_keeps_the_prior_endnote_queue_exactly_once() -> Result<()>
{
    let mut model = prefix()?;
    let mut paper = section(2, 3000);
    paper.notes.endnote_position = Some(EndnotePosition::DocumentEnd);
    let a = paragraph(&mut model, "A", paper)?;
    let mut props = model.paragraph_properties(a)?.clone();
    props.references.push(note(1, "F", false));
    model.set_paragraph_properties(a, props)?;
    for value in ["B", "C", "D", "E", "F", "G", "H"] {
        model.insert(Object::Paragraph(value.into()))?;
    }
    let i = model.insert(Object::Paragraph("I".into()))?;
    for value in ["J", "K", "L"] {
        model.insert(Object::Paragraph(value.into()))?;
    }
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let mut pager = Pagination::default();
    let mut faces = fonts();
    let opts = options();
    let status = pager.through(&before, &mut faces, &opts, 5)?;
    assert_eq!(status.total, None);
    assert!((5..9).contains(&status.confirmed));
    let original = paginate(&before, &mut fonts(), &opts)?;
    for physical in 1..=status.confirmed {
        assert_eq!(
            pager.page(&before, physical)?,
            &original[physical as usize - 1]
        );
    }
    let edited = doc.edit(before.version(), |tx| {
        let mut props = tx.model().paragraph_properties(i)?.clone();
        props.references.push(note(1, "G", false));
        tx.set_paragraph_properties(i, props)
    })?;
    let updated = compare(&mut pager, &mut faces, &edited, &opts)?;
    assert!(pager.progress().reused_prefix > 0);
    assert_eq!(printed(&updated, a), "A11 F");
    assert_eq!(printed(&updated, i), "I22 G");
    let undone = doc.undo(edited.version())?;
    assert_eq!(compare(&mut pager, &mut faces, &undone, &opts)?, original);
    let restored = doc.redo(undone.version())?;
    assert_eq!(compare(&mut pager, &mut faces, &restored, &opts)?, updated);
    Ok(())
}
