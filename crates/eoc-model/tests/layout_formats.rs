use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::ops::Range;

use eoc_model::{
    Cell, CellAddress, CellValue, DiagnosticKind, Document, Drawing, EditTarget, Format, Location,
    Model, ModelError, Object, Shape, Style, Table, TextFormat, WordFonts,
};

fn span(bytes: Range<usize>, format: Format) -> TextFormat {
    TextFormat { bytes, format }
}

fn face(name: &str) -> Format {
    Format {
        font_family: Some(name.into()),
        ..Format::default()
    }
}

#[test]
fn imported_formats_validate_all_ranges_before_binding_any_run() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("x\u{301}字y".into()))?;
    for bad in [
        vec![span(0..1, face("A")), span(0..3, face("B"))],
        vec![span(0..2, face("A"))],
        vec![span(0..1, face("A")), span(3..6, face(" "))],
        vec![span(3..3, face("A"))],
        vec![span(3..8, face("A"))],
    ] {
        assert_eq!(
            model.record_text_formats(id, &bad),
            Err(ModelError::InvalidLocation)
        );
        assert!(model.text_formats(id)?.is_empty());
    }
    model.record_text_formats(
        id,
        &[
            span(0..1, face("A")),
            span(1..3, face("B")),
            span(3..6, face("B")),
            span(6..7, Format::default()),
        ],
    )?;
    assert_eq!(
        model.text_formats(id)?,
        [span(0..1, face("A")), span(1..6, face("B"))]
    );
    assert_eq!(
        model.record_text_formats(id, &[]),
        Err(ModelError::InvalidLocation)
    );
    Ok(())
}

#[test]
fn word_slots_follow_characters_flags_and_language_hints() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("Aé中בبé“".into()))?;
    let slots = WordFonts {
        ascii: Some("Ascii".into()),
        ansi: Some("Ansi".into()),
        asian: Some("Asian".into()),
        complex: Some("Complex".into()),
        ..WordFonts::default()
    };
    model.record_word_fonts(id, 0..6, slots.clone())?;
    model.record_word_fonts(
        id,
        6..8,
        WordFonts {
            cs: true,
            ..slots.clone()
        },
    )?;
    model.record_word_fonts(
        id,
        8..10,
        WordFonts {
            rtl: true,
            ..slots.clone()
        },
    )?;
    model.record_word_fonts(
        id,
        10..15,
        WordFonts {
            hint_asian: true,
            chinese: true,
            ..slots
        },
    )?;
    assert_eq!(
        model.layout_formats(EditTarget::Object(id))?,
        [
            span(0..1, face("Ascii")),
            span(1..3, face("Ansi")),
            span(3..6, face("Asian")),
            span(6..10, face("Complex")),
            span(10..15, face("Asian")),
        ]
    );
    Ok(())
}

#[test]
fn direct_attributes_override_only_their_declared_fields() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("Ab中cd".into()))?;
    let root = model.insert_style(Style {
        parent: None,
        format: Format {
            bold: Some(true),
            italic: Some(true),
            font_size_hundredths_pt: NonZeroU32::new(1000),
            color_rgb: Some([1, 2, 3]),
            ..face("Base")
        },
    })?;
    let child = model.insert_style(Style {
        parent: Some(root),
        format: Format {
            italic: Some(false),
            font_size_hundredths_pt: NonZeroU32::new(1150),
            ..Format::default()
        },
    })?;
    model.set_style(id, Some(child))?;
    model.record_font(id, 1..6, "Source")?;
    let changes = Format {
        bold: Some(false),
        italic: Some(true),
        font_size_hundredths_pt: NonZeroU32::new(1375),
        color_rgb: Some([0, 0, 0]),
        ..Format::default()
    };
    model.set_text_format(id, 1..5, changes.clone())?;
    model.set_text_format(id, 2..5, face("Selection"))?;
    let base = model.resolve_style(child)?;
    let selected = Format {
        font_family: Some("Selection".into()),
        ..changes.clone()
    };
    assert_eq!(
        model.layout_formats(EditTarget::Object(id))?,
        [
            span(0..1, base.clone()),
            span(
                1..2,
                Format {
                    font_family: Some("Source".into()),
                    ..changes.clone()
                }
            ),
            span(2..5, selected.clone()),
            span(
                5..6,
                Format {
                    font_family: Some("Source".into()),
                    ..base.clone()
                }
            ),
            span(6..7, base),
        ]
    );
    assert_eq!(
        model.text_formats(id)?,
        &[span(1..2, changes), span(2..5, selected)]
    );
    Ok(())
}

#[test]
fn whole_graphemes_keep_the_first_source_without_rewriting_diagnostics() -> Result<(), ModelError> {
    let mut model = Model::default();
    let target = model.insert(Object::Paragraph("e\u{301}x👩\u{200d}💻".into()))?;
    model.record_text_runs(target, &[0..1, 1..3, 3..4, 4..8, 8..15])?;
    for (range, name) in [
        (0..1, "Latin"),
        (1..3, "Mark"),
        (3..4, "Latin"),
        (4..8, "Emoji"),
        (8..15, "Other"),
    ] {
        model.record_font(target, range, name)?;
    }
    let doc = Document::new(model)?;
    let snapshot = doc.snapshot()?;
    let object = EditTarget::Object(target);
    let expected = [span(0..4, face("Latin")), span(4..15, face("Emoji"))];
    let mut display = snapshot.model().layout_formats(object)?;
    assert_eq!(display, expected);
    display[0].format.font_family = Some("Substitute".into());
    let fonts = BTreeMap::from([("Substitute".into(), BTreeSet::from(['x', 'e', '\u{301}']))]);
    let diagnostics = snapshot.diagnostics(&fonts)?;
    let mut found = Vec::new();
    for diagnostic in &diagnostics {
        assert_eq!(diagnostic.kind, DiagnosticKind::MissingFont);
        let Location::Text {
            object,
            bytes,
            family,
        } = &diagnostic.location
        else {
            panic!()
        };
        assert_eq!(*object, target);
        found.push((bytes.clone(), family.as_ref()));
    }
    assert_eq!(
        found,
        [
            (0..1, "Latin"),
            (1..3, "Mark"),
            (3..4, "Latin"),
            (4..8, "Emoji"),
            (8..15, "Other")
        ]
    );
    assert_eq!(snapshot.model().layout_formats(object)?, expected);
    assert!(snapshot.model().text_formats(target)?.is_empty());
    assert_eq!(doc.snapshot()?.version(), snapshot.version());
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn table_cell_and_inline_declarations_are_layered_per_anchor() -> Result<(), ModelError> {
    let mut model = Model::default();
    let base = Format {
        bold: Some(true),
        color_rgb: Some([2, 3, 4]),
        font_size_hundredths_pt: NonZeroU32::new(1100),
        ..face("Table")
    };
    let table_style = model.insert_style(Style {
        parent: None,
        format: base.clone(),
    })?;
    let cell_parent = model.insert_style(Style {
        parent: None,
        format: Format {
            bold: Some(false),
            ..face("Cell")
        },
    })?;
    let cell_style = model.insert_style(Style {
        parent: Some(cell_parent),
        format: Format {
            italic: Some(true),
            ..Format::default()
        },
    })?;
    let mut table = Table::new(2, 3).unwrap();
    table
        .set(
            0,
            0,
            Cell {
                text: "a中z".into(),
                style: Some(cell_style),
                column_span: 2,
                ..Cell::default()
            },
        )
        .unwrap();
    table
        .set(
            1,
            0,
            Cell {
                text: "ab".into(),
                ..Cell::default()
            },
        )
        .unwrap();
    let id = model.insert(Object::Table(table))?;
    model.set_style(id, Some(table_style))?;
    let address = |row, column| CellAddress {
        table: id,
        row,
        column,
    };
    model.record_cell_font(address(0, 0), 1..4, "Inline")?;
    let cell = Format {
        bold: Some(false),
        italic: Some(true),
        font_family: Some("Cell".into()),
        ..base.clone()
    };
    assert_eq!(
        model.layout_formats(EditTarget::Cell(address(0, 0)))?,
        [
            span(0..1, cell.clone()),
            span(
                1..4,
                Format {
                    font_family: Some("Inline".into()),
                    ..cell.clone()
                }
            ),
            span(4..5, cell),
        ]
    );
    assert_eq!(
        model.layout_formats(EditTarget::Cell(address(1, 0)))?,
        [span(0..2, base)]
    );
    assert!(
        model
            .layout_formats(EditTarget::Cell(address(0, 2)))?
            .is_empty()
    );
    for invalid in [address(0, 1), address(2, 0), address(0, 3)] {
        assert_eq!(
            model.layout_formats(EditTarget::Cell(invalid)),
            Err(ModelError::InvalidCell(invalid))
        );
    }
    assert_eq!(
        model.layout_formats(EditTarget::Object(id)),
        Err(ModelError::InvalidLocation)
    );
    Ok(())
}

#[test]
fn unspecified_slots_and_plain_gaps_do_not_invent_or_join_formats() -> Result<(), ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("x中yz".into()))?;
    let target = EditTarget::Object(id);
    assert!(model.layout_formats(target)?.is_empty());
    let style = model.insert_style(Style {
        parent: None,
        format: face("Base"),
    })?;
    model.set_style(id, Some(style))?;
    model.record_word_fonts(
        id,
        1..4,
        WordFonts {
            ascii: Some("Unused".into()),
            ..WordFonts::default()
        },
    )?;
    model.set_text_format(id, 5..6, face("Base"))?;
    assert_eq!(
        model.layout_formats(target)?,
        [span(0..1, face("Base")), span(4..6, face("Base"))]
    );
    let empty = model.insert(Object::Paragraph(String::new()))?;
    model.record_word_fonts(
        empty,
        0..0,
        WordFonts {
            ascii: Some("Empty".into()),
            ..WordFonts::default()
        },
    )?;
    assert!(model.layout_formats(EditTarget::Object(empty))?.is_empty());
    Ok(())
}

#[test]
fn text_boxes_follow_edits_and_undo_without_stale_ranges() -> Result<(), ModelError> {
    let mut model = Model::default();
    let drawing = |shape| {
        Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 120,
            height_emu: 100,
            shape,
        })
    };
    let id = model.insert(drawing(Shape::TextBox("abc".into())))?;
    let target = EditTarget::Object(id);
    model.record_font(id, 1..2, "Source")?;
    model.set_text_format(
        id,
        1..2,
        Format {
            italic: Some(false),
            ..Format::default()
        },
    )?;
    let expected = Format {
        italic: Some(false),
        ..face("Source")
    };
    let rect = model.insert(drawing(Shape::Rectangle))?;
    assert_eq!(
        model.layout_formats(EditTarget::Object(rect)),
        Err(ModelError::InvalidLocation)
    );
    model.remove(rect)?;
    assert_eq!(
        model.layout_formats(EditTarget::Object(rect)),
        Err(ModelError::MissingObject(rect))
    );
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let after = doc.edit(before.version(), |tx| {
        tx.replace_utf8(target, &[(1..2, "中文")])
    })?;
    assert_eq!(
        after.model().layout_formats(target)?,
        [span(1..7, expected.clone())]
    );
    assert_eq!(
        before.model().layout_formats(target)?,
        [span(1..2, expected.clone())]
    );
    let undone = doc.undo(after.version())?;
    assert_eq!(
        undone.model().layout_formats(target)?,
        [span(1..2, expected)]
    );
    Ok(())
}

#[test]
fn a_font_over_a_whole_cell_follows_edits_and_copies_until_the_cell_is_empty()
-> Result<(), ModelError> {
    let mut table = Table::new(200, 3).unwrap();
    for row in 0..200 {
        let text = CellValue::Text(format!("text {row}"));
        table.set_value(row, 1, text).unwrap();
    }
    let mut model = Model::default();
    let id = model.insert(Object::Table(table))?;
    let at = |table, row| CellAddress {
        table,
        row,
        column: 1,
    };
    for row in 0..200 {
        let end = format!("text {row}").len();
        model.record_cell_font(at(id, row), 0..end, "Whole")?;
        for again in [0..end, 1..2] {
            assert_eq!(
                model.record_cell_font(at(id, row), again, "Whole"),
                Err(ModelError::InvalidLocation)
            );
        }
    }
    let copy = model.duplicate(id)?;
    let family = |model: &Model, cell| -> Result<Option<(std::ops::Range<usize>, String)>, _> {
        let formats = model.layout_formats(EditTarget::Cell(cell))?;
        assert!(formats.len() < 2);
        let found = formats
            .into_iter()
            .find_map(|f| Some((f.bytes, f.format.font_family?)));
        Ok::<_, ModelError>(found)
    };
    let doc = Document::new(model)?;
    let write = |row, text: &str| {
        doc.edit(doc.snapshot()?.version(), |tx| {
            let Object::Table(mut table) = tx.model().object(id)?.clone() else {
                unreachable!()
            };
            table
                .set_value(row, 1, CellValue::Text(text.into()))
                .unwrap();
            tx.replace(id, Object::Table(table))
        })
    };
    for text in ["another", "a", "longer than before"] {
        let edited = write(70, text)?;
        let expected = Some((0..text.len(), "Whole".to_owned()));
        assert_eq!(family(edited.model(), at(id, 70))?, expected);
    }
    write(70, "")?;
    let refilled = write(70, "new")?;
    assert_eq!(family(refilled.model(), at(id, 70))?, None);
    for cell in [at(id, 71), at(copy, 70), at(copy, 199)] {
        let end = format!("text {}", cell.row).len();
        let expected = Some((0..end, "Whole".to_owned()));
        assert_eq!(family(refilled.model(), cell)?, expected);
    }
    let issues = refilled.diagnostics(&BTreeMap::new())?;
    assert_eq!(issues.len(), 399);
    Ok(())
}
