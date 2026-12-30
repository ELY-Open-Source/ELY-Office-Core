use super::*;
use eoc_doc::{
    FieldCommand, FieldId, ReferenceError, paginate_for_print, reference_index, refresh_fields,
};
use eoc_model::{BodyField, EditTarget, ModelError, Snapshot};
use std::ops::Range;

fn code(bytes: Range<usize>, instruction: &str) -> TextReference {
    TextReference {
        bytes,
        kind: ReferenceKind::Field(BodyField {
            instruction: instruction.into(),
            locked: false,
            dirty: true,
        }),
    }
}

fn attach(model: &mut Model, id: ObjectId, references: Vec<TextReference>) -> Result<()> {
    let mut props = model.paragraph_properties(id)?.clone();
    props.references = references;
    model.set_paragraph_properties(id, props)?;
    Ok(())
}

fn text(s: &Snapshot, id: ObjectId) -> &str {
    EditTarget::Object(id).text(s.model()).unwrap()
}

#[test]
fn page_fields_and_bookmarks_start_on_their_actual_line_across_a_manual_break() -> Result<()> {
    let mut model = Model::default();
    let mut layout = section(3, 5200);
    layout.number_start = Some(8);
    layout.number_format = NumberFormat::UpperRoman;
    let p = paragraph(&mut model, "0|0\n0|0|0|0", layout)?;
    let mut props = model.paragraph_properties(p)?.clone();
    props.breaks = vec![(3, Break::Page)];
    props.references = vec![
        code(0..1, r"PAGE \* Arabic"),
        code(2..3, "PAGEREF K"),
        TextReference {
            bytes: 4..5,
            kind: ReferenceKind::Bookmark("K".into()),
        },
        code(4..5, r"PAGE \*roman"),
        code(6..7, r"NUMPAGES \* Arabic"),
        code(8..9, r"SECTIONPAGES \* roman"),
        code(10..11, r"SEQ EOC \r 2 \* ALPHABETIC"),
    ];
    model.set_paragraph_properties(p, props)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let ids = reference_index(base.model())?.fields;
    let mut f = fonts();
    let updated = refresh_fields(&doc, &base, &mut f, &options(), FieldCommand::Update(&ids))?;
    assert_eq!(text(&updated, p), "8|IX\nix|2|ii|B");
    let pages = paginate(&updated, &mut f, &options())?;
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].displayed, "VIII");
    assert_eq!(pages[1].displayed, "IX");
    assert_eq!(pages[1].lines[0].source, Some(5..14));
    assert_eq!(
        updated.model().paragraph_properties(p)?.breaks,
        vec![(4, Break::Page)]
    );
    let unchanged = refresh_fields(
        &doc,
        &updated,
        &mut f,
        &options(),
        FieldCommand::Update(&ids),
    )?;
    assert_eq!(unchanged.version(), updated.version());
    let undone = doc.undo(unchanged.version())?;
    assert_eq!(text(&undone, p), text(&base, p));
    assert!(!doc.can_undo(undone.version())?);
    Ok(())
}

#[test]
fn section_pages_use_real_shared_or_forced_starts_including_parity_fillers() -> Result<()> {
    for (start, width, expected) in [
        (SectionBreak::Continuous, 2000, ("1", "1", 1)),
        (SectionBreak::Continuous, 2400, ("1", "1", 2)),
        (SectionBreak::OddPage, 2000, ("2", "1", 3)),
    ] {
        let mut model = Model::default();
        let a = paragraph(&mut model, "0", section(4, 2000))?;
        let mut layout = section(4, width);
        layout.start = start;
        let b = paragraph(&mut model, "0", layout)?;
        for p in [a, b] {
            attach(&mut model, p, vec![code(0..1, "SECTIONPAGES")])?;
        }
        let doc = Document::new(model)?;
        let base = doc.snapshot()?;
        let (printed, pages) = paginate_for_print(
            &base,
            &mut fonts(),
            &PrintOptions {
                update_fields: true,
                ..options()
            },
        )?;
        assert_eq!(
            (text(&printed, a), text(&printed, b), pages.len()),
            expected
        );
        assert_eq!(doc.snapshot()?.version(), base.version());
        assert_eq!(doc.mark_saved(&printed), Err(ModelError::WrongDocument));
    }
    Ok(())
}

#[test]
fn paginating_a_long_cached_page_count_reaches_the_smaller_result_before_publishing() -> Result<()>
{
    let mut model = Model::default();
    let stale = "9".repeat(60);
    let id = paragraph(&mut model, &stale, section(1, 500))?;
    attach(&mut model, id, vec![code(0..stale.len(), "NUMPAGES")])?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let mut f = fonts();
    let old = paginate(&base, &mut f, &options())?;
    assert!(old.len() > 9);
    let fields = reference_index(base.model())?.fields;
    let next = refresh_fields(
        &doc,
        &base,
        &mut f,
        &options(),
        FieldCommand::Update(&fields),
    )?;
    assert_eq!(next.version().revision, base.version().revision + 1);
    assert_eq!(text(&next, id), "1");
    assert_eq!(paginate(&next, &mut f, &options())?.len(), 1);
    assert_eq!(text(&doc.undo(next.version())?, id), stale);
    Ok(())
}

#[test]
fn cyclic_roman_page_counts_report_the_conflicting_field_without_an_edit_or_print() -> Result<()> {
    let mut model = Model::default();
    let mut content = "A\n".repeat(7);
    let start = content.len();
    content.push_str("IX");
    let id = paragraph(&mut model, &content, section(1, 360))?;
    let mut props = model.paragraph_properties(id)?.clone();
    props.references = vec![code(start..content.len(), r"NUMPAGES \* ROMAN")];
    props.breaks = (0..7).map(|index| (2 * index + 1, Break::Page)).collect();
    model.set_paragraph_properties(id, props)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let mut f = fonts();
    assert_eq!(paginate(&base, &mut f, &options())?.len(), 8);
    let field = FieldId {
        paragraph: id,
        index: 0,
    };
    let expected = PaginationError::Reference(ReferenceError::Unstable(field));
    assert_eq!(
        refresh_fields(
            &doc,
            &base,
            &mut f,
            &options(),
            FieldCommand::Update(&[field])
        )
        .err(),
        Some(expected.clone())
    );
    assert_eq!(
        paginate_for_print(
            &base,
            &mut f,
            &PrintOptions {
                update_fields: true,
                ..options()
            }
        )
        .err(),
        Some(expected)
    );
    assert_eq!(base.version(), doc.snapshot()?.version());
    assert!(!doc.can_undo(base.version())?);
    Ok(())
}

#[test]
fn a_locked_child_never_changes_through_an_unlocked_coincident_parent() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "7", section(2, 2000))?;
    let mut child = code(0..1, "PAGE");
    let ReferenceKind::Field(inner) = &mut child.kind else {
        unreachable!()
    };
    inner.locked = true;
    attach(&mut model, p, vec![code(0..1, "NUMPAGES"), child])?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let fields = reference_index(base.model())?.fields;
    for ids in [&fields[..1], &fields[1..], &fields[..]] {
        let snapshot = refresh_fields(
            &doc,
            &base,
            &mut fonts(),
            &options(),
            FieldCommand::Update(ids),
        )?;
        assert_eq!(snapshot.version(), base.version());
    }
    assert_eq!(text(&doc.snapshot()?, p), "7");
    Ok(())
}

#[test]
fn rebuilding_away_a_nested_entry_preserves_the_identity_of_selected_following_fields() -> Result<()>
{
    let mut model = Model::default();
    let contents = paragraph(&mut model, "A\t0\nB\t0|9", section(8, 4800))?;
    attach(
        &mut model,
        contents,
        vec![
            code(0..7, "TOC"),
            code(2..3, "PAGEREF A"),
            code(6..7, "PAGEREF B"),
            code(8..9, "NUMPAGES"),
        ],
    )?;
    for name in ["A", "B"] {
        let id = model.insert(Object::Paragraph(name.to_owned()))?;
        if name == "B" {
            model.set_paragraph_format(
                id,
                ParagraphFormat {
                    heading_level: NonZeroU32::new(1),
                    ..ParagraphFormat::default()
                },
            )?;
        }
        attach(
            &mut model,
            id,
            vec![TextReference {
                bytes: 0..1,
                kind: ReferenceKind::Bookmark(name.to_owned()),
            }],
        )?;
    }
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let fields = reference_index(base.model())?.fields;
    let next = refresh_fields(
        &doc,
        &base,
        &mut fonts(),
        &options(),
        FieldCommand::Update(&[fields[0], fields[3]]),
    )?;
    assert_eq!(text(&next, contents), "B\t1|1");
    let mut children = vec![
        code(0..3, "TOC"),
        code(2..3, "PAGEREF B"),
        code(4..5, "NUMPAGES"),
    ];
    for reference in &mut children {
        if let ReferenceKind::Field(field) = &mut reference.kind {
            field.dirty = false;
        }
    }
    assert_eq!(
        next.model().paragraph_properties(contents)?.references,
        children
    );
    let undone = doc.undo(next.version())?;
    assert_eq!(text(&undone, contents), "A\t0\nB\t0|9");
    assert_eq!(text(&doc.redo(undone.version())?, contents), "B\t1|1");
    Ok(())
}

#[test]
fn a_collapsed_field_starts_on_the_empty_line_following_a_hard_break() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "A\n", section(2, 2000))?;
    let mut props = model.paragraph_properties(p)?.clone();
    props.breaks = vec![(1, Break::Page)];
    props.references = vec![code(2..2, "PAGE")];
    model.set_paragraph_properties(p, props)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let ids = reference_index(base.model())?.fields;
    let next = refresh_fields(
        &doc,
        &base,
        &mut fonts(),
        &options(),
        FieldCommand::Update(&ids),
    )?;
    assert_eq!(text(&next, p), "A\n2");
    assert_eq!(
        next.model().paragraph_properties(p)?.references[0].bytes,
        2..3
    );
    Ok(())
}

#[test]
fn refresh_and_print_do_not_reveal_hidden_bookmark_text_in_a_reference_or_contents() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(&mut model, "0|0", section(8, 4800))?;
    attach(
        &mut model,
        p,
        vec![code(0..1, "REF K"), code(2..3, r"TOC \n")],
    )?;
    let heading = model.insert(Object::Paragraph("AXB".into()))?;
    model.set_paragraph_format(
        heading,
        ParagraphFormat {
            heading_level: NonZeroU32::new(1),
            ..ParagraphFormat::default()
        },
    )?;
    attach(
        &mut model,
        heading,
        vec![TextReference {
            bytes: 0..3,
            kind: ReferenceKind::Bookmark("K".into()),
        }],
    )?;
    model.record_text_formats(
        heading,
        &[eoc_model::TextFormat {
            bytes: 1..2,
            format: Format {
                hidden: Some(true),
                ..Format::default()
            },
        }],
    )?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    for (show_hidden, expected) in [(false, "AB|AB"), (true, "AXB|AXB"), (false, "AB|AB")] {
        let options = PrintOptions {
            show_hidden,
            update_fields: true,
            ..options()
        };
        let (preview, pages) = paginate_for_print(&base, &mut fonts(), &options)?;
        assert_eq!(text(&preview, p), expected);
        assert_eq!(printed(&pages, p), expected);
        assert_eq!(doc.snapshot()?.version(), base.version());
    }
    let ids = reference_index(base.model())?.fields;
    let updated = refresh_fields(
        &doc,
        &base,
        &mut fonts(),
        &options(),
        FieldCommand::Update(&ids),
    )?;
    assert_eq!(text(&updated, p), "AB|AB");
    assert_eq!(text(&updated, heading), "AXB");
    Ok(())
}
