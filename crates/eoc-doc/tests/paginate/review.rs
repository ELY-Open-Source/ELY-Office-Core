use super::*;
use eoc_doc::{OverflowCause, PrintedBalloon};
use eoc_model::{CellAddress, CharacterStyle, CommentId};

fn hidden(value: bool) -> Format {
    Format {
        hidden: Some(value),
        ..Format::default()
    }
}

fn comment(model: &mut Model, target: CommentTarget, text: &str, reply: bool) -> Result<CommentId> {
    let replies = if reply {
        vec![CommentReply {
            author: "B".into(),
            text: "R".into(),
            created_unix_ms: 1,
            parent: None,
        }]
    } else {
        Vec::new()
    };
    Ok(model.record_comment(
        Comment {
            target,
            author: "A".into(),
            text: text.into(),
            created_unix_ms: 0,
        },
        CommentThread {
            resolved: false,
            replies,
        },
    )?)
}

fn balloon_text(page: &OutputPage, balloon: &PrintedBalloon) -> String {
    let area = page.review_area.unwrap();
    let bounds = balloon.bounds;
    assert!(area.left <= bounds.left && bounds.right <= area.right);
    assert!(area.top <= bounds.top && bounds.bottom <= area.bottom);
    assert!(bounds.left < bounds.right && bounds.top < bounds.bottom);
    assert!(page.rects.iter().any(|r| {
        r.x == bounds.left
            && r.y == bounds.top
            && r.width == bounds.right - bounds.left
            && r.height == bounds.bottom - bounds.top
    }));
    let mut value = String::new();
    for line in &page.lines[balloon.lines.clone()] {
        let top = line.baseline - line.line.ascent;
        assert!(line.source.is_none() && line.revision.is_none() && !line.repeated);
        assert!(bounds.left <= line.x && line.x + line.line.advance <= bounds.right);
        assert!(bounds.top <= top && top + line.line.thickness <= bounds.bottom);
        value.push_str(&line.text[line.line.bytes.clone()]);
    }
    value
}

#[test]
fn hidden_source_ranges_remove_page_breaks_and_do_not_escape_through_running_references()
-> Result<()> {
    let mut model = Model::default();
    let text = "A中\nB";
    let id = model.insert(Object::Paragraph(text.into()))?;
    let mut paper = section(4, 3000);
    paper.header.odd = Some(vec![HeaderRun::Field(Field::Reference("K".into()))]);
    model.set_paragraph_properties(
        id,
        ParagraphProperties {
            section: Some(Box::new(paper)),
            breaks: vec![(4, Break::Page)],
            references: vec![TextReference {
                bytes: 0..4,
                kind: ReferenceKind::Bookmark("K".into()),
            }],
            ..ParagraphProperties::default()
        },
    )?;
    model.set_text_format(id, 1..5, hidden(true))?;
    let doc = Document::new(model)?;
    let snapshot = doc.snapshot()?;
    let mut fonts = fonts();
    let mut opts = options();
    let pages = paginate(&snapshot, &mut fonts, &opts)?;
    assert_eq!(pages.len(), 1);
    let lines = &pages[0].lines;
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0].source, Some(0..1));
    assert_eq!(lines[1].source, Some(5..6));
    assert_eq!(lines[0].baseline, lines[1].baseline);
    assert_eq!(lines[0].text.as_ref(), "AB");
    assert_eq!(lines[2].text.as_ref(), "A");
    assert!(lines[2].source.is_none() && lines[2].baseline < MARGIN);
    mapping(&pages, id, text);

    opts.show_hidden = true;
    let shown = paginate(&snapshot, &mut fonts, &opts)?;
    assert_eq!(shown.len(), 2);
    assert_eq!(shown[1].lines[0].source, Some(5..6));
    assert!(
        shown
            .iter()
            .all(|p| p.lines.last().unwrap().text.as_ref() == "A中")
    );
    mapping(&shown, id, text);
    opts.show_hidden = false;
    let restored = paginate(&snapshot, &mut fonts, &opts)?;
    assert_eq!(printed(&restored, id), printed(&pages, id));
    assert_eq!(doc.snapshot()?.version(), snapshot.version());
    Ok(())
}

#[test]
fn original_formatting_resolves_named_hidden_runs_and_explicit_visibility_again() -> Result<()> {
    let mut model = Model::default();
    let character = model.insert_style(Style {
        parent: None,
        format: hidden(true),
    })?;
    let id = paragraph(&mut model, "ABCD", section(4, 3000))?;
    let mut props = model.paragraph_properties(id)?.clone();
    props.characters.push(CharacterStyle {
        bytes: 1..3,
        style: character,
    });
    model.set_paragraph_properties(id, props)?;
    model.set_text_format(id, 2..3, hidden(false))?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let changed = doc.track_format(old.version(), id, 1..2, hidden(false), "A", None)?;
    let revision = changed.model().revisions(id)?[0].id;
    let mut fonts = fonts();
    let mut opts = options();
    assert_eq!(printed(&paginate(&old, &mut fonts, &opts)?, id), "ACD");
    assert_eq!(printed(&paginate(&changed, &mut fonts, &opts)?, id), "ABCD");
    opts.review = ReviewView::Original;
    let original = paginate(&changed, &mut fonts, &opts)?;
    assert_eq!(printed(&original, id), "ACD");
    mapping(&original, id, "ABCD");
    opts.print_revisions = true;
    assert_eq!(opts.review_view(), ReviewView::Markup);
    let marked = paginate(&changed, &mut fonts, &opts)?;
    assert_eq!(printed(&marked, id), "ABCD");
    let line = marked[0]
        .lines
        .iter()
        .find(|l| l.revision == Some(revision))
        .unwrap();
    assert_eq!(line.source, Some(1..2));
    let area = marked[0].review_area.unwrap();
    assert!(marked[0].rects.iter().any(|r| {
        r.x >= area.left
            && r.x + r.width <= area.right
            && r.height == line.line.thickness
            && r.y == line.baseline - line.line.ascent
    }));
    assert_eq!(opts.review, ReviewView::Original);
    assert_eq!(doc.snapshot()?.version(), changed.version());
    Ok(())
}

#[test]
fn paired_moves_identify_the_same_revision_in_both_margins_and_only_map_live_bytes() -> Result<()> {
    let mut model = Model::default();
    let a = paragraph(&mut model, "A中B", section(6, 3000))?;
    let b = model.insert(Object::Paragraph("CD".into()))?;
    let doc = Document::new(model)?;
    let moved = doc.track_move(doc.snapshot()?.version(), a, 1..4, (b, 1), "A", None)?;
    let key = moved.model().revisions(a)?[0].id;
    let mut fonts = fonts();
    let mut opts = options();
    let final_view = paginate(&moved, &mut fonts, &opts)?;
    assert_eq!(printed(&final_view, a), "AB");
    assert_eq!(printed(&final_view, b), "C中D");
    assert!(final_view[0].rects.is_empty() && final_view[0].review_area.is_none());
    opts.review = ReviewView::Original;
    let original = paginate(&moved, &mut fonts, &opts)?;
    assert_eq!(printed(&original, a), "A中B");
    assert_eq!(printed(&original, b), "CD");
    assert!(original[0].rects.is_empty());
    let deletion = original[0]
        .lines
        .iter()
        .find(|l| l.revision == Some(key))
        .unwrap();
    assert_eq!(deletion.object, a);
    assert!(deletion.source.is_none());

    opts.print_revisions = true;
    let print = paginate(&moved, &mut fonts, &opts)?;
    assert_eq!(printed(&print, a), "A中B");
    assert_eq!(printed(&print, b), "C中D");
    let pair = print[0]
        .lines
        .iter()
        .filter(|l| l.revision == Some(key))
        .collect::<Vec<_>>();
    assert_eq!(pair.len(), 2);
    assert_eq!(pair[0].source, None);
    assert_eq!(pair[1].source, Some(1..4));
    assert_ne!(pair[0].color, pair[1].color);
    mapping(&print, a, "AB");
    mapping(&print, b, "C中D");
    opts.print_revisions = false;
    opts.review = ReviewView::Markup;
    let markup = paginate(&moved, &mut fonts, &opts)?;
    assert_eq!(markup[0].rects, print[0].rects);
    assert_eq!(markup[0].lines.len(), print[0].lines.len());
    for (left, right) in markup[0].lines.iter().zip(&print[0].lines) {
        assert_eq!(
            (left.x, left.baseline, &left.line),
            (right.x, right.baseline, &right.line)
        );
    }
    assert_eq!(doc.snapshot()?.version(), moved.version());
    Ok(())
}

#[test]
fn hidden_only_comment_uses_no_space_then_reflows_to_the_actual_anchor_and_stacks_replies()
-> Result<()> {
    let mut model = Model::default();
    let text = "A".repeat(18);
    let id = paragraph(&mut model, &text, section(6, 3000))?;
    model.set_text_format(id, 17..18, hidden(true))?;
    let target = CommentTarget::Text {
        paragraph: id,
        bytes: 17..18,
    };
    let key = comment(&mut model, target.clone(), "C", true)?;
    let doc = Document::new(model)?;
    let snapshot = doc.snapshot()?;
    let mut opts = options();
    let mut fonts = fonts();
    opts.comments = true;
    let hidden = paginate(&snapshot, &mut fonts, &opts)?;
    assert_eq!(printed(&hidden, id), &text[..17]);
    assert!(hidden[0].review_area.is_none() && hidden[0].balloons.is_empty());
    opts.show_hidden = true;
    opts.comments = false;
    let plain = paginate(&snapshot, &mut fonts, &opts)?;
    assert_eq!(plain[0].lines.len(), 1);
    assert_eq!(plain[0].lines[0].source, Some(0..18));

    opts.comments = true;
    let pages = paginate(&snapshot, &mut fonts, &opts)?;
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    let area = page.review_area.unwrap();
    let body: Vec<_> = page.lines.iter().filter(|l| l.source.is_some()).collect();
    assert_eq!(body.len(), 2);
    assert!(body.iter().all(|l| l.x + l.line.advance <= area.left));
    let anchor = body[1];
    let cluster = anchor.line.clusters.last().unwrap();
    assert_eq!(page.balloons.len(), 2);
    let root = &page.balloons[0];
    let reply = &page.balloons[1];
    assert_eq!(root.comment, key);
    assert_eq!(root.reply, None);
    assert_eq!(reply.comment, key);
    assert_eq!(reply.reply, Some(0));
    assert_eq!(root.anchor_page, 1);
    assert_eq!(root.anchor.left, anchor.x + cluster.start);
    assert_eq!(root.anchor.top, anchor.baseline - anchor.line.ascent);
    assert_eq!(root.anchor, reply.anchor);
    assert!(root.bounds.bottom < reply.bounds.top);
    assert_eq!(balloon_text(page, root), "A\tC");
    assert_eq!(balloon_text(page, reply), "B\tR");
    mapping(&pages, id, &text);
    assert_eq!(doc.snapshot()?.model().comment(key)?.target, target);
    assert_eq!(doc.snapshot()?.version(), snapshot.version());
    Ok(())
}

#[test]
fn mirror_gutters_and_overflow_comments_skip_parity_blanks_and_count_in_running_fields()
-> Result<()> {
    let mut model = Model::default();
    let mut paper = section(2, 3000);
    paper.page.mirror = true;
    paper.header.odd = Some(vec![HeaderRun::Field(Field::NumPages)]);
    let id = paragraph(&mut model, "X", paper.clone())?;
    paper.start = SectionBreak::OddPage;
    paragraph(&mut model, "Y", paper)?;
    let note = "A\nB\nC\nD\nE";
    let key = comment(
        &mut model,
        CommentTarget::Text {
            paragraph: id,
            bytes: 0..1,
        },
        note,
        false,
    )?;
    let snap = Document::new(model)?.snapshot()?;
    let mut opts = options();
    let mut fonts = fonts();
    let plain = paginate(&snap, &mut fonts, &opts)?;
    assert_eq!(plain.len(), 3);
    opts.comments = true;
    let pages = paginate(&snap, &mut fonts, &opts)?;
    assert!(pages.len() > plain.len());
    assert!(pages[1].parity_blank);
    assert!(
        pages[1].lines.is_empty() && pages[1].review_area.is_none() && pages[1].balloons.is_empty()
    );
    let first = pages[0].balloons[0].anchor;
    let mut complete = String::new();
    for page in pages.iter().filter(|p| !p.parity_blank) {
        let area = page.review_area.unwrap();
        if page.physical.is_multiple_of(2) {
            assert_eq!(area.left, 0);
        } else {
            assert_eq!(area.right, page.width);
        }
        let header = page.lines.iter().find(|l| l.baseline < MARGIN).unwrap();
        assert_eq!(header.text.as_ref(), pages.len().to_string());
        for balloon in &page.balloons {
            assert_eq!(balloon.comment, key);
            assert_eq!(balloon.anchor_page, 1);
            assert_eq!(balloon.anchor, first);
            complete.push_str(&balloon_text(page, balloon));
        }
    }
    assert_eq!(complete, format!("A\t{note}"));
    opts.comments = false;
    assert_eq!(paginate(&snap, &mut fonts, &opts)?.len(), plain.len());
    Ok(())
}

#[test]
fn uniform_hidden_cell_formats_and_nested_cells_obey_the_same_output_switch() -> Result<()> {
    fn cell(value: &str) -> Cell {
        Cell {
            text: value.into(),
            ..Cell::default()
        }
    }
    let mut nested = Table::new(1, 1)?;
    nested.set(0, 0, cell("Z"))?;
    let mut layout = TableLayout::default();
    layout.cells.insert(
        (0, 0),
        CellLayout {
            format: hidden(true),
            ..CellLayout::default()
        },
    );
    nested.set_document_layout(layout)?;
    let mut table = Table::new(1, 2)?;
    table.set(0, 0, cell("X"))?;
    table.set(0, 1, cell("Y"))?;
    let mut layout = TableLayout::default();
    layout.cells.insert(
        (0, 0),
        CellLayout {
            format: hidden(true),
            ..CellLayout::default()
        },
    );
    layout.cells.insert(
        (0, 1),
        CellLayout {
            nested: vec![(0, nested)],
            ..CellLayout::default()
        },
    );
    table.set_document_layout(layout)?;
    let mut model = Model::default();
    let id = model.insert(Object::Table(table))?;
    paragraph(&mut model, "A", section(10, 4000))?;
    let cell = CellAddress {
        table: id,
        row: 0,
        column: 1,
    };
    let key = comment(&mut model, CommentTarget::Cell(cell), "C", false)?;
    let snap = Document::new(model)?.snapshot()?;
    let mut opts = options();
    let mut fonts = fonts();
    let concealed = paginate(&snap, &mut fonts, &opts)?;
    assert_eq!(printed(&concealed, id), "Y");
    opts.show_hidden = true;
    let shown = paginate(&snap, &mut fonts, &opts)?;
    assert_eq!(printed(&shown, id), "XZY");
    opts.comments = true;
    let notes = paginate(&snap, &mut fonts, &opts)?;
    let page = &notes[0];
    assert_eq!(page.balloons.len(), 1);
    assert_eq!(page.balloons[0].comment, key);
    assert_eq!(balloon_text(page, &page.balloons[0]), "A\tC");
    Ok(())
}

#[test]
fn comments_shrink_explicit_columns_together_and_preserve_their_gap_and_separator() -> Result<()> {
    let mut model = Model::default();
    let mut paper = section(5, 4200);
    paper.columns = vec![
        Column {
            width: 1950,
            gap_after: 300,
        },
        Column {
            width: 1950,
            gap_after: 0,
        },
    ];
    paper.separator = true;
    let id = model.insert(Object::Paragraph("A\nB".into()))?;
    model.set_paragraph_properties(
        id,
        ParagraphProperties {
            section: Some(Box::new(paper.clone())),
            breaks: vec![(1, Break::Column)],
            ..ParagraphProperties::default()
        },
    )?;
    comment(
        &mut model,
        CommentTarget::Text {
            paragraph: id,
            bytes: 2..3,
        },
        "C",
        false,
    )?;
    let snapshot = Document::new(model)?.snapshot()?;
    let mut opts = options();
    opts.comments = true;
    let pages = paginate(&snapshot, &mut fonts(), &opts)?;
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    let area = page.review_area.unwrap();
    let body: Vec<_> = page.lines.iter().filter(|l| l.source.is_some()).collect();
    assert_eq!(body.len(), 2);
    assert_eq!(area.left, 4230 * EMU_PER_TWIP);
    assert_eq!(body[0].x, MARGIN);
    assert_eq!(body[1].x, MARGIN + (1605 + 300) * EMU_PER_TWIP);
    assert!(
        page.rects
            .iter()
            .any(|r| r.x == MARGIN + (1605 + 150) * EMU_PER_TWIP
                && r.width == EMU_PER_TWIP
                && r.height == area.bottom - area.top)
    );
    assert_eq!(page.balloons.len(), 1);
    assert_eq!(page.balloons[0].anchor.left, body[1].x);
    assert_eq!(
        snapshot
            .model()
            .paragraph_properties(id)?
            .section
            .as_deref(),
        Some(&paper)
    );
    Ok(())
}

#[test]
fn repeated_header_has_one_comment_and_one_cell_anchor_even_after_row_continuation() -> Result<()> {
    let mut model = Model::default();
    let mut table = Table::new(2, 1)?;
    table.set(
        0,
        0,
        Cell {
            text: "H".into(),
            ..Cell::default()
        },
    )?;
    table.set(
        1,
        0,
        Cell {
            text: "A\nB\nC\nD\nE".into(),
            ..Cell::default()
        },
    )?;
    table.set_document_layout(TableLayout {
        header_rows: 1,
        ..TableLayout::default()
    })?;
    let id = model.insert(Object::Table(table))?;
    paragraph(&mut model, "X", section(3, 3000))?;
    let address = CellAddress {
        table: id,
        row: 0,
        column: 0,
    };
    let key = comment(&mut model, CommentTarget::Cell(address), "C", false)?;
    let snap = Document::new(model)?.snapshot()?;
    let mut opts = options();
    opts.comments = true;
    let pages = paginate(&snap, &mut fonts(), &opts)?;
    assert!(
        pages
            .iter()
            .skip(1)
            .any(|p| p.lines.iter().any(|l| l.repeated))
    );
    let comments: Vec<_> = pages.iter().flat_map(|p| &p.balloons).collect();
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].comment, key);
    assert_eq!(comments[0].anchor_page, 1);
    let first = pages[0]
        .lines
        .iter()
        .find(|l| l.cell == Some(address))
        .unwrap();
    assert_eq!(comments[0].anchor.top, first.baseline - first.line.ascent);
    assert_eq!(comments[0].anchor.left, first.x);
    assert_eq!(balloon_text(&pages[0], comments[0]), "A\tC");
    Ok(())
}

#[test]
fn deleted_hidden_text_obeys_visibility_and_keeps_its_revision_when_revealed() -> Result<()> {
    let mut model = Model::default();
    let id = paragraph(&mut model, "A中B", section(4, 3000))?;
    model.set_text_format(id, 1..4, hidden(true))?;
    let doc = Document::new(model)?;
    let changed = doc.track_text(doc.snapshot()?.version(), id, 1..4, "", "A", None)?;
    let key = changed.model().revisions(id)?[0].id;
    let mut fonts = fonts();
    for view in [ReviewView::Original, ReviewView::Markup] {
        let mut opts = options();
        opts.review = view;
        let hidden = paginate(&changed, &mut fonts, &opts)?;
        assert_eq!(printed(&hidden, id), "AB");
        assert!(hidden[0].rects.is_empty());
        opts.show_hidden = true;
        let shown = paginate(&changed, &mut fonts, &opts)?;
        assert_eq!(printed(&shown, id), "A中B");
        let old = shown[0]
            .lines
            .iter()
            .find(|l| l.revision == Some(key))
            .unwrap();
        assert_eq!(old.source, None);
        assert_eq!(&old.text[old.line.bytes.clone()], "中");
        assert_eq!(shown[0].rects.is_empty(), view == ReviewView::Original);
        mapping(&shown, id, "AB");
    }
    Ok(())
}

#[test]
fn balloon_flows_below_fixed_page_content_without_moving_its_anchor() -> Result<()> {
    let mut model = Model::default();
    let paper = section(6, 3000);
    let x = (i64::from(paper.page.width) - 400) * EMU_PER_TWIP;
    let id = paragraph(&mut model, "A", paper)?;
    comment(
        &mut model,
        CommentTarget::Text {
            paragraph: id,
            bytes: 0..1,
        },
        "C",
        false,
    )?;
    let mut picture = picture();
    picture.left_emu = x;
    picture.top_emu = MARGIN;
    model.insert(Object::Drawing(picture))?;
    let fixed = model.insert(Object::Drawing(Drawing {
        left_emu: x,
        top_emu: MARGIN + ROW,
        width_emu: ROW as u64,
        height_emu: ROW as u64,
        shape: Shape::TextBox("B".into()),
    }))?;
    let snap = Document::new(model)?.snapshot()?;
    let mut opts = options();
    opts.comments = true;
    let pages = paginate(&snap, &mut fonts(), &opts)?;
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    assert_eq!(page.images[0].x, x);
    let line = page.lines.iter().find(|l| l.object == fixed).unwrap();
    assert_eq!(line.x, x);
    let balloon = &page.balloons[0];
    assert_eq!(balloon.anchor.top, MARGIN);
    assert!(balloon.bounds.top >= line.baseline - line.line.ascent + line.line.thickness);
    assert_eq!(balloon_text(page, balloon), "A\tC");
    Ok(())
}

#[test]
fn hidden_box_runs_cannot_change_the_original_bytes_reported_for_real_overflow() -> Result<()> {
    let mut model = Model::default();
    paragraph(&mut model, "X", section(6, 4000))?;
    let id = model.insert(Object::Drawing(Drawing {
        left_emu: MARGIN,
        top_emu: MARGIN + ROW,
        width_emu: MARGIN as u64,
        height_emu: ROW as u64,
        shape: Shape::TextBox("AX\nBC".into()),
    }))?;
    model.set_text_format(id, 1..2, hidden(true))?;
    model.set_text_format(id, 3..4, hidden(true))?;
    let snap = Document::new(model)?.snapshot()?;
    let mut opts = options();
    let mut fonts = fonts();
    let clipped = paginate(&snap, &mut fonts, &opts)?;
    assert_eq!(printed(&clipped, id), "A\n");
    assert_eq!(clipped[0].overflow.len(), 1);
    assert_eq!(clipped[0].overflow[0].cause, OverflowCause::TextBox);
    assert_eq!(clipped[0].overflow[0].bytes, 4..5);
    opts.show_full_content = true;
    let complete = paginate(&snap, &mut fonts, &opts)?;
    assert_eq!(printed(&complete, id), "A\nC");
    assert!(complete.iter().all(|p| p.overflow.is_empty()));
    opts.show_hidden = true;
    assert_eq!(printed(&paginate(&snap, &mut fonts, &opts)?, id), "AX\nBC");
    Ok(())
}

/// A list item that became an indented, centred paragraph, and the next item of its list.
fn reformatted() -> Result<(Document, ObjectId, ObjectId)> {
    let level = ListLevel {
        marker: Marker::Number(NumberFormat::Decimal),
        pattern: "%1.".into(),
        start: 1,
        restart_after: None,
        suffix: ListSuffix::Space,
        alignment: None,
        tab: None,
        format: Format::default(),
        indent: 300,
        first_line: 0,
    };
    let list = ParagraphFlow {
        numbering: Some(Numbering {
            instance: "1".into(),
            levels: vec![level].into(),
            level: 0,
            restart: None,
        }),
        ..ParagraphFlow::default()
    };
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph("AB".into()))?;
    let second = model.insert(Object::Paragraph("AB".into()))?;
    properties(&mut model, second, list.clone())?;
    let moved = ParagraphFlow {
        start: Some(900),
        ..ParagraphFlow::default()
    };
    properties(&mut model, first, moved)?;
    let centred = ParagraphFormat {
        alignment: Some(Alignment::Center),
        ..ParagraphFormat::default()
    };
    model.set_paragraph_format(first, centred)?;
    let previous = Box::new(eoc_model::PriorParagraph {
        flow: list,
        ..Default::default()
    });
    model.record_revisions(
        first,
        vec![eoc_model::Revision {
            id: eoc_model::RevisionId::new()?,
            bytes: 0..0,
            removed: Vec::new(),
            author: "A".into(),
            created_unix_ms: None,
            kind: eoc_model::RevisionKind::Paragraph { previous },
        }],
    )?;
    Ok((Document::new(model)?, first, second))
}

#[test]
fn the_original_view_lays_out_paragraphs_with_their_earlier_format_and_list() -> Result<()> {
    let (doc, first, _) = reformatted()?;
    let mut fonts = fonts();
    let last = options();
    let original = PrintOptions {
        review: ReviewView::Original,
        ..options()
    };
    let start = doc.snapshot()?;
    let mut kept = eoc_doc::Pagination::default();
    for view in [&original, &last] {
        assert_eq!(
            kept.finish(&start, &mut fonts, view)?,
            paginate(&start, &mut fonts, view)?
        );
    }
    let before = paginate(&start, &mut fonts, &original)?;
    let after = paginate(&start, &mut fonts, &last)?;
    assert_ne!(before, after);
    // Both decisions give the page that one of the views showed.
    let rejected = doc.review(start.version(), None, eoc_model::ReviewDecision::Reject)?;
    assert_eq!(paginate(&rejected, &mut fonts, &last)?, before);
    let undone = doc.undo(rejected.version())?;
    let accepted = doc.review(undone.version(), None, eoc_model::ReviewDecision::Accept)?;
    assert_eq!(paginate(&accepted, &mut fonts, &last)?, after);
    // Typing and deciding in the original view reuses pages without mixing the two formats.
    let undone = doc.undo(accepted.version())?;
    kept.finish(&undone, &mut fonts, &original)?;
    let typed = doc.edit(undone.version(), |tx| {
        tx.replace_utf8(eoc_model::EditTarget::Object(first), &[(1..1, "A")])
    })?;
    assert_eq!(
        kept.finish(&typed, &mut fonts, &original)?,
        paginate(&typed, &mut fonts, &original)?
    );
    let accepted = doc.review(typed.version(), None, eoc_model::ReviewDecision::Accept)?;
    assert_eq!(
        kept.finish(&accepted, &mut fonts, &original)?,
        paginate(&accepted, &mut fonts, &original)?
    );
    Ok(())
}
