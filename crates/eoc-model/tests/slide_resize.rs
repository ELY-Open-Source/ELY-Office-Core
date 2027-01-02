use std::num::NonZeroU32;

use SlideResize::{Fill, Fit};
use eoc_model::{
    BorderStyle, BoxDesign, BoxFit, BoxParagraph, BoxProperties, Cell, CellBorder, CellLayout,
    CellRange, Chart, ChartKind, Comment, CommentReply, CommentTarget, CommentThread, Crop,
    Document, Drawing, DrawingStyle, Format, LineSpacing, Model, ModelError, Object, ObjectId,
    PageDesign, ParagraphFlow, Picture, PictureData, Placeholder, PlaceholderKind, Segment, Series,
    Shadow, Shape, SlideDesign, SlideGuide, SlideLayer, SlideLayout, SlideMaster,
    SlideObjectSettings, SlideOverflow, SlideOverflowTarget as Target, SlideRect, SlideResize,
    SlideSize, Stroke, TabAlignment, TabLeader, TabStop, Table, TableLayout, VectorPath,
};

type Result<T> = std::result::Result<T, ModelError>;

fn size(width_emu: u64, height_emu: u64) -> SlideSize {
    SlideSize {
        width_emu,
        height_emu,
    }
}

fn rect(left_emu: i64, top_emu: i64, width_emu: u64, height_emu: u64) -> SlideRect {
    SlideRect {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
    }
}

fn slide() -> Result<Model> {
    let mut model = Model::default();
    model.begin_slide()?;
    model.set_slide_size(size(1_200_000, 800_000))?;
    Ok(model)
}

fn shape(r: SlideRect, shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: r.left_emu,
        top_emu: r.top_emu,
        width_emu: r.width_emu,
        height_emu: r.height_emu,
        shape,
    })
}

fn drawing(model: &Model, id: ObjectId) -> &Drawing {
    let Object::Drawing(d) = model.object(id).unwrap() else {
        panic!()
    };
    d
}

fn bounds(model: &Model, id: ObjectId) -> SlideRect {
    drawing(model, id).into()
}

fn font(n: u32) -> Format {
    Format {
        font_size_hundredths_pt: NonZeroU32::new(n),
        ..Default::default()
    }
}

#[test]
fn screen_letterboxing_handles_both_orientations_without_touching_layout() -> Result<()> {
    let mut model = slide()?;
    let wide = size(16_000_000, 9_000_000);
    model.set_slide_size(wide)?;
    let id = model.insert(shape(
        rect(0, 0, 8_000_000, 3_000_000),
        Shape::TextBox("形式\n形势".into()),
    ))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let original = start.model().effective_box(id)?;
    let view = start.model().slide_size().unwrap().fit_screen(1600, 1200)?;
    assert_eq!(
        [view.left_px, view.top_px, view.width_px, view.height_px],
        [0., 150., 1600., 900.]
    );
    assert_eq!(view.project([8_000_000., 4_500_000.]), Some([800., 600.]));
    assert_eq!(view.unproject([800., 600.]), Some([8_000_000., 4_500_000.]));
    assert_eq!(view.unproject([0., 150.]), Some([0., 0.]));
    for point in [[0., 149.], [0., 1050.], [1600., 600.], [f64::NAN, 600.]] {
        assert_eq!(view.unproject(point), None);
    }
    let tall = size(9_000_000, 16_000_000).fit_screen(1280, 720)?;
    assert_eq!(
        [tall.left_px, tall.top_px, tall.width_px, tall.height_px],
        [437.5, 0., 405., 720.]
    );
    assert_eq!(tall.unproject([437., 0.]), None);
    assert_eq!(tall.unproject([842.5, 0.]), None);
    assert_eq!(size(4, 3).fit_screen(1024, 768)?.pixels_per_emu, 256.);
    assert_eq!(wide.fit_screen(0, 720), Err(ModelError::InvalidLocation));
    assert_eq!(
        size(0, 3).fit_screen(800, 600),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(doc.snapshot()?.version(), start.version());
    assert_eq!(doc.snapshot()?.model().effective_box(id)?, original);
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn fit_and_fill_previews_separate_new_overflow_from_source_overflow_and_commit_once() -> Result<()>
{
    let mut model = slide()?;
    let first = model.slides()[0];
    let left = model.insert(shape(
        rect(100_000, 100_000, 200_000, 100_000),
        Shape::Rectangle,
    ))?;
    let prior = model.insert(shape(
        rect(-10_000, 320_000, 120_000, 50_000),
        Shape::Ellipse,
    ))?;
    let hidden = model.insert(shape(
        rect(900_000, 220_000, 160_000, 50_000),
        Shape::Rectangle,
    ))?;
    model.set_slide_object_settings(
        hidden,
        SlideObjectSettings {
            hidden: true,
            ..Default::default()
        },
    )?;
    model.set_slide_guides(
        first,
        vec![
            SlideGuide::Vertical(400_001),
            SlideGuide::Horizontal(200_001),
        ],
    )?;
    let thread = CommentThread {
        resolved: true,
        replies: vec![CommentReply {
            author: "EOC".into(),
            created_unix_ms: 1234,
            text: "形势".into(),
            parent: None,
        }],
    };
    let comment = model.record_comment(
        Comment {
            target: CommentTarget::Slide {
                slide: first,
                x_emu: 400_001,
                y_emu: 200_001,
            },
            text: "形式".into(),
            author: "EOC".into(),
            created_unix_ms: 1200,
        },
        thread.clone(),
    )?;
    let last = model.begin_slide()?;
    model.set_slide_hidden(last, true)?;
    model.set_slide_notes(last, "EOC".into())?;
    let right = model.insert(shape(
        rect(700_000, 100_000, 150_000, 200_000),
        Shape::Rectangle,
    ))?;
    model.set_drawing_style(
        right,
        DrawingStyle {
            shadow: Some(Shadow {
                offset_emu: [100_000, 0],
                blur_emu: 20_000,
                rgba: [0, 0, 0, 255],
                ..Shadow::default()
            }),
            ..Default::default()
        },
    )?;
    let doc = Document::new(model)?;
    let source = doc.snapshot()?;
    let target = size(600_000, 800_000);
    let fit = source.preview_slide_resize(target, Fit)?;
    let fill = source.preview_slide_resize(target, Fill)?;
    let small = fit.snapshot.model();
    assert_eq!(bounds(small, left), rect(50_000, 250_000, 100_000, 50_000));
    assert_eq!(
        small.slide_guides(first)?,
        [
            SlideGuide::Vertical(200_001),
            SlideGuide::Horizontal(300_001)
        ]
    );
    assert_eq!(
        small.comment(comment)?.target,
        CommentTarget::Slide {
            slide: first,
            x_emu: 200_001,
            y_emu: 300_001
        }
    );
    assert_eq!(fit.overflow.len(), 1);
    assert_eq!(fit.overflow[0].target, Target::Object(prior));
    let large = fill.snapshot.model();
    assert_eq!(
        bounds(large, left),
        rect(-200_000, 100_000, 200_000, 100_000)
    );
    assert_eq!(
        large.comment(comment)?.target,
        CommentTarget::Slide {
            slide: first,
            x_emu: 100_001,
            y_emu: 200_001
        }
    );
    assert_eq!(large.comment_thread(comment)?, &thread);
    assert_eq!(large.slide_notes(last)?, "EOC");
    assert!(large.slide_hidden(last)?);
    assert_eq!(
        fill.overflow
            .iter()
            .map(|e| (e.slide, e.target))
            .collect::<Vec<_>>(),
        [
            (first, Target::Object(left)),
            (first, Target::Object(prior)),
            (last, Target::Object(right))
        ]
    );
    assert_eq!(fill.overflow[0].before, None);
    assert_eq!(fill.overflow[0].after, bounds(large, left));
    assert_eq!(fill.overflow[1].before, Some(bounds(source.model(), prior)));
    assert_eq!(fill.overflow[2].before, None);
    assert_eq!(
        fill.overflow[2].after.left_emu + fill.overflow[2].after.width_emu as i64,
        670_000
    );
    assert_eq!(doc.snapshot()?.version(), source.version());
    assert!(!doc.is_modified()?);
    assert!(!doc.can_undo(source.version())?);
    let committed = doc.edit(source.version(), |tx| tx.resize_slides(target, Fit))?;
    assert_eq!(committed.model().slide_size(), Some(target));
    for &id in source.model().order() {
        assert_eq!(committed.model().object(id)?, small.object(id)?);
        assert_eq!(
            committed.model().drawing_style(id)?,
            small.drawing_style(id)?
        );
    }
    assert_eq!(committed.changes().comments, [comment].into());
    let restored = doc.undo(committed.version())?;
    assert_eq!(restored.model().slide_size(), source.model().slide_size());
    assert_eq!(
        restored.model().comment(comment)?,
        source.model().comment(comment)?
    );
    assert_eq!(
        restored.model().slide_guides(first)?,
        source.model().slide_guides(first)?
    );
    assert!(!doc.can_undo(restored.version())?);
    let again = doc.redo(restored.version())?;
    assert_eq!(again.model().comment(comment)?, small.comment(comment)?);
    assert_eq!(bounds(again.model(), right), bounds(small, right));
    Ok(())
}

#[test]
fn overflow_matches_presented_fields_and_local_replacements_on_each_page() -> Result<()> {
    use PlaceholderKind::{Body, Date, Footer, Header, SlideNumber};
    let mut model = slide()?;
    let first = model.slides()[0];
    let local = model.begin_slide()?;
    let hidden = model.begin_slide()?;
    let key = |kind, index| Placeholder {
        kind,
        index: Some(index),
    };
    let mut master = SlideMaster::default();
    let mut layout = SlideLayout {
        master: "1".into(),
        ..Default::default()
    };
    let number = rect(1_150_000, 600_000, 100_000, 60_000);
    let left = rect(100_000, 600_000, 100_000, 60_000);
    for (index, kind, frame) in [
        (1, Date, left),
        (2, Footer, left),
        (3, SlideNumber, number),
        (4, Header, left),
    ] {
        master
            .layer
            .placeholders
            .entry(key(kind, index))
            .or_default();
        master
            .layer
            .placeholder_frames
            .insert(key(kind, index), frame);
        layout
            .layer
            .placeholders
            .entry(key(kind, index + 40))
            .or_default();
    }
    master
        .layer
        .placeholder_text
        .insert(key(Date, 1), "2026".into());
    master
        .layer
        .placeholder_text
        .insert(key(Footer, 2), "EOC".into());
    master
        .layer
        .placeholder_text
        .insert(key(Header, 4), String::new());
    layout
        .layer
        .placeholder_frames
        .insert(key(Date, 41), rect(400_000, 600_000, 100_000, 60_000));
    model.set_slide_design(SlideDesign {
        masters: [("1".into(), master)].into(),
        layouts: [("2".into(), layout)].into(),
        ..Default::default()
    })?;
    let mut page = PageDesign {
        layout: Some("2".into()),
        ..Default::default()
    };
    model.set_page_design(first, page.clone())?;
    page.layer.show_slide_number = Some(false);
    model.set_page_design(local, page.clone())?;
    page.layer.placeholders.entry(key(Footer, 42)).or_default();
    page.layer.placeholder_hidden.insert(key(Footer, 42), true);
    model.set_page_design(hidden, page)?;
    let id = model.insert_on_slide(
        local,
        Drawing {
            left_emu: 950_000,
            top_emu: 600_000,
            width_emu: 100_000,
            height_emu: 60_000,
            shape: Shape::TextBox("EOC".into()),
        },
    )?;
    model.set_box_design(
        id,
        BoxDesign {
            placeholder: Some(key(Body, 42)),
            ..Default::default()
        },
    )?;
    let source = Document::new(model)?.snapshot()?;
    let target = size(600_000, 800_000);
    let fit = source.preview_slide_resize(target, Fit)?;
    assert_eq!(
        fit.overflow,
        [SlideOverflow {
            slide: first,
            target: Target::Field(SlideNumber),
            before: Some(number),
            after: rect(575_000, 500_000, 50_000, 30_000),
        }]
    );
    let fill = source.preview_slide_resize(target, Fill)?;
    let m = fill.snapshot.model();
    let fields = m.slide_fields(first)?;
    assert_eq!(fields.len(), 3);
    assert_eq!(fields[0].1.text(), "EOC");
    assert_eq!(fields[1].1.text(), "2026");
    assert_eq!(fields[2].1.text(), "1");
    for slide in [local, hidden] {
        let remaining = m.slide_fields(slide)?;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].1.text(), "2026");
    }
    assert_eq!(
        fill.overflow,
        [
            SlideOverflow {
                slide: first,
                target: Target::Field(Footer),
                before: None,
                after: rect(-200_000, 600_000, 100_000, 60_000),
            },
            SlideOverflow {
                slide: first,
                target: Target::Field(SlideNumber),
                before: Some(number),
                after: rect(850_000, 600_000, 100_000, 60_000),
            },
            SlideOverflow {
                slide: local,
                target: Target::Object(id),
                before: None,
                after: rect(650_000, 600_000, 100_000, 60_000),
            },
        ]
    );
    Ok(())
}

#[test]
fn inherited_geometry_and_fonts_scale_once_without_baking_in_autofit_or_changing_breaks()
-> Result<()> {
    let mut model = slide()?;
    let page = model.slides()[0];
    let slot = Placeholder {
        kind: PlaceholderKind::Title,
        index: Some(7),
    };
    let frame = rect(20_000, 40_000, 720_000, 360_000);
    let paragraph = |n| BoxParagraph {
        format: font(n),
        ..Default::default()
    };
    let mut design = SlideDesign::default();
    design.defaults.text.paragraph = paragraph(1200);
    let mut master = SlideMaster::default();
    master.layer.text.paragraph = paragraph(1600);
    design.masters.insert("1".into(), master);
    let mut layout = SlideLayout {
        master: "1".into(),
        ..Default::default()
    };
    layout.layer.placeholders.insert(
        slot,
        BoxProperties {
            paragraph: paragraph(1800),
            ..Default::default()
        },
    );
    layout.layer.placeholder_frames.insert(slot, frame);
    design.layouts.insert("2".into(), layout);
    model.set_slide_design(design)?;
    let mut imported = SlideLayer::default();
    imported.text.paragraph = paragraph(1400);
    imported.placeholders.insert(slot, BoxProperties::default());
    imported.placeholder_frames.insert(slot, frame);
    model.set_page_design(
        page,
        PageDesign {
            layout: Some("2".into()),
            defaults: Some(imported),
            ..Default::default()
        },
    )?;
    let text = "EOC\n形式";
    let id = model.insert(shape(frame, Shape::TextBox(text.into())))?;
    let fit = BoxFit::Scaled {
        scale: 75_000,
        line_reduction: 10_000,
    };
    let flow = ParagraphFlow {
        start: Some(120),
        end: Some(60),
        first_line: Some(-30),
        before: Some(40),
        after_lines: Some(50),
        line: Some(LineSpacing::Exact(240)),
        tabs: vec![TabStop {
            position: 300,
            alignment: TabAlignment::Decimal,
            leader: TabLeader::Dots,
        }],
        ..Default::default()
    };
    let mut local = BoxDesign {
        placeholder: Some(slot),
        inherit_frame: true,
        properties: BoxProperties {
            margins: [Some(12_000), None, Some(8_000), None],
            fit: Some(fit),
            columns: Some(2),
            column_gap: Some(20_000),
            paragraph: BoxParagraph {
                flow,
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    };
    local.paragraphs.insert(1, paragraph(2100));
    model.set_box_design(id, local)?;
    model.set_text_format(
        id,
        0..1,
        Format {
            spacing: Some(12),
            position: Some(-2),
            ..font(2400)
        },
    )?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let target = size(1_800_000, 1_600_000);
    let preview = start.preview_slide_resize(target, Fit)?;
    let committed = doc.edit(start.version(), |tx| tx.resize_slides(target, Fit))?;
    let repeat = doc.edit(committed.version(), |tx| tx.resize_slides(target, Fit))?;
    assert!(repeat.changes().is_empty());
    for state in [&preview.snapshot, &committed, &repeat] {
        let model = state.model();
        let resolved = model.effective_box(id)?;
        assert_eq!(resolved.text(), text);
        assert_eq!(resolved.paragraphs.len(), 2);
        assert_eq!(resolved.paragraphs[0].bytes, 0..3);
        assert_eq!(resolved.paragraphs[1].bytes, 4..10);
        assert_eq!(resolved.fit, fit);
        assert_eq!(resolved.margins, [18_000, 0, 12_000, 0]);
        assert_eq!(resolved.column_gap, 30_000);
        let flow = &resolved.paragraphs[0].flow;
        assert_eq!(
            (flow.start, flow.end, flow.first_line),
            (Some(180), Some(90), Some(-45))
        );
        assert_eq!(flow.before, Some(60));
        assert_eq!(flow.after_lines, Some(50));
        assert_eq!(flow.line, Some(LineSpacing::Exact(360)));
        assert_eq!(flow.tabs[0].position, 450);
        assert_eq!(
            resolved.paragraphs[0].format.font_size_hundredths_pt,
            NonZeroU32::new(2700)
        );
        assert_eq!(
            resolved.paragraphs[1].format.font_size_hundredths_pt,
            NonZeroU32::new(3150)
        );
        let design = model.box_design(id)?.unwrap();
        assert!(design.inherit_frame);
        assert_eq!(
            design.properties.paragraph.format.font_size_hundredths_pt,
            None
        );
        assert!(!design.paragraphs.contains_key(&0));
        assert_eq!(model.text_formats(id)?.len(), 1);
        let direct = &model.text_formats(id)?[0];
        assert_eq!(direct.bytes, 0..1);
        assert_eq!(
            direct.format,
            Format {
                spacing: Some(18),
                position: Some(-3),
                ..font(3600)
            }
        );
        let placed = rect(30_000, 260_000, 1_080_000, 540_000);
        assert_eq!(bounds(model, id), placed);
        assert_eq!(model.placeholder_frame(page, slot)?, Some(placed));
        let imported = model.page_design(page)?.defaults.as_ref().unwrap();
        assert_eq!(imported.placeholder_frames[&slot], placed);
        assert_eq!(imported.text.paragraph.format, font(2100));
        assert_eq!(
            model.slide_design().masters["1"]
                .layer
                .text
                .paragraph
                .format,
            font(2400)
        );
        assert_eq!(
            model.slide_design().defaults.text.paragraph.format,
            font(1800)
        );
    }
    let original = start.model().effective_box(id)?;
    assert_eq!(
        original.paragraphs[0].format.font_size_hundredths_pt,
        NonZeroU32::new(1800)
    );
    assert_eq!(original.fit, fit);
    Ok(())
}

#[test]
fn nested_groups_use_local_coordinates_and_keep_linked_endpoints_and_picture_bytes() -> Result<()> {
    let mut model = slide()?;
    let path = VectorPath {
        segments: vec![Segment::Move([0, 0]), Segment::Line([40_000, 40_000])],
        even_odd: false,
    };
    let line = model.insert(shape(rect(0, 0, 40_000, 40_000), Shape::Path(path.clone())))?;
    model.set_drawing_style(
        line,
        DrawingStyle {
            stroke: Some(Stroke {
                width_emu: 400,
                rgba: [0, 0, 0, 255],
            }),
            clip: Some(path),
            ..Default::default()
        },
    )?;
    let title = model.insert(shape(
        rect(60_000, 0, 60_000, 40_000),
        Shape::TextBox("EOC".into()),
    ))?;
    let wire = model.insert(shape(
        rect(40_000, 20_000, 20_000, 1),
        Shape::Connector {
            start: line,
            end: title,
        },
    ))?;
    let inner = model.insert(shape(
        rect(40_000, 20_000, 240_000, 80_000),
        Shape::Group(vec![line, title, wire]),
    ))?;
    model.set_slide_object_settings(
        inner,
        SlideObjectSettings {
            child_space: Some(rect(0, 0, 120_000, 40_000)),
            ..Default::default()
        },
    )?;
    let gif: &[u8] =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
    let image = Picture {
        data: PictureData::new(gif.into(), 1, 1)?,
        crop: Crop::new(1000, 2000, 3000, 4000)?,
        alt_text: "EOC".into(),
    };
    let photo = model.insert(shape(
        rect(280_000, 20_000, 80_000, 80_000),
        Shape::Picture(image.clone()),
    ))?;
    let outer = model.insert(shape(
        rect(320_000, 180_000, 320_000, 80_000),
        Shape::Group(vec![inner, photo]),
    ))?;
    model.set_slide_object_settings(
        outer,
        SlideObjectSettings {
            child_space: Some(rect(40_000, 20_000, 320_000, 80_000)),
            ..Default::default()
        },
    )?;
    model.set_drawing_style(
        outer,
        DrawingStyle {
            angle: 90 * 60_000,
            flip_x: true,
            ..Default::default()
        },
    )?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let target = size(1_800_000, 1_600_000);
    let changed = doc.edit(start.version(), |tx| tx.resize_slides(target, Fit))?;
    let out = changed.model();
    assert_eq!(
        out.group_space(outer)?,
        rect(60_000, 30_000, 480_000, 120_000)
    );
    assert_eq!(out.group_space(inner)?, rect(0, 0, 180_000, 60_000));
    assert_eq!(bounds(out, inner), rect(60_000, 30_000, 360_000, 120_000));
    assert_eq!(bounds(out, outer), rect(480_000, 470_000, 480_000, 120_000));
    let mapped = |p: [f64; 2]| [p[0] * 1.5, p[1] * 1.5 + 200_000.];
    for id in [line, title, photo, inner, outer] {
        let original = start.model().slide_geometry(id)?;
        assert_eq!(
            out.slide_geometry(id)?.corners_emu,
            original.corners_emu.map(mapped)
        );
    }
    assert_eq!(
        out.connector_points(wire)?,
        start.model().connector_points(wire)?.map(mapped)
    );
    let style = out.drawing_style(line)?.unwrap();
    assert_eq!(style.stroke.unwrap().width_emu, 600);
    assert_eq!(
        style.clip.as_ref().unwrap().segments[1],
        Segment::Line([60_000, 60_000])
    );
    let Shape::Path(local) = &drawing(out, line).shape else {
        panic!()
    };
    assert_eq!(local.segments[1], Segment::Line([60_000, 60_000]));
    let Shape::Picture(current) = &drawing(out, photo).shape else {
        panic!()
    };
    assert_eq!(current, &image);
    assert!(std::ptr::eq(current.data.bytes(), image.data.bytes()));
    assert_eq!(
        out.effective_box(title)?.paragraphs[0]
            .format
            .font_size_hundredths_pt,
        NonZeroU32::new(2700)
    );
    assert_eq!(out.order(), start.model().order());
    Ok(())
}

#[test]
fn chart_frames_and_table_tracks_change_without_scaling_data_sources_or_paper_masters() -> Result<()>
{
    use eoc_model::{RowLayout, SlidePaper, SlideSetup};
    let mut model = slide()?;
    let page = model.slides()[0];
    let setup = SlideSetup {
        first_number: 4,
        notes_size: Some(size(4_000_000, 6_000_000)),
    };
    model.set_slide_setup(setup)?;
    let notes = SlidePaper {
        size: setup.notes_size,
        thumbnails: vec![rect(200, 300, 400, 500)],
        ..Default::default()
    };
    let handout = SlidePaper {
        size: Some(size(5_000_000, 9_000_000)),
        ..Default::default()
    };
    model.record_paper_masters(notes.clone(), handout.clone())?;
    let mut table = Table::new(2, 2).unwrap();
    table
        .set(
            0,
            0,
            Cell {
                text: "EOC".into(),
                column_span: 2,
                ..Default::default()
            },
        )
        .unwrap();
    table
        .grid_mut()
        .columns
        .set_size(0..1, Some(160_000))
        .unwrap();
    table
        .grid_mut()
        .columns
        .set_size(1..2, Some(240_000))
        .unwrap();
    table
        .grid_mut()
        .rows
        .set_default_size(Some(120_000))
        .unwrap();
    let mut layout = TableLayout {
        margins: [Some(20); 4],
        widths: vec![240, 360],
        ..Default::default()
    };
    layout.rows.insert(
        1,
        RowLayout {
            height: Some(120),
            exact: true,
            ..Default::default()
        },
    );
    layout.cells.insert(
        (0, 0),
        CellLayout {
            format: font(1600),
            margins: [None, Some(30), None, None],
            borders: [Some(CellBorder {
                width_eighth_pt: 8,
                color: [0, 0, 0],
                style: BorderStyle::Single,
            }); 4],
            ..Default::default()
        },
    );
    table.set_document_layout(layout).unwrap();
    let visible = model.insert_slide_structure(
        page,
        rect(100_000, 100_000, 400_000, 240_000),
        Object::Table(table),
    )?;
    let mut data = Table::new(2, 1).unwrap();
    data.set(
        0,
        0,
        Cell {
            text: "1".into(),
            ..Default::default()
        },
    )
    .unwrap();
    data.set(
        1,
        0,
        Cell {
            text: "2".into(),
            ..Default::default()
        },
    )
    .unwrap();
    data.grid_mut().rows.set_size(1..2, Some(50_000)).unwrap();
    let table = model.insert(Object::Table(data))?;
    let values = CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: 2,
        column_count: 1,
    };
    let chart = Chart::new(
        "EOC".into(),
        vec![Series::new("1".into(), ChartKind::Column, values)],
    );
    let chart = model.insert_slide_structure(
        page,
        rect(800_000, 100_000, 350_000, 240_000),
        Object::Chart(chart),
    )?;
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let preview = base.preview_slide_resize(size(800_000, 800_000), Fill)?;
    let resized = preview.snapshot.model();
    assert_eq!(
        resized.slide_frame(visible)?,
        Some(rect(-100_000, 100_000, 400_000, 240_000))
    );
    assert_eq!(
        preview
            .overflow
            .iter()
            .map(|r| r.target)
            .collect::<Vec<_>>(),
        [Target::Object(visible), Target::Object(chart)]
    );
    let changed = doc.edit(base.version(), |tx| {
        tx.resize_slides(size(600_000, 400_000), Fit)
    })?;
    let model = changed.model();
    assert_eq!(
        model.slide_frame(chart)?,
        Some(rect(400_000, 50_000, 175_000, 120_000))
    );
    assert_eq!(
        model.slide_frame(visible)?,
        Some(rect(50_000, 50_000, 200_000, 120_000))
    );
    assert_eq!(model.slide_frame(table)?, None);
    assert!(std::ptr::eq(
        base.model().object(chart)?,
        model.object(chart)?
    ));
    assert!(std::ptr::eq(
        base.model().object(table)?,
        model.object(table)?
    ));
    let Object::Table(scaled) = model.object(visible)? else {
        panic!()
    };
    assert_eq!(scaled.cell(0, 0).unwrap().column_span, 2);
    let grid = scaled.grid().unwrap();
    assert_eq!(grid.rows.default_size(), Some(60_000));
    assert_eq!(grid.columns.size(1), Some(120_000));
    let layout = scaled.document_layout().unwrap();
    assert_eq!(layout.widths, [120, 180]);
    assert_eq!(layout.rows[&1].height, Some(60));
    assert_eq!(layout.margins, [Some(10); 4]);
    let cell = &layout.cells[&(0, 0)];
    assert_eq!(cell.margins[1], Some(15));
    assert_eq!(cell.borders[0].unwrap().width_eighth_pt, 4);
    assert_eq!(cell.format, font(800));
    assert_eq!(model.slide_setup(), setup);
    assert_eq!(model.notes_master(), &notes);
    assert_eq!(model.handout_master(), &handout);
    Ok(())
}

#[test]
fn rejected_comment_positions_and_locked_descendants_leave_even_the_draft_unchanged() -> Result<()>
{
    let mut model = slide()?;
    let page = model.slides()[0];
    let first = model.insert(shape(
        rect(20_000, 40_000, 300_000, 200_000),
        Shape::Ellipse,
    ))?;
    let frame = rect(600_000, 200_000, 100_000, 100_000);
    let child = model.insert(shape(frame, Shape::Rectangle))?;
    let parent = model.insert(shape(frame, Shape::Group(vec![child])))?;
    model.set_slide_object_settings(
        child,
        SlideObjectSettings {
            lock_size: true,
            ..Default::default()
        },
    )?;
    let id = model.record_comment(
        Comment {
            target: CommentTarget::Slide {
                slide: page,
                x_emu: 1,
                y_emu: 300_000,
            },
            author: "EOC".into(),
            text: "形式".into(),
            created_unix_ms: 1_714_000_000_000,
        },
        Default::default(),
    )?;
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    let target = size(600_000, 800_000);
    assert_eq!(
        original.preview_slide_resize(target, Fit).err(),
        Some(ModelError::ReadOnly)
    );
    let failed = doc.edit(original.version(), |tx| {
        tx.set_slide_object_settings(child, Default::default())?;
        assert_eq!(
            tx.resize_slides(target, Fill),
            Err(ModelError::InvalidLocation)
        );
        assert_eq!(tx.model().slide_size(), original.model().slide_size());
        for obj in [first, child, parent] {
            assert_eq!(tx.model().object(obj)?, original.model().object(obj)?);
        }
        assert_eq!(tx.model().comment(id)?, original.model().comment(id)?);
        tx.resize_slides(size(0, 500), Fit)
    });
    assert_eq!(failed.err(), Some(ModelError::InvalidLocation));
    assert_eq!(doc.snapshot()?.version(), original.version());
    assert!(
        doc.snapshot()?
            .model()
            .slide_object_settings(child)?
            .lock_size
    );
    assert!(!doc.can_undo(original.version())?);
    assert!(!doc.is_modified()?);
    Ok(())
}

#[test]
fn non_integral_scale_does_not_treat_rounded_extents_as_a_shear() -> Result<()> {
    let mut model = slide()?;
    let id = model.insert(shape(rect(0, 0, 90_001, 110_000), Shape::Rectangle))?;
    model.set_drawing_style(
        id,
        DrawingStyle {
            stroke: Some(Stroke {
                width_emu: 12700,
                rgba: [0, 0, 0, 255],
            }),
            shadow: Some(Shadow {
                offset_emu: [-30, 30],
                blur_emu: 3000,
                rgba: [0, 0, 0, 80],
                ..Shadow::default()
            }),
            ..Default::default()
        },
    )?;
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let target = size(800_000, 900_000);
    let preview = before.preview_slide_resize(target, Fit)?;
    let after = preview.snapshot.model();
    assert_eq!(bounds(after, id), rect(0, 183_333, 60_001, 73_333));
    let style = after.drawing_style(id)?.unwrap();
    assert_eq!(style.stroke.unwrap().width_emu, 8467);
    assert_eq!(style.shadow.unwrap().blur_emu, 2000);
    assert_eq!(style.shadow.unwrap().offset_emu, [-20, 20]);
    assert_eq!(
        before.preview_slide_resize(size(1, 1), Fit).err(),
        Some(ModelError::InvalidLocation)
    );
    assert_eq!(
        before.preview_slide_resize(size(u64::MAX, 1), Fill).err(),
        Some(ModelError::InvalidLocation)
    );
    assert_eq!(doc.snapshot()?.version(), before.version());
    let mut missing = Model::default();
    missing.begin_slide()?;
    let missing = Document::new(missing)?.snapshot()?;
    assert_eq!(
        missing.preview_slide_resize(target, Fit).err(),
        Some(ModelError::InvalidLocation)
    );
    Ok(())
}

#[test]
fn fit_projects_shared_edges_once_and_keeps_the_last_emu_inside_the_slide() -> Result<()> {
    let mut model = slide()?;
    let first = model.insert(shape(rect(1, 1, 100_001, 100_001), Shape::Rectangle))?;
    let next = model.insert(shape(
        rect(100_002, 100_002, 1_099_998, 699_998),
        Shape::Rectangle,
    ))?;
    let flush = model.insert(shape(
        rect(100_001, 100_001, 1_099_999, 699_999),
        Shape::Rectangle,
    ))?;
    let last = model.insert(shape(rect(1_199_999, 799_999, 1, 1), Shape::Rectangle))?;
    let doc = Document::new(model)?;
    let source = doc.snapshot()?;
    let target = size(600_000, 400_000);
    let preview = source.preview_slide_resize(target, Fit)?;
    let committed = doc.edit(source.version(), |tx| tx.resize_slides(target, Fit))?;
    assert!(preview.overflow.is_empty());
    for state in [&preview.snapshot, &committed] {
        let m = state.model();
        assert_eq!(bounds(m, first), rect(1, 1, 50_000, 50_000));
        assert_eq!(bounds(m, next), rect(50_001, 50_001, 549_999, 349_999));
        assert_eq!(bounds(m, flush), bounds(m, next));
        assert_eq!(bounds(m, last), rect(599_999, 399_999, 1, 1));
    }
    assert_eq!(
        source
            .preview_slide_resize(size(300_000, 200_000), Fit)
            .err(),
        Some(ModelError::InvalidLocation)
    );
    Ok(())
}

#[test]
fn centered_resize_preserves_shared_edges_and_thin_connector_frames() -> Result<()> {
    let mut model = slide()?;
    let page = model.slides()[0];
    let start = model.insert(shape(rect(0, 0, 400_000, 110_000), Shape::Rectangle))?;
    let end = model.insert(shape(rect(800_000, 0, 400_000, 110_000), Shape::Rectangle))?;
    let below = model.insert(shape(
        rect(0, 110_000, 1_200_000, 690_000),
        Shape::Rectangle,
    ))?;
    let wire = model.insert(shape(
        rect(400_000, 55_000, 400_000, 1),
        Shape::Connector { start, end },
    ))?;
    model.set_slide_guides(page, vec![SlideGuide::Horizontal(110_000)])?;
    let source = Document::new(model)?.snapshot()?;
    let fit = source.preview_slide_resize(size(800_000, 900_000), Fit)?;
    let m = fit.snapshot.model();
    assert!(fit.overflow.is_empty());
    let top = bounds(m, start);
    let bottom = bounds(m, below);
    assert_eq!(top.top_emu + top.height_emu as i64, bottom.top_emu);
    assert_eq!(
        m.slide_guides(page)?,
        [SlideGuide::Horizontal(bottom.top_emu)]
    );
    let fill = source.preview_slide_resize(size(300_000, 180_000), Fill)?;
    let m = fill.snapshot.model();
    assert_eq!(bounds(m, wire), rect(100_000, 3_750, 100_000, 1));
    assert_eq!(
        m.connector_points(wire)?,
        [[100_000., 3_750.], [200_000., 3_750.]]
    );
    Ok(())
}

#[test]
fn manual_breaks_share_the_paragraph_default_even_after_a_fully_styled_first_line() -> Result<()> {
    let mut model = slide()?;
    let text = "A\nB\nC\nD\nE";
    let id = model.insert(shape(
        rect(0, 0, 800_000, 400_000),
        Shape::TextBox(text.into()),
    ))?;
    let mut design = BoxDesign {
        soft_breaks: [1, 2, 4].into(),
        ..Default::default()
    };
    design.paragraphs.entry(3).or_default().format = font(1800);
    model.set_box_design(id, design.clone())?;
    model.set_text_format(id, 0..1, font(2000))?;
    model.set_text_format(id, 8..9, font(2400))?;
    let doc = Document::new(model)?;
    let source = doc.snapshot()?;
    let target = size(600_000, 400_000);
    let preview = source.preview_slide_resize(target, Fit)?;
    let committed = doc.edit(source.version(), |tx| tx.resize_slides(target, Fit))?;
    for state in [&preview.snapshot, &committed] {
        let m = state.model();
        let local = m.box_design(id)?.unwrap();
        assert_eq!(local.soft_breaks, design.soft_breaks);
        assert_eq!(local.paragraphs.len(), 2);
        // Half of the 18 pt that text without a size has.
        assert_eq!(local.paragraphs[&0].format, font(900));
        assert_eq!(local.paragraphs[&3].format, font(900));
        let content = m.effective_box(id)?;
        assert_eq!(content.text(), text);
        let sizes = content
            .paragraphs
            .iter()
            .map(|p| p.formats[0].format.font_size_hundredths_pt.unwrap().get())
            .collect::<Vec<_>>();
        assert_eq!(sizes, [1000, 900, 900, 900, 1200]);
    }
    assert_eq!(
        doc.undo(committed.version())?.model().box_design(id)?,
        Some(&design)
    );
    Ok(())
}

#[test]
fn enlarging_into_portrait_crops_edges_symmetrically_and_scales_direct_text_once() -> Result<()> {
    let mut model = slide()?;
    model.set_slide_size(size(16_000_000, 9_000_000))?;
    let initial = rect(4_000_000, 1_000_000, 8_000_000, 2_000_000);
    let id = model.insert(shape(initial, Shape::TextBox("EOC".into())))?;
    model.set_text_format(id, 0..3, font(1500))?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let target = size(12_000_000, 18_000_000);
    let fit = start.preview_slide_resize(target, Fit)?;
    let fill = start.preview_slide_resize(target, Fill)?;
    assert_eq!(
        bounds(fit.snapshot.model(), id),
        rect(3_000_000, 6_375_000, 6_000_000, 1_500_000)
    );
    assert_eq!(fit.snapshot.model().text_formats(id)?[0].format, font(1125));
    assert!(fit.overflow.is_empty());
    assert_eq!(fill.overflow.len(), 1);
    assert_eq!(fill.overflow[0].target, Target::Object(id));
    assert_eq!(fill.overflow[0].before, None);
    let changed = doc.edit(start.version(), |tx| tx.resize_slides(target, Fill))?;
    let repeat = doc.edit(changed.version(), |tx| tx.resize_slides(target, Fill))?;
    for version in [&fill.snapshot, &changed, &repeat] {
        let after = version.model();
        assert_eq!(
            bounds(after, id),
            rect(-2_000_000, 2_000_000, 16_000_000, 4_000_000)
        );
        assert_eq!(after.text_formats(id)?[0].format, font(3000));
        assert_eq!(after.box_design(id)?, None);
    }
    assert_eq!(bounds(start.model(), id), initial);
    assert_eq!(start.model().text_formats(id)?[0].format, font(1500));
    Ok(())
}
