use super::*;
use eoc_doc::{Pagination, TextPosition};
use eoc_model::{Affinity, CellAddress, EditTarget, Snapshot};

fn cell(text: &str) -> Cell {
    Cell {
        text: text.into(),
        ..Cell::default()
    }
}

fn address(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn document(mut table: Table, rows: u32) -> Result<(Document, ObjectId, ObjectId)> {
    table.set(
        0,
        0,
        Cell {
            column_span: 2,
            ..cell("H")
        },
    )?;
    table.set_document_layout(TableLayout {
        fixed: true,
        widths: vec![1200, 1200],
        header_rows: 1,
        ..TableLayout::default()
    })?;
    let mut model = Model::default();
    let id = model.insert(Object::Table(table))?;
    paragraph(&mut model, "X", section(rows, 2400))?;
    let tail = model.insert(Object::Paragraph("Y".into()))?;
    Ok((Document::new(model)?, id, tail))
}

fn long_row() -> Result<(Document, ObjectId, ObjectId)> {
    let mut table = Table::new(2, 2)?;
    let text = (1..=25)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join("\n");
    table.set(1, 0, cell(&text))?;
    table.set(1, 1, cell("A\nB\nC"))?;
    document(table, 3)
}

// The fixtures use unprefixed, left-to-right text. Derive stops directly from the cold layout.
fn confirmed(cache: &Pagination, snapshot: &Snapshot, full: &[OutputPage]) -> Result<()> {
    let progress = cache.progress();
    let count = progress.confirmed as usize;
    assert!(count <= full.len());
    for expected in &full[..count] {
        let physical = expected.physical;
        let actual = cache.page(snapshot, physical)?;
        assert_eq!(actual.fragments, expected.fragments);
        assert_eq!(actual, expected);
        for (index, line) in expected.lines.iter().enumerate() {
            let y = line.baseline - line.line.ascent;
            let x = line.x;
            let hit = cache.hit(snapshot, physical, x, y)?;
            if line.repeated
                || !line.path.is_empty()
                || line.source.is_none() && line.cell.is_none()
            {
                assert_eq!(hit, None);
                continue;
            }
            let (target, bytes) = if let Some(cell) = line.cell {
                (EditTarget::Cell(cell), &line.line.bytes)
            } else {
                (
                    EditTarget::Object(line.object),
                    line.source.as_ref().unwrap(),
                )
            };
            assert_eq!(
                target.text(snapshot.model())?[bytes.clone()],
                line.text[line.line.bytes.clone()]
            );
            let position = TextPosition {
                page: physical,
                line: index,
                target,
                byte: bytes.start,
                affinity: Affinity::After,
                x,
                y,
            };
            assert_eq!(hit, Some(position));
            let anchor = snapshot.anchor_utf8(target, bytes.start, Affinity::After)?;
            assert_eq!(cache.locate(snapshot, &anchor)?, Some(position));
        }
    }
    if let Some(total) = progress.total {
        assert_eq!(total, progress.confirmed);
        assert_eq!(count, full.len());
    } else {
        let next = progress.confirmed + 1;
        assert_eq!(
            cache.page(snapshot, next),
            Err(PaginationError::UnconfirmedPage(next))
        );
        assert_eq!(
            cache.hit(snapshot, next, MARGIN, MARGIN),
            Err(PaginationError::UnconfirmedPage(next))
        );
    }
    Ok(())
}

fn finish(
    cache: &mut Pagination,
    snapshot: &Snapshot,
    faces: &mut Fonts,
) -> Result<Vec<OutputPage>> {
    let opts = options();
    let full = paginate(snapshot, &mut fonts(), &opts)?;
    assert_eq!(cache.finish(snapshot, faces, &opts)?, full.as_slice());
    confirmed(cache, snapshot, &full)?;
    Ok(full)
}

#[test]
fn split_row_resumes_at_the_viewport_and_a_later_edit_keeps_the_completed_table() -> Result<()> {
    let (doc, id, tail) = long_row()?;
    let snapshot = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut faces = fonts();
    let opts = options();
    let full = paginate(&snapshot, &mut fonts(), &opts)?;
    let body = address(id, 1, 0);
    let first = cache.through(&snapshot, &mut faces, &opts, 1)?;
    assert_eq!((first.confirmed, first.total), (2, None));
    assert_eq!(
        cache.complete(&snapshot, &faces, &opts),
        Err(PaginationError::IncompleteLayout)
    );
    confirmed(&cache, &snapshot, &full)?;
    let target = EditTarget::Cell(body);
    let at = target.text(snapshot.model())?.find("15\n").unwrap();
    let anchor = snapshot.anchor_utf8(target, at, Affinity::After)?;
    assert_eq!(
        cache.locate(&snapshot, &anchor),
        Err(PaginationError::IncompleteLayout)
    );

    let ahead = cache.through(&snapshot, &mut faces, &opts, 7)?;
    assert_eq!((ahead.confirmed, ahead.total), (8, None));
    confirmed(&cache, &snapshot, &full)?;
    let found = cache.locate(&snapshot, &anchor)?.unwrap();
    assert_eq!((found.page, found.byte), (8, at));
    assert_eq!(cache.through(&snapshot, &mut faces, &opts, 2)?, ahead);
    assert_eq!(cache.locate(&snapshot, &anchor)?, Some(found));
    assert_eq!(cache.finish(&snapshot, &mut faces, &opts)?, full.as_slice());
    confirmed(&cache, &snapshot, &full)?;

    let mut fragments = 0;
    let mut value = String::new();
    for page in full.iter().filter(|p| !p.fragments.is_empty()) {
        let header = page
            .fragments
            .iter()
            .find(|f| f.address == address(id, 0, 0))
            .unwrap();
        assert_eq!(header.repeated, fragments > 0);
        assert!(header.complete && !header.continued);
        let part = page.fragments.iter().find(|f| f.address == body).unwrap();
        assert_eq!(part.continued, fragments > 0);
        assert_eq!(part.complete, fragments == 12);
        assert!(part.bounds.top >= header.bounds.bottom && part.bounds.bottom > part.bounds.top);
        for run in page.lines.iter().filter(|l| l.cell == Some(body)) {
            assert_eq!(run.line.bytes.start, value.len());
            value.push_str(&run.text[run.line.bytes.clone()]);
        }
        fragments += 1;
    }
    assert_eq!(fragments, 13);
    assert_eq!(value, target.text(snapshot.model())?);
    let changed = doc.edit(snapshot.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(tail), &[(0..1, "A\nB\nC\nD")])
    })?;
    let after = finish(&mut cache, &changed, &mut faces)?;
    assert!(after.len() > full.len());
    assert!(cache.progress().reused_prefix > 0);
    assert_eq!(cache.progress().previous_total, Some(full.len() as u32));
    assert_eq!(cache.page(&snapshot, 1), Err(PaginationError::StaleLayout));
    assert_eq!(cache.locate(&changed, &anchor)?, Some(found));
    assert_eq!(printed(&after, tail), "A\nB\nC\nD");
    let restored = doc.undo(changed.version())?;
    assert_eq!(finish(&mut cache, &restored, &mut faces)?, full);
    Ok(())
}

#[test]
fn pending_cell_edit_undo_redo_and_table_removal_discard_the_old_continuation() -> Result<()> {
    let (doc, id, _) = long_row()?;
    let initial = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut faces = fonts();
    let opts = options();
    let target = EditTarget::Cell(address(id, 1, 0));
    let anchor = initial.anchor_utf8(target, 2, Affinity::After)?;
    let original = paginate(&initial, &mut fonts(), &opts)?;
    cache.through(&initial, &mut faces, &opts, 1)?;
    confirmed(&cache, &initial, &original)?;
    let start = cache.locate(&initial, &anchor)?.unwrap();
    assert_eq!((start.page, start.byte), (1, 2));

    let edited = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(target, &[(0..0, "X\nY\n")])
    })?;
    let expanded = paginate(&edited, &mut fonts(), &opts)?;
    let pending = cache.through(&edited, &mut faces, &opts, 1)?;
    assert_eq!((pending.confirmed, pending.total), (2, None));
    confirmed(&cache, &edited, &expanded)?;
    assert_eq!(
        cache.locate(&initial, &anchor),
        Err(PaginationError::StaleLayout)
    );
    let moved = cache.locate(&edited, &anchor)?.unwrap();
    assert_eq!((moved.page, moved.byte), (2, 6));

    let reverted = doc.undo(edited.version())?;
    cache.through(&reverted, &mut faces, &opts, 4)?;
    confirmed(&cache, &reverted, &original)?;
    assert_eq!(cache.locate(&reverted, &anchor)?, Some(start));
    assert_eq!(finish(&mut cache, &reverted, &mut faces)?, original);
    let redone = doc.redo(reverted.version())?;
    let part = cache.through(&redone, &mut faces, &opts, 1)?;
    assert_eq!((part.confirmed, part.total), (2, None));
    confirmed(&cache, &redone, &expanded)?;
    assert_eq!(cache.locate(&redone, &anchor)?, Some(moved));

    let removed = doc.edit(redone.version(), |tx| tx.remove(id).map(|_| ()))?;
    let short = finish(&mut cache, &removed, &mut faces)?;
    assert_eq!(short.len(), 1);
    assert!(short[0].fragments.is_empty());
    assert!(short[0].lines.iter().all(|l| l.object != id && !l.repeated));
    let restored = doc.undo(removed.version())?;
    assert_eq!(finish(&mut cache, &restored, &mut faces)?, expanded);
    assert_eq!(cache.locate(&restored, &anchor)?, Some(moved));
    Ok(())
}

#[test]
fn vertical_merge_split_and_empty_row_fragments_survive_page_boundaries() -> Result<()> {
    let mut table = Table::new(16, 2)?;
    for row in 1..16 {
        if row != 9 {
            table.set(row, 0, cell("A"))?;
            table.set(row, 1, cell(&row.to_string()))?;
        }
    }
    table.merge(1, 0, 8, 1)?;
    let (doc, id, _) = document(table, 4)?;
    let initial = doc.snapshot()?;
    let mut cache = Pagination::default();
    let mut faces = fonts();
    let opts = options();
    let first = cache.through(&initial, &mut faces, &opts, 1)?;
    assert_eq!((first.confirmed, first.total), (2, None));
    let original = finish(&mut cache, &initial, &mut faces)?;
    let merged = address(id, 1, 0);
    let spans: Vec<_> = original
        .iter()
        .flat_map(|p| &p.fragments)
        .filter(|f| f.address == merged)
        .map(|f| (f.continued, f.complete))
        .collect();
    assert_eq!(spans, [(false, false), (true, false), (true, true)]);
    for column in 0..2 {
        let blank = address(id, 9, column);
        let empty: Vec<_> = original
            .iter()
            .flat_map(|p| &p.fragments)
            .filter(|f| f.address == blank)
            .collect();
        assert_eq!(empty.len(), 1);
        let part = empty[0];
        assert!(part.complete && !part.continued && !part.repeated);
        assert!(part.bounds.bottom > part.bounds.top && part.bounds.right > part.bounds.left);
        let anchor = initial.anchor_utf8(EditTarget::Cell(blank), 0, Affinity::After)?;
        let stop = cache.locate(&initial, &anchor)?.unwrap();
        assert_eq!((stop.x, stop.y), (part.bounds.left, part.bounds.top));
    }
    let Object::Table(table) = initial.model().object(id)? else {
        unreachable!()
    };
    let mut split = table.clone();
    split.split(1, 0)?;
    let edited = doc.edit(initial.version(), |tx| tx.replace(id, Object::Table(split)))?;
    cache.through(&edited, &mut faces, &opts, 1)?;
    let expanded = finish(&mut cache, &edited, &mut faces)?;
    assert!(expanded.len() > original.len());
    assert!(
        expanded
            .iter()
            .flat_map(|p| &p.fragments)
            .any(|f| f.address == address(id, 2, 0))
    );
    assert!(
        !original
            .iter()
            .flat_map(|p| &p.fragments)
            .any(|f| f.address == address(id, 2, 0))
    );
    let undo = doc.undo(edited.version())?;
    assert_eq!(finish(&mut cache, &undo, &mut faces)?, original);
    let redo = doc.redo(undo.version())?;
    assert_eq!(finish(&mut cache, &redo, &mut faces)?, expanded);
    Ok(())
}

#[test]
fn table_viewport_does_not_visit_an_unsupported_object_beyond_the_requested_pages() -> Result<()> {
    let (doc, _, _) = long_row()?;
    let initial = doc.snapshot()?;
    let opts = options();
    let reference = paginate(&initial, &mut fonts(), &opts)?;
    let blocked = doc.edit(initial.version(), |tx| {
        tx.insert(Object::Drawing(Drawing {
            shape: Shape::Rectangle,
            ..picture()
        }))?;
        Ok(())
    })?;
    let id = *blocked.model().order().last().unwrap();
    let mut cache = Pagination::default();
    let mut faces = fonts();
    for requested in [1, 7] {
        let part = cache.through(&blocked, &mut faces, &opts, requested)?;
        assert_eq!((part.confirmed, part.total), (requested + 1, None));
        confirmed(&cache, &blocked, &reference)?;
    }
    assert_eq!(
        cache.finish(&blocked, &mut faces, &opts),
        Err(PaginationError::Unsupported(id))
    );
    assert_eq!(
        paginate(&blocked, &mut fonts(), &opts),
        Err(PaginationError::Unsupported(id))
    );
    let restored = doc.undo(blocked.version())?;
    assert_eq!(finish(&mut cache, &restored, &mut faces)?, reference);
    Ok(())
}

#[test]
fn page_count_footer_on_the_first_paragraph_also_applies_to_the_preceding_table() -> Result<()> {
    for field in [Field::NumPages, Field::SectionPages] {
        let (doc, _, _) = long_row()?;
        let initial = doc.snapshot()?;
        let owner = initial.model().order()[1];
        let mut props = initial.model().paragraph_properties(owner)?.clone();
        props.section.as_mut().unwrap().footer.odd = Some(vec![HeaderRun::Field(field)]);
        let snap = doc.edit(initial.version(), |tx| {
            tx.set_paragraph_properties(owner, props)
        })?;
        let mut cache = Pagination::default();
        let mut faces = fonts();
        let opts = options();
        let full = paginate(&snap, &mut fonts(), &opts)?;
        let count = full.len() as u32;
        assert!(count > 2);
        let progress = cache.through(&snap, &mut faces, &opts, 1)?;
        assert_eq!(progress.total, Some(count));
        confirmed(&cache, &snap, &full)?;
        let first = cache.page(&snap, 1)?;
        let footer = first
            .lines
            .iter()
            .find(|line| line.object == owner && line.source.is_none())
            .unwrap();
        assert_eq!(footer.text.as_ref(), count.to_string());
    }
    Ok(())
}

#[test]
fn paper_height_change_invalidates_both_tables_before_the_first_paragraph() -> Result<()> {
    let (doc, _, _) = long_row()?;
    let initial = doc.snapshot()?;
    let owner = initial.model().order()[1];
    let mut second = Table::new(1, 1)?;
    second.set(0, 0, cell("B"))?;
    let old = doc.edit(initial.version(), |tx| {
        let id = tx.insert(Object::Table(second))?;
        tx.move_to(id, 1)
    })?;
    let mut cache = Pagination::default();
    let mut faces = fonts();
    let small = finish(&mut cache, &old, &mut faces)?;
    let mut props = old.model().paragraph_properties(owner)?.clone();
    props.section.as_mut().unwrap().page.height += ROW_TWIPS;
    let changed = doc.edit(old.version(), |tx| {
        tx.set_paragraph_properties(owner, props)
    })?;
    let tall = finish(&mut cache, &changed, &mut faces)?;
    assert!(tall.len() < small.len());
    assert_eq!(cache.progress().reused_prefix, 0);
    assert_ne!(tall[0].height, small[0].height);
    let restored = doc.undo(changed.version())?;
    assert_eq!(finish(&mut cache, &restored, &mut faces)?, small);
    Ok(())
}
