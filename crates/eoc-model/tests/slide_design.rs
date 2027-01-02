use std::collections::BTreeMap;

use eoc_model::{
    Alignment, BoxDesign, BoxFit, BoxParagraph, BoxProperties, BoxVertical, Document, Drawing,
    DrawingStyle, EditTarget, Fill, Format, ListLevel, ListSuffix, Marker, MeasuredLine, Model,
    ModelError, NumberFormat, Numbering, Object, PageDesign, ParagraphFlow, Placeholder,
    PlaceholderKind, Shape, SlideDesign, SlideLayer, SlideLayout, SlideMaster, SlidePaint,
    TextFormat, Theme, ThemeColor, ThemeFont,
};

fn drawing(value: &str) -> Drawing {
    Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 220,
        height_emu: 80,
        shape: Shape::TextBox(value.into()),
    }
}

fn placeholder(index: Option<u32>) -> Placeholder {
    Placeholder {
        kind: PlaceholderKind::Body,
        index,
    }
}

fn source(rgb: [u8; 3]) -> SlideDesign {
    let theme = Theme {
        major: "1".into(),
        minor: "2".into(),
        colors: BTreeMap::from([(ThemeColor::Accent1, rgb), (ThemeColor::Dark1, [0; 3])]),
    };
    let mut master = SlideMaster {
        theme: Some("1".into()),
        ..SlideMaster::default()
    };
    master.layer.background = Some(SlidePaint::Theme(ThemeColor::Accent1));
    let role = master
        .layer
        .placeholders
        .entry(placeholder(None))
        .or_default();
    role.paragraph.theme_color = Some(ThemeColor::Accent1);
    role.paragraph.format.bold = Some(true);
    role.paragraph.flow.start = Some(20);
    role.margins = [Some(4), None, None, None];
    let mut layout = SlideLayout {
        master: "1".into(),
        ..SlideLayout::default()
    };
    let slot = layout
        .layer
        .placeholders
        .entry(placeholder(Some(7)))
        .or_default();
    slot.paragraph.theme_font = Some(ThemeFont::Major);
    slot.paragraph.flow.end = Some(10);
    slot.margins[3] = Some(20);
    slot.fill = Some(SlidePaint::Theme(ThemeColor::Accent1));
    let mut defaults = SlideLayer::default();
    defaults.text.paragraph.format.italic = Some(true);
    SlideDesign {
        themes: BTreeMap::from([("1".into(), theme)]),
        masters: BTreeMap::from([("1".into(), master)]),
        layouts: BTreeMap::from([("1".into(), layout)]),
        defaults,
        own_fields: false,
    }
}

fn page() -> PageDesign {
    PageDesign {
        layout: Some("1".into()),
        ..PageDesign::default()
    }
}

fn body() -> BoxDesign {
    BoxDesign {
        placeholder: Some(placeholder(Some(7))),
        ..BoxDesign::default()
    }
}

#[test]
fn editing_the_master_keeps_page_slot_paragraph_and_utf8_run_overrides() -> Result<(), ModelError> {
    let mut model = Model::default();
    let first = model.begin_slide()?;
    let second = model.begin_slide()?;
    model.set_slide_design(source([1, 2, 3]))?;
    model.set_page_design(first, page())?;
    let mut local = page();
    local.layer.background = Some(SlidePaint::None);
    local.layer.text.paragraph.format.italic = Some(false);
    model.set_page_design(second, local)?;
    let id = model.insert_on_slide(first, drawing("形式\n123"))?;
    let peer = model.insert_on_slide(second, drawing("EOC"))?;
    let mut design = body();
    design.properties.rotation = Some(-5400000);
    design.paragraphs.entry(1).or_default().format.bold = Some(false);
    model.set_box_design(id, design)?;
    model.set_box_design(peer, body())?;
    model.set_drawing_style(
        id,
        DrawingStyle {
            angle: 120000,
            ..DrawingStyle::default()
        },
    )?;
    let run = TextFormat {
        bytes: 3..8,
        format: Format {
            color_rgb: Some([7, 7, 7]),
            ..Format::default()
        },
    };
    model.record_text_formats(id, std::slice::from_ref(&run))?;
    assert_eq!(
        model.record_text_formats(id, &[run]),
        Err(ModelError::InvalidLocation)
    );
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let original = before.model().effective_box(id)?;
    let p = &original.paragraphs[0];
    assert_eq!(p.format.font_family.as_deref(), Some("1"));
    assert_eq!(p.flow.start, Some(20));
    assert_eq!(p.flow.end, Some(10));
    assert_eq!(p.format.bold, Some(true));
    assert_eq!(p.format.italic, Some(true));
    assert_eq!(p.formats[0].bytes, 0..3);
    assert_eq!(p.formats[1].bytes, 3..6);
    assert_eq!(original.paragraphs[1].bytes, 7..10);
    assert_eq!(original.paragraphs[1].formats[0].bytes, 0..1);
    assert_eq!(original.paragraphs[1].format.bold, Some(false));
    assert_eq!(original.rotation, -5400000);
    assert_eq!(original.style.angle, 120000);
    assert_eq!(original.style.fill, Some(Fill::Solid([1, 2, 3, 255])));
    let after = doc.edit(before.version(), |tx| {
        let mut updated = source([4, 5, 6]);
        updated.masters.get_mut("1").unwrap().layer.text.margins[1] = Some(12);
        tx.set_slide_design(updated)
    })?;
    let changed = after.model().effective_box(id)?;
    assert!(after.changes().slides.contains(&first));
    assert!(after.changes().invalidated.contains(&id));
    assert_eq!(changed.margins, [4, 12, 0, 20]);
    assert_eq!(
        changed.paragraphs[0].formats[0].format.color_rgb,
        Some([4, 5, 6])
    );
    assert_eq!(
        changed.paragraphs[0].formats[1].format.color_rgb,
        Some([7, 7, 7])
    );
    assert_eq!(
        after.model().slide_background(first)?,
        Some(Fill::Solid([4, 5, 6, 255]))
    );
    assert_eq!(after.model().slide_background(second)?, None);
    assert_eq!(
        after.model().effective_box(peer)?.paragraphs[0]
            .format
            .italic,
        Some(false)
    );
    assert_eq!(before.model().effective_box(id)?, original);
    let undone = doc.undo(after.version())?;
    assert_eq!(undone.model().effective_box(id)?, original);
    let redone = doc.redo(undone.version())?;
    assert_eq!(redone.model().effective_box(id)?, changed);
    Ok(())
}

#[test]
fn importing_colliding_ancestors_twice_preserves_both_presentation_defaults()
-> Result<(), ModelError> {
    let mut source_model = Model::default();
    let a = source_model.begin_slide()?;
    source_model.set_slide_design(source([1, 2, 3]))?;
    source_model.set_page_design(a, page())?;
    let id = source_model.insert_on_slide(a, drawing("EOC"))?;
    source_model.set_box_design(id, body())?;
    let mut other = source([3, 2, 1]);
    other.defaults.text.paragraph.format.italic = Some(false);
    let imported = other.import(source_model.slide_design(), source_model.page_design(a)?)?;
    assert_ne!(imported.layout, page().layout);
    assert_eq!(
        other.import(source_model.slide_design(), &page())?,
        imported
    );
    assert_eq!(
        (other.layouts.len(), other.masters.len(), other.themes.len()),
        (2, 2, 2)
    );
    let mut destination = Model::default();
    let original = destination.begin_slide()?;
    let b = destination.begin_slide()?;
    destination.set_slide_design(other)?;
    destination.set_page_design(original, page())?;
    destination.set_page_design(b, imported)?;
    let local = destination.insert_on_slide(original, drawing("EOC"))?;
    destination.set_box_design(local, body())?;
    let copy = destination.insert_on_slide(b, drawing("EOC"))?;
    destination.set_box_design(copy, body())?;
    assert_eq!(
        destination.effective_box(copy)?,
        source_model.effective_box(id)?
    );
    assert_eq!(
        destination.effective_box(local)?.paragraphs[0]
            .format
            .italic,
        Some(false)
    );
    let duplicate = destination.duplicate_slide(b)?;
    assert_eq!(
        destination.page_design(duplicate)?,
        destination.page_design(b)?
    );
    assert_eq!(
        destination.slide_background(duplicate)?,
        Some(Fill::Solid([1, 2, 3, 255]))
    );
    assert_eq!(
        destination.slide_background(original)?,
        Some(Fill::Solid([3, 2, 1, 255]))
    );
    destination.validate_slide_design()
}

#[test]
fn invalid_ancestry_slots_and_geometry_never_publish_partial_edits() -> Result<(), ModelError> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    model.set_slide_design(source([8; 3]))?;
    model.set_page_design(slide, page())?;
    let id = model.insert_on_slide(slide, drawing("形式"))?;
    let mut design = body();
    design.properties.paragraph.theme_color = Some(ThemeColor::Dark1);
    model.set_box_design(id, design)?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    for mut broken in [source([0; 3]), source([1; 3]), source([2; 3])] {
        match broken.themes["1"].colors[&ThemeColor::Accent1][0] {
            0 => broken.themes.clear(),
            1 => broken.masters.clear(),
            _ => {
                broken
                    .themes
                    .get_mut("1")
                    .unwrap()
                    .colors
                    .remove(&ThemeColor::Dark1);
            }
        }
        let result = doc.edit(old.version(), |tx| {
            tx.set_text_format(
                id,
                0..3,
                Format {
                    bold: Some(true),
                    ..Format::default()
                },
            )?;
            tx.set_slide_design(broken)
        });
        assert_eq!(result.err(), Some(ModelError::InvalidLocation));
    }
    for properties in [
        BoxProperties {
            columns: Some(17),
            ..Default::default()
        },
        BoxProperties {
            fit: Some(BoxFit::Shrink { minimum: 0 }),
            ..Default::default()
        },
        BoxProperties {
            paragraph: BoxParagraph {
                level: Some(9),
                ..Default::default()
            },
            ..Default::default()
        },
    ] {
        let bad = BoxDesign {
            properties,
            ..Default::default()
        };
        assert!(
            doc.edit(old.version(), |tx| tx.set_box_design(id, bad))
                .is_err()
        );
    }
    let mut bad = body();
    bad.paragraphs.insert(1, BoxParagraph::default());
    assert!(
        doc.edit(old.version(), |tx| tx.set_box_design(id, bad))
            .is_err()
    );
    assert!(
        doc.edit(old.version(), |tx| tx
            .set_page_design(slide, PageDesign::default()))
            .is_err()
    );
    assert_eq!(doc.snapshot()?.version(), old.version());
    assert!(doc.snapshot()?.model().text_formats(id)?.is_empty());
    Ok(())
}

fn list() -> Numbering {
    let marker = ListLevel {
        marker: Marker::Number(NumberFormat::Decimal),
        pattern: "%1".into(),
        start: 1,
        restart_after: None,
        suffix: ListSuffix::Space,
        alignment: Some(Alignment::Start),
        tab: None,
        format: Format::default(),
        indent: Some(20),
        first_line: Some(-20),
    };
    Numbering {
        instance: "1".into(),
        levels: vec![marker.clone(), marker].into(),
        level: 0,
        restart: Some(3),
    }
}

#[test]
fn splitting_a_list_keeps_one_restart_and_deleting_first_paragraph_rebases_others()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let id = model.insert_on_slide(slide, drawing("形式\n123"))?;
    let mut design = BoxDesign::default();
    design.properties.levels.entry(1).or_default().alignment = Some(Alignment::Center);
    design.paragraphs.insert(
        0,
        BoxParagraph {
            level: Some(1),
            flow: ParagraphFlow {
                numbering: Some(list()),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    design.paragraphs.entry(1).or_default().alignment = Some(Alignment::End);
    model.set_box_design(id, design)?;
    let doc = Document::new(model)?;
    let old = doc.snapshot()?;
    let split = doc.edit(old.version(), |tx| {
        tx.record_text_formats(
            id,
            &[TextFormat {
                bytes: 0..6,
                format: Format {
                    bold: Some(true),
                    ..Default::default()
                },
            }],
        )?;
        tx.replace_utf8(EditTarget::Object(id), &[(3..3, "\n")])
    })?;
    let resolved = split.model().effective_box(id)?;
    assert_eq!(resolved.text(), "形\n式\n123");
    assert_eq!(resolved.paragraphs.len(), 3);
    let n = resolved.paragraphs[0].flow.numbering.as_ref().unwrap();
    assert_eq!((n.level, n.restart), (1, Some(3)));
    assert_eq!(resolved.paragraphs[1].alignment, Alignment::Center);
    assert_eq!(
        resolved.paragraphs[1]
            .flow
            .numbering
            .as_ref()
            .unwrap()
            .restart,
        None
    );
    assert_eq!(resolved.paragraphs[1].formats[0].format.bold, Some(true));
    let deleted = doc.edit(split.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..8, "")])
    })?;
    let resolved = deleted.model().effective_box(id)?;
    assert_eq!(resolved.text(), "123");
    assert_eq!(resolved.paragraphs[0].alignment, Alignment::End);
    assert!(resolved.paragraphs[0].flow.numbering.is_none());
    let removed = doc.edit(deleted.version(), |tx| {
        let mut shape = drawing("");
        shape.shape = Shape::Rectangle;
        tx.replace(id, Object::Drawing(shape))
    })?;
    assert!(removed.model().box_design(id)?.is_none());
    assert_eq!(
        doc.undo(removed.version())?.model().effective_box(id)?,
        resolved
    );
    Ok(())
}

#[test]
fn measured_geometry_retains_overflow_locations_and_payloads_through_all_fit_modes()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let id = model.insert_on_slide(slide, drawing("形式\n123\nEOC"))?;
    let mut design = BoxDesign::default();
    design.properties.columns = Some(2);
    design.properties.column_gap = Some(10);
    design.properties.vertical = Some(BoxVertical::Bottom);
    design.properties.margins = [Some(10), Some(5), Some(10), Some(5)];
    model.set_box_design(id, design)?;
    let mut resolved = model.effective_box(id)?;
    let measure = |i: usize, p: &eoc_model::ResolvedParagraph, width: u64, scale: u32| {
        assert_eq!(width, 100);
        Ok::<_, ModelError>(vec![MeasuredLine {
            bytes: 0..p.bytes.len(),
            x: 1,
            width: 99,
            hanging: 0,
            height: (40 * u64::from(scale)).div_ceil(100_000),
            payload: i,
        }])
    };
    let full = resolved.layout(measure)?;
    assert_eq!(full.overflow, Some(11));
    assert_eq!((full.lines[0].x, full.lines[0].y), (6, 30));
    assert_eq!((full.lines[1].x, full.lines[1].y), (116, 10));
    assert_eq!(full.lines[2].column, 1);
    assert_eq!(full.lines[2].bytes, 11..14);
    assert_eq!(full.lines[2].payload, 2);
    assert!(full.lines[2].overflow);
    resolved.fit = BoxFit::Shrink { minimum: 40_000 };
    let small = resolved.layout(measure)?;
    assert_eq!(small.scale, 75_000);
    assert_eq!(small.overflow, None);
    assert_eq!((small.lines[1].column, small.lines[1].y), (0, 40));
    assert_eq!((small.lines[2].column, small.lines[2].y), (1, 40));
    resolved.fit = BoxFit::Shrink { minimum: 80_000 };
    let limited = resolved.layout(measure)?;
    assert_eq!(limited.scale, 80_000);
    assert_eq!(limited.overflow, Some(11));
    resolved.fit = BoxFit::ResizeShape;
    let shape = resolved.layout(measure)?;
    assert_eq!((shape.width, shape.height), (220, 100));
    assert_eq!(shape.overflow, None);
    resolved.wrap = false;
    let wide = resolved.layout(|_, p, _, _| {
        Ok::<_, ModelError>(vec![MeasuredLine {
            bytes: 0..p.bytes.len(),
            x: 0,
            width: 200,
            hanging: 0,
            height: 40,
            payload: (),
        }])
    })?;
    assert_eq!(wide.width, 420);
    assert_eq!(wide.overflow, None);
    Ok(())
}

#[test]
fn alignment_breaks_and_invalid_character_boundaries_are_measured_in_box_coordinates()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let mut shape = drawing("形式\n1\n2");
    shape.height_emu = 1_000;
    let id = model.insert_on_slide(slide, shape)?;
    let mut design = BoxDesign::default();
    design.properties.columns = Some(2);
    design.properties.vertical = Some(BoxVertical::Justified);
    design.paragraphs.entry(0).or_default().flow.before = Some(1);
    design
        .paragraphs
        .entry(2)
        .or_default()
        .flow
        .column_break_before = Some(true);
    model.set_box_design(id, design)?;
    let mut resolved = model.effective_box(id)?;
    let measure = |_, p: &eoc_model::ResolvedParagraph, _, _| {
        Ok::<_, ModelError>(vec![MeasuredLine {
            bytes: 0..p.bytes.len(),
            x: 0,
            width: 10,
            hanging: 0,
            height: 100,
            payload: (),
        }])
    };
    let layout = resolved.layout(measure)?;
    // PowerPoint ignores the space before the first paragraph of a box.
    assert_eq!(layout.lines[0].y, 0);
    assert_eq!(layout.lines[1].y, 900);
    assert_eq!(layout.lines[2].column, 1);
    assert_eq!(layout.lines[2].y, 0);
    resolved.vertical = BoxVertical::Distributed;
    assert_eq!(resolved.layout(measure)?.lines[2].y, 450);
    resolved.vertical = BoxVertical::Top;
    resolved.paragraphs[1].flow.before = Some(1);
    assert_eq!(resolved.layout(measure)?.lines[1].y, 100 + 635);
    let bad = resolved.layout(|_, _, _, _| {
        Ok::<_, ModelError>(vec![MeasuredLine {
            bytes: 0..1,
            x: 0,
            width: 10,
            hanging: 0,
            height: 10,
            payload: (),
        }])
    });
    assert_eq!(bad, Err(ModelError::InvalidLocation));
    Ok(())
}
