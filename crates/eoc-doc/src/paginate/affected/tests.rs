use super::*;
use eoc_model::{
    BodyField, CharacterStyle, Comment, CommentThread, Crop, Document, Drawing, EditTarget, Field,
    Format, ListLevel, ListSuffix, Marker, NamedStyle, NumberFormat, Numbering, Picture,
    PictureData, Shape, Style, StyleKind, WordSettings,
};

fn paragraph(model: &mut Model) -> Result<ObjectId> {
    Ok(model.insert(Object::Paragraph("ABC".into()))?)
}

fn section(model: &mut Model, runs: Option<Vec<HeaderRun>>) -> Result<ObjectId> {
    let p = paragraph(model)?;
    let mut paper = Section::default();
    paper.header.odd = runs;
    model.set_paragraph_properties(
        p,
        ParagraphProperties {
            section: Some(Box::new(paper)),
            ..ParagraphProperties::default()
        },
    )?;
    Ok(p)
}

fn changed(
    before: &Snapshot,
    after: &Snapshot,
    old: &PrintOptions,
    new: &PrintOptions,
) -> Result<Objects> {
    let (left, right) = (Shown::new(before, old)?, Shown::new(after, new)?);
    super::changed((before, &left), (after, &right))
}

fn diff(before: &Snapshot, after: &Snapshot) -> Result<Objects> {
    let options = PrintOptions::default();
    changed(before, after, &options, &options)
}

#[test]
fn skipped_revisions_use_the_net_change_and_local_hyphenation_is_symmetric() -> Result<()> {
    let mut model = Model::default();
    let a = paragraph(&mut model)?;
    let b = paragraph(&mut model)?;
    let c = paragraph(&mut model)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let first = doc.edit(base.version(), |tx| {
        tx.replace(a, Object::Paragraph("A".into()))
    })?;
    let second = doc.edit(first.version(), |tx| {
        tx.replace(b, Object::Paragraph("B".into()))
    })?;
    assert_eq!(diff(&first, &second)?, Objects::from([b]));
    assert_eq!(diff(&base, &second)?, Objects::from([a, b]));
    let third = doc.edit(second.version(), |tx| {
        tx.replace(a, Object::Paragraph("ABC".into()))
    })?;
    assert_eq!(diff(&base, &third)?, Objects::from([b]));
    let mut old = PrintOptions::default();
    old.hyphens.insert(c, vec![1]);
    let mut new = old.clone();
    new.hyphens.insert(c, vec![2]);
    new.hyphens.insert(a, vec![]);
    assert_eq!(changed(&third, &third, &old, &new)?, Objects::from([a, c]));
    assert_eq!(changed(&third, &third, &new, &old)?, Objects::from([a, c]));
    let changed = doc.edit(third.version(), |tx| {
        tx.remove(c)?;
        tx.insert(Object::Paragraph("D".into()))?;
        Ok(())
    })?;
    let d = *changed.model().order().last().unwrap();
    assert_eq!(diff(&third, &changed)?, Objects::from([c, d]));
    assert_eq!(
        diff(&changed, &doc.undo(changed.version())?)?,
        Objects::from([c, d])
    );
    let foreign = Document::new(Model::default())?.snapshot()?;
    assert_eq!(
        diff(&base, &foreign),
        Err(PaginationError::Model(ModelError::WrongDocument))
    );
    Ok(())
}

#[test]
fn linked_headers_observe_visible_bookmarks_but_not_locked_fields_or_cached_body_results()
-> Result<()> {
    let mut model = Model::default();
    let first = section(
        &mut model,
        Some(vec![HeaderRun::Field(Field::Reference("_A".into()))]),
    )?;
    let next = section(&mut model, None)?;
    let stopped = section(&mut model, Some(vec![]))?;
    let field = BodyField {
        instruction: r"REF _A \h".into(),
        dirty: true,
        locked: false,
    };
    let cached = paragraph(&mut model)?;
    model.set_paragraph_properties(
        cached,
        ParagraphProperties {
            references: vec![TextReference {
                bytes: 0..1,
                kind: ReferenceKind::Field(field.clone()),
            }],
            ..ParagraphProperties::default()
        },
    )?;
    let locked = section(
        &mut model,
        Some(vec![HeaderRun::Field(Field::Stored {
            field: BodyField {
                locked: true,
                ..field
            },
            result: "A".into(),
            complex: true,
        })]),
    )?;
    let target = paragraph(&mut model)?;
    model.set_paragraph_properties(
        target,
        ParagraphProperties {
            references: vec![TextReference {
                bytes: 0..1,
                kind: ReferenceKind::Bookmark("_A".into()),
            }],
            ..ParagraphProperties::default()
        },
    )?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let outside = doc.edit(before.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(target), &[(2..3, "D")])
    })?;
    assert_eq!(diff(&before, &outside)?, Objects::from([target]));
    let inside = doc.edit(outside.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(target), &[(0..1, "X")])
    })?;
    assert_eq!(
        diff(&outside, &inside)?,
        Objects::from([first, next, target])
    );
    let shown = doc.edit(inside.version(), |tx| {
        let mut props = tx.model().paragraph_properties(locked)?.clone();
        let field = &mut props.section.as_mut().unwrap().header.odd.as_mut().unwrap()[0];
        if let HeaderRun::Field(Field::Stored { field, .. }) = field {
            field.locked = false;
        }
        tx.set_paragraph_properties(locked, props)
    })?;
    let hidden = doc.edit(shown.version(), |tx| {
        tx.set_text_format(
            target,
            0..1,
            Format {
                hidden: Some(true),
                ..Format::default()
            },
        )
    })?;
    assert_eq!(
        diff(&shown, &hidden)?,
        Objects::from([first, next, locked, target])
    );
    let options = PrintOptions {
        show_hidden: true,
        ..PrintOptions::default()
    };
    assert_eq!(
        changed(&shown, &hidden, &options, &options)?,
        Objects::from([target])
    );
    let unlinked = doc.edit(hidden.version(), |tx| {
        let mut props = tx.model().paragraph_properties(stopped)?.clone();
        props.section.as_mut().unwrap().header.odd = None;
        tx.set_paragraph_properties(stopped, props)
    })?;
    assert_eq!(diff(&hidden, &unlinked)?, Objects::from([stopped]));
    let updated = doc.edit(unlinked.version(), |tx| {
        let mut props = tx.model().paragraph_properties(first)?.clone();
        props.section.as_mut().unwrap().header.odd = Some(vec![HeaderRun::Text("A".into())]);
        tx.set_paragraph_properties(first, props)
    })?;
    assert_eq!(
        diff(&unlinked, &updated)?,
        Objects::from([first, next, stopped])
    );
    Ok(())
}

#[test]
fn list_numbering_stops_at_a_restart_and_ignores_other_instances() -> Result<()> {
    let mut model = Model::default();
    let mut ids = Vec::new();
    let levels: std::sync::Arc<[_]> = [ListLevel {
        marker: Marker::Number(NumberFormat::Decimal),
        pattern: "%1.".into(),
        start: 1,
        indent: Some(720),
        first_line: Some(-360),
        suffix: ListSuffix::Tab,
        restart_after: None,
        tab: None,
        alignment: None,
        format: Format::default(),
    }]
    .into();
    for (instance, restart) in [
        ("A", None),
        ("B", None),
        ("A", None),
        ("A", Some(4)),
        ("A", None),
    ] {
        let id = paragraph(&mut model)?;
        let mut props = ParagraphProperties::default();
        props.flow.numbering = Some(Numbering {
            instance: instance.into(),
            levels: levels.clone(),
            restart,
            level: 0,
        });
        model.set_paragraph_properties(id, props)?;
        ids.push(id);
    }
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let removed = doc.edit(base.version(), |tx| {
        tx.remove(ids[0])?;
        Ok(())
    })?;
    assert_eq!(diff(&base, &removed)?, Objects::from([ids[0], ids[2]]));
    assert_eq!(diff(&removed, &base)?, Objects::from([ids[0], ids[2]]));
    Ok(())
}

#[test]
fn paragraph_and_character_style_ancestors_invalidate_only_their_actual_users() -> Result<()> {
    let mut model = Model::default();
    model.set_word_settings(WordSettings {
        default_format: Format {
            color_rgb: Some([1, 2, 3]),
            ..Format::default()
        },
        ..WordSettings::default()
    })?;
    let pstyle = model.insert_named_style(
        NamedStyle::new("P", StyleKind::Paragraph),
        Style {
            format: Format {
                color_rgb: Some([4, 5, 6]),
                ..Format::default()
            },
            ..Style::default()
        },
    )?;
    let root =
        model.insert_named_style(NamedStyle::new("A", StyleKind::Character), Style::default())?;
    let child = model.insert_named_style(
        NamedStyle::new("B", StyleKind::Character),
        Style {
            parent: Some(root),
            ..Style::default()
        },
    )?;
    let a = paragraph(&mut model)?;
    let b = paragraph(&mut model)?;
    paragraph(&mut model)?;
    model.set_style(a, Some(pstyle))?;
    model.set_style(b, Some(pstyle))?;
    model.set_paragraph_properties(
        a,
        ParagraphProperties {
            characters: vec![CharacterStyle {
                bytes: 1..2,
                style: child,
            }],
            ..ParagraphProperties::default()
        },
    )?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let color = doc.edit(base.version(), |tx| {
        tx.update_style(
            root,
            Style {
                format: Format {
                    color_rgb: Some([1, 2, 3]),
                    ..Format::default()
                },
                ..Style::default()
            },
        )
    })?;
    assert_eq!(diff(&base, &color)?, Objects::from([a]));
    let size = doc.edit(color.version(), |tx| {
        tx.update_style(
            pstyle,
            Style {
                format: Format {
                    bold: Some(true),
                    ..Format::default()
                },
                ..Style::default()
            },
        )
    })?;
    assert_eq!(diff(&color, &size)?, Objects::from([a, b]));
    Ok(())
}

#[test]
fn reanchoring_and_removing_a_picture_reaches_the_old_and_new_text_owners() -> Result<()> {
    let mut model = Model::default();
    let a = paragraph(&mut model)?;
    let b = paragraph(&mut model)?;
    paragraph(&mut model)?;
    let svg: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><rect width="1" height="1"/></svg>"#;
    let picture = model.insert(Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 1234,
        height_emu: 1234,
        shape: Shape::Picture(Picture {
            data: PictureData::new(svg.into(), 1, 1)?,
            crop: Crop::default(),
            alt_text: String::new(),
        }),
    }))?;
    model.set_picture_anchor(picture, a, 0)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let moved = doc.edit(base.version(), |tx| tx.set_picture_anchor(picture, b, 2))?;
    assert_eq!(diff(&base, &moved)?, Objects::from([a, b, picture]));
    let removed = doc.edit(moved.version(), |tx| {
        tx.remove(picture)?;
        Ok(())
    })?;
    assert_eq!(diff(&moved, &removed)?, Objects::from([b, picture]));
    assert_eq!(diff(&base, &removed)?, Objects::from([a, picture]));
    Ok(())
}

#[test]
fn thread_changes_only_reach_printed_comments_and_revisions_are_body_edits() -> Result<()> {
    let mut model = Model::default();
    let a = paragraph(&mut model)?;
    let b = paragraph(&mut model)?;
    let comment = model.record_comment(
        Comment {
            target: CommentTarget::Text {
                paragraph: a,
                bytes: 0..1,
            },
            author: "A".into(),
            created_unix_ms: 0,
            text: "1".into(),
        },
        CommentThread::default(),
    )?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let resolved = doc.edit(base.version(), |tx| tx.set_comment_resolved(comment, true))?;
    assert!(diff(&base, &resolved)?.is_empty());
    let options = PrintOptions {
        comments: true,
        ..PrintOptions::default()
    };
    assert_eq!(
        changed(&base, &resolved, &options, &options)?,
        Objects::from([a])
    );
    let revision = doc.track_text(resolved.version(), b, 1..2, "D", "A", None)?;
    assert_eq!(diff(&resolved, &revision)?, Objects::from([b]));
    assert_eq!(
        changed(&base, &revision, &options, &options)?,
        Objects::from([a, b])
    );
    let removed = doc.edit(revision.version(), |tx| {
        tx.remove_comment(comment)?;
        Ok(())
    })?;
    assert_eq!(
        changed(&revision, &removed, &options, &options)?,
        Objects::from([a])
    );
    Ok(())
}

#[test]
fn merged_cells_invalidate_the_covered_series_without_touching_a_neighboring_column() -> Result<()>
{
    use eoc_model::{Cell, CellRange, Chart, ChartKind, Series, Table};

    let mut model = Model::default();
    let mut grid = Table::new(2, 3)?;
    let mut cell = Cell {
        column_span: 2,
        text: "1".into(),
        ..Cell::default()
    };
    grid.set(0, 0, cell.clone())?;
    let table = model.insert(Object::Table(grid.clone()))?;
    let series = |column| {
        let range = CellRange {
            table,
            first_row: 0,
            first_column: column,
            row_count: 2,
            column_count: 1,
        };
        Object::Chart(Chart::new(
            String::new(),
            vec![Series::new("A".into(), ChartKind::Column, range)],
        ))
    };
    let inside = model.insert(series(1))?;
    model.insert(series(2))?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    cell.text = "2".into();
    grid.set(0, 0, cell)?;
    let after = doc.edit(before.version(), |tx| {
        tx.replace(table, Object::Table(grid))
    })?;
    assert_eq!(diff(&before, &after)?, Objects::from([table, inside]));
    assert_eq!(diff(&after, &before)?, Objects::from([table, inside]));
    Ok(())
}

#[test]
fn inactive_first_page_slots_still_link_later_sections_and_number_restarts_end_the_chain()
-> Result<()> {
    let mut model = Model::default();
    let mut create = |first, restart, footer| -> Result<ObjectId> {
        let id = paragraph(&mut model)?;
        let mut paper = Section {
            different_first: first,
            number_start: restart,
            ..Section::default()
        };
        paper.footer.first = footer;
        model.set_paragraph_properties(
            id,
            ParagraphProperties {
                section: Some(Box::new(paper)),
                ..ParagraphProperties::default()
            },
        )?;
        Ok(id)
    };
    let source = create(true, Some(1), Some(vec![HeaderRun::Text("A".into())]))?;
    let inherited = create(false, None, None)?;
    let shown = create(true, None, None)?;
    create(true, Some(8), Some(Vec::new()))?;
    create(true, None, None)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let replaced = doc.edit(base.version(), |tx| {
        let mut props = tx.model().paragraph_properties(source)?.clone();
        props.section.as_mut().unwrap().footer.first = Some(vec![HeaderRun::Text("B".into())]);
        tx.set_paragraph_properties(source, props)
    })?;
    assert_eq!(diff(&base, &replaced)?, Objects::from([source, shown]));
    let changed = doc.edit(replaced.version(), |tx| {
        let mut props = tx.model().paragraph_properties(source)?.clone();
        props.section.as_mut().unwrap().number_start = Some(7);
        tx.set_paragraph_properties(source, props)
    })?;
    assert_eq!(
        diff(&replaced, &changed)?,
        Objects::from([source, inherited, shown])
    );
    Ok(())
}
