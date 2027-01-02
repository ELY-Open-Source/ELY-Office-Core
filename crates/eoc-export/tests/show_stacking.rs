#[path = "support/plain.rs"]
mod plain;
use std::fmt::Write;

use eoc_export::{
    screen,
    show::{Options, Output},
};
use eoc_model::{
    BorderStyle, Cell, CellAddress, CellBorder, CellLayout, CellRange, CellValue, Chart, ChartKind,
    Crop, Document, Drawing, DrawingStyle, EMU_PER_LOGICAL_PX as PX, Effects, Fill, Glow, Model,
    Object, ObjectId, Picture, PictureCover, PictureFill, PictureTiles, Series, Shadow, Shape,
    SlideId, SlideObjectSettings, SlidePaint, SlideRect, SlideSize, Snapshot, Stroke, Table,
    TableLayout, VerticalAlign,
};
use eoc_render::{ImagePage, SlideHitMap, chart, chart::LabelKind, picture_data};
use eoc_text::{Fonts, TextStyle};

const RED: [u8; 4] = [203, 18, 47, 255];
const BLUE: [u8; 4] = [14, 83, 216, 255];
const GREEN: [u8; 4] = [17, 176, 83, 255];
const WHITE: [u8; 4] = [255; 4];

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    fonts
}

fn rect(x: i64, y: i64, w: i64, h: i64) -> SlideRect {
    SlideRect {
        left_emu: x * PX,
        top_emu: y * PX,
        width_emu: (w * PX) as u64,
        height_emu: (h * PX) as u64,
    }
}

fn deck() -> (Model, SlideId) {
    let mut model = Model::default();
    let slide = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: (600 * PX) as u64,
            height_emu: (320 * PX) as u64,
        })
        .unwrap();
    (model, slide)
}

fn add(
    model: &mut Model,
    slide: SlideId,
    at: SlideRect,
    shape: Shape,
    style: DrawingStyle,
) -> ObjectId {
    let id = model
        .insert_on_slide(
            slide,
            Drawing {
                left_emu: at.left_emu,
                top_emu: at.top_emu,
                width_emu: at.width_emu,
                height_emu: at.height_emu,
                shape,
            },
        )
        .unwrap();
    model.set_drawing_style(id, style).unwrap();
    id
}

fn solid(rgba: [u8; 4]) -> DrawingStyle {
    DrawingStyle {
        fill: Some(Fill::Solid(rgba)),
        ..Default::default()
    }
}

fn snapshot(model: Model) -> Snapshot {
    Document::new(model).unwrap().snapshot().unwrap()
}

fn image(snapshot: &Snapshot, slide: SlideId) -> ImagePage {
    let mut fonts = fonts();
    Output::new(snapshot, &[slide], &mut fonts, &Options::default())
        .unwrap()
        .image(0, 96, [0; 4], &mut || false)
        .unwrap()
}

fn pdf(snapshot: &Snapshot, slide: SlideId) -> String {
    let mut fonts = fonts();
    let output = Output::new(snapshot, &[slide], &mut fonts, &Options::default()).unwrap();
    String::from_utf8_lossy(&plain::plain(&output.pdf(&mut || false).unwrap())).into_owned()
}

fn pixel(image: &ImagePage, x: u32, y: u32) -> [u8; 4] {
    image.rgba.as_chunks::<4>().0[(y * image.width + x) as usize]
}

fn unicode(text: &str) -> String {
    let mut out = String::from("FEFF");
    for unit in text.encode_utf16() {
        write!(out, "{unit:04X}").unwrap();
    }
    out
}

#[test]
fn a_merged_cell_has_only_outer_borders_and_keeps_text_inside_its_insets() {
    for vertical in [VerticalAlign::Top, VerticalAlign::Bottom] {
        let (mut model, slide) = deck();
        let mut table = Table::new(2, 3).unwrap();
        table
            .set(
                0,
                0,
                Cell {
                    text: "EOC".into(),
                    row_span: 2,
                    column_span: 2,
                    style: None,
                },
            )
            .unwrap();
        let mut layout = TableLayout::default();
        layout.cells.insert(
            (0, 0),
            CellLayout {
                fill: Some([RED[0], RED[1], RED[2]]),
                // Top 10, right 20, bottom 15 and left 30 logical pixels.
                margins: [Some(150), Some(300), Some(225), Some(450)],
                vertical,
                borders: [Some(CellBorder {
                    width_eighth_pt: 24,
                    style: BorderStyle::Single,
                    color: [GREEN[0], GREEN[1], GREEN[2]],
                }); 4],
                ..Default::default()
            },
        );
        table.set_document_layout(layout).unwrap();
        model
            .insert_slide_structure(slide, rect(10, 10, 210, 100), Object::Table(table))
            .unwrap();
        let page = image(&snapshot(model), slide);
        // The outer half of a border at the table edge is outside the frame.
        for (x, y) in [(11, 60), (80, 11), (149, 60), (151, 60), (80, 109)] {
            assert_eq!(pixel(&page, x, y), GREEN, "{x} {y}");
        }
        assert_eq!(pixel(&page, 153, 60), [0; 4]);
        let mut ink = Vec::new();
        for y in 12..108 {
            for x in 12..148 {
                let color = pixel(&page, x, y);
                assert_ne!(color, GREEN, "{x} {y}");
                if color != RED {
                    ink.push((x, y));
                }
            }
        }
        assert!(ink.len() > 20);
        assert!(
            ink.iter()
                .all(|(x, y)| (39..=130).contains(x) && (19..=95).contains(y))
        );
        let top = ink.iter().map(|p| p.1).min().unwrap();
        assert_eq!(top < 50, vertical == VerticalAlign::Top);
    }
}

#[test]
fn chart_labels_legend_and_axes_stack_with_shapes_and_share_the_slide_hit() {
    let (mut model, slide) = deck();
    let below = add(
        &mut model,
        slide,
        rect(80, 20, 100, 100),
        Shape::Rectangle,
        solid(RED),
    );
    let mut data = Table::new(4, 2).unwrap();
    data.set_value(0, 1, CellValue::Text("ABC".into())).unwrap();
    for (row, n) in [(1, 2.), (2, 6.), (3, 4.)] {
        data.set_value(row, 0, CellValue::Text(row.to_string()))
            .unwrap();
        data.set_value(row, 1, CellValue::Number(n)).unwrap();
    }
    let source = model.insert(Object::Table(data)).unwrap();
    let range = |first_column| CellRange {
        table: source,
        first_row: 1,
        first_column,
        row_count: 3,
        column_count: 1,
    };
    let mut series = Series::new(String::new(), ChartKind::Column, range(1));
    series.name_cell = Some(CellAddress {
        table: source,
        row: 0,
        column: 1,
    });
    series.categories = Some(range(0));
    series.labels.value = true;
    let mut spec = Chart::new("123".into(), vec![series]);
    spec.primary.x.title = "EOC".into();
    spec.primary.y.title = "CBA".into();
    let id = model
        .insert_slide_structure(slide, rect(100, 40, 420, 260), Object::Chart(spec))
        .unwrap();
    let document = Document::new(model).unwrap();
    let plain = document.snapshot().unwrap();
    let layout = chart::layout(&plain, id, &mut fonts(), &TextStyle::default(), 420, 260).unwrap();
    let before = image(&plain, slide);
    assert_eq!(pixel(&before, 90, 30), RED);
    assert_eq!(pixel(&before, 102, 42), WHITE);

    let area = |label: &chart::ChartLabel| {
        let b = label.bounds;
        (
            100 + b.left.floor() as u32..100 + b.right.ceil() as u32,
            40 + b.top.floor() as u32..40 + b.bottom.ceil() as u32,
        )
    };
    let mut kinds = [0; 6];
    for label in layout.labels() {
        let slot = match label.kind {
            LabelKind::Title => 0,
            LabelKind::AxisTitle { x, .. } => 1 + usize::from(x),
            LabelKind::Tick { .. } => 3,
            LabelKind::Legend(_) => 4,
            LabelKind::Data(_) => 5,
            LabelKind::Field => panic!("no pivot table is behind this chart"),
        };
        kinds[slot] += 1;
        let (columns, rows) = area(label);
        assert!(columns.end <= 520 && rows.end <= 300, "{:?}", label.kind);
        assert!(
            rows.clone()
                .any(|y| columns.clone().any(|x| pixel(&before, x, y) != WHITE)),
            "{:?}",
            label.kind
        );
    }
    assert!(kinds.iter().all(|n| *n > 0), "{kinds:?}");

    let legend = layout
        .labels()
        .iter()
        .find(|l| matches!(l.kind, LabelKind::Legend(_)))
        .unwrap();
    let (columns, rows) = area(legend);
    let cover = rect(
        columns.start.into(),
        rows.start.into(),
        columns.len() as i64,
        rows.len() as i64,
    );
    let covered = document
        .edit(plain.version(), |tx| {
            let cover = tx.insert_on_slide(
                slide,
                Drawing {
                    left_emu: cover.left_emu,
                    top_emu: cover.top_emu,
                    width_emu: cover.width_emu,
                    height_emu: cover.height_emu,
                    shape: Shape::Rectangle,
                },
            )?;
            tx.set_drawing_style(cover, solid(BLUE))
        })
        .unwrap();
    let after = image(&covered, slide);
    for y in 0..after.height {
        for x in 0..after.width {
            let expected = if columns.contains(&x) && rows.contains(&y) {
                BLUE
            } else {
                pixel(&before, x, y)
            };
            assert_eq!(pixel(&after, x, y), expected, "{x} {y}");
        }
    }

    let at = [
        (f64::from(columns.start) + columns.len() as f64 / 2.) * PX as f64,
        (f64::from(rows.start) + rows.len() as f64 / 2.) * PX as f64,
    ];
    let find = |state: &Snapshot, at| {
        SlideHitMap::new(state, slide, &mut fonts())
            .unwrap()
            .hit(at, 0.)
            .unwrap()
            .unwrap()
    };
    let hit = find(&plain, at);
    assert_eq!(hit.id, id);
    let [x, y] = hit.local_emu.map(|v| v / PX as f64);
    let LabelKind::Legend(target) = legend.kind else {
        unreachable!()
    };
    assert_eq!(layout.hit_test(x, y), Some(target));
    assert_ne!(find(&covered, at).id, id);
    assert_eq!(find(&plain, [90.5 * PX as f64, 30.5 * PX as f64]).id, below);

    // The chart stays vector text in the PDF, also below another shape.
    let text = pdf(&covered, slide);
    for value in ["123", "ABC", "EOC", "CBA"] {
        assert!(text.contains(&unicode(value)), "{value}");
    }
    assert!(!text.contains("/Subtype /Image"));
}

#[test]
fn mirrored_and_group_scaled_text_stays_editable_text_in_both_outputs() {
    let build = |flip_x: bool, scaled: bool| {
        let (mut model, slide) = deck();
        let frame = rect(50, 50, 200, 80);
        let own = if scaled { rect(0, 0, 100, 40) } else { frame };
        let text = add(
            &mut model,
            slide,
            own,
            Shape::TextBox("EOC".into()),
            DrawingStyle::default(),
        );
        let group = add(
            &mut model,
            slide,
            frame,
            Shape::Group(vec![text]),
            DrawingStyle {
                flip_x,
                ..Default::default()
            },
        );
        model
            .set_slide_object_settings(
                group,
                SlideObjectSettings {
                    child_space: Some(own),
                    ..Default::default()
                },
            )
            .unwrap();
        (snapshot(model), slide)
    };
    let (plain, page) = build(false, false);
    let reference = image(&plain, page);
    assert!(reference.rgba.iter().any(|v| *v != 0));
    for (flip_x, scaled) in [(true, false), (false, true), (true, true)] {
        let (state, page) = build(flip_x, scaled);
        assert!(
            image(&state, page).rgba == reference.rgba,
            "{flip_x} {scaled}"
        );
        let text = pdf(&state, page);
        assert!(text.contains(&unicode("EOC")));
        assert!(!text.contains("/Subtype /Image"));
        // The frame is mirrored about its center and the text is mirrored back inside it.
        assert_eq!(text.contains("q -1 0 0 1 150 0 cm"), flip_x);
    }
}

#[test]
fn a_thick_stroke_reaches_outside_the_frame_in_pixels_and_vectors() {
    let (mut model, slide) = deck();
    add(
        &mut model,
        slide,
        rect(50, 50, 100, 60),
        Shape::Rectangle,
        DrawingStyle {
            stroke: Some(Stroke {
                width_emu: (12 * PX) as u64,
                rgba: BLUE,
            }),
            ..solid(RED)
        },
    );
    let state = snapshot(model);
    let page = image(&state, slide);
    for (x, y, color) in [
        (43, 80, [0; 4]),
        (45, 80, BLUE),
        (54, 80, BLUE),
        (57, 80, RED),
        (154, 80, BLUE),
        (100, 114, BLUE),
    ] {
        assert_eq!(pixel(&page, x, y), color, "{x} {y}");
    }
    let text = pdf(&state, slide);
    // Only the page itself clips.
    assert_eq!(text.matches(" re W n").count(), 1);
    assert!(text.contains(" 9 w\n"));
}

#[test]
fn a_view_takes_over_every_object_that_did_not_change() {
    let (mut model, slide) = deck();
    let plain = DrawingStyle::default();
    let words = |text: &str| Shape::TextBox(text.to_owned());
    let first = add(
        &mut model,
        slide,
        rect(10, 10, 200, 40),
        words("one"),
        plain.clone(),
    );
    add(
        &mut model,
        slide,
        rect(150, 20, 90, 60),
        Shape::Ellipse,
        solid(RED),
    );
    let table = Object::Table(Table::new(2, 2).unwrap());
    let table = model.insert(table).unwrap();
    let at = rect(200, 60, 200, 80);
    model.set_slide_frame(table, at).unwrap();
    add(
        &mut model,
        slide,
        rect(300, 40, 90, 60),
        Shape::Rectangle,
        solid(BLUE),
    );
    let last = add(
        &mut model,
        slide,
        rect(20, 200, 200, 40),
        words("two"),
        plain,
    );
    let document = Document::new(model).unwrap();
    let mut fonts = fonts();
    let mut draw = |snapshot: &Snapshot, last: Option<screen::Stage>, changed: &[ObjectId]| {
        let scale = 1. / PX as f64;
        let last = last.map(|last| (last, changed.iter().copied().collect()));
        screen::Stage::new(snapshot, slide, &mut fonts, scale, last, &mut || false).unwrap()
    };
    let start = document.snapshot().unwrap();
    let mut stage = draw(&start, None, &[]);
    assert_eq!(stage.reused(), 0);
    for (id, text) in [(first, "one more"), (last, "two more")] {
        let version = document.snapshot().unwrap().version();
        let next = document
            .edit(version, |tx| {
                tx.replace_utf8(eoc_model::EditTarget::Object(id), &[(3..3, &text[3..])])
            })
            .unwrap();
        // The drawings below and above the table are prepared apart.
        let whole = draw(&next, None, &[]);
        assert!(whole.image() != stage.image());
        stage = draw(&next, Some(stage), &[id]);
        assert_eq!(stage.reused(), 3);
        let part = stage.drawn().unwrap();
        assert!(part.width * part.height < 600 * 320 / 10, "{part:?}");
        assert!(stage.image() == whole.image());
    }
    let same = document.snapshot().unwrap();
    let before = stage.image().rgba.clone();
    stage = draw(&same, Some(stage), &[]);
    assert_eq!(stage.drawn(), None);
    assert!(stage.image().rgba == before);
}

// PowerPoint 16.0.20625 prints such a title with a box for each missing character.
#[test]
fn a_missing_character_in_a_chart_label_is_printed_and_reported() {
    let (mut model, slide) = deck();
    let mut data = Table::new(1, 1).unwrap();
    data.set_value(0, 0, CellValue::Number(2.)).unwrap();
    let table = model.insert(Object::Table(data)).unwrap();
    let values = CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: 1,
        column_count: 1,
    };
    let series = Series::new("A".into(), ChartKind::Column, values);
    let chart = Object::Chart(Chart::new("AB形".into(), vec![series]));
    let id = model
        .insert_slide_structure(slide, rect(100, 40, 420, 260), chart)
        .unwrap();
    let snapshot = snapshot(model);
    let mut fonts = fonts();
    let output = Output::new(&snapshot, &[slide], &mut fonts, &Options::default()).unwrap();
    let found: Vec<_> = output
        .chart_issues()
        .map(|(at, label, issue)| (at, label, &label[issue.bytes.clone()]))
        .collect();
    assert_eq!(found, [(id, "AB形", "形")]);
    let pdf = output.pdf(&mut || false).unwrap();
    assert!(String::from_utf8_lossy(&plain::plain(&pdf)).contains(&unicode("AB形")));
}

#[test]
fn a_shadow_is_one_picture_below_its_object_and_a_group_casts_a_joint_one() {
    let (mut model, slide) = deck();
    let cast = |x: i64, y: i64| {
        Some(Shadow {
            offset_emu: [x * PX, y * PX],
            rgba: RED,
            ..Shadow::default()
        })
    };
    let style = DrawingStyle {
        shadow: cast(10, 5),
        ..solid(BLUE)
    };
    let alone = rect(100, 100, 40, 20);
    add(&mut model, slide, alone, Shape::Rectangle, style);
    let members = [(300, 100), (350, 110)].map(|(x, y)| {
        let style = DrawingStyle {
            shadow: (x == 300).then(|| cast(0, -20)).flatten(),
            ..solid(GREEN)
        };
        add(
            &mut model,
            slide,
            rect(x, y, 60, 40),
            Shape::Rectangle,
            style,
        )
    });
    let style = DrawingStyle {
        shadow: cast(0, 80),
        ..DrawingStyle::default()
    };
    let group = Shape::Group(members.to_vec());
    add(&mut model, slide, rect(300, 100, 110, 50), group, style);
    let state = snapshot(model);

    let text = pdf(&state, slide);
    // Two pixels for each logical one: 40 by 20, the member with 60 by 40, and the group
    // with 110 by 50 and 20 more where that member casts its own shadow.
    for size in [
        "/Width 80 /Height 40",
        "/Width 220 /Height 140",
        "/Width 120 /Height 80",
    ] {
        assert_eq!(text.matches(size).count(), 1, "{size}");
    }
    let shadow = text.find("30 0 0 -15 82.5 93.75 cm").unwrap();
    let body = text
        .find("0.0549 0.3255 0.8471 rg")
        .or_else(|| text.find(" rg\n"));
    assert!(shadow < body.unwrap());

    let image = image(&state, slide);
    assert_eq!(pixel(&image, 145, 115), RED);
    assert_eq!(pixel(&image, 120, 110), BLUE);
    // The member casts upwards, and the group adds nothing for that.
    assert_eq!(pixel(&image, 320, 90), RED);
    assert_eq!(pixel(&image, 320, 170), [0; 4]);
    assert_eq!(pixel(&image, 320, 185), RED);
    assert_eq!(pixel(&image, 400, 225), RED);
}

#[test]
fn a_glowing_box_is_one_picture_with_its_text_on_top_as_text() {
    let (mut model, slide) = deck();
    let style = DrawingStyle {
        effects: Effects {
            glow: Some(Glow {
                radius_emu: 10 * PX as u64,
                rgba: RED,
            }),
            ..Effects::default()
        },
        ..solid(BLUE)
    };
    let text = Shape::TextBox("AB".into());
    add(&mut model, slide, rect(100, 100, 80, 40), text, style);
    let state = snapshot(model);
    let page = pdf(&state, slide);
    // Two pixels for each logical one, with the glow on every side.
    assert!(page.contains("/Width 200 /Height 120"));
    let picture = page.find(" Do\n").unwrap();
    let words = page.find(&unicode("AB")).unwrap();
    let shown = page.find("BT\n").unwrap();
    assert!(picture < shown && words > 0);

    let image = image(&state, slide);
    // PowerPoint has 229 at a quarter of the radius, where one pixel more or less changes 27.
    let [r, g, b, alpha] = pixel(&image, 97, 120);
    assert_eq!([r, g, b], RED[..3]);
    assert!((216..=242).contains(&alpha), "{alpha}");
    assert_eq!(pixel(&image, 88, 120), [0; 4]);
    assert_eq!(pixel(&image, 170, 130), BLUE);
}

#[test]
fn a_picture_fill_is_embedded_once_for_all_its_tiles_and_slides() {
    let (mut model, slide) = deck();
    // Red and blue.
    let mut bytes =
        b"BM\x3e\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x02\0\0\0\x01\0\0\0\x01\0\x18\0".to_vec();
    bytes.extend([0; 24]);
    bytes.extend([0, 0, 255, 255, 0, 0, 0, 0]);
    let stretched = PictureFill {
        data: picture_data(bytes.into()).unwrap(),
        crop: [0; 4],
        alpha: 255,
        upright: false,
        cover: PictureCover::Stretched([0; 4]),
    };
    let filled = |fill: PictureFill| DrawingStyle {
        fill: Some(Fill::Picture(fill.into())),
        ..DrawingStyle::default()
    };
    let tiled = PictureFill {
        cover: PictureCover::Tiled(PictureTiles {
            size_emu: [20 * PX as u64; 2],
            offset_emu: [0; 2],
            anchor: [0; 2],
            mirrored: [true, false],
        }),
        ..stretched.clone()
    };
    let half = PictureFill {
        crop: [50_000, 0, 0, 0],
        ..stretched.clone()
    };
    for (left, fill) in [(100, tiled), (300, half)] {
        let at = rect(left, 100, 50, 40);
        add(&mut model, slide, at, Shape::Rectangle, filled(fill));
    }
    let mut design = model.page_design(slide).unwrap().clone();
    design.layer.background = Some(SlidePaint::Fill(Fill::Picture(stretched.into())));
    model.set_page_design(slide, design).unwrap();
    let state = snapshot(model);

    let page = image(&state, slide);
    let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
    for (x, y, color) in [
        // The background, then tiles of which every second is mirrored, then the blue half.
        (20, 20, red),
        (580, 300, blue),
        (102, 110, red),
        (118, 110, blue),
        (122, 130, blue),
        (138, 130, red),
        (142, 110, red),
        (348, 120, blue),
    ] {
        assert_eq!(pixel(&page, x, y), color, "{x} {y}");
    }

    // At the cut PowerPoint mixes in what is cut off.
    let cut = pixel(&page, 302, 120);
    let close = (cut.iter().zip([115, 0, 140, 255])).all(|(a, b)| a.abs_diff(b) <= 3);
    assert!(close, "{cut:?}");

    let text = pdf(&state, slide);
    assert_eq!(text.matches("/Width 2 /Height 1").count(), 1);
    assert_eq!(text.matches("/Width 1 /Height 1").count(), 1);
    // One for the background, a tile with its mirrored neighbor, and the cut one.
    assert_eq!(text.matches(" Do\n").count(), 4);
    assert_eq!(text.matches("/PatternType 1").count(), 1);
    // The background is drawn over the whole page, upright.
    assert!(text.contains("450 0 0 -240 0 240 cm"));
}

/// 53 by 37 computed pixels on 40 by 30.
#[test]
fn a_picture_file_has_the_curve_of_powerpoint_files_and_the_window_that_of_its_window() {
    // Row 11 of the picture file and row 7 of the window, from PowerPoint 16.0.20625.
    const FILE: [u8; 40] = [
        124, 232, 107, 118, 137, 141, 171, 36, 149, 197, 159, 167, 74, 159, 139, 150, 80, 62, 180,
        202, 107, 134, 91, 185, 120, 96, 79, 87, 220, 131, 91, 141, 119, 185, 36, 115, 97, 153,
        200, 85,
    ];
    const WINDOW: [u8; 40] = [
        132, 160, 47, 134, 141, 155, 193, 96, 131, 95, 194, 78, 137, 131, 128, 73, 137, 147, 136,
        190, 79, 111, 150, 176, 80, 118, 134, 132, 174, 113, 150, 148, 167, 58, 118, 119, 159, 66,
        108, 153,
    ];
    let (mut model, slide) = deck();
    let mut bytes =
        b"BM\0\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x35\0\0\0\x25\0\0\0\x01\0\x18\0".to_vec();
    bytes.extend([0; 24]);
    for y in (0..37usize).rev() {
        for x in 0..53usize {
            bytes.extend([(x * 73 + y * 151 + x * y * 37) as u8; 3]);
        }
        bytes.push(0);
    }
    let picture = Shape::Picture(Picture {
        data: picture_data(bytes.into()).unwrap(),
        crop: Crop::default(),
        alt_text: String::new(),
    });
    let at = rect(100, 100, 40, 30);
    add(&mut model, slide, at, picture, DrawingStyle::default());
    let state = snapshot(model);
    let file = image(&state, slide);
    let scale = 1. / PX as f64;
    let stage =
        screen::Stage::new(&state, slide, &mut fonts(), scale, None, &mut || false).unwrap();
    for (page, row, wanted) in [(&file, 11, FILE), (stage.image(), 7, WINDOW)] {
        for (x, wanted) in (100..).zip(wanted) {
            let [gray, ..] = pixel(page, x, 100 + row);
            assert!(gray.abs_diff(wanted) <= 2, "{row} {x}: {gray} {wanted}");
        }
    }
}
