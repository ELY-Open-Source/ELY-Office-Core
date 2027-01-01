use super::*;
use eoc_doc::Pagination;
use eoc_model::{Affinity, EditTarget, Snapshot};

fn report(count: usize) -> Result<(Document, Vec<ObjectId>)> {
    let mut m = Model::default();
    let mut ids = vec![paragraph(&mut m, "A", section(3, 2600))?];
    for i in 1..count {
        ids.push(m.insert(Object::Paragraph(format!("A{i}")))?);
    }
    Ok((Document::new(m)?, ids))
}

fn same(p: &mut Pagination, s: &Snapshot, f: &mut Fonts, options: &PrintOptions) -> Result<()> {
    let full = paginate(s, &mut fonts(), options)?;
    let actual = p.finish(s, f, options)?;
    assert_eq!(actual.len(), full.len());
    for (i, (left, right)) in actual.iter().zip(&full).enumerate() {
        assert_eq!(left, right, "{i}");
    }
    assert_eq!(p.progress().total, Some(full.len() as u32));
    Ok(())
}

#[test]
fn a_jump_walks_the_missing_prefix_and_exposes_only_complete_pages() -> Result<()> {
    let (doc, ids) = report(150)?;
    let snapshot = doc.snapshot()?;
    let opts = options();
    let mut cache = Pagination::default();
    let mut f = fonts();
    let full = paginate(&snapshot, &mut fonts(), &opts)?;
    assert_eq!(full.len(), 50);
    let step = cache.through(&snapshot, &mut f, &opts, 1)?;
    assert_eq!((step.confirmed, step.total), (2, None));
    assert!(step.reflowed_objects < 10);
    assert_eq!(cache.page(&snapshot, 1)?, &full[0]);
    assert_eq!(cache.page(&snapshot, 2)?, &full[1]);
    assert_eq!(
        cache.complete(&snapshot, &f, &opts),
        Err(PaginationError::IncompleteLayout)
    );
    for number in [0, 3, 50, 51] {
        assert_eq!(
            cache.hit(&snapshot, number, 0, 0),
            Err(PaginationError::UnconfirmedPage(number))
        );
    }
    let target = snapshot.anchor_utf8(EditTarget::Object(ids[101]), 1, Affinity::After)?;
    assert_eq!(
        cache.locate(&snapshot, &target),
        Err(PaginationError::IncompleteLayout)
    );
    let more = cache.through(&snapshot, &mut f, &opts, 34)?;
    assert_eq!((more.confirmed, more.total), (35, None));
    let spot = cache.locate(&snapshot, &target)?.unwrap();
    assert_eq!((spot.page, spot.byte), (34, 1));
    assert_eq!(cache.page(&snapshot, spot.page)?, &full[33]);
    assert_eq!(cache.through(&snapshot, &mut f, &opts, 14)?, more);
    same(&mut cache, &snapshot, &mut f, &opts)?;
    assert_eq!(cache.progress().reflowed_objects, ids.len());
    Ok(())
}

#[test]
fn bounded_reflow_reuses_both_sides_only_after_the_complete_boundary_matches() -> Result<()> {
    let (doc, ids) = report(180)?;
    let s = doc.snapshot()?;
    let mut cache = Pagination::default();
    let opts = options();
    let mut f = fonts();
    same(&mut cache, &s, &mut f, &opts)?;
    let a = doc.edit(s.version(), |tx| {
        tx.replace(ids[89], Object::Paragraph("BBB".into()))
    })?;
    assert_eq!(cache.page(&a, 30), Err(PaginationError::StaleLayout));
    same(&mut cache, &a, &mut f, &opts)?;
    let step = cache.progress();
    assert!(
        step.reused_prefix >= 26 && step.reused_suffix >= 26,
        "{step:?}"
    );
    assert!(step.reflowed_objects < 18, "{step:?}");
    assert_eq!(step.previous_total, Some(60));
    assert_eq!(cache.page(&s, 30), Err(PaginationError::StaleLayout));
    let b = doc.edit(a.version(), |tx| {
        tx.replace(ids[4], Object::Paragraph("C".into()))?;
        tx.replace(ids[168], Object::Paragraph("D".into()))
    })?;
    same(&mut cache, &b, &mut f, &opts)?;
    assert!(cache.progress().reused_suffix < 5);
    let undo = doc.undo(b.version())?;
    same(&mut cache, &undo, &mut f, &opts)?;
    let redo = doc.redo(undo.version())?;
    same(&mut cache, &redo, &mut f, &opts)?;
    let flow = doc.edit(redo.version(), |tx| {
        tx.replace(ids[90], Object::Paragraph("A\nB\nC".into()))
    })?;
    same(&mut cache, &flow, &mut f, &opts)?;
    assert_eq!(cache.progress().reused_suffix, 0);
    assert_eq!(cache.progress().total, Some(61));
    Ok(())
}

#[test]
fn adding_and_removing_empty_paragraphs_recomputes_shifted_anchors_and_old_estimates() -> Result<()>
{
    let (doc, ids) = report(105)?;
    let first = doc.snapshot()?;
    let mut p = Pagination::default();
    let mut f = fonts();
    let o = options();
    same(&mut p, &first, &mut f, &o)?;
    let target = first.anchor_utf8(EditTarget::Object(ids[90]), 1, Affinity::After)?;
    let old = p.locate(&first, &target)?.unwrap();
    let next = doc.edit(first.version(), |tx| {
        for _ in 0..3 {
            let id = tx.insert(Object::Paragraph(String::new()))?;
            tx.move_to(id, 33)?;
        }
        Ok(())
    })?;
    let step = p.through(&next, &mut f, &o, 14)?;
    assert_eq!((step.previous_total, step.total), (Some(35), None));
    assert_eq!(p.page(&next, 35), Err(PaginationError::UnconfirmedPage(35)));
    same(&mut p, &next, &mut f, &o)?;
    assert_eq!(p.locate(&next, &target)?.unwrap().page, old.page + 1);
    let back = doc.undo(next.version())?;
    same(&mut p, &back, &mut f, &o)?;
    assert_eq!(p.locate(&back, &target)?.unwrap(), old);
    Ok(())
}

#[test]
fn environment_and_per_paragraph_hyphens_are_checked_separately() -> Result<()> {
    let (doc, ids) = report(96)?;
    let s = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut opts = options();
    let mut f = fonts();
    same(&mut cache, &s, &mut f, &opts)?;
    opts.hyphens.insert(ids[60], vec![1]);
    assert_eq!(
        cache.complete(&s, &f, &opts),
        Err(PaginationError::StaleLayout)
    );
    same(&mut cache, &s, &mut f, &opts)?;
    assert!(cache.progress().reused_prefix >= 17);
    f.alias("alternate", "EOC-Latn")?;
    assert_eq!(
        cache.complete(&s, &f, &opts),
        Err(PaginationError::StaleLayout)
    );
    cache.finish(&s, &mut f, &opts)?;
    assert_eq!(cache.progress().reused_prefix, 0);
    assert_eq!(cache.progress().reflowed_objects, ids.len());
    opts.review = ReviewView::Markup;
    cache.finish(&s, &mut f, &opts)?;
    assert_eq!(cache.progress().reflowed_objects, ids.len());
    opts.hyphens.insert(ids[60], vec![0]);
    assert_eq!(
        cache.finish(&s, &mut f, &opts),
        Err(PaginationError::InvalidHyphen {
            object: ids[60],
            byte: 0
        })
    );
    assert_eq!(cache.progress().confirmed, 0);
    assert_eq!(cache.page(&s, 1), Err(PaginationError::IncompleteLayout));
    Ok(())
}

#[test]
fn offscreen_failure_does_not_produce_a_final_layout_or_change_the_document() -> Result<()> {
    let (doc, ids) = report(81)?;
    let mut f = Fonts::default();
    f.add_embedded(empty_notdef().into())?;
    let mut p = Pagination::default();
    let opts = options();
    let first = doc.snapshot()?;
    let snapshot = doc.edit(first.version(), |tx| {
        tx.replace(ids[72], Object::Paragraph("\u{10ffff}".into()))
    })?;
    assert_eq!(p.through(&snapshot, &mut f, &opts, 1)?.confirmed, 2);
    assert!(
        matches!(p.finish(&snapshot,&mut f,&opts),Err(PaginationError::MissingGlyph{object,..}) if object==ids[72])
    );
    assert_eq!(
        p.complete(&snapshot, &f, &opts),
        Err(PaginationError::IncompleteLayout)
    );
    assert_eq!(doc.snapshot()?.version(), snapshot.version());
    let restored = doc.undo(snapshot.version())?;
    let mut full = Fonts::default();
    full.add_embedded(empty_notdef().into())?;
    assert_eq!(
        p.finish(&restored, &mut f, &opts)?,
        paginate(&restored, &mut full, &opts)?
    );
    Ok(())
}

#[test]
fn a_single_paragraph_continues_at_its_measured_line_and_restarts_after_an_edit() -> Result<()> {
    let mut m = Model::default();
    let text = std::iter::repeat_n("AB A ffi C", 125)
        .collect::<Vec<_>>()
        .join("\n");
    let id = paragraph(&mut m, &text, section(4, 2200))?;
    let doc = Document::new(m)?;
    let first = doc.snapshot()?;
    let mut p = Pagination::default();
    let mut f = fonts();
    let o = options();
    let full = paginate(&first, &mut fonts(), &o)?;
    assert!(full.len() > 25);
    for n in [1, 4, 10, 5, 15] {
        let progress = p.through(&first, &mut f, &o, n)?;
        assert_eq!(progress.total, None);
        assert_eq!(progress.confirmed, if n == 5 { 11 } else { n + 1 });
        assert_eq!(p.page(&first, n)?, &full[n as usize - 1]);
    }
    same(&mut p, &first, &mut f, &o)?;
    let edited = doc.edit(first.version(), |tx| {
        tx.replace(id, Object::Paragraph(format!("ABC\n{text}")))
    })?;
    assert_eq!(p.through(&edited, &mut f, &o, 2)?.confirmed, 3);
    let restored = doc.undo(edited.version())?;
    same(&mut p, &restored, &mut f, &o)?;
    let redo = doc.redo(restored.version())?;
    same(&mut p, &redo, &mut f, &o)
}

#[test]
fn a_floating_exclusion_with_two_alternating_first_lines_returns_the_conflicting_anchor()
-> Result<()> {
    let mut model = Model::default();
    let owner = paragraph(&mut model, "A B", section(12, 1200))?;
    properties(
        &mut model,
        owner,
        ParagraphFlow {
            before_lines: Some(100),
            ..ParagraphFlow::default()
        },
    )?;
    model.set_text_format(
        owner,
        2..3,
        Format {
            font_size_hundredths_pt: NonZeroU32::new(2400),
            ..Format::default()
        },
    )?;
    let mut drawing = picture();
    drawing.width_emu = (900 * EMU_PER_TWIP) as u64;
    drawing.top_emu = ROW * 7 / 2;
    let id = model.insert(Object::Drawing(drawing))?;
    model.set_picture_layout(
        id,
        PictureLayout {
            wrap: WrapMode::Square,
            horizontal: HorizontalOrigin::Column,
            vertical: VerticalOrigin::Margin,
            locked: true,
            ..PictureLayout::default()
        },
    )?;
    model.set_picture_anchor(id, owner, 0)?;
    let doc = Document::new(model)?;
    let s = doc.snapshot()?;
    let mut p = Pagination::default();
    let mut f = fonts();
    let opts = options();
    let problem = PaginationError::UnstablePlacement {
        paragraph: owner,
        byte: 0,
    };
    assert_eq!(p.finish(&s, &mut f, &opts).err(), Some(problem.clone()));
    assert_eq!(p.progress().confirmed, 0);
    assert_eq!(paginate(&s, &mut fonts(), &opts).err(), Some(problem));
    let cleared = doc.edit(s.version(), |tx| tx.remove(id).map(|_| ()))?;
    same(&mut p, &cleared, &mut f, &opts)
}

#[test]
fn balanced_sections_resume_groups_and_reconsider_the_last_page_after_editing() -> Result<()> {
    let mut m = Model::default();
    let mut paper = section(3, 3000);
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
    let first = paragraph(&mut m, "A", paper)?;
    let mut ids = vec![first];
    for n in 1..111 {
        ids.push(m.insert(Object::Paragraph(format!("B{n}")))?);
    }
    let doc = Document::new(m)?;
    let s = doc.snapshot()?;
    let mut p = Pagination::default();
    let mut f = fonts();
    let o = options();
    let full = paginate(&s, &mut fonts(), &o)?;
    assert_eq!(full.len(), 19);
    for n in [1, 8, 16] {
        let status = p.through(&s, &mut f, &o, n)?;
        assert_eq!(status.confirmed, n + 1);
        assert!(status.reflowed_objects < ids.len());
        assert_eq!(p.page(&s, n + 1)?, &full[n as usize]);
    }
    same(&mut p, &s, &mut f, &o)?;
    let a = doc.edit(s.version(), |tx| {
        tx.replace(ids[109], Object::Paragraph("B\nB".into()))
    })?;
    same(&mut p, &a, &mut f, &o)?;
    assert!(p.progress().reused_prefix >= 14);
    let longer = std::iter::repeat_n("X", 48).collect::<Vec<_>>().join("\n");
    let b = doc.edit(a.version(), |tx| {
        tx.replace(ids[5], Object::Paragraph(longer))
    })?;
    let step = p.through(&b, &mut f, &o, 2)?;
    assert_eq!(step.confirmed, 3);
    assert!(step.reflowed_objects < 7);
    same(&mut p, &b, &mut f, &o)?;
    let undo = doc.undo(b.version())?;
    same(&mut p, &undo, &mut f, &o)
}

#[test]
fn an_edit_finishes_only_the_pages_whose_body_or_running_text_changed() -> Result<()> {
    let (doc, ids) = report(180)?;
    let first = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut f = fonts();
    let opts = options();
    same(&mut cache, &first, &mut f, &opts)?;
    assert_eq!(cache.progress().finished_pages, 60);
    let before = cache.complete(&first, &f, &opts)?.to_vec();

    let edited = doc.edit(first.version(), |tx| {
        tx.replace(ids[89], Object::Paragraph("BBB".into()))
    })?;
    same(&mut cache, &edited, &mut f, &opts)?;
    assert_eq!(cache.progress().finished_pages, 1);
    let made: Vec<_> = before
        .iter()
        .zip(cache.complete(&edited, &f, &opts)?)
        .filter(|(old, new)| !old.lines.same(&new.lines))
        .map(|(_, new)| new.physical)
        .collect();
    assert_eq!(made, [30]);

    // One more page changes the total shown in no header here, but moves everything after it.
    let grown = doc.edit(edited.version(), |tx| {
        tx.replace(ids[150], Object::Paragraph("C\nC\nC\nC".into()))
    })?;
    same(&mut cache, &grown, &mut f, &opts)?;
    let step = cache.progress();
    assert_eq!(step.total, Some(61));
    assert!((11..=12).contains(&step.finished_pages), "{step:?}");
    Ok(())
}

#[test]
fn a_total_in_the_header_finishes_every_page_again_when_it_changes() -> Result<()> {
    let mut m = Model::default();
    let mut paper = section(3, 2600);
    paper.header.odd = Some(vec![
        eoc_model::HeaderRun::Field(eoc_model::Field::Page),
        eoc_model::HeaderRun::Field(eoc_model::Field::NumPages),
    ]);
    let mut ids = vec![paragraph(&mut m, "1", paper)?];
    for _ in 1..30 {
        ids.push(m.insert(Object::Paragraph("1".into()))?);
    }
    let doc = Document::new(m)?;
    let first = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut f = fonts();
    let opts = options();
    same(&mut cache, &first, &mut f, &opts)?;
    let count = cache.progress().total.unwrap() as usize;
    let edited = doc.edit(first.version(), |tx| {
        tx.replace(ids[15], Object::Paragraph("2".into()))
    })?;
    same(&mut cache, &edited, &mut f, &opts)?;
    assert_eq!(cache.progress().finished_pages, 1);
    let grown = doc.edit(edited.version(), |tx| {
        tx.replace(ids[29], Object::Paragraph("1\n1\n1\n1".into()))
    })?;
    same(&mut cache, &grown, &mut f, &opts)?;
    let step = cache.progress();
    assert!(step.total.unwrap() as usize > count);
    assert_eq!(step.finished_pages, step.total.unwrap() as usize);
    Ok(())
}

#[test]
fn a_shift_or_distant_replacements_shape_only_the_paragraphs_they_change() -> Result<()> {
    let (doc, ids) = report(180)?;
    let first = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut f = fonts();
    let opts = options();
    same(&mut cache, &first, &mut f, &opts)?;
    assert_eq!(cache.progress().shaped_paragraphs, 180);

    // A pasted line moves every page boundary after it.
    let pasted = doc.edit(first.version(), |tx| {
        tx.replace(ids[4], Object::Paragraph("A4\nA".into()))
    })?;
    same(&mut cache, &pasted, &mut f, &opts)?;
    let step = cache.progress();
    assert!(step.reflowed_objects > 170, "{step:?}");
    assert_eq!(step.shaped_paragraphs, 1);

    let replaced = doc.edit(pasted.version(), |tx| {
        for n in [10, 90, 170] {
            tx.replace(ids[n], Object::Paragraph("BBB".into()))?;
        }
        Ok(())
    })?;
    same(&mut cache, &replaced, &mut f, &opts)?;
    let step = cache.progress();
    assert!(step.reflowed_objects > 150, "{step:?}");
    assert_eq!(step.shaped_paragraphs, 3);

    let removed = doc.edit(replaced.version(), |tx| tx.remove(ids[1]).map(drop))?;
    same(&mut cache, &removed, &mut f, &opts)?;
    assert_eq!(cache.progress().shaped_paragraphs, 0);
    let undone = doc.undo(removed.version())?;
    same(&mut cache, &undone, &mut f, &opts)?;
    assert!(cache.progress().shaped_paragraphs <= 1);
    Ok(())
}

#[test]
fn a_new_width_or_format_is_shaped_again_and_the_old_width_is_still_known() -> Result<()> {
    let mut model = Model::default();
    let first = paragraph(&mut model, "AAA AAA AAA", section(6, 1200))?;
    for _ in 0..20 {
        model.insert(Object::Paragraph("AAA AAA AAA".into()))?;
    }
    let last = *model.order().last().unwrap();
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut f = fonts();
    let opts = options();
    same(&mut cache, &start, &mut f, &opts)?;
    let paper = |width| ParagraphProperties {
        section: Some(Box::new(section(6, width))),
        ..ParagraphProperties::default()
    };
    let wide = doc.edit(start.version(), |tx| {
        tx.set_paragraph_properties(first, paper(2600))
    })?;
    same(&mut cache, &wide, &mut f, &opts)?;
    assert_eq!(cache.progress().shaped_paragraphs, 21);
    let back = doc.undo(wide.version())?;
    same(&mut cache, &back, &mut f, &opts)?;
    assert_eq!(cache.progress().shaped_paragraphs, 0);
    let large = doc.edit(back.version(), |tx| {
        let format = Format {
            font_size_hundredths_pt: NonZeroU32::new(1800),
            ..Format::default()
        };
        tx.set_text_format(last, 0..3, format)
    })?;
    same(&mut cache, &large, &mut f, &opts)?;
    assert_eq!(cache.progress().shaped_paragraphs, 1);
    Ok(())
}
