//! Slide text lines against the frozen answers of PowerPoint in `powerpoint_lines.tsv`.
use std::num::NonZeroU32;
use std::sync::Arc;

use eoc_model::{
    BoxDesign, BoxFit, BoxFont, BoxLayout, BoxThemeRun, Drawing, Format, LineSpacing, Model, Shape,
    Strike, TextFormat, Underline,
};
use eoc_render::{EMU_PER_PT, LineRules, SlideTextLine, layout_slide_text, text_rules};
use eoc_text::Fonts;

const ANSWERS: &str = include_str!("powerpoint_lines.tsv");
const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const HANS: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf");
const SIZE: i64 = 40 * EMU_PER_PT;

fn rows(kinds: &[&str]) -> Vec<Vec<&'static str>> {
    ANSWERS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|row| kinds.contains(&row[0]))
        .collect()
}

fn table(data: &[u8], tag: &[u8; 4]) -> usize {
    let count = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let record = (0..count)
        .map(|index| 12 + 16 * index)
        .find(|&at| &data[at..at + 4] == tag)
        .unwrap();
    u32::from_be_bytes(data[record + 8..record + 12].try_into().unwrap()) as usize
}

fn put(data: &mut [u8], at: usize, value: u16) {
    data[at..at + 2].copy_from_slice(&value.to_be_bytes());
}

fn embed(data: Vec<u8>) -> Fonts {
    let mut fonts = Fonts::default();
    fonts.add_embedded(Arc::from(data)).unwrap();
    fonts
}

/// The test font, which has 1000 units per em, with other Windows metrics.
fn metrics(ascent: u16, descent: u16) -> Vec<u8> {
    windows(FONT, ascent, descent)
}

fn windows(font: &[u8], ascent: u16, descent: u16) -> Vec<u8> {
    let mut data = font.to_vec();
    let start = table(&data, b"OS/2");
    put(&mut data, start + 74, ascent);
    put(&mut data, start + 76, descent);
    data
}

fn fonts(ascent: u16, descent: u16) -> Fonts {
    embed(metrics(ascent, descent))
}

/// The same with 2048 units per em and the given advances.
fn advances(ascent: u16, descent: u16, widths: &[(char, u16)]) -> Fonts {
    let mut data = metrics(ascent, descent);
    let (head, wide) = (table(&data, b"head"), table(&data, b"hmtx"));
    let glyphs: Vec<_> = {
        let face = ttf_parser::Face::parse(&data, 0).unwrap();
        let glyph = |ch| usize::from(face.glyph_index(ch).unwrap().0);
        widths
            .iter()
            .map(|&(ch, width)| (glyph(ch), width))
            .collect()
    };
    put(&mut data, head + 18, 2048);
    for (glyph, width) in glyphs {
        put(&mut data, wide + 4 * glyph, width);
    }
    embed(data)
}

fn layout(
    fonts: &mut Fonts,
    size: Option<u32>,
    line: Option<LineSpacing>,
    fit: BoxFit,
) -> BoxLayout<SlideTextLine> {
    let mut design = BoxDesign::default();
    design.properties.fit = Some(fit);
    design.properties.paragraph.format.font_size_hundredths_pt = size.and_then(NonZeroU32::new);
    design.properties.paragraph.flow.line = line;
    textbox(fonts, "AA", design)
}

fn textbox(fonts: &mut Fonts, text: &str, design: BoxDesign) -> BoxLayout<SlideTextLine> {
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let drawing = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 9_144_000,
        height_emu: 6_858_000,
        shape: Shape::TextBox(text.into()),
    };
    let id = model.insert_on_slide(page, drawing).unwrap();
    model.set_box_design(id, design).unwrap();
    layout_slide_text(fonts, &model.effective_box(id).unwrap()).unwrap()
}

#[test]
fn line_heights_and_baselines_match_powerpoint_for_every_measured_font_and_spacing() {
    let rows = rows(&["font", "spacing"]);
    assert_eq!(rows.len(), 23);
    for row in rows {
        let number = |at: usize| row[at].parse::<f64>().unwrap();
        let line = match row[1].split_once(' ') {
            Some(("lines", factor)) => {
                let factor: f64 = factor.parse().unwrap();
                Some(LineSpacing::Auto((factor * 240.).round() as u32))
            }
            Some(("points", points)) => {
                Some(LineSpacing::Exact(points.parse::<u32>().unwrap() * 20))
            }
            _ => None,
        };
        let mut fonts = fonts(row[4].parse().unwrap(), row[5].parse().unwrap());
        let result = layout(&mut fonts, Some(4_000), line, BoxFit::None);
        let height = result.lines[0].height as f64 / SIZE as f64;
        assert!((height - number(2)).abs() < 1e-4, "{row:?} {height}");
        let baseline = result.lines[0].payload.line.ascent as f64 / SIZE as f64;
        let measured = number(3) + number(6) / 1_000.;
        assert!((baseline - measured).abs() < 0.007, "{row:?} {baseline}");
    }
}

/// Every face counts by the shares of its ascent and descent. The mark at the end of a line has the
/// Latin font and the size of the text before it, and a line that only wraps has none.
#[test]
fn lines_of_several_fonts_have_the_baselines_of_powerpoint() {
    let known = rows(&["font"]);
    let rows = rows(&["mixed"]);
    assert_eq!(rows.len(), 23);
    for row in rows {
        let mut fonts = Fonts::default();
        let (mut text, mut runs, mut largest) = (String::new(), Vec::new(), 0);
        for part in row[1].split(" + ") {
            let (rest, letters) = part.rsplit_once(' ').unwrap();
            let (names, size) = rest.rsplit_once(' ').unwrap();
            let (latin, asian) = names.split_once('/').unwrap();
            let size: u32 = size.parse().unwrap();
            // The east asian font is a second file under its own name.
            let asian_name = format!("{asian} ea");
            for (font, name, data) in [(latin, latin, FONT), (asian, &*asian_name, HANS)] {
                let row = known.iter().find(|row| row[1] == font).unwrap();
                let data = windows(data, row[4].parse().unwrap(), row[5].parse().unwrap());
                fonts.add_embedded_as(name, data.into()).unwrap();
            }
            let start = text.len();
            let wrapped = row[2] == "wrapped";
            let count = if wrapped { 60 } else { 2 };
            text += &match letters {
                "han" => "汉".repeat(count),
                _ if wrapped => "AA ".repeat(count),
                _ => "A".repeat(count),
            };
            runs.push((start..text.len(), latin, asian_name, size));
            largest = largest.max(size);
        }
        let mut model = Model::default();
        let page = model.begin_slide().unwrap();
        let drawing = Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 9_144_000,
            height_emu: 6_858_000,
            shape: Shape::TextBox(text),
        };
        let id = model.insert_on_slide(page, drawing).unwrap();
        let mut design = BoxDesign::default();
        for (bytes, latin, asian, size) in runs {
            let format = Format {
                font_family: Some(latin.into()),
                font_size_hundredths_pt: NonZeroU32::new(size * 100),
                ..Format::default()
            };
            model.set_text_format(id, bytes.clone(), format).unwrap();
            design.theme_runs.push(BoxThemeRun {
                bytes,
                font: None,
                east_asian: Some(BoxFont::Named(asian)),
                complex: None,
                color: None,
            });
        }
        model.set_box_design(id, design).unwrap();
        let result = layout_slide_text(&mut fonts, &model.effective_box(id).unwrap()).unwrap();
        assert_eq!(result.lines.len() > 1, row[2] == "wrapped", "{row:?}");
        let size = (i64::from(largest) * EMU_PER_PT) as f64;
        let line = &result.lines[0];
        assert!((line.height as f64 / size - 1.2).abs() < 1e-4, "{row:?}");
        let baseline = line.payload.line.ascent as f64 / size;
        let measured: f64 = row[4].parse().unwrap();
        assert!((baseline - measured).abs() < 0.003, "{row:?} {baseline}");
    }
}

#[test]
fn fitted_text_is_drawn_in_the_whole_points_of_powerpoint() {
    let rows = rows(&["fit"]);
    assert_eq!(rows.len(), 50);
    let mut fonts = fonts(905, 212);
    for row in rows {
        let hundredths = |at: usize| (row[at].parse::<f64>().unwrap() * 100.).round() as u32;
        let fit = BoxFit::Scaled {
            scale: hundredths(2) * 10,
            line_reduction: 0,
        };
        let result = layout(&mut fonts, Some(hundredths(1)), None, fit);
        let size = result.lines[0].payload.line.clusters[0].size_emu;
        assert_eq!(size, row[3].parse::<i64>().unwrap() * EMU_PER_PT, "{row:?}");
    }
}

#[test]
fn text_without_a_size_is_eighteen_points() {
    let result = layout(&mut fonts(905, 212), None, None, BoxFit::None);
    let line = &result.lines[0];
    assert_eq!(line.payload.line.clusters[0].size_emu, 18 * EMU_PER_PT);
    assert_eq!(line.height, 18 * EMU_PER_PT as u64 * 6 / 5);
}

/// Slide 3 of the text deck: 18 pt, 1.2 lines, 6 pt before each paragraph. PowerPoint puts the
/// first line at the top and the next paragraph 25.92 + 6 pt lower.
#[test]
fn space_before_counts_from_the_second_paragraph_on() {
    let mut design = BoxDesign::default();
    let flow = &mut design.properties.paragraph.flow;
    flow.line = Some(LineSpacing::Auto(288));
    flow.before = Some(120);
    let result = textbox(&mut fonts(905, 212), "AA\nAA\nAA", design);
    let tops: Vec<_> = result.lines.iter().map(|line| line.y).collect();
    let step = 3_192 * EMU_PER_PT / 100;
    assert_eq!(tops, [0, step, 2 * step]);
}

/// S1/01, page 1: PowerPoint measures this line at 140.505 pt in 16 pt, which is four ideographs
/// in SimSun and everything after them in Arial.
#[test]
fn blanks_and_digits_after_ideographs_take_the_latin_face() {
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let drawing = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 2_520_000,
        height_emu: 576_000,
        shape: Shape::TextBox("项目进展 01-1 1986".into()),
    };
    let id = model.insert_on_slide(page, drawing).unwrap();
    let mut design = BoxDesign::default();
    design.properties.paragraph.format.font_family = Some("Arial".into());
    design.properties.paragraph.east_asian = Some(BoxFont::Named("SimSun".into()));
    model.set_box_design(id, design).unwrap();
    let body = model.effective_box(id).unwrap();
    let faces: Vec<_> = body.paragraphs[0]
        .formats
        .iter()
        .map(|run| {
            (
                run.bytes.clone(),
                run.format.font_family.as_deref().unwrap(),
            )
        })
        .collect();
    assert_eq!(faces, [(0..12, "SimSun"), (12..22, "Arial")]);
}

/// Slide 1 of the text deck in 11 pt: the full stop would fit in half its width, and PowerPoint
/// puts it on the next line. It measures every full-width mark as one em.
#[test]
fn full_width_marks_are_never_narrowed_to_fit() {
    const HANS: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf");
    let mut fonts = Fonts::default();
    fonts.add_embedded(Arc::from(HANS)).unwrap();
    let mut design = BoxDesign::default();
    design.properties.paragraph.format.font_size_hundredths_pt = NonZeroU32::new(18_000);
    design.properties.paragraph.flow.kinsoku = Some(false);
    // The box is exactly four ems wide.
    let result = textbox(&mut fonts, "体例修八。", design.clone());
    let lines: Vec<_> = result.lines.iter().map(|line| line.bytes.clone()).collect();
    assert_eq!(lines, [0..12, 12..15]);
    design.properties.paragraph.format.font_size_hundredths_pt = NonZeroU32::new(15_500);
    let result = textbox(&mut fonts, "体例修八。", design);
    let lines: Vec<_> = result.lines.iter().map(|line| line.bytes.clone()).collect();
    assert_eq!(lines, [0..12, 12..15]);
}

/// The language of the text decides whether PowerPoint keeps marks off the line edges and lets
/// one of them hang. The test font has one ideograph for all and no wide parenthesis.
#[test]
fn marks_at_line_edges_follow_the_language_as_in_powerpoint() {
    const HANS: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf");
    let mut fonts = Fonts::default();
    fonts.add_embedded(Arc::from(HANS)).unwrap();
    let rows = include_str!("powerpoint_edges.tsv").lines();
    let rows: Vec<Vec<&str>> = rows
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split('\t').collect())
        .collect();
    assert_eq!(rows.len(), 48);
    let mut checked = 0;
    for row in rows {
        let answer = row[4].replace('（', "「");
        let answer: String = answer
            .chars()
            .map(|c| if "「」。|".contains(c) { c } else { '体' })
            .collect();
        let mut design = BoxDesign::default();
        design.properties.margins = [Some(0), Some(0), Some(0), Some(520 * EMU_PER_PT as u64)];
        let paragraph = &mut design.properties.paragraph;
        paragraph.format.language = (row[0] != "-").then(|| row[0].to_owned());
        paragraph.format.alt_language = (row[1] != "-").then(|| row[1].to_owned());
        let rule = |at: usize| (row[at] != "-").then(|| row[at] == "1");
        paragraph.flow.kinsoku = rule(2);
        paragraph.flow.overflow_punct = rule(3);
        let text = answer.replace('|', "");
        let result = textbox(&mut fonts, &text, design);
        let lines: Vec<_> = result
            .lines
            .iter()
            .map(|line| &text[line.bytes.clone()])
            .collect();
        assert_eq!(lines.join("|"), answer, "{row:?}");
        checked += 1;
    }
    assert_eq!(checked, 48);
}

const WIDTHS: &str = include_str!("powerpoint_widths.tsv");

fn measured(kind: &str) -> Vec<Vec<&'static str>> {
    WIDTHS
        .lines()
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|row| row[0] == kind)
        .collect()
}

fn hundredths(row: &[&str], at: usize) -> u32 {
    row[at].parse().unwrap()
}

/// Every advance is rounded to an eighth of a point. Letter spacing is not.
#[test]
fn line_widths_match_powerpoint_in_three_fonts() {
    let rows = measured("width");
    assert_eq!(rows.len(), 16);
    for row in rows {
        let unit = |at: usize| row[at].parse::<u16>().unwrap();
        let widths = [
            ('H', unit(4)),
            ('n', unit(5)),
            ('o', unit(6)),
            (' ', unit(7)),
        ];
        let mut fonts = advances(1_854, 434, &widths);
        let mut design = BoxDesign::default();
        let format = &mut design.properties.paragraph.format;
        format.font_size_hundredths_pt = NonZeroU32::new(hundredths(&row, 2));
        format.kern = Some(0);
        let spacing: i32 = row[3].parse().unwrap();
        format.spacing = (spacing != 0).then_some(spacing / 5);
        let result = textbox(&mut fonts, "HHHH nnnn oooo", design);
        let width = result.lines[0].width as f64 / EMU_PER_PT as f64;
        let answer: f64 = row[8].parse().unwrap();
        assert!((width - answer).abs() < 0.02, "{row:?} {width}");
    }
}

#[test]
fn stacked_characters_take_the_steps_of_powerpoint() {
    let rows = measured("stacked");
    assert_eq!(rows.len(), 15);
    for row in rows {
        let (ascent, descent) = (row[4].parse().unwrap(), row[5].parse().unwrap());
        let mut fonts = advances(ascent, descent, &[('H', 1_479)]);
        let mut design = BoxDesign::default();
        design.properties.writing = Some(eoc_model::BoxWriting::WordArtVertical);
        design.properties.paragraph.format.font_size_hundredths_pt =
            NonZeroU32::new(hundredths(&row, 2));
        let count: usize = row[3].parse().unwrap();
        let result = textbox(&mut fonts, &"H".repeat(count), design);
        let points = |value: u64| value as f64 / EMU_PER_PT as f64;
        let line = &result.lines[0];
        for (own, at) in [(line.width, 6), (line.height, 7)] {
            let answer: f64 = row[at].parse().unwrap();
            assert!(
                (points(own) - answer).abs() < 0.03,
                "{row:?} {}",
                points(own)
            );
        }
    }
}

/// PowerPoint kerns from 12 pt on if the file says nothing, and never joins letters.
#[test]
fn kerning_starts_at_twelve_points_and_letters_are_not_joined() {
    let mut fonts = fonts(905, 212);
    let mut width = |text: &str, size, kern| {
        let mut design = BoxDesign::default();
        let format = &mut design.properties.paragraph.format;
        format.font_size_hundredths_pt = NonZeroU32::new(size);
        format.kern = kern;
        textbox(&mut fonts, text, design).lines[0].width
    };
    for (size, kern, kerned) in [
        (1_200, None, true),
        (1_150, None, false),
        (1_150, Some(2), true),
        (4_000, Some(0), false),
        (2_000, Some(80), false),
    ] {
        let apart = width("A", size, kern) + width("V", size, kern);
        let pair = width("AV", size, kern);
        assert_eq!(pair < apart, kerned, "{size} {kern:?}");
        assert!(pair <= apart + 1);
    }
    let apart = width("f", 2_000, Some(0)) + width("i", 2_000, Some(0));
    assert!(width("fi", 2_000, Some(0)).abs_diff(apart) <= 1);
}

fn format_named(name: &str) -> Format {
    let mut format = Format::default();
    match name {
        "super" | "supersingle" => format.baseline = Some(30_000),
        "small" | "smallsingle" => format.small_caps = Some(true),
        "caps" => format.caps = Some(true),
        _ => {}
    }
    match name {
        "single" | "supersingle" | "smallsingle" => format.underline = Some(Underline::Single),
        "double" => format.underline = Some(Underline::Double),
        "heavy" => format.underline = Some(Underline::Heavy),
        "strike" => format.strike = Some(Strike::Single),
        "dstrike" => format.strike = Some(Strike::Double),
        _ => {}
    }
    format
}

#[test]
fn raised_text_and_capitals_have_the_widths_of_powerpoint_and_keep_their_letters() {
    let rows = measured("form");
    assert_eq!(rows.len(), 16);
    for row in rows {
        let widths: Vec<_> = "Hxg twoXGTWO"
            .chars()
            .zip(&row[4..16])
            .map(|(ch, width)| (ch, width.parse().unwrap()))
            .collect();
        let mut fonts = advances(1_854, 434, &widths);
        let size = hundredths(&row, 2);
        let mut design = BoxDesign::default();
        design.properties.paragraph.format = Format {
            font_size_hundredths_pt: NonZeroU32::new(size),
            kern: Some(0),
            ..format_named(row[3])
        };
        let result = textbox(&mut fonts, "Hxg two", design);
        let line = &result.lines[0];
        let width = line.width as f64 / EMU_PER_PT as f64;
        let answer: f64 = row[16].parse().unwrap();
        assert!((width - answer).abs() < 0.02, "{row:?} {width}");
        let clusters = &line.payload.line.clusters;
        assert_eq!(clusters.len(), 7);
        assert!(
            clusters
                .iter()
                .enumerate()
                .all(|(at, c)| c.bytes == (at..at + 1))
        );
        let rise = i64::from(size) * EMU_PER_PT / 100 * 3 / 10;
        let raised = if row[3] == "super" { rise } else { 0 };
        assert!(clusters.iter().all(|c| (c.rise_emu - raised).abs() <= 1));
        let small: Vec<_> = clusters.iter().map(|c| c.small).collect();
        let lower = [false, true, true, false, true, true, true];
        assert_eq!(small, lower.map(|low| low && row[3] == "small"));
    }
}

/// Position and thickness come from the font, by rules that also fit Times New Roman.
#[test]
fn underlines_and_strikes_lie_where_powerpoint_draws_them() {
    let rows = measured("rule");
    assert_eq!(rows.len(), 14);
    for row in rows {
        let unit = |at: usize| row[at].parse::<i16>().unwrap().to_be_bytes();
        let mut data = FONT.to_vec();
        let (head, post) = (table(&data, b"head"), table(&data, b"post"));
        let os2 = table(&data, b"OS/2");
        data[head + 18..head + 20].copy_from_slice(&2048_u16.to_be_bytes());
        for (start, at) in [(post + 8, 3), (post + 10, 4), (os2 + 26, 5), (os2 + 28, 6)] {
            data[start..start + 2].copy_from_slice(&unit(at));
        }
        let mut fonts = embed(data);
        let mut design = BoxDesign::default();
        let format = Format {
            font_size_hundredths_pt: NonZeroU32::new(1_800),
            ..format_named(row[2])
        };
        design.properties.paragraph.format = format.clone();
        let result = textbox(&mut fonts, "Hxg two", design);
        let line = &result.lines[0].payload.line;
        let formats = [TextFormat {
            bytes: 0..7,
            format,
        }];
        let rules = text_rules(&fonts, line, &formats, LineRules::SLIDE).unwrap();
        let em = 18. * EMU_PER_PT as f64;
        let mut own: Vec<_> = rules
            .iter()
            .map(|rule| {
                let [top, bottom] = [0, 2].map(|at| rule.corners[at][1] / em);
                ((top + bottom) / 2., top - bottom)
            })
            .collect();
        own.sort_by(|a, b| a.0.total_cmp(&b.0));
        let answers: Vec<Vec<f64>> = row[7]
            .split(' ')
            .map(|pair| pair.split('/').map(|v| v.parse().unwrap()).collect())
            .collect();
        assert_eq!(own.len(), answers.len(), "{row:?}");
        // PowerPoint's PDF puts these lines on a grid of 600 dpi, as every thickness here shows.
        // Place and thickness round on their own, so a middle can be two steps away.
        let step = 0.12 / 18.;
        for ((middle, thickness), answer) in own.iter().zip(&answers) {
            let steps = answer[1] / step;
            assert!((steps - steps.round()).abs() < 0.01, "{row:?}");
            assert!((middle - answer[0]).abs() < 2. * step, "{row:?} {own:?}");
            assert!((thickness - answer[1]).abs() < step, "{row:?} {own:?}");
        }
    }
}

#[test]
fn dashes_leave_gaps_and_only_word_leaves_blanks_out() {
    let mut fonts = fonts(905, 212);
    let rules = |fonts: &mut Fonts, underline, rules| {
        let format = Format {
            underline: Some(underline),
            ..Format::default()
        };
        let mut design = BoxDesign::default();
        design.properties.paragraph.format = format.clone();
        let result = textbox(fonts, "AA AA", design);
        let formats = [TextFormat {
            bytes: 0..5,
            format,
        }];
        text_rules(fonts, &result.lines[0].payload.line, &formats, rules).unwrap()
    };
    let (slide, word) = (LineRules::SLIDE, LineRules::default());
    assert_eq!(rules(&mut fonts, Underline::Words, slide).len(), 1);
    assert_eq!(rules(&mut fonts, Underline::Words, word).len(), 2);
    assert_eq!(rules(&mut fonts, Underline::Single, word).len(), 1);
    assert!(rules(&mut fonts, Underline::None, slide).is_empty());
    let dotted = rules(&mut fonts, Underline::Dotted, slide);
    assert!(dotted.len() > 5);
    assert!(
        dotted
            .windows(2)
            .all(|pair| pair[0].corners[1][0] < pair[1].corners[0][0])
    );
}
