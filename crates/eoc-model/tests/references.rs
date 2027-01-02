use std::ops::Range;

use eoc_model::{
    BodyField, Capability, ContentControl, DiagnosticKind, Document, EditTarget, FieldCode,
    KeptMarkup, Model, ModelError, Object, ParagraphProperties, ReferenceKind, SequenceAction,
    TextReference,
};

fn field(instruction: &str) -> BodyField {
    BodyField {
        instruction: instruction.to_owned(),
        dirty: false,
        locked: false,
    }
}

fn entry(bytes: Range<usize>, kind: ReferenceKind) -> TextReference {
    TextReference { bytes, kind }
}

#[test]
fn read_supported_instructions_without_losing_raw_commands() {
    let command = r#"  tOc \o "2-7" \h \z \u \n  "#;
    let toc = field(command);
    assert_eq!(
        toc.code(),
        Some(FieldCode::TableOfContents {
            first: 2,
            last: 7,
            pages: false
        })
    );
    assert_eq!(toc.instruction, command);
    for code in [
        r#"SEQ "EOC" \r 19 \* Arabic"#,
        r"seq EOC \* ARABIC \r 19 \* MERGEFORMAT",
    ] {
        assert_eq!(
            field(code).code(),
            Some(FieldCode::Sequence {
                name: "EOC",
                action: SequenceAction::Reset(19)
            })
        );
    }
    assert_eq!(
        field(r"pageref EOC \h").code(),
        Some(FieldCode::PageReference("EOC"))
    );
    assert_eq!(
        field(r#"ref "A B" \h"#).code(),
        Some(FieldCode::Reference("A B"))
    );
    for bad in [
        "",
        "PAGE 2",
        r"PAGE \*",
        r"PAGE \* nope",
        r"SEQ EOC \*",
        r"SEQ EOC \* \* Arabic",
        r"SEQ 0",
        r"SEQ EOC \r 1 \c",
        r"SEQ EOC \s 10",
        r#"TOC \o "0-4""#,
        r"TOC \o 4-2",
        r"REF",
        r#"REF "x"x"#,
        r#"REF "x"#,
    ] {
        assert_eq!(field(bad).code(), None, "{bad}");
    }
}

#[test]
fn overlapping_bookmarks_and_adjacent_field_links_rebase_in_one_transaction()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("AB初DE".into()))?;
    let original = vec![
        entry(0..6, ReferenceKind::Bookmark("A".into())),
        entry(1..7, ReferenceKind::Bookmark("B".into())),
        entry(1..2, ReferenceKind::Hyperlink("#A".into())),
        entry(2..5, ReferenceKind::Field(field("PAGE"))),
        entry(5..5, ReferenceKind::IndexEntry("D".into())),
        entry(5..7, ReferenceKind::Hyperlink("#B".into())),
    ];
    model.set_paragraph_properties(
        id,
        ParagraphProperties {
            references: original.clone(),
            ..Default::default()
        },
    )?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let changed = doc.edit(before.version(), |tx| {
        tx.replace_utf8(
            EditTarget::Object(id),
            &[(1..2, ""), (2..5, "10"), (6..7, "形势")],
        )
    })?;
    assert_eq!(
        changed.model().object(id)?,
        &Object::Paragraph("A10D形势".into())
    );
    let refs = &changed.model().paragraph_properties(id)?.references;
    assert_eq!(
        refs.iter().map(|r| r.bytes.clone()).collect::<Vec<_>>(),
        [0..4, 1..10, 1..3, 3..3, 3..10]
    );
    assert!(matches!(refs[2].kind, ReferenceKind::Field(_)));
    let undone = doc.undo(changed.version())?;
    assert_eq!(
        undone.model().paragraph_properties(id)?.references,
        original
    );
    assert_eq!(
        doc.redo(undone.version())?
            .model()
            .paragraph_properties(id)?
            .references,
        *refs
    );
    Ok(())
}

#[test]
fn invalid_offsets_overlapping_domains_and_locked_reference_changes_are_atomic()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("初abc".into()))?;
    let properties = ParagraphProperties {
        controls: vec![ContentControl {
            bytes: 3..5,
            tag: "EOC".into(),
            alias: None,
            lock_content: true,
            lock_control: false,
        }],
        references: vec![entry(3..5, ReferenceKind::Hyperlink("#A".into()))],
        ..Default::default()
    };
    model.set_paragraph_properties(id, properties.clone())?;
    for refs in [
        vec![entry(1..2, ReferenceKind::Bookmark("A".into()))],
        vec![entry(6..7, ReferenceKind::Bookmark("A".into()))],
        vec![entry(0..0, ReferenceKind::Hyperlink("#A".into()))],
        vec![
            entry(0..4, ReferenceKind::Field(field("PAGE"))),
            entry(3..5, ReferenceKind::Field(field("NUMPAGES"))),
        ],
        vec![
            entry(0..4, ReferenceKind::Hyperlink("#B".into())),
            entry(3..5, ReferenceKind::Hyperlink("#A".into())),
        ],
        vec![entry(0..3, ReferenceKind::IndexEntry("A".into()))],
        vec![entry(0..3, ReferenceKind::Field(field("")))],
    ] {
        assert_eq!(
            model.set_paragraph_properties(
                id,
                ParagraphProperties {
                    references: refs,
                    ..properties.clone()
                }
            ),
            Err(ModelError::InvalidLocation)
        );
    }
    let doc = Document::new(model)?;
    let version = doc.snapshot()?.version();
    let mut changed = properties.clone();
    changed.references.clear();
    assert!(matches!(
        doc.edit(version, |tx| tx.set_paragraph_properties(id, changed)),
        Err(ModelError::Restricted { .. })
    ));
    assert_eq!(doc.snapshot()?.version(), version);
    assert_eq!(
        doc.snapshot()?.model().paragraph_properties(id)?,
        &properties
    );
    Ok(())
}

/// References of one paragraph after an edit, and again after it was taken back.
fn moved(
    text: &str,
    references: &[TextReference],
    bytes: Range<usize>,
    value: &str,
) -> Result<Vec<(usize, usize)>, ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph(text.into()))?;
    let properties = ParagraphProperties {
        references: references.to_vec(),
        ..Default::default()
    };
    model.set_paragraph_properties(id, properties)?;
    let doc = Document::new(model)?;
    let edited = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(bytes, value)])
    })?;
    let undone = doc.undo(edited.version())?;
    assert_eq!(
        undone.model().paragraph_properties(id)?.references,
        references
    );
    let found = &edited.model().paragraph_properties(id)?.references;
    Ok(found.iter().map(|r| (r.bytes.start, r.bytes.end)).collect())
}

#[test]
fn text_typed_at_the_end_of_a_field_or_mark_stands_behind_it() -> Result<(), ModelError> {
    let page = || ReferenceKind::Field(field("PAGE"));
    let unknown = || ReferenceKind::Field(field("DOCPROPERTY Title"));
    let whole = || ReferenceKind::Kept(KeptMarkup::Field);
    for kind in [page(), unknown(), whole()] {
        let at = |bytes| [entry(bytes, kind.clone())];
        assert_eq!(moved("A12B", &at(1..3), 3..3, "x")?, [(1, 3)]);
        assert_eq!(moved("A12", &at(1..3), 3..3, "x")?, [(1, 3)]);
        assert_eq!(moved("A12B", &at(1..3), 1..1, "x")?, [(2, 4)]);
        assert_eq!(moved("12B", &at(0..2), 0..0, "x")?, [(1, 3)]);
        // Without text it stays in front of what is typed at the end of the paragraph.
        assert_eq!(moved("A", &at(1..1), 1..1, "x")?, [(1, 1)]);
        assert_eq!(moved("", &at(0..0), 0..0, "x")?, [(0, 0)]);
    }
    // A new result takes the place of the old one, and an open contents list goes on.
    assert_eq!(moved("A1B", &[entry(1..2, page())], 1..2, "12")?, [(1, 3)]);
    let toc = [entry(0..1, ReferenceKind::Field(field("TOC")))];
    assert_eq!(moved("A", &toc, 1..1, "x")?, [(0, 2)]);
    let bookmark = |bytes| entry(bytes, ReferenceKind::Bookmark("A".into()));
    let link = |bytes| entry(bytes, ReferenceKind::Hyperlink("#A".into()));
    // Text typed at the start goes into a bookmark, but not into a link.
    assert_eq!(moved("ABC", &[bookmark(1..2)], 2..2, "x")?, [(1, 2)]);
    assert_eq!(moved("ABC", &[bookmark(1..2)], 1..1, "x")?, [(1, 3)]);
    assert_eq!(moved("B", &[bookmark(0..1)], 0..0, "x")?, [(0, 2)]);
    assert_eq!(moved("AB", &[bookmark(1..1)], 1..1, "x")?, [(1, 1)]);
    assert_eq!(moved("ABC", &[link(1..2)], 2..2, "x")?, [(1, 2)]);
    assert_eq!(moved("ABC", &[link(1..2)], 1..1, "x")?, [(2, 3)]);
    assert_eq!(moved("B", &[link(0..1)], 0..0, "x")?, [(1, 2)]);
    // The first of two marks at one place is the outer one.
    for at in [0, 1] {
        let text = &"AB"[1 - at..];
        let inner = [link(at..at + 1), bookmark(at..at + 1)];
        assert_eq!(moved(text, &inner, at..at, "x")?, [(at + 1, at + 2); 2]);
        let outer = [bookmark(at..at + 1), link(at..at + 1)];
        let expected = [(at, at + 2), (at + 1, at + 2)];
        assert_eq!(moved(text, &outer, at..at, "x")?, expected);
    }
    Ok(())
}

#[test]
fn kept_markup_refuses_edits_across_it_and_cannot_be_added_or_dropped() -> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.insert(Object::Paragraph("ABCD".into()))?;
    let last = model.insert(Object::Paragraph("EF".into()))?;
    let kept = |bytes, kind| entry(bytes, ReferenceKind::Kept(kind));
    for (id, references) in [
        (
            first,
            vec![
                kept(1..2, KeptMarkup::Field),
                kept(3..3, KeptMarkup::FieldStart),
            ],
        ),
        (last, vec![kept(1..1, KeptMarkup::FieldEnd)]),
    ] {
        let properties = ParagraphProperties {
            references,
            ..Default::default()
        };
        model.set_paragraph_properties(id, properties)?;
    }
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let refused = |id| ModelError::Restricted {
        object: Some(id),
        level: Capability::Preserve,
        reason: DiagnosticKind::UnsupportedObject,
    };
    for (id, bytes) in [(first, 1..2), (first, 0..2), (first, 2..4), (last, 0..2)] {
        let edited = doc.edit(base.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(bytes, "")])
        });
        assert_eq!(edited.err(), Some(refused(id)));
    }
    let mut own = base.model().paragraph_properties(first)?.clone();
    own.references.clear();
    let dropped = doc.edit(base.version(), |tx| {
        tx.set_paragraph_properties(first, own.clone())
    });
    assert_eq!(dropped.err(), Some(refused(first)));
    let mut more = base.model().paragraph_properties(last)?.clone();
    more.references
        .push(entry(2..2, ReferenceKind::Field(field("QUOTE"))));
    let added = doc.edit(base.version(), |tx| tx.set_paragraph_properties(last, more));
    assert_eq!(added.err(), Some(ModelError::InvalidLocation));
    for id in [first, last] {
        let removed = doc.edit(base.version(), |tx| tx.remove(id).map(drop));
        assert_eq!(removed.err(), Some(refused(id)));
    }
    assert_eq!(doc.snapshot()?.version(), base.version());
    // With both ends of the field gone nothing is torn apart.
    doc.edit(base.version(), |tx| {
        tx.remove(first)?;
        tx.remove(last).map(drop)
    })?;
    Ok(())
}
