use std::ops::Range;

use eoc_model::{
    BodyField, ContentControl, Document, EditTarget, FieldCode, Model, ModelError, Object,
    ParagraphProperties, ReferenceKind, SequenceAction, TextReference,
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
