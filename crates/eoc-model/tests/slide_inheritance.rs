use std::collections::BTreeMap;

use eoc_model::{
    BoxDesign, BoxProperties, Document, Drawing, Fill, Format, Model, ModelError, Object, ObjectId,
    PageDesign, Placeholder, PlaceholderKind, Shape, SlideColorMap, SlideDesign, SlideId,
    SlideLayout, SlideMaster, SlideObjectSettings, SlidePaint, SlideRect, Theme, ThemeColor,
};

type Result<T> = std::result::Result<T, ModelError>;

fn key(kind: PlaceholderKind, index: u32) -> Placeholder {
    Placeholder {
        kind,
        index: Some(index),
    }
}

fn rect(left: i64) -> SlideRect {
    SlideRect {
        left_emu: left,
        top_emu: 400,
        width_emu: 4000,
        height_emu: 1200,
    }
}

fn setup() -> Result<(Model, SlideId, ObjectId)> {
    use PlaceholderKind::*;
    use ThemeColor::*;
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let mut registry = SlideDesign::default();
    registry.themes.insert(
        "1".into(),
        Theme {
            major: "1".into(),
            minor: "2".into(),
            colors: BTreeMap::from([
                (Dark1, [1; 3]),
                (Light1, [2; 3]),
                (Accent1, [3; 3]),
                (Accent2, [4; 3]),
            ]),
        },
    );
    let mut master = SlideMaster {
        theme: Some("1".into()),
        ..Default::default()
    };
    let layer = &mut master.layer;
    layer.background = Some(SlidePaint::Theme(Background1));
    layer.color_map = Some(SlideColorMap::Override(BTreeMap::from([
        (Text1, Accent2),
        (Background1, Accent1),
    ])));
    layer.show_footer = Some(false);
    layer.text.paragraph.format.italic = Some(true);
    let footer = key(Footer, 5);
    layer.placeholders.insert(footer, BoxProperties::default());
    layer.placeholder_text.insert(footer, "形式".into());
    let body = key(Body, 7);
    let title = key(Title, 4);
    layer.placeholders.entry(body).or_default().margins[3] = Some(88);
    layer.placeholders.entry(title).or_default().margins[3] = Some(77);
    layer.placeholder_frames.insert(body, rect(64));
    layer.placeholder_frames.insert(title, rect(32));
    let p = &mut layer
        .placeholders
        .entry(Placeholder {
            kind: Title,
            index: None,
        })
        .or_default()
        .paragraph;
    p.format.bold = Some(true);
    p.theme_color = Some(Text1);
    registry.masters.insert("1".into(), master);
    let mut layout = SlideLayout {
        master: "1".into(),
        ..Default::default()
    };
    layout.layer.show_master_shapes = Some(false);
    layout.layer.show_master_placeholder_animations = Some(false);
    layout.layer.color_map = Some(SlideColorMap::Override(BTreeMap::from([(Text1, Light1)])));
    layout
        .layer
        .placeholders
        .entry(key(CenterTitle, 7))
        .or_default()
        .margins[0] = Some(45);
    layout
        .layer
        .placeholders
        .entry(key(Body, 4))
        .or_default()
        .margins[0] = Some(33);
    registry.layouts.insert("1".into(), layout.clone());
    layout
        .layer
        .placeholder_frames
        .insert(key(CenterTitle, 7), rect(256));
    layout.layer.show_footer = Some(true);
    registry.layouts.insert("2".into(), layout);
    model.set_slide_design(registry)?;
    model.set_page_design(
        slide,
        PageDesign {
            layout: Some("1".into()),
            ..Default::default()
        },
    )?;
    let id = model.insert_on_slide(
        slide,
        Drawing {
            left_emu: 32,
            top_emu: 400,
            width_emu: 4000,
            height_emu: 1200,
            shape: Shape::TextBox("形式\nEOC".into()),
        },
    )?;
    let mut design = BoxDesign {
        placeholder: Some(key(Body, 7)),
        inherit_frame: true,
        ..Default::default()
    };
    design.properties.margins[1] = Some(0);
    design.paragraphs.entry(1).or_default().level = Some(1);
    model.set_box_design(id, design)?;
    model.set_text_format(
        id,
        0..6,
        Format {
            bold: Some(false),
            ..Default::default()
        },
    )?;
    Ok((model, slide, id))
}

fn actual(model: &Model, id: ObjectId) -> Result<SlideRect> {
    let Object::Drawing(drawing) = model.object(id)? else {
        return Err(ModelError::InvalidLocation);
    };
    Ok(SlideRect::from(drawing))
}

#[test]
fn layout_index_precedes_kind_and_master_indices_do_not_bind_independent_slots() -> Result<()> {
    use ThemeColor::*;
    let (mut model, slide, id) = setup()?;
    let resolved = model.effective_box(id)?;
    assert_eq!(resolved.margins, [45, 0, 0, 77]);
    assert_eq!(
        resolved.paragraphs[0].format.font_family.as_deref(),
        Some("1")
    );
    assert_eq!(resolved.paragraphs[0].format.bold, Some(true));
    assert_eq!(resolved.paragraphs[0].format.italic, None);
    assert_eq!(resolved.paragraphs[0].formats[0].format.bold, Some(false));
    assert_eq!(resolved.paragraphs[0].format.color_rgb, Some([2; 3]));
    assert_eq!(
        model.slide_background(slide)?,
        Some(Fill::Solid([2, 2, 2, 255]))
    );
    assert_eq!(model.slide_color(slide, Dark1)?, [1; 3]);
    assert!(!model.slide_display(slide)?.show_master_shapes);
    assert_eq!(model.slide_field(slide, PlaceholderKind::Footer)?, None);
    let mut page = model.page_design(slide)?.clone();
    page.layer.color_map = Some(SlideColorMap::Master);
    page.layer.show_master_shapes = Some(true);
    model.set_page_design(slide, page.clone())?;
    assert!(model.slide_display(slide)?.show_master_shapes);
    assert!(
        !model
            .slide_display(slide)?
            .show_master_placeholder_animations
    );
    assert_eq!(model.slide_color(slide, Text1)?, [4; 3]);
    assert_eq!(
        model.slide_background(slide)?,
        Some(Fill::Solid([3, 3, 3, 255]))
    );
    page.layer.background = Some(SlidePaint::None);
    page.layer.color_map = Some(SlideColorMap::Override(BTreeMap::from([
        (Accent1, Accent2),
        (Accent2, Accent1),
    ])));
    model.set_page_design(slide, page)?;
    assert_eq!(model.slide_background(slide)?, None);
    assert_eq!(model.slide_color(slide, Accent1)?, [4; 3]);
    assert_eq!(model.slide_color(slide, Accent2)?, [3; 3]);
    assert_eq!(model.slide_color(slide, Text1)?, [1; 3]);
    Ok(())
}

#[test]
fn reapplying_layout_and_resetting_format_are_separate_reversible_edits() -> Result<()> {
    let (model, slide, id) = setup()?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let applied = doc.edit(before.version(), |tx| tx.reapply_layout(slide, "2"))?;
    let placed = applied.model();
    assert_eq!(actual(placed, id)?, rect(256));
    assert_eq!(
        placed.slide_field(slide, PlaceholderKind::Footer)?,
        Some("形式")
    );
    assert_eq!(
        placed.box_design(id)?.unwrap().placeholder,
        Some(key(PlaceholderKind::CenterTitle, 7))
    );
    assert_eq!(placed.text_formats(id)?, before.model().text_formats(id)?);
    let reset = doc.edit(applied.version(), |tx| tx.reset_box_format(id))?;
    let clean = reset.model().effective_box(id)?;
    assert_eq!(clean.text(), "形式\nEOC");
    assert_eq!(clean.paragraphs[1].level, 1);
    assert_eq!(clean.paragraphs[0].formats[0].format.bold, Some(true));
    assert!(reset.model().text_formats(id)?.is_empty());
    assert_eq!(actual(reset.model(), id)?, rect(256));
    assert!(reset.model().box_design(id)?.unwrap().inherit_frame);
    let prior = doc.undo(reset.version())?;
    assert_eq!(prior.model().effective_box(id)?, placed.effective_box(id)?);
    let initial = doc.undo(prior.version())?;
    assert_eq!(
        initial.model().page_design(slide)?,
        before.model().page_design(slide)?
    );
    assert_eq!(actual(initial.model(), id)?, rect(32));
    let again = doc.redo(initial.version())?;
    let cleared = doc.redo(again.version())?;
    assert_eq!(cleared.model().effective_box(id)?, clean);
    Ok(())
}

#[test]
fn editing_a_master_moves_only_inherited_frames_and_respects_locks() -> Result<()> {
    let (mut model, slide, id) = setup()?;
    let fixed = model.insert_on_slide(
        slide,
        Drawing {
            left_emu: 32,
            top_emu: 400,
            width_emu: 4000,
            height_emu: 1200,
            shape: Shape::TextBox("EOC".into()),
        },
    )?;
    model.set_box_design(
        fixed,
        BoxDesign {
            placeholder: Some(key(PlaceholderKind::Body, 4)),
            ..Default::default()
        },
    )?;
    let mut design = model.slide_design().clone();
    let slot = key(PlaceholderKind::Title, 4);
    design
        .masters
        .get_mut("1")
        .unwrap()
        .layer
        .placeholder_frames
        .insert(slot, rect(120));
    model.set_slide_design(design.clone())?;
    assert_eq!(actual(&model, id)?, rect(120));
    assert_eq!(actual(&model, fixed)?, rect(32));
    model.set_slide_object_settings(
        id,
        SlideObjectSettings {
            lock_position: true,
            ..Default::default()
        },
    )?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    design
        .masters
        .get_mut("1")
        .unwrap()
        .layer
        .placeholder_frames
        .insert(slot, rect(180));
    assert!(matches!(
        doc.edit(before.version(), |tx| tx.set_slide_design(design)),
        Err(ModelError::ReadOnly)
    ));
    assert!(matches!(
        doc.edit(before.version(), |tx| tx.reapply_layout(slide, "2")),
        Err(ModelError::ReadOnly)
    ));
    assert_eq!(doc.snapshot()?.version(), before.version());
    assert_eq!(actual(doc.snapshot()?.model(), id)?, rect(120));
    Ok(())
}

#[test]
fn a_manual_break_moves_with_its_text_and_retains_the_paragraph_format() -> Result<()> {
    let (mut model, _, id) = setup()?;
    let mut design = model.box_design(id)?.unwrap().clone();
    let mut paragraph = design.paragraphs.remove(&1).unwrap();
    let first = eoc_model::ListLevel {
        marker: eoc_model::Marker::Number(eoc_model::NumberFormat::Decimal),
        pattern: "%1".into(),
        start: 1,
        restart_after: None,
        suffix: eoc_model::ListSuffix::Space,
        alignment: None,
        tab: None,
        format: Format::default(),
        indent: Some(120),
        first_line: Some(-60),
    };
    let second = eoc_model::ListLevel {
        indent: Some(240),
        pattern: "%2".into(),
        ..first.clone()
    };
    paragraph.flow.numbering = Some(eoc_model::Numbering {
        instance: "1".into(),
        levels: vec![first, second].into(),
        level: 1,
        restart: None,
    });
    design.paragraphs.insert(0, paragraph);
    design.soft_breaks.insert(1);
    model.set_box_design(id, design)?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let initial = start.model().effective_box(id)?;
    assert_eq!(initial.paragraphs[1].level, 1);
    assert_eq!(initial.paragraphs[0].flow.after, Some(0));
    assert!(initial.paragraphs[1].flow.suppress_numbering);
    assert_eq!(initial.paragraphs[1].flow.start, Some(240));
    assert_eq!(initial.paragraphs[1].flow.first_line, Some(0));
    assert!(initial.paragraphs[1].flow.numbering.is_none());
    let shifted = doc.edit(start.version(), |tx| {
        tx.replace_utf8(eoc_model::EditTarget::Object(id), &[(0..0, "1\n")])
    })?;
    let m = shifted.model();
    assert_eq!(
        m.box_design(id)?.unwrap().soft_breaks,
        std::collections::BTreeSet::from([2])
    );
    let text = m.effective_box(id)?;
    assert_eq!(text.text(), "1\n形式\nEOC");
    assert!(!text.paragraphs[1].flow.suppress_numbering);
    assert!(text.paragraphs[2].flow.suppress_numbering);
    assert_eq!(text.paragraphs[2].level, 1);
    let merged = doc.edit(shifted.version(), |tx| {
        tx.replace_utf8(eoc_model::EditTarget::Object(id), &[(8..9, "")])
    })?;
    let m = merged.model();
    assert!(m.box_design(id)?.unwrap().soft_breaks.is_empty());
    assert_eq!(m.effective_box(id)?.text(), "1\n形式EOC");
    let restored = doc.undo(merged.version())?;
    assert_eq!(restored.model().effective_box(id)?, text);
    Ok(())
}

#[test]
fn reapplying_through_an_unmatched_layout_keeps_the_slot_for_the_next_layout() -> Result<()> {
    let (mut model, slide, id) = setup()?;
    let mut design = model.slide_design().clone();
    design.layouts.insert(
        "3".into(),
        SlideLayout {
            master: "1".into(),
            ..Default::default()
        },
    );
    model.set_slide_design(design)?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let detached = doc.edit(before.version(), |tx| tx.reapply_layout(slide, "3"))?;
    let local = detached.model().box_design(id)?.unwrap();
    assert_eq!(local.placeholder, Some(key(PlaceholderKind::Body, 7)));
    assert!(!local.inherit_frame);
    assert_eq!(actual(detached.model(), id)?, rect(32));
    let restored = doc.edit(detached.version(), |tx| tx.reapply_layout(slide, "2"))?;
    let bound = restored.model().box_design(id)?.unwrap();
    assert_eq!(
        bound.placeholder,
        Some(key(PlaceholderKind::CenterTitle, 7))
    );
    assert!(bound.inherit_frame);
    assert_eq!(actual(restored.model(), id)?, rect(256));
    for snap in [&detached, &restored] {
        assert_eq!(
            snap.model().text_formats(id)?,
            before.model().text_formats(id)?
        );
        assert_eq!(snap.model().effective_box(id)?.text(), "形式\nEOC");
    }
    let undone = doc.undo(restored.version())?;
    assert_eq!(undone.model().box_design(id)?, Some(local));
    Ok(())
}
