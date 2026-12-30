use std::ops::Range;

use eoc_model::{
    BatchEdit, Break, Capability, CharacterStyle, ContentControl, DiagnosticKind, Document,
    EditTarget, Equation, Format, Model, ModelError, NamedStyle, Object, ObjectId,
    ParagraphProperties, Snapshot, Style, StyleId, StyleKind, TextFormat,
};

type Result<T> = std::result::Result<T, ModelError>;

fn control(
    tag: &str,
    bytes: Range<usize>,
    lock_content: bool,
    lock_control: bool,
) -> ContentControl {
    ContentControl {
        tag: tag.into(),
        alias: None,
        bytes,
        lock_content,
        lock_control,
    }
}

fn bold() -> Format {
    Format {
        bold: Some(true),
        ..Default::default()
    }
}

fn denied(doc: &Document, base: &Snapshot, id: ObjectId, result: Result<Snapshot>) -> Result<()> {
    assert_eq!(
        result.err(),
        Some(ModelError::Restricted {
            object: Some(id),
            level: Capability::Preserve,
            reason: DiagnosticKind::ProtectedRegion,
        })
    );
    let current = doc.snapshot()?;
    assert_eq!(current.version(), base.version());
    assert_eq!(current.content_id(), base.content_id());
    assert_eq!(current.model().order(), base.model().order());
    for &key in base.model().order() {
        assert_eq!(current.model().object(key)?, base.model().object(key)?);
        assert_eq!(
            current.model().text_formats(key)?,
            base.model().text_formats(key)?
        );
        assert_eq!(
            current.model().paragraph_properties(key)?,
            base.model().paragraph_properties(key)?
        );
    }
    Ok(())
}

fn character(model: &mut Model) -> Result<StyleId> {
    model.insert_named_style(
        NamedStyle::new("EOC", StyleKind::Character),
        Style {
            parent: None,
            format: Format {
                italic: Some(true),
                ..Default::default()
            },
        },
    )
}

#[test]
fn wrapper_lock_allows_editing_the_contents_but_prevents_unwrapping_or_replacing_the_paragraph()
-> Result<()> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("01\n2".into()))?;
    let style = character(&mut model)?;
    model.set_paragraph_properties(
        id,
        ParagraphProperties {
            controls: vec![control("1", 1..3, false, true)],
            ..Default::default()
        },
    )?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let changed = doc.edit(base.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(1..2, "形式")])?;
        tx.set_text_format(id, 1..4, bold())?;
        let mut props = tx.model().paragraph_properties(id)?.clone();
        props.characters.push(CharacterStyle { bytes: 4..7, style });
        props.breaks.push((7, Break::Column));
        tx.set_paragraph_properties(id, props)
    })?;
    assert_eq!(
        changed.model().object(id)?,
        &Object::Paragraph("0形式\n2".into())
    );
    let props = changed.model().paragraph_properties(id)?;
    assert_eq!(props.controls, [control("1", 1..8, false, true)]);
    assert_eq!(props.breaks, [(7, Break::Column)]);
    assert_eq!(props.characters, [CharacterStyle { bytes: 4..7, style }]);
    assert_eq!(
        changed.model().text_formats(id)?,
        [TextFormat {
            bytes: 1..4,
            format: bold()
        }]
    );
    let version = changed.version();
    for attempt in [
        doc.edit(version, |tx| {
            let mut next = props.clone();
            next.controls.clear();
            tx.set_paragraph_properties(id, next)
        }),
        doc.edit(version, |tx| tx.remove(id).map(drop)),
        doc.edit(version, |tx| {
            tx.replace(id, Object::Equation(Equation::Atom("1".into())))
        }),
    ] {
        denied(&doc, &changed, id, attempt)?;
    }
    let undone = doc.undo(version)?;
    assert_eq!(undone.content_id(), base.content_id());
    assert_eq!(
        doc.redo(undone.version())?.content_id(),
        changed.content_id()
    );
    Ok(())
}

fn protected() -> Result<(Document, ObjectId, StyleId)> {
    let mut model = Model::default();
    model.insert(Object::Paragraph("EOC".into()))?;
    let id = model.insert(Object::Paragraph("012\n34\n5".into()))?;
    let style = character(&mut model)?;
    model.set_text_format(id, 3..4, bold())?;
    model.set_paragraph_properties(
        id,
        ParagraphProperties {
            controls: vec![
                control("1", 2..5, true, false),
                control("2", 5..8, false, true),
            ],
            breaks: vec![(3, Break::Page), (6, Break::Column)],
            characters: vec![CharacterStyle { bytes: 3..4, style }],
            ..Default::default()
        },
    )?;
    Ok((Document::new(model)?, id, style))
}

#[test]
fn partial_overlap_cannot_clear_or_change_locked_text_runs_or_breaks() -> Result<()> {
    let (doc, id, style) = protected()?;
    let base = doc.snapshot()?;
    let version = base.version();
    let props = base.model().paragraph_properties(id)?;
    for attempt in [
        doc.edit(version, |tx| tx.set_text_format(id, 1..3, bold())),
        doc.edit(version, |tx| tx.set_text_format(id, 4..6, bold())),
        doc.edit(version, |tx| {
            tx.set_text_format(id, 3..4, Format::default())
        }),
        doc.edit(version, |tx| {
            tx.replace(id, Object::Paragraph("019\n34\n5".into()))
        }),
        doc.edit(version, |tx| {
            tx.set_text_format(id, 0..2, bold())?;
            let mut next = props.clone();
            next.characters.clear();
            tx.set_paragraph_properties(id, next)
        }),
        doc.edit(version, |tx| {
            let mut next = props.clone();
            next.characters[0].bytes = 3..6;
            tx.set_paragraph_properties(id, next)
        }),
        doc.edit(version, |tx| {
            let mut next = props.clone();
            next.breaks[0].1 = Break::Column;
            tx.set_paragraph_properties(id, next)
        }),
        doc.edit(version, |tx| {
            let mut next = props.clone();
            next.breaks.clear();
            tx.set_paragraph_properties(id, next)
        }),
    ] {
        denied(&doc, &base, id, attempt)?;
    }
    assert!(!doc.is_modified()? && !doc.can_undo(version)?);
    let outside = doc.edit(version, |tx| {
        tx.set_text_format(id, 0..2, bold())?;
        tx.set_text_format(id, 5..8, bold())?;
        let mut next = props.clone();
        next.characters.push(CharacterStyle { bytes: 5..6, style });
        next.breaks[1].1 = Break::Page;
        tx.set_paragraph_properties(id, next)
    })?;
    let now = outside.model().paragraph_properties(id)?;
    assert_eq!(now.breaks, [(3, Break::Page), (6, Break::Page)]);
    assert_eq!(now.characters[0], props.characters[0]);
    assert_eq!(now.characters[1], CharacterStyle { bytes: 5..6, style });
    assert_eq!(outside.model().text_formats(id)?.len(), 3);
    Ok(())
}

#[test]
fn edits_around_content_rebase_every_range_and_a_failed_batch_keeps_redo() -> Result<()> {
    let (doc, id, style) = protected()?;
    let base = doc.snapshot()?;
    let target = EditTarget::Object(id);
    let moved = doc.edit(base.version(), |tx| {
        tx.replace_utf8(target, &[(0..1, "形式"), (2..5, "2\n3"), (5..6, "形势")])
    })?;
    assert_eq!(target.text(moved.model())?, "形式12\n3形势\n5");
    assert_eq!(moved.changes().updated, [id].into());
    let now = moved.model().paragraph_properties(id)?;
    assert_eq!(
        now.controls,
        [
            control("1", 7..10, true, false),
            control("2", 10..18, false, true)
        ]
    );
    assert_eq!(now.breaks, [(8, Break::Page), (16, Break::Column)]);
    assert_eq!(now.characters, [CharacterStyle { bytes: 8..9, style }]);
    assert_eq!(
        moved.model().text_formats(id)?,
        [TextFormat {
            bytes: 8..9,
            format: bold()
        }]
    );
    denied(
        &doc,
        &moved,
        id,
        doc.edit(moved.version(), |tx| tx.set_text_format(id, 7..8, bold())),
    )?;
    let back = doc.undo(moved.version())?;
    assert_eq!(
        back.model().paragraph_properties(id)?,
        base.model().paragraph_properties(id)?
    );
    assert_eq!(
        back.model().text_formats(id)?,
        base.model().text_formats(id)?
    );
    assert_eq!(target.text(back.model())?, "012\n34\n5");
    let other = EditTarget::Object(back.model().order()[0]);
    let failed = doc.edit_batch(
        back.version(),
        &[
            BatchEdit::Text {
                target: other,
                bytes: 0..3,
                value: "0",
            },
            BatchEdit::Text {
                target,
                bytes: 0..1,
                value: "形式",
            },
            BatchEdit::Text {
                target,
                bytes: 2..3,
                value: "9",
            },
        ],
    );
    denied(&doc, &back, id, failed)?;
    assert!(!doc.is_modified()? && !doc.can_undo(back.version())? && doc.can_redo(back.version())?);
    let redone = doc.redo(back.version())?;
    assert_eq!(redone.content_id(), moved.content_id());
    assert_eq!(redone.model().paragraph_properties(id)?, now);
    Ok(())
}

#[test]
fn equal_final_text_cannot_hide_removal_of_locked_formatting_and_breaks() -> Result<()> {
    let (doc, id, _) = protected()?;
    let base = doc.snapshot()?;
    let result = doc.edit(base.version(), |tx| {
        tx.replace_utf8(
            EditTarget::Object(id),
            &[(0..1, "EOC"), (2..3, "2\n"), (3..4, "")],
        )
    });
    denied(&doc, &base, id, result)?;
    assert!(!doc.is_modified()? && !doc.can_undo(base.version())?);
    Ok(())
}

#[test]
fn adjacent_empty_controls_keep_their_order_and_only_the_first_receives_input() -> Result<()> {
    for locked in [true, false] {
        let mut model = Model::default();
        let id = model.insert(Object::Paragraph(String::new()))?;
        let controls = vec![
            control("1", 0..0, locked, false),
            control("2", 0..0, true, true),
        ];
        model.set_paragraph_properties(
            id,
            ParagraphProperties {
                controls: controls.clone(),
                ..Default::default()
            },
        )?;
        let doc = Document::new(model)?;
        let base = doc.snapshot()?;
        let target = EditTarget::Object(id);
        let result = doc.edit(base.version(), |tx| {
            tx.replace_utf8(target, &[(0..0, "形式")])
        });
        if locked {
            denied(&doc, &base, id, result)?;
            continue;
        }
        let inserted = result?;
        assert_eq!(target.text(inserted.model())?, "形式");
        assert_eq!(
            inserted.model().paragraph_properties(id)?.controls,
            [
                control("1", 0..6, false, false),
                control("2", 6..6, true, true)
            ]
        );
        denied(
            &doc,
            &inserted,
            id,
            doc.edit(inserted.version(), |tx| tx.remove(id).map(drop)),
        )?;
        let empty = doc.edit(inserted.version(), |tx| {
            tx.replace_utf8(target, &[(0..6, "")])
        })?;
        assert_eq!(empty.model().paragraph_properties(id)?.controls, controls);
        assert_eq!(target.text(empty.model())?, "");
        let restored = doc.undo(empty.version())?;
        assert_eq!(
            restored.model().paragraph_properties(id)?,
            inserted.model().paragraph_properties(id)?
        );
    }
    Ok(())
}
