use super::*;
use eoc_model::{
    Alignment, BoxDesign, BoxFit, BoxVertical, Format, ListLevel, ListSuffix, Marker, NumberFormat,
    Numbering,
};
use eoc_render::layout_slide_text;
use eoc_text::Fonts;
use std::sync::Arc;

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(Arc::from(
            include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        ))
        .unwrap();
    fonts
}

fn textbox(text: &str, w: i64, h: i64) -> (Model, ObjectId) {
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let Object::Drawing(drawing) = object(Shape::TextBox(text.into()), [0, 0, w, h]) else {
        unreachable!()
    };
    let id = model.insert_on_slide(page, drawing).unwrap();
    (model, id)
}

fn paint(model: Model, id: ObjectId) -> CpuTile {
    let snap = Document::new(model).unwrap().snapshot().unwrap();
    let layout = Layout {
        content_width_emu: NonZeroU64::new(80 * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(48 * PX as u64).unwrap(),
    };
    let view = Viewport::new(80, 48, 1., 1.).unwrap();
    let list = DisplayList::with_fonts(&snap, 0, layout, view, &[layer(id)], &mut fonts()).unwrap();
    let tile = full(&list);
    compare_tiles(&list, &tile, [7, 9]);
    tile
}

#[test]
fn retained_lines_distinguish_shrink_and_resize_with_actual_glyphs() {
    let (mut model, id) = textbox("A\nB\nC", 112, 28);
    let mut design = BoxDesign::default();
    design.properties.columns = Some(2);
    design.properties.column_gap = Some(8 * PX as u64);
    design.properties.margins = [Some(2 * PX as u64); 4];
    design.properties.vertical = Some(BoxVertical::Bottom);
    design.properties.paragraph.format.font_size_hundredths_pt = std::num::NonZeroU32::new(1200);
    model.set_box_design(id, design).unwrap();
    let mut body = model.effective_box(id).unwrap();
    let mut fonts = fonts();
    let layout = layout_slide_text(&mut fonts, &body).unwrap();
    assert_eq!(layout.overflow, Some(4));
    assert_eq!(layout.lines.len(), 3);
    assert_eq!(layout.lines[0].column, 0);
    assert_eq!(layout.lines[1].column, 1);
    assert_eq!(layout.lines[2].bytes, 4..5);
    assert_eq!(layout.lines[1].x, 60 * PX);
    assert!(layout.lines[0].y > 2 * PX);
    assert!(layout.lines[2].overflow);
    body.fit = BoxFit::Shrink { minimum: 20_000 };
    let fit = layout_slide_text(&mut fonts, &body).unwrap();
    assert!((20_000..100_000).contains(&fit.scale));
    assert_eq!(fit.overflow, None);
    assert_eq!(fit.height, body.height);
    body.fit = BoxFit::ResizeShape;
    let expanded = layout_slide_text(&mut fonts, &body).unwrap();
    assert_eq!(expanded.overflow, None);
    assert_eq!(expanded.scale, 100_000);
    assert!(expanded.height > body.height);
    assert_eq!(expanded.lines.len(), layout.lines.len());
}

#[test]
fn numbering_does_not_shift_utf8_ranges_or_repeat_on_wrapped_lines() {
    let (mut model, id) = textbox("AAA AAA AAA AAA\nA", 57, 180);
    let mut design = BoxDesign::default();
    design.properties.paragraph.flow.numbering = Some(Numbering {
        instance: "1".into(),
        levels: vec![ListLevel {
            marker: Marker::Number(NumberFormat::Decimal),
            pattern: "%1".into(),
            start: 1,
            restart_after: None,
            suffix: ListSuffix::Space,
            alignment: Some(Alignment::Start),
            tab: None,
            format: Format {
                color_rgb: Some([0, 255, 0]),
                ..Default::default()
            },
            indent: Some(180),
            first_line: Some(-180),
        }]
        .into(),
        level: 0,
        restart: None,
    });
    model.set_box_design(id, design).unwrap();
    let body = model.effective_box(id).unwrap();
    let layout = layout_slide_text(&mut fonts(), &body).unwrap();
    assert!(layout.lines.len() > 2);
    let labels: Vec<_> = layout
        .lines
        .iter()
        .filter_map(|r| r.payload.label.as_ref())
        .collect();
    assert_eq!(labels.len(), 2);
    assert_ne!(labels[0].clusters, labels[1].clusters);
    assert_eq!(layout.lines.first().unwrap().bytes.start, 0);
    assert_eq!(layout.lines.last().unwrap().bytes, 16..17);
    for line in &layout.lines {
        let start = body.paragraphs[line.paragraph].bytes.start;
        for c in &line.payload.line.clusters {
            assert!(line.bytes.start <= start + c.bytes.start);
            assert!(start + c.bytes.end <= line.bytes.end);
        }
    }
}

#[test]
fn rotations_keep_highlights_and_foreground_together_and_hidden_boxes_clear() {
    let (mut model, id) = textbox("A", 80, 48);
    let mut design = BoxDesign::default();
    design.properties.rotation = Some(180 * 60_000);
    design.properties.margins[3] = Some(3 * PX as u64);
    design.properties.paragraph.format = Format {
        font_size_hundredths_pt: std::num::NonZeroU32::new(1200),
        color_rgb: Some([255, 0, 0]),
        highlight_rgb: Some([0, 255, 0]),
        ..Default::default()
    };
    model.set_box_design(id, design).unwrap();
    let mut hidden = model.slide_object_settings(id).unwrap().clone();
    hidden.hidden = true;
    let doc = Document::new(model).unwrap();
    let before = doc.snapshot().unwrap();
    let bounds = Layout {
        content_width_emu: NonZeroU64::new(80 * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(48 * PX as u64).unwrap(),
    };
    let view = Viewport::new(80, 48, 1., 1.).unwrap();
    let list =
        DisplayList::with_fonts(&before, 0, bounds, view, &[layer(id)], &mut fonts()).unwrap();
    let tile = full(&list);
    let mut colors = [0; 2];
    for (i, [r, g, _, a]) in tile.pixels().as_chunks::<4>().0.iter().enumerate() {
        if *a != 0 {
            assert!(i % 80 > 40 && i / 80 >= 24);
            colors[usize::from(g > r)] += 1;
        }
    }
    assert!(colors.iter().all(|n| *n > 3), "{colors:?}");
    compare_tiles(&list, &tile, [17, 9]);
    doc.edit(before.version(), |tx| {
        tx.set_slide_object_settings(id, hidden)
    })
    .unwrap();
    let after = doc.snapshot().unwrap();
    let cleared =
        DisplayList::with_fonts(&after, 0, bounds, view, &[layer(id)], &mut fonts()).unwrap();
    assert!(full(&cleared).pixels().iter().all(|x| *x == 0));
}

#[test]
fn empty_paragraphs_occupy_lines_inside_the_box() {
    let (model, id) = textbox("A\n\nA", 80, 48);
    let body = model.effective_box(id).unwrap();
    let layout = layout_slide_text(&mut fonts(), &body).unwrap();
    assert_eq!(layout.lines.len(), 3);
    assert_eq!(layout.lines[1].bytes, 2..2);
    assert!(layout.lines[0].y < layout.lines[1].y && layout.lines[1].y < layout.lines[2].y);
    assert!(paint(model, id).pixels().iter().any(|v| *v != 0));
}

#[test]
fn connector_uses_the_moved_group_world_edges_for_pixels_and_hits() -> Result<(), RenderError> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let left = model.insert(object(Shape::Rectangle, [2, 8, 8, 4]))?;
    let sibling = model.insert(object(Shape::Ellipse, [2, 18, 8, 4]))?;
    let right = model.insert(object(Shape::Rectangle, [46, 8, 8, 4]))?;
    let edge = insert(
        &mut model,
        Shape::Connector {
            start: left,
            end: right,
        },
        [0, 0, 1, 1],
        DrawingStyle {
            stroke: Some(Stroke {
                width_emu: 2 * PX as u64,
                rgba: GREEN,
            }),
            ..DrawingStyle::default()
        },
    );
    let doc = Document::new(model)?;
    let base = doc.snapshot()?;
    let moved = doc.edit(base.version(), |tx| {
        let selection = tx.model().select_objects(page, &[left, sibling])?;
        let group = tx.group_objects(&selection)?;
        let selected = tx.model().select_objects(page, &[group])?;
        tx.move_objects(&selected, xy(20, 0))
    })?;
    let [a, b] = moved.model().connector_points(edge)?;
    assert_eq!(a, xy(30, 10).map(|v| v as f64));
    assert_eq!(b, xy(46, 10).map(|v| v as f64));
    let viewport = Viewport::new(60, 32, 1., 1.)?;
    let commands = frame(&moved, viewport, &[layer(edge)]);
    let pixels = full(&commands);
    assert_eq!(pixel(&pixels, 20, 10), CLEAR);
    assert_eq!(hit(&commands, 20, 10), None);
    assert_eq!(pixel(&pixels, 37, 10), GREEN);
    assert_eq!(hit(&commands, 37, 10), Some(Target::Drawing(edge)));
    compare_tiles(&commands, &pixels, [11, 7]);
    let undone = doc.undo(moved.version())?;
    let list = frame(&undone, viewport, &[layer(edge)]);
    assert_eq!(pixel(&full(&list), 20, 10), GREEN);
    Ok(())
}

/// A group that is stretched in one direction shows its members as they are after it is dissolved:
/// not skewed, and with lines and shadows that keep their size. The PDF places them like this too.
#[test]
fn members_of_a_stretched_group_look_as_they_do_without_it() {
    use eoc_model::{SlideObjectSettings, SlideRect};
    for turn in [0, 90] {
        let mut model = Model::default();
        let page = model.begin_slide().unwrap();
        let style = |angle: i32, color| DrawingStyle {
            angle: angle * 60_000,
            stroke: Some(Stroke {
                width_emu: 3 * PX as u64,
                rgba: RED,
            }),
            shadow: Some(Shadow {
                offset_emu: xy(5, 5),
                blur_emu: 0,
                rgba: [0, 0, 0, 255],
                ..Shadow::default()
            }),
            ..filled(Fill::Solid(color))
        };
        let members = [
            insert(
                &mut model,
                Shape::Rectangle,
                [10, 12, 20, 14],
                style(30, BLUE),
            ),
            insert(
                &mut model,
                Shape::Ellipse,
                [40, 10, 24, 14],
                style(80, GREEN),
            ),
        ];
        let group = insert(
            &mut model,
            Shape::Group(members.to_vec()),
            [40, 70, 160, 40],
            DrawingStyle {
                angle: turn * 60_000,
                ..DrawingStyle::default()
            },
        );
        let space = SlideRect {
            left_emu: 0,
            top_emu: 0,
            width_emu: 80 * PX as u64,
            height_emu: 40 * PX as u64,
        };
        let settings = SlideObjectSettings {
            child_space: Some(space),
            ..Default::default()
        };
        model.set_slide_object_settings(group, settings).unwrap();
        let whole = model.select_objects(page, &[group]).unwrap();
        let document = Document::new(model).unwrap();
        let before = document.snapshot().unwrap();
        let after = document
            .edit(before.version(), |tx| tx.split_groups(&whole).map(drop))
            .unwrap();
        let viewport = Viewport::new(240, 180, 1., 1.).unwrap();
        let show = |state: &Snapshot, draws: &[Draw]| full(&frame(state, viewport, draws));
        // A member drawn on its own, as while it is animated.
        for id in members {
            let (own, free) = (show(&before, &[layer(id)]), show(&after, &[layer(id)]));
            assert!(own.pixels() == free.pixels(), "{turn}");
        }
        let (own, free) = (
            show(&before, &[layer(group)]),
            show(&after, &members.map(layer)),
        );
        let pairs = own.pixels().chunks(4).zip(free.pixels().chunks(4));
        let inked = pairs.clone().filter(|(_, b)| b[3] != 0).count();
        // Edges may fall on other parts of a pixel, because a group is drawn as one picture.
        let far = pairs.filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > 96));
        let far = far.count();
        assert!(
            inked > 1_500 && far * 50 < inked,
            "{turn}: {far} of {inked}"
        );
    }
}
