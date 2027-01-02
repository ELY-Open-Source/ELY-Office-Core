use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroU64};
use std::sync::Arc;

use eoc_model::{
    Alignment, BoxDesign, BoxFit, BoxFont, BoxParagraph, BoxThemeRun, BoxVertical, BoxWriting,
    Document, Drawing, EditTarget, Format, LineSpacing, ListLevel, ListSuffix, Marker, Model,
    NumberFormat, Numbering, ObjectId, PageDesign, Shape, SlideDesign, SlideLayout, SlideMaster,
    TabAlignment, TabLeader, TabStop, TextFormat, Theme, ThemeFont,
};
use eoc_render::{
    DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, EMU_PER_PT, Layout, Rotation, SlideTextLine,
    Viewport, layout_slide_text, text_style,
};
use eoc_text::{FontId, Fonts, TextStyle};

const PX: u64 = EMU_PER_LOGICAL_PX as u64;
const ROT: i32 = 90 * 60_000;
const LATIN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const HANS: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf");
const HANT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hant/font.ttf");
const HEBR: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hebr/font.ttf");

fn add(fonts: &mut Fonts, data: &[u8]) -> FontId {
    fonts.add_embedded(Arc::from(data)).unwrap()[0]
}

fn latin() -> Fonts {
    let mut fonts = Fonts::default();
    add(&mut fonts, LATIN);
    fonts
}

fn drawing(text: &str, width: u64, height: u64) -> Drawing {
    Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: width * PX,
        height_emu: height * PX,
        shape: Shape::TextBox(text.into()),
    }
}

/// Text without a size is 12 pt here, so that the boxes below stay small.
fn textbox(text: &str, width: u64, height: u64, mut design: BoxDesign) -> (Model, ObjectId) {
    let size = &mut design.properties.paragraph.format.font_size_hundredths_pt;
    *size = size.or(NonZeroU32::new(1200));
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let id = model
        .insert_on_slide(page, drawing(text, width, height))
        .unwrap();
    model.set_box_design(id, design).unwrap();
    (model, id)
}

#[test]
fn adding_one_ideograph_then_removing_it_restores_saved_scale_without_touching_design() {
    let mut design = BoxDesign::default();
    let fit = BoxFit::Scaled {
        scale: 85_000,
        line_reduction: 12_500,
    };
    design.properties.fit = Some(fit);
    design.properties.wrap = Some(false);
    design.properties.paragraph.format.font_size_hundredths_pt = NonZeroU32::new(1200);
    let (model, id) = textbox("形", 24, 28, design.clone());
    let doc = Document::new(model).unwrap();
    let before = doc.snapshot().unwrap();
    let mut fonts = Fonts::default();
    add(&mut fonts, HANS);
    let body = before.model().effective_box(id).unwrap();
    let initial = layout_slide_text(&mut fonts, &body).unwrap();
    assert_eq!(initial.scale, 85_000);
    assert_eq!(initial.overflow, None);
    let changed = doc
        .edit(before.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(3..3, "式")])
        })
        .unwrap();
    let full = changed.model().effective_box(id).unwrap();
    let smaller = layout_slide_text(&mut fonts, &full).unwrap();
    assert_eq!(smaller.overflow, None);
    // Every scale below 9.5 of 12 pt is drawn in 9 pt, the largest whole size that fits.
    assert!((75_000..79_167).contains(&smaller.scale));
    assert_eq!(smaller.lines[0].bytes, 0..6);
    assert_eq!(smaller.lines[0].width, 24 * PX);
    assert_eq!(
        smaller.lines[0].payload.line.clusters[0].size_emu,
        9 * EMU_PER_PT
    );
    for _ in 0..5 {
        assert_eq!(layout_slide_text(&mut fonts, &full).unwrap(), smaller);
    }
    assert_eq!(full.fit, fit);
    assert_eq!(changed.model().box_design(id).unwrap(), Some(&design));
    let shortened = doc
        .edit(changed.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(3..6, "")])
        })
        .unwrap();
    let restored = shortened.model().effective_box(id).unwrap();
    assert_eq!(layout_slide_text(&mut fonts, &restored).unwrap(), initial);
    let undo = doc.undo(shortened.version()).unwrap();
    assert_eq!(
        layout_slide_text(&mut fonts, &undo.model().effective_box(id).unwrap()).unwrap(),
        smaller
    );
    assert_eq!(
        layout_slide_text(&mut fonts, &before.model().effective_box(id).unwrap()).unwrap(),
        initial
    );
}

#[test]
fn restoring_a_real_face_restarts_at_design_size_and_clears_the_fallback_overflow() {
    let mut design = BoxDesign::default();
    design.properties.paragraph.format.font_family = Some("EOC-Latn".into());
    design.properties.wrap = Some(false);
    let (model, id) = textbox("AAA", 32, 36, design);
    let mut body = model.effective_box(id).unwrap();
    let mut fonts = Fonts::default();
    let fallback = add(&mut fonts, HANS);
    let fixed = layout_slide_text(&mut fonts, &body).unwrap();
    assert_eq!(fixed.scale, 100_000);
    assert_eq!(fixed.overflow, Some(0));
    assert_eq!(fixed.lines[0].payload.line.clusters[0].font, fallback);
    body.fit = BoxFit::Shrink { minimum: 20_000 };
    let substitute = layout_slide_text(&mut fonts, &body).unwrap();
    assert!(substitute.scale < 100_000);
    assert_eq!(substitute.overflow, None);
    let real = add(&mut fonts, LATIN);
    let restored = layout_slide_text(&mut fonts, &body).unwrap();
    assert_eq!(restored.scale, 100_000);
    assert_eq!(restored.overflow, None);
    assert!(
        restored.lines[0]
            .payload
            .line
            .clusters
            .iter()
            .all(|c| c.font == real && c.size_emu == 12 * EMU_PER_PT)
    );
    assert_eq!(
        restored,
        layout_slide_text(&mut fonts, &model.effective_box(id).unwrap()).unwrap()
    );
}

#[test]
fn line_reduction_changes_percentage_spacing_only_and_keeps_paint_baselines_in_sync() {
    let (model, id) = textbox("A\nA", 128, 180, BoxDesign::default());
    let mut body = model.effective_box(id).unwrap();
    let mut fonts = latin();
    body.fit = BoxFit::Scaled {
        scale: 80_000,
        line_reduction: 0,
    };
    let single = layout_slide_text(&mut fonts, &body).unwrap().lines[0].height;
    let actual = single * 3 / 2;
    for p in &mut body.paragraphs {
        p.flow.line = Some(LineSpacing::Auto(360));
    }
    let plain = layout_slide_text(&mut fonts, &body).unwrap();
    assert_eq!(plain.lines[0].height, actual);
    body.fit = BoxFit::Scaled {
        scale: 80_000,
        line_reduction: 20_000,
    };
    let compressed = layout_slide_text(&mut fonts, &body).unwrap();
    let expected = actual - actual * 20 / 150;
    let row = &compressed.lines[0];
    assert_eq!(row.height, expected);
    assert_eq!(compressed.lines[1].y - row.y, expected as i64);
    assert_eq!(row.payload.line.thickness, expected as i64);
    assert!(row.payload.line.ascent < plain.lines[0].payload.line.ascent);
    assert_eq!(
        row.payload.line.clusters,
        plain.lines[0].payload.line.clusters
    );
    for spacing in [LineSpacing::Exact(600), LineSpacing::AtLeast(600)] {
        body.paragraphs[0].flow.line = Some(spacing);
        let layout = layout_slide_text(&mut fonts, &body).unwrap();
        assert_eq!(layout.lines[0].height, 30 * EMU_PER_PT as u64);
        assert_eq!(layout.lines[1].y, 30 * EMU_PER_PT);
    }
}

#[test]
fn resize_expands_only_the_required_axes_and_keeps_larger_run_metrics() {
    let mut design = BoxDesign::default();
    design.properties.fit = Some(BoxFit::ResizeShape);
    design.properties.wrap = Some(false);
    design.properties.margins = [Some(2 * PX); 4];
    let (mut model, id) = textbox("AA\nA", 20, 15, design);
    model
        .record_text_formats(
            id,
            &[TextFormat {
                bytes: 1..2,
                format: Format {
                    font_size_hundredths_pt: NonZeroU32::new(2400),
                    ..Format::default()
                },
            }],
        )
        .unwrap();
    let mut body = model.effective_box(id).unwrap();
    let mut fonts = latin();
    let horizontal = layout_slide_text(&mut fonts, &body).unwrap();
    assert_eq!(horizontal.overflow, None);
    assert_eq!(horizontal.scale, 100_000);
    assert_eq!(horizontal.width, horizontal.lines[0].width + 4 * PX);
    assert!(horizontal.width > body.width);
    assert!(horizontal.lines[0].height > horizontal.lines[1].height);
    assert_eq!(
        horizontal.height,
        horizontal.lines.iter().map(|r| r.height).sum::<u64>() + 4 * PX
    );
    body.writing = BoxWriting::Vertical;
    let vertical = layout_slide_text(&mut fonts, &body).unwrap();
    assert_eq!(vertical.overflow, None);
    assert_eq!(
        (vertical.width, vertical.height),
        (horizontal.height, horizontal.width)
    );
    assert!(vertical.lines[0].x > vertical.lines[1].x);
    assert_eq!(vertical.lines[0].y, 2 * EMU_PER_LOGICAL_PX);
    assert_eq!(
        vertical.lines[0].payload.line.clusters,
        horizontal.lines[0].payload.line.clusters
    );
    assert_eq!(model.effective_box(id).unwrap().width, 20 * PX);
}

#[test]
fn rotated_flow_keeps_physical_insets_reverses_columns_and_adds_text_rotation_once() {
    let (model, id) = textbox("A\nB", 80, 150, BoxDesign::default());
    let mut body = model.effective_box(id).unwrap();
    body.margins = [4 * PX, 6 * PX, 8 * PX, 10 * PX];
    body.rotation = 12 * 60_000;
    body.vertical = BoxVertical::Center;
    body.columns = 2;
    body.rtl_columns = true;
    body.column_gap = 6 * PX;
    body.paragraphs[1].flow.column_break_before = Some(true);
    let mut fonts = latin();
    for (writing, turn) in [(BoxWriting::Vertical, ROT), (BoxWriting::Vertical270, -ROT)] {
        body.writing = writing;
        let layout = layout_slide_text(&mut fonts, &body).unwrap();
        assert_eq!(layout.overflow, None);
        assert_eq!((layout.lines[0].column, layout.lines[1].column), (1, 0));
        let y = if turn == ROT {
            76 * EMU_PER_LOGICAL_PX
        } else {
            70 * EMU_PER_LOGICAL_PX - layout.lines[0].height as i64
        };
        assert_eq!(layout.lines[0].y, y);
        let physical = layout.lines[0].clone();
        let placed = SlideTextLine::positioned(layout, &body).unwrap();
        let row = &placed[0];
        assert_eq!(row.rotation, (turn + body.rotation).rem_euclid(4 * ROT));
        let point = Rotation::new(turn).apply(
            row.x as f64 + row.line.advance as f64 / 2.,
            row.y as f64 + row.line.thickness as f64 / 2.,
            body.width as f64 / 2.,
            body.height as f64 / 2.,
        );
        assert!((point.0 - (physical.x as f64 + physical.width as f64 / 2.)).abs() <= 1.);
        assert!((point.1 - (physical.y as f64 + physical.height as f64 / 2.)).abs() <= 1.);
    }
}

#[test]
fn mixed_vertical_uses_native_upright_glyphs_and_stacked_word_art_keeps_latin_upright() {
    let (model, id) = textbox("形A式\nA", 100, 160, BoxDesign::default());
    let mut body = model.effective_box(id).unwrap();
    let mut fonts = latin();
    add(&mut fonts, HANS);
    for writing in [
        BoxWriting::EastAsianVertical,
        BoxWriting::MongolianVertical,
        BoxWriting::WordArtVertical,
        BoxWriting::WordArtVerticalRtl,
    ] {
        body.writing = writing;
        let layout = layout_slide_text(&mut fonts, &body).unwrap();
        assert_eq!(layout.overflow, None);
        let rtl = matches!(
            writing,
            BoxWriting::EastAsianVertical | BoxWriting::WordArtVerticalRtl
        );
        let stacked = matches!(
            writing,
            BoxWriting::WordArtVertical | BoxWriting::WordArtVerticalRtl
        );
        assert_eq!(layout.lines[0].x > layout.lines[1].x, rtl);
        let first = &layout.lines[0].payload.line;
        assert_eq!(first.clusters.len(), 3);
        assert_eq!(first.clusters[0].bytes, 0..3);
        assert!(!first.clusters[0].sideways);
        assert!(first.clusters[0].glyphs[0].y_advance < 0);
        assert_eq!(first.clusters[1].sideways, !stacked);
        if stacked {
            let a = &first.clusters[1].glyphs[0];
            assert_eq!(a.x_advance, 0);
            assert!(a.y_advance < 0);
        }
        let positioned = SlideTextLine::positioned(layout, &body).unwrap();
        assert_eq!(positioned.len(), 4);
        assert_eq!(positioned[0].rotation, 0);
        assert_eq!(positioned[1].rotation, if stacked { 0 } else { ROT });
        assert_eq!(positioned[1].line.bytes, 3..4);
        assert_eq!(positioned[2].line.bytes, 4..7);
        assert!(positioned[2].y > positioned[0].y);
        assert!(
            positioned
                .iter()
                .flat_map(|p| &p.line.clusters)
                .all(|c| !c.sideways)
        );
    }
}

#[test]
fn theme_and_named_script_faces_follow_language_and_local_level_before_shaping() {
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let mut master = SlideMaster {
        theme: Some("1".into()),
        ..SlideMaster::default()
    };
    master.layer.theme_fonts.minor = BTreeMap::from([
        ("Hans".into(), "EOC-Hans".into()),
        ("Hant".into(), "EOC-Hant".into()),
        ("Hebr".into(), "EOC-Hebr".into()),
    ]);
    let theme = Theme {
        major: "EOC-Latn".into(),
        minor: "EOC-Latn".into(),
        colors: Default::default(),
    };
    let slide = SlideDesign {
        themes: BTreeMap::from([("1".into(), theme)]),
        masters: BTreeMap::from([("1".into(), master)]),
        layouts: BTreeMap::from([(
            "1".into(),
            SlideLayout {
                master: "1".into(),
                ..SlideLayout::default()
            },
        )]),
        ..SlideDesign::default()
    };
    model.set_slide_design(slide).unwrap();
    model
        .set_page_design(
            page,
            PageDesign {
                layout: Some("1".into()),
                ..PageDesign::default()
            },
        )
        .unwrap();
    let id = model
        .insert_on_slide(page, drawing("A形式式\n形\u{05d0}\u{05d1}A", 240, 180))
        .unwrap();
    let mut design = BoxDesign::default();
    let p = &mut design.properties.paragraph;
    p.format.language = Some("zh-CN".into());
    p.east_asian = Some(BoxFont::Theme(ThemeFont::Minor));
    p.complex = Some(BoxFont::Theme(ThemeFont::Minor));
    design.theme_runs.push(BoxThemeRun {
        bytes: 7..10,
        font: None,
        color: None,
        east_asian: Some(BoxFont::Named("EOC-Hant".into())),
        complex: None,
    });
    let level = design.properties.levels.entry(1).or_default();
    level.format.language = Some("zh-Hant-TW".into());
    level.format.font_size_hundredths_pt = NonZeroU32::new(1800);
    let mut local = BoxParagraph {
        level: Some(1),
        ..BoxParagraph::default()
    };
    local.flow.bidi = Some(true);
    design.paragraphs.insert(1, local);
    model.set_box_design(id, design).unwrap();
    let body = model.effective_box(id).unwrap();
    assert_eq!(body.paragraphs[1].level, 1);
    let names = |index: usize| {
        body.paragraphs[index]
            .formats
            .iter()
            .map(|r| (r.bytes.clone(), r.format.font_family.as_deref().unwrap()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(0),
        [(0..1, "EOC-Latn"), (1..7, "EOC-Hans"), (7..10, "EOC-Hant")]
    );
    // PowerPoint 16.0.20625.20254 takes the Hebrew font of the theme only in a run marked as Hebrew. In
    // Chinese ones it drew Arial, also where the theme named Times New Roman.
    assert_eq!(
        names(1),
        [(0..3, "EOC-Hant"), (3..7, "Arial"), (7..8, "EOC-Latn")]
    );
    let style = text_style(&TextStyle::default(), &body.paragraphs[1].format);
    assert_eq!(style.language, "zh-Hant-TW");
    let mut fonts = latin();
    let hans = add(&mut fonts, HANS);
    let hant = add(&mut fonts, HANT);
    let hebr = add(&mut fonts, HEBR);
    let layout = layout_slide_text(&mut fonts, &body).unwrap();
    assert_eq!(layout.overflow, None);
    let first = &layout.lines[0].payload.line;
    assert_eq!(first.clusters[1].font, hans);
    assert_eq!(first.clusters[3].font, hant);
    let second = &layout.lines[1];
    assert_eq!(second.x as u64 + second.width, body.width);
    let clusters = &second.payload.line.clusters;
    assert_eq!(
        clusters.iter().filter(|c| c.rtl && c.font == hebr).count(),
        2
    );
    assert!(clusters.iter().any(|c| c.bytes == (0..3) && c.font == hant));
    assert!(clusters.iter().all(|c| c.size_emu == 18 * EMU_PER_PT));
}

#[test]
fn hanging_number_and_explicit_tab_survive_a_manual_break_without_renumbering() {
    let mut design = BoxDesign::default();
    let flow = &mut design.properties.paragraph.flow;
    flow.numbering = Some(Numbering {
        instance: "1".into(),
        levels: vec![ListLevel {
            marker: Marker::Number(NumberFormat::Decimal),
            pattern: "%1".into(),
            start: 1,
            restart_after: None,
            suffix: ListSuffix::Tab,
            alignment: Some(Alignment::Start),
            tab: Some(480),
            format: Format {
                font_size_hundredths_pt: NonZeroU32::new(1800),
                ..Format::default()
            },
            indent: Some(360),
            first_line: Some(-360),
        }]
        .into(),
        level: 0,
        restart: None,
    });
    flow.tabs.push(TabStop {
        position: 1440,
        alignment: TabAlignment::Start,
        leader: TabLeader::None,
    });
    let (model, id) = textbox("A\tB\u{2028}A\nC", 180, 180, design.clone());
    let body = model.effective_box(id).unwrap();
    let layout = layout_slide_text(&mut latin(), &body).unwrap();
    assert_eq!(layout.overflow, None);
    assert_eq!(layout.lines.len(), 3);
    let first = &layout.lines[0];
    let marker = first.payload.label.as_ref().unwrap();
    assert_eq!(marker.clusters[0].start + first.x, 0);
    assert_eq!(marker.ascent, first.payload.line.ascent);
    assert_eq!(marker.clusters[0].size_emu, 18 * EMU_PER_PT);
    assert_eq!(first.x, 480 * eoc_model::EMU_PER_TWIP);
    let at_b = first
        .payload
        .line
        .clusters
        .iter()
        .find(|c| c.bytes == (2..3))
        .unwrap();
    assert_eq!(at_b.start + first.x, 1440 * eoc_model::EMU_PER_TWIP);
    assert_eq!(layout.lines[1].bytes, 6..7);
    assert_eq!(layout.lines[1].x, 360 * eoc_model::EMU_PER_TWIP);
    assert!(layout.lines[1].payload.label.is_none());
    assert_ne!(
        marker.clusters[0].glyphs,
        layout.lines[2].payload.label.as_ref().unwrap().clusters[0].glyphs
    );
    assert!(first.height > layout.lines[1].height);
    design.soft_breaks.insert(1);
    design.paragraphs.entry(0).or_default().format.italic = Some(true);
    let (model, id) = textbox("A\tB\nA\nC", 180, 180, design);
    let body = model.effective_box(id).unwrap();
    assert_eq!(body.paragraphs[1].format.italic, Some(true));
    assert_eq!(body.paragraphs[2].format.italic, None);
    let continued = layout_slide_text(&mut latin(), &body).unwrap();
    assert_eq!(continued.overflow, None);
    assert_eq!(continued.lines[1].x, 360 * eoc_model::EMU_PER_TWIP);
    assert!(continued.lines[1].payload.label.is_none());
    assert_eq!(
        continued.lines[2].payload.label.as_ref().unwrap().clusters[0].glyphs,
        layout.lines[2].payload.label.as_ref().unwrap().clusters[0].glyphs
    );
}

#[test]
fn raster_ink_follows_the_same_vertical_slots_for_upright_and_sideways_text() {
    let mut design = BoxDesign::default();
    design.properties.writing = Some(BoxWriting::EastAsianVertical);
    design.properties.margins = [Some(6 * PX); 4];
    design.properties.paragraph.format.color_rgb = Some([255, 0, 0]);
    let (mut model, id) = textbox("形A", 96, 96, design);
    model
        .record_text_formats(
            id,
            &[TextFormat {
                bytes: 3..4,
                format: Format {
                    color_rgb: Some([0, 0, 255]),
                    ..Format::default()
                },
            }],
        )
        .unwrap();
    let mut fonts = latin();
    add(&mut fonts, HANS);
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let dimensions = Layout {
        content_width_emu: NonZeroU64::new(96 * PX).unwrap(),
        content_height_emu: NonZeroU64::new(96 * PX).unwrap(),
    };
    let list = DisplayList::with_fonts(
        &snapshot,
        0,
        dimensions,
        Viewport::new(96, 96, 1., 1.).unwrap(),
        &[Draw::Drawing {
            id,
            angle: 0,
            rgba: [0, 0, 0, 255],
        }],
        &mut fonts,
    )
    .unwrap();
    let tile = list
        .paint(
            DeviceRect {
                x: 0,
                y: 0,
                width: 96,
                height: 96,
            },
            usize::MAX,
        )
        .unwrap();
    let mut top = Vec::new();
    let mut bottom = Vec::new();
    for (index, &[r, _, b, a]) in tile.pixels().as_chunks::<4>().0.iter().enumerate() {
        if a == 0 {
            continue;
        }
        assert!(index % 96 > 48);
        if r > b {
            top.push(index / 96);
        } else if b > r {
            bottom.push(index / 96);
        }
    }
    assert!(top.len() > 4 && bottom.len() > 4);
    assert!(top.last().unwrap() <= bottom.first().unwrap());
}

/// PowerPoint 16.0.20625.20254: a paragraph runs from left to right unless it says otherwise,
/// whatever its first letter is.
#[test]
fn a_first_hebrew_word_does_not_turn_the_paragraph_round() {
    for bidi in [None, Some(false), Some(true)] {
        let mut design = BoxDesign::default();
        design.properties.paragraph.flow.bidi = bidi;
        let (model, id) = textbox("\u{5d0}\u{5d1} AB", 200, 40, design);
        let mut fonts = latin();
        add(&mut fonts, HEBR);
        let layout = layout_slide_text(&mut fonts, &model.effective_box(id).unwrap()).unwrap();
        let clusters = &layout.lines[0].payload.line.clusters;
        let drawn: Vec<_> = clusters.iter().map(|c| c.bytes.start).collect();
        if bidi == Some(true) {
            assert_eq!(drawn, [5, 6, 4, 2, 0]);
        } else {
            assert_eq!(drawn, [2, 0, 4, 5, 6], "{bidi:?}");
        }
    }
}
