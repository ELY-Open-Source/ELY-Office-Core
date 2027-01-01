use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::ops::Range;

use eoc_doc::{
    FieldId, FieldPages, FieldUpdate, ReferenceError, ReferenceTarget, reference_index,
    update_fields,
};
use eoc_model::{
    Affinity, BodyField, Cell, CellAddress, Document, EditTarget, Format, Model, ModelError,
    NamedStyle, Note, NumberFormat, Object, ObjectId, ParagraphFormat, ParagraphProperties,
    ReferenceKind, Section, SectionBreak, Snapshot, Style, StyleKind, Table, TextReference,
};

type Result<T> = std::result::Result<T, ReferenceError>;

fn mark(bytes: Range<usize>, kind: ReferenceKind) -> TextReference {
    TextReference { bytes, kind }
}

fn field(bytes: Range<usize>, instruction: &str) -> TextReference {
    mark(
        bytes,
        ReferenceKind::Field(BodyField {
            instruction: instruction.into(),
            locked: false,
            dirty: true,
        }),
    )
}

fn id(paragraph: ObjectId, index: usize) -> FieldId {
    FieldId { paragraph, index }
}

fn paragraph(model: &mut Model, text: &str, references: Vec<TextReference>) -> Result<ObjectId> {
    let p = model.insert(Object::Paragraph(text.into()))?;
    model.set_paragraph_properties(
        p,
        ParagraphProperties {
            references,
            ..ParagraphProperties::default()
        },
    )?;
    Ok(p)
}

fn heading(model: &mut Model, paragraph: ObjectId, level: u32) -> Result<()> {
    model.set_paragraph_format(
        paragraph,
        ParagraphFormat {
            heading_level: NonZeroU32::new(level),
            ..ParagraphFormat::default()
        },
    )?;
    Ok(())
}

fn text(snapshot: &Snapshot, paragraph: ObjectId) -> Result<&str> {
    Ok(EditTarget::Object(paragraph).text(snapshot.model())?)
}

fn references(snapshot: &Snapshot, paragraph: ObjectId) -> Result<&[TextReference]> {
    Ok(&snapshot.model().paragraph_properties(paragraph)?.references)
}

fn body(snapshot: &Snapshot, field: FieldId) -> Result<&BodyField> {
    match &references(snapshot, field.paragraph)?[field.index].kind {
        ReferenceKind::Field(value) => Ok(value),
        _ => Err(ReferenceError::InvalidField(field)),
    }
}

#[test]
fn outline_and_forward_references_use_the_same_new_caption_as_contents_and_index() -> Result<()> {
    let mut model = Model::default();
    let toc = paragraph(
        &mut model,
        "X|Y",
        vec![
            field(0..1, r#"TOC \o "1-2" \h \z"#),
            field(2..3, r#"TOC \o "2-3" \n"#),
        ],
    )?;
    let cross = paragraph(
        &mut model,
        "R P",
        vec![field(0..1, r"REF _A \h"), field(2..3, "PAGEREF _A")],
    )?;
    let a = paragraph(
        &mut model,
        "甲0",
        vec![
            mark(0..4, ReferenceKind::Bookmark("_A".into())),
            mark(0..0, ReferenceKind::IndexEntry("B".into())),
            field(3..4, r"SEQ X \s 1"),
        ],
    )?;
    let mut named = NamedStyle::new("H1", StyleKind::Paragraph);
    named.paragraph.heading_level = NonZeroU32::new(1);
    let style = model.insert_named_style(named, Style::default())?;
    model.set_style(a, Some(style))?;
    let b = paragraph(
        &mut model,
        "B",
        vec![
            mark(0..0, ReferenceKind::IndexEntry("B".into())),
            mark(1..1, ReferenceKind::IndexEntry("A".into())),
        ],
    )?;
    heading(&mut model, b, 2)?;
    let c = paragraph(
        &mut model,
        "C",
        vec![mark(1..1, ReferenceKind::IndexEntry("A".into()))],
    )?;
    heading(&mut model, c, 3)?;
    let index = paragraph(&mut model, "I", vec![field(0..1, "INDEX")])?;
    let nav = reference_index(&model)?;
    assert_eq!(
        nav.outline
            .iter()
            .map(|h| (h.level, h.target.paragraph))
            .collect::<Vec<_>>(),
        [(1, a), (2, b), (3, c)]
    );
    assert_eq!(nav.destinations[&id(cross, 0)], nav.bookmarks["_A"]);
    assert_eq!(nav.destinations[&id(cross, 1)], nav.bookmarks["_A"]);
    assert_eq!(
        nav.captions["X"],
        [ReferenceTarget {
            paragraph: a,
            bytes: 3..4
        }]
    );
    assert_eq!(nav.entries["A"].len(), 2);
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let pages = FieldPages {
        total: 12,
        pages: &BTreeMap::from([(a, 2), (b, 5), (c, 5)]),
    };
    let saved = update_fields(&doc, &base, &nav.fields, &pages, FieldUpdate::Rebuild)?;
    assert_eq!(text(&saved, toc)?, "甲1\t2\nB\t5|B\nC");
    assert_eq!(text(&saved, a)?, "甲1");
    assert_eq!(text(&saved, cross)?, "甲1 2");
    assert_eq!(text(&saved, index)?, "A\t5\nB\t2, 5");
    assert_eq!(references(&saved, toc)?[0].bytes, 0.."甲1\t2\nB\t5".len());
    assert_eq!(text(&base, cross)?, "R P");
    for &field in &nav.fields {
        assert!(!body(&saved, field)?.dirty);
    }
    let changed = doc.edit(saved.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(b), &[(0..1, "乙")])
    })?;
    let pages = FieldPages {
        total: 12,
        pages: &BTreeMap::from([(a, 2), (b, 11), (c, 11)]),
    };
    let numbered = update_fields(
        &doc,
        &changed,
        &nav.fields,
        &pages,
        FieldUpdate::PageNumbers,
    )?;
    assert_eq!(text(&numbered, toc)?, "甲1\t2\nB\t11|B\nC");
    assert_eq!(text(&numbered, index)?, text(&saved, index)?);
    let rebuilt = update_fields(&doc, &numbered, &nav.fields, &pages, FieldUpdate::Rebuild)?;
    assert_eq!(text(&rebuilt, toc)?, "甲1\t2\n乙\t11|乙\nC");
    assert_eq!(text(&rebuilt, index)?, "A\t11\nB\t2, 11");
    Ok(())
}

#[test]
fn selective_utf8_update_rebases_notes_links_styles_and_anchors_without_touching_locked_fields()
-> Result<()> {
    let mut model = Model::default();
    let target = paragraph(
        &mut model,
        "A😀B",
        vec![mark(1..5, ReferenceKind::Bookmark("K".into()))],
    )?;
    let note = Note {
        citation: Some("1".into()),
        body: "A\nB".into(),
        format: Default::default(),
    };
    let locked = mark(
        8..9,
        ReferenceKind::Field(BodyField {
            instruction: "PAGE".into(),
            locked: true,
            dirty: true,
        }),
    );
    let p = paragraph(
        &mut model,
        "甲0-中Q!",
        vec![
            mark(3..4, ReferenceKind::Bookmark("R".into())),
            field(3..4, r"REF K \* MERGEFORMAT"),
            mark(4..4, ReferenceKind::Footnote(note.clone())),
            mark(5..8, ReferenceKind::Hyperlink("#K".into())),
            locked.clone(),
            field(9..10, "REF MISSING"),
            mark(10..10, ReferenceKind::Endnote(note.clone())),
        ],
    )?;
    model.set_text_format(
        p,
        3..4,
        Format {
            bold: Some(true),
            ..Format::default()
        },
    )?;
    model.set_text_format(
        p,
        5..8,
        Format {
            italic: Some(true),
            ..Format::default()
        },
    )?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let anchor = base.anchor_utf8(EditTarget::Object(p), 5, Affinity::After)?;
    let pages = FieldPages {
        total: 0,
        pages: &BTreeMap::new(),
    };
    let changed = update_fields(
        &doc,
        &base,
        &[id(p, 1), id(p, 4)],
        &pages,
        FieldUpdate::Rebuild,
    )?;
    assert_eq!(text(&changed, p)?, "甲😀-中Q!");
    assert_eq!(changed.resolve_utf8(&anchor)?, 8);
    assert_eq!(text(&base, p)?, "甲0-中Q!");
    let refs = references(&changed, p)?;
    assert_eq!(refs[0].bytes, 3..7);
    assert_eq!(refs[1].bytes, 3..7);
    assert_eq!(refs[2], mark(7..7, ReferenceKind::Footnote(note.clone())));
    assert_eq!(refs[3], mark(8..11, ReferenceKind::Hyperlink("#K".into())));
    assert_eq!(refs[4], mark(11..12, locked.kind));
    assert_eq!(refs[5], field(12..13, "REF MISSING"));
    assert_eq!(refs[6], mark(13..13, ReferenceKind::Endnote(note)));
    assert!(!body(&changed, id(p, 1))?.dirty);
    let formats = changed.model().text_formats(p)?;
    assert_eq!(formats[0].bytes, 3..7);
    assert_eq!(formats[0].format.bold, Some(true));
    assert_eq!(formats[1].bytes, 8..11);
    assert_eq!(formats[1].format.italic, Some(true));
    let nav = reference_index(changed.model())?;
    assert_eq!(
        nav.internal_link("#K"),
        Some(&ReferenceTarget {
            paragraph: target,
            bytes: 1..5
        })
    );
    assert!(nav.internal_link("file:///A#K").is_none());
    assert!(nav.internal_link("#MISSING").is_none());
    assert_eq!(nav.hyperlinks["#K"][0].bytes, 8..11);
    assert_eq!(nav.footnotes[0].bytes, 7..7);
    assert_eq!(nav.endnotes[0].bytes, 13..13);
    let undone = doc.undo(changed.version())?;
    assert_eq!(undone.resolve_utf8(&anchor)?, 5);
    assert_eq!(references(&undone, p)?, references(&base, p)?);
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.resolve_utf8(&anchor)?, 8);
    assert_eq!(references(&redone, p)?, references(&changed, p)?);
    assert!(matches!(
        update_fields(&doc, &base, &[id(p, 1)], &pages, FieldUpdate::Rebuild),
        Err(ReferenceError::Model(ModelError::StaleRevision { .. }))
    ));
    Ok(())
}

#[test]
fn physical_pages_section_restarts_and_shared_pages_use_distinct_counts() -> Result<()> {
    let mut model = Model::default();
    let mut paragraphs = Vec::new();
    for section in [
        Some(Section {
            number_format: NumberFormat::UpperRoman,
            number_start: Some(8),
            ..Section::default()
        }),
        Some(Section {
            number_format: NumberFormat::LowerLetter,
            number_start: Some(1),
            ..Section::default()
        }),
        Some(Section {
            start: SectionBreak::Continuous,
            ..Section::default()
        }),
        None,
    ] {
        let p = paragraph(
            &mut model,
            "P/T/S",
            vec![
                field(0..1, "PAGE"),
                field(2..3, "NUMPAGES"),
                field(4..5, "SECTIONPAGES"),
            ],
        )?;
        let mut props = model.paragraph_properties(p)?.clone();
        props.section = section.map(Box::new);
        model.set_paragraph_properties(p, props)?;
        paragraphs.push(p);
    }
    let [a, b, c, d] = paragraphs[..] else {
        unreachable!()
    };
    let fields = reference_index(&model)?.fields;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let missing = FieldPages {
        total: 10,
        pages: &BTreeMap::from([(a, 1), (c, 6), (d, 9)]),
    };
    assert!(matches!(
        update_fields(&doc, &base, &fields, &missing, FieldUpdate::Rebuild),
        Err(ReferenceError::MissingPage { field, paragraph }) if field == id(a, 2) && paragraph == b
    ));
    let invalid = FieldPages {
        total: 10,
        pages: &BTreeMap::from([(a, 11)]),
    };
    assert!(matches!(
        update_fields(&doc, &base, &[id(a, 0)], &invalid, FieldUpdate::Rebuild),
        Err(ReferenceError::InvalidPage { field, paragraph }) if field == id(a, 0) && paragraph == a
    ));
    assert_eq!(doc.snapshot()?.version(), base.version());
    let pages = FieldPages {
        total: 10,
        pages: &BTreeMap::from([(a, 1), (b, 4), (c, 6), (d, 9)]),
    };
    let updated = update_fields(&doc, &base, &fields, &pages, FieldUpdate::Rebuild)?;
    assert_eq!(text(&updated, a)?, "VIII/X/III");
    assert_eq!(text(&updated, b)?, "a/j/c");
    assert_eq!(text(&updated, c)?, "3/10/5");
    assert_eq!(text(&updated, d)?, "6/10/5");
    let current = update_fields(&doc, &updated, &fields, &pages, FieldUpdate::Rebuild)?;
    assert_eq!(current.version(), updated.version());
    assert_eq!(
        doc.undo(current.version())?.model().object(a)?,
        base.model().object(a)?
    );
    Ok(())
}

#[test]
fn captions_restart_at_the_requested_heading_and_count_unselected_predecessors() -> Result<()> {
    let mut model = Model::default();
    let a = paragraph(&mut model, "A", vec![])?;
    heading(&mut model, a, 1)?;
    let p = paragraph(
        &mut model,
        "9,9",
        vec![field(0..1, r"SEQ P \s 1"), field(2..3, r"SEQ P \s 1")],
    )?;
    let b = paragraph(&mut model, "B", vec![])?;
    heading(&mut model, b, 2)?;
    let q = paragraph(
        &mut model,
        "0,0,0,0",
        vec![
            field(0..1, r"SEQ P \s 1"),
            field(2..3, r"SEQ P \c"),
            field(4..5, r"SEQ P \r 9"),
            field(6..7, r"SEQ P \n"),
        ],
    )?;
    let c = paragraph(&mut model, "C", vec![])?;
    heading(&mut model, c, 1)?;
    let r = paragraph(
        &mut model,
        "0,0",
        vec![field(0..1, r"SEQ P \s 1"), field(2..3, "SEQ Q")],
    )?;
    let nav = reference_index(&model)?;
    assert_eq!(nav.captions["P"].len(), 6);
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let pages = FieldPages {
        total: 0,
        pages: &BTreeMap::new(),
    };
    let updated = update_fields(&doc, &base, &nav.fields[1..], &pages, FieldUpdate::Rebuild)?;
    assert_eq!(text(&updated, p)?, "9,2");
    assert!(body(&updated, id(p, 0))?.dirty);
    assert_eq!(text(&updated, q)?, "3,3,9,10");
    assert_eq!(text(&updated, r)?, "1,1");
    Ok(())
}

#[test]
fn multiple_empty_results_can_share_a_start_with_an_existing_utf8_run() -> Result<()> {
    let mut model = Model::default();
    let p = paragraph(
        &mut model,
        "0中",
        vec![
            field(0..0, "SEQ X"),
            field(0..0, "NUMPAGES"),
            field(0..1, "PAGE"),
            mark(1..4, ReferenceKind::Hyperlink("#B".into())),
        ],
    )?;
    let q = paragraph(&mut model, "", vec![field(0..0, r"SEQ Y \r 12")])?;
    let fields = reference_index(&model)?.fields;
    let doc = Document::new(model)?;
    let pages = FieldPages {
        total: 14,
        pages: &BTreeMap::from([(p, 5)]),
    };
    let updated = update_fields(
        &doc,
        &doc.snapshot()?,
        &fields,
        &pages,
        FieldUpdate::Rebuild,
    )?;
    assert_eq!(text(&updated, p)?, "1145中");
    let refs = references(&updated, p)?;
    assert_eq!(refs[0].bytes, 0..1);
    assert_eq!(refs[1].bytes, 1..3);
    assert_eq!(refs[2].bytes, 3..4);
    assert_eq!(refs[3].bytes, 4..7);
    assert_eq!(text(&updated, q)?, "12");
    assert_eq!(references(&updated, q)?[0].bytes, 0..2);
    Ok(())
}

#[test]
fn duplicate_dangling_and_circular_targets_fail_without_publishing_partial_results() -> Result<()> {
    let mut model = Model::default();
    let a = paragraph(
        &mut model,
        "A",
        vec![
            mark(0..1, ReferenceKind::Bookmark("A".into())),
            field(0..1, "REF B"),
        ],
    )?;
    let b = paragraph(
        &mut model,
        "B",
        vec![
            mark(0..1, ReferenceKind::Bookmark("A".into())),
            field(0..1, "REF A"),
        ],
    )?;
    assert_eq!(
        reference_index(&model),
        Err(ReferenceError::DuplicateBookmark {
            name: "A".into(),
            first: ReferenceTarget {
                paragraph: a,
                bytes: 0..1
            },
            duplicate: ReferenceTarget {
                paragraph: b,
                bytes: 0..1
            },
        })
    );
    let mut props = model.paragraph_properties(b)?.clone();
    props.references[0].kind = ReferenceKind::Bookmark("B".into());
    model.set_paragraph_properties(b, props)?;
    let p = paragraph(
        &mut model,
        "1,0",
        vec![field(0..1, "NUMPAGES"), field(2..3, "PAGEREF C")],
    )?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let pages = FieldPages {
        total: 23,
        pages: &BTreeMap::new(),
    };
    assert!(matches!(
        update_fields(&doc, &base, &[id(p, 0), id(p, 1)], &pages, FieldUpdate::Rebuild),
        Err(ReferenceError::MissingBookmark { field, name }) if field == id(p, 1) && name == "C"
    ));
    assert!(matches!(
        update_fields(
            &doc,
            &base,
            &[id(a, 1), id(b, 1)],
            &pages,
            FieldUpdate::Rebuild
        ),
        Err(ReferenceError::Circular(_))
    ));
    assert!(matches!(
        update_fields(&doc, &base, &[id(a, 0)], &pages, FieldUpdate::Rebuild),
        Err(ReferenceError::InvalidField(field)) if field == id(a, 0)
    ));
    assert_eq!(doc.snapshot()?.version(), base.version());
    assert_eq!(text(&doc.snapshot()?, p)?, "1,0");
    let updated = update_fields(&doc, &base, &[id(a, 1)], &pages, FieldUpdate::Rebuild)?;
    assert_eq!(text(&updated, a)?, "B");
    assert!(body(&updated, id(b, 1))?.dirty);
    Ok(())
}

#[test]
fn page_number_only_preserves_manual_labels_and_detects_a_stale_contents_structure() -> Result<()> {
    let mut model = Model::default();
    let old = "甲\tA\t8\n乙\t9";
    let p = paragraph(
        &mut model,
        old,
        vec![
            field(0..old.len(), "TOC"),
            mark(0..3, ReferenceKind::Hyperlink("#H".into())),
            mark(8..11, ReferenceKind::Bookmark("_B".into())),
        ],
    )?;
    model.set_text_format(
        p,
        8..11,
        Format {
            italic: Some(true),
            ..Format::default()
        },
    )?;
    let a = paragraph(
        &mut model,
        "C",
        vec![mark(0..1, ReferenceKind::Bookmark("H".into()))],
    )?;
    let b = paragraph(&mut model, "D", vec![])?;
    heading(&mut model, a, 1)?;
    heading(&mut model, b, 2)?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let pages = FieldPages {
        total: 30,
        pages: &BTreeMap::from([(a, 12), (b, 25)]),
    };
    let updated = update_fields(&doc, &base, &[id(p, 0)], &pages, FieldUpdate::PageNumbers)?;
    assert_eq!(text(&updated, p)?, "甲\tA\t12\n乙\t25");
    assert_eq!(references(&updated, p)?[1].bytes, 0..3);
    assert_eq!(references(&updated, p)?[2].bytes, 9..12);
    assert_eq!(updated.model().text_formats(p)?[0].bytes, 9..12);
    let changed = doc.edit(updated.version(), |tx| {
        tx.set_paragraph_format(b, ParagraphFormat::default())
    })?;
    assert!(matches!(
        update_fields(&doc, &changed, &[id(p, 0)], &pages, FieldUpdate::PageNumbers),
        Err(ReferenceError::InvalidContents(field)) if field == id(p, 0)
    ));
    assert_eq!(doc.snapshot()?.version(), changed.version());
    Ok(())
}

#[test]
fn ambiguous_bookmarks_and_broken_graphemes_roll_back_every_selected_paragraph() -> Result<()> {
    let mut model = Model::default();
    let a = paragraph(&mut model, "0", vec![field(0..1, "NUMPAGES")])?;
    let b = paragraph(
        &mut model,
        "123",
        vec![
            field(0..3, "NUMPAGES"),
            mark(1..2, ReferenceKind::Bookmark("B".into())),
        ],
    )?;
    let c = paragraph(&mut model, "e\u{301}", vec![field(0..1, "NUMPAGES")])?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let pages = FieldPages {
        total: 24,
        pages: &BTreeMap::new(),
    };
    assert!(matches!(
        update_fields(&doc, &base, &[id(a, 0), id(b, 0)], &pages, FieldUpdate::Rebuild),
        Err(ReferenceError::Overlap { field, reference: 1 }) if field == id(b, 0)
    ));
    assert!(matches!(
        update_fields(
            &doc,
            &base,
            &[id(a, 0), id(c, 0)],
            &pages,
            FieldUpdate::Rebuild
        ),
        Err(ReferenceError::Model(ModelError::InvalidLocation))
    ));
    let current = doc.snapshot()?;
    assert_eq!(current.version(), base.version());
    assert_eq!(text(&current, a)?, "0");
    assert!(body(&current, id(a, 0))?.dirty);
    Ok(())
}

/// A table of one row. Returns it with the first paragraph of every cell.
fn row(model: &mut Model, texts: &[&str]) -> Result<(ObjectId, Vec<ObjectId>)> {
    let mut table = Table::new(1, texts.len() as u32).unwrap();
    for (column, text) in (0..).zip(texts) {
        let cell = Cell {
            text: (*text).into(),
            ..Cell::default()
        };
        table.set(0, column, cell).unwrap();
    }
    let id = model.insert(Object::Table(table))?;
    model.adopt_cells(id)?;
    let mut blocks = Vec::new();
    for column in 0..texts.len() as u32 {
        blocks.push(model.story(at(id, column))?[0]);
    }
    Ok((id, blocks))
}

fn at(table: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table,
        row: 0,
        column,
    }
}

fn refer(model: &mut Model, paragraph: ObjectId, references: Vec<TextReference>) -> Result<()> {
    let properties = ParagraphProperties {
        references,
        ..ParagraphProperties::default()
    };
    Ok(model.set_paragraph_properties(paragraph, properties)?)
}

#[test]
fn cells_take_part_in_outline_captions_notes_and_bookmarks_in_reading_order() -> Result<()> {
    let mut model = Model::default();
    let cross = paragraph(&mut model, "R", vec![field(0..1, "REF _C")])?;
    let (_, cells) = row(&mut model, &["0 A", "0"])?;
    let [a, b] = cells[..] else { unreachable!() };
    let references = vec![
        mark(0..3, ReferenceKind::Bookmark("_C".into())),
        field(0..1, "SEQ X"),
    ];
    refer(&mut model, a, references)?;
    heading(&mut model, a, 1)?;
    let note = ReferenceKind::Footnote(Note::default());
    refer(&mut model, b, vec![field(0..1, "SEQ X"), mark(1..1, note)])?;
    let last = paragraph(&mut model, "0", vec![field(0..1, "SEQ X")])?;
    let index = reference_index(&model)?;
    assert_eq!(index.outline.len(), 1);
    assert_eq!(index.outline[0].target.paragraph, a);
    assert_eq!(index.bookmarks["_C"].paragraph, a);
    assert_eq!(index.footnotes[0].paragraph, b);
    let captions: Vec<_> = index.captions["X"].iter().map(|c| c.paragraph).collect();
    assert_eq!(captions, [a, b, last]);
    assert_eq!(
        index.fields,
        [id(cross, 0), id(a, 1), id(b, 0), id(last, 0)]
    );
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let pages = FieldPages {
        total: 1,
        pages: &BTreeMap::new(),
    };
    let updated = update_fields(&doc, &base, &index.fields, &pages, FieldUpdate::Rebuild)?;
    for (paragraph, expected) in [(cross, "1 A"), (a, "1 A"), (b, "2"), (last, "3")] {
        assert_eq!(text(&updated, paragraph)?, expected);
    }
    let undone = doc.undo(updated.version())?;
    assert_eq!(text(&undone, a)?, "0 A");
    assert_eq!(text(&undone, last)?, "0");
    Ok(())
}

#[test]
fn a_leading_table_has_the_section_of_the_first_body_paragraph() -> Result<()> {
    for sectioned in [true, false] {
        let mut model = Model::default();
        let (_, cells) = row(&mut model, &["P"])?;
        refer(&mut model, cells[0], vec![field(0..1, "PAGE")])?;
        if sectioned {
            let first = paragraph(&mut model, "", Vec::new())?;
            let section = Section {
                number_format: NumberFormat::UpperRoman,
                number_start: Some(4),
                ..Section::default()
            };
            let properties = ParagraphProperties {
                section: Some(Box::new(section)),
                ..ParagraphProperties::default()
            };
            model.set_paragraph_properties(first, properties)?;
        }
        let doc = Document::new(model)?;
        let base = doc.snapshot()?;
        let pages = FieldPages {
            total: 2,
            pages: &BTreeMap::from([(cells[0], 2)]),
        };
        let selected = [id(cells[0], 0)];
        let updated = update_fields(&doc, &base, &selected, &pages, FieldUpdate::Rebuild)?;
        let expected = if sectioned { "V" } else { "2" };
        assert_eq!(text(&updated, cells[0])?, expected);
        let absent = FieldPages {
            total: 2,
            pages: &BTreeMap::new(),
        };
        let result = update_fields(&doc, &updated, &selected, &absent, FieldUpdate::Rebuild);
        assert!(matches!(
            result,
            Err(ReferenceError::MissingPage { paragraph, .. }) if paragraph == cells[0]
        ));
    }
    Ok(())
}

#[test]
fn a_contents_list_grows_inside_its_cell_and_does_not_reach_the_next_one() -> Result<()> {
    let mut model = Model::default();
    let (table, cells) = row(&mut model, &["H1\t1\nH2\t1", "9"])?;
    let [first, other] = cells[..] else {
        unreachable!()
    };
    let second = model.story(at(table, 0))?[1];
    refer(&mut model, first, vec![field(0..4, r#"TOC \o "1-1""#)])?;
    let following = |references| ParagraphProperties {
        references,
        continues_contents: true,
        ..ParagraphProperties::default()
    };
    model.set_paragraph_properties(second, following(Vec::new()))?;
    model.set_paragraph_properties(other, following(vec![field(0..1, "PAGE")]))?;
    let mut places = BTreeMap::from([(other, 1)]);
    for title in ["H1", "H2", "H3"] {
        let p = paragraph(&mut model, title, Vec::new())?;
        heading(&mut model, p, 1)?;
        places.insert(p, 1);
    }
    let index = reference_index(&model)?;
    assert_eq!(index.fields, [id(first, 0), id(other, 0)]);
    assert!(index.parents.is_empty());
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let pages = FieldPages {
        total: 1,
        pages: &places,
    };
    let updated = update_fields(&doc, &base, &[id(first, 0)], &pages, FieldUpdate::Rebuild)?;
    let story = updated.model().story(at(table, 0))?;
    let mut lines = Vec::new();
    for &entry in story {
        lines.push(text(&updated, entry)?);
    }
    assert_eq!(lines, ["H1\t1", "H2\t1", "H3\t1"]);
    assert_eq!((story[0], story[2]), (first, second));
    assert_eq!(updated.model().order(), base.model().order());
    assert_eq!(text(&updated, other)?, "9");
    let undone = doc.undo(updated.version())?;
    assert_eq!(undone.model().story(at(table, 0))?, [first, second]);
    Ok(())
}
