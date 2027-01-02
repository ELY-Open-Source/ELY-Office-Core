//! Which text properties and fills each file format holds. Writers refuse a new edit that states
//! another one.
//! Conversions and pastes remove it first and name it as a loss.
use std::collections::BTreeSet;

use eoc_model::FormatProperty::{self, *};
use eoc_model::Underline::{Accounting, Double, DoubleAccounting, Single};
use eoc_model::{Fill, Format, LineJoin, Model, ObjectId, Script, Segment, Shape, Snapshot};

use crate::{FileFormat, Result, odf};

const DOCX: &[FormatProperty] = &[Baseline, AltLanguage];
const PPTX: &[FormatProperty] = &[
    WidthPercent,
    Position,
    SnapToGrid,
    Emphasis,
    Ligatures,
    Hidden,
    UnderlineColor,
    RightToLeft,
];
const ODT: &[FormatProperty] = &[
    Spacing,
    WidthPercent,
    Position,
    Kern,
    SnapToGrid,
    Emphasis,
    Ligatures,
    RightToLeft,
    Baseline,
    AltLanguage,
];
/// The second language goes to the Asian or complex slot where it fits one.
const ODP: &[FormatProperty] = &[
    Spacing,
    WidthPercent,
    Position,
    Kern,
    SnapToGrid,
    Emphasis,
    Ligatures,
    RightToLeft,
    Baseline,
];

/// PowerPoint's own superscript and subscript, in 1/100000 of the size.
const SUPERSCRIPT: i32 = 30_000;
const SUBSCRIPT: i32 = -25_000;
/// Slide text without a stated limit is kerned from 12 points, here in half points.
const SLIDE_KERN: u32 = 24;

/// What text in `target` cannot hold. Sheets have their own writers and losses.
pub(crate) fn missing(target: FileFormat) -> &'static [FormatProperty] {
    match target {
        FileFormat::Docx(_) => DOCX,
        FileFormat::Pptx(_) => PPTX,
        FileFormat::Odt(_) => ODT,
        FileFormat::Odp(_) => ODP,
        FileFormat::Xlsx(_) | FileFormat::Ods(_) => &[],
    }
}

/// Whether a writer must refuse the format. A second language alone is never a reason.
pub(crate) fn refuses(format: &Format, target: FileFormat) -> bool {
    missing(target)
        .iter()
        .any(|&property| property != AltLanguage && format.states(property))
}

/// Changes the format to one that `target` holds and returns the names of what was lost.
pub fn hold(format: &mut Format, target: FileFormat) -> Vec<FormatProperty> {
    let mut lost = Vec::new();
    if !matches!(target, FileFormat::Xlsx(_)) && !missing(target).contains(&Underline) {
        let plain = match format.underline {
            Some(Accounting) => Some(Single),
            Some(DoubleAccounting) => Some(Double),
            _ => None,
        };
        if plain.is_some() {
            format.underline = plain;
            lost.push(Underline);
        }
    }
    match target {
        FileFormat::Pptx(_) => {
            if let Some(script) = format.script.take()
                && format.baseline.is_none()
            {
                format.baseline = Some(match script {
                    Script::Baseline => 0,
                    Script::Superscript => SUPERSCRIPT,
                    Script::Subscript => SUBSCRIPT,
                });
            }
        }
        FileFormat::Docx(_) | FileFormat::Odt(_) | FileFormat::Odp(_) => {
            if let Some(rise) = format.baseline.take() {
                format.script = Some(match rise.signum() {
                    1 => Script::Superscript,
                    -1 => Script::Subscript,
                    _ => Script::Baseline,
                });
                if ![SUBSCRIPT, 0, SUPERSCRIPT].contains(&rise) {
                    lost.push(Baseline);
                }
            }
        }
        FileFormat::Xlsx(_) | FileFormat::Ods(_) => {}
    }
    if matches!(target, FileFormat::Odp(_)) && format.kern == Some(SLIDE_KERN) {
        format.kern = None;
    }
    for &property in missing(target) {
        if format.clear(property) {
            lost.push(property);
        }
    }
    if matches!(target, FileFormat::Odt(_) | FileFormat::Odp(_)) {
        if format
            .language
            .as_deref()
            .is_some_and(|tag| !odf::valid_language(tag))
        {
            format.clear(Language);
            lost.push(Language);
        }
        if format.alt_language.is_some() {
            let pair = languages(format.language.as_deref(), format.alt_language.as_deref());
            let pair = (pair.0.map(str::to_owned), pair.1.map(str::to_owned));
            if pair.1.is_none() {
                lost.push(AltLanguage);
            }
            (format.language, format.alt_language) = pair;
        }
    }
    lost
}

/// The slot beside the Latin one that ODF has for a language.
pub(crate) fn slot(tag: &str) -> Option<&'static str> {
    let primary = tag
        .split('-')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match primary.as_str() {
        "zh" | "ja" | "ko" | "yue" => Some("asian"),
        "ar" | "he" | "fa" | "ur" | "ps" | "sd" | "ug" | "yi" | "syr" | "dv" | "hi" | "mr"
        | "ne" | "sa" | "bn" | "as" | "pa" | "gu" | "or" | "ta" | "te" | "kn" | "ml" | "si"
        | "th" | "lo" | "my" | "km" | "bo" => Some("complex"),
        _ => None,
    }
}

/// The languages for ODF's Latin slot and for one of its others. DrawingML states the language of
/// the keyboard first, so Chinese text with an English second language changes places.
pub(crate) fn languages<'a>(
    first: Option<&'a str>,
    second: Option<&'a str>,
) -> (Option<&'a str>, Option<&'a str>) {
    let fits = |tag: &&str| slot(tag).is_some() && odf::valid_language(tag);
    let Some(other) = second.filter(|tag| odf::valid_language(tag)) else {
        return (first, None);
    };
    if fits(&other) {
        (first, Some(other))
    } else if let Some(own) = first.filter(fits) {
        (Some(other), Some(own))
    } else {
        (first, None)
    }
}

pub(crate) type Losses = BTreeSet<(Option<ObjectId>, FormatProperty)>;

/// Notes what `hold` changes and loses while it passes over the formats of a document.
fn holder<'a>(
    target: FileFormat,
    changed: &'a mut bool,
    losses: &'a mut Losses,
) -> impl FnMut(Option<ObjectId>, &mut Format) + 'a {
    move |object, format| {
        let old = format.clone();
        losses.extend(hold(format, target).into_iter().map(|lost| (object, lost)));
        *changed |= old != *format;
    }
}

/// Changes all text of the model to what `target` holds.
pub(crate) fn hold_all(model: &mut Model, target: FileFormat) {
    model.change_formats(holder(target, &mut false, &mut Losses::new()));
}

/// The mean color of a gradient or pattern, or `None` for a plain color.
pub(crate) fn mean(fill: &Fill) -> Option<[u8; 4]> {
    let parts: Vec<(f64, [u8; 4])> = match fill {
        Fill::Solid(_) => return None,
        Fill::Picture(picture) => {
            // A picture that cannot be read shows nothing.
            let Ok(image) = eoc_render::decode_image(picture.data.bytes(), 0) else {
                return Some([0; 4]);
            };
            let pixels = image.page.rgba.as_chunks::<4>().0.iter();
            let clear = |[r, g, b, a]: [u8; 4]| {
                let a = u32::from(a) * u32::from(picture.alpha) / 255;
                [r, g, b, a as u8]
            };
            pixels.map(|&pixel| (1., clear(pixel))).collect()
        }
        Fill::Linear { stops, .. } | Fill::Radial { stops, .. } | Fill::Center { stops, .. } => {
            let place = |i: usize| f64::from(stops[i].offset);
            let last = stops.len().checked_sub(1)?;
            (0..=last)
                .map(|i| {
                    // A stop shares the way to each neighbor and owns the way to an end.
                    let from = if i == 0 {
                        0.
                    } else {
                        (place(i - 1) + place(i)) / 2.
                    };
                    let to = if i == last {
                        100_000.
                    } else {
                        (place(i) + place(i + 1)) / 2.
                    };
                    (to - from, stops[i].rgba)
                })
                .collect()
        }
        Fill::Pattern {
            rows,
            foreground,
            background,
            ..
        } => {
            let dots: u32 = rows.iter().map(|row| row.count_ones()).sum();
            vec![
                (f64::from(dots), *foreground),
                (f64::from(64 - dots), *background),
            ]
        }
    };
    let whole: f64 = parts.iter().map(|(weight, _)| weight).sum();
    let alpha: f64 = parts.iter().map(|(w, rgba)| w * f64::from(rgba[3])).sum();
    let mut color = [0; 4];
    if alpha > 0. {
        for (i, value) in color.iter_mut().enumerate().take(3) {
            let sum: f64 = parts
                .iter()
                .map(|(w, rgba)| w * f64::from(rgba[3]) * f64::from(rgba[i]))
                .sum();
            *value = (sum / alpha).round() as u8;
        }
        color[3] = (alpha / whole).round() as u8;
    }
    Some(color)
}

/// A color on white paper.
fn on_paper([r, g, b, a]: [u8; 4]) -> [u8; 4] {
    let mix =
        |v: u8| ((u32::from(v) * u32::from(a) + 255 * (255 - u32::from(a)) + 127) / 255) as u8;
    [mix(r), mix(g), mix(b), 255]
}

/// The document with text and fills that `target` holds, or `None` if it already does.
/// The length of the point at every corner of an outline, in widths of its line.
fn points(shape: &Shape) -> Vec<f64> {
    let path = match shape {
        Shape::Rectangle | Shape::TextBox(_) | Shape::Picture(_) => {
            return vec![std::f64::consts::SQRT_2];
        }
        Shape::Path(path) => path,
        _ => return Vec::new(),
    };
    let way = |from: [i64; 2], to: [i64; 2]| {
        let [x, y] = std::array::from_fn(|i| (to[i] - from[i]) as f64);
        let length = f64::hypot(x, y);
        (length > 0.).then(|| [x / length, y / length])
    };
    let mut found = Vec::new();
    let mut turn = |before: Option<[f64; 2]>, after: Option<[f64; 2]>| {
        if let (Some([a, b]), Some([c, d])) = (before, after) {
            // Half the angle between the lines has this sine.
            let sine = ((1. + a * c + b * d) / 2.).max(0.).sqrt();
            found.push(1. / sine);
        }
    };
    let (mut start, mut at) = ([0; 2], [0; 2]);
    let (mut first, mut last) = (None, None);
    for segment in &path.segments {
        // Where the segment passes, its end last. Its directions come from those that differ.
        let (stops, end) = match *segment {
            Segment::Move(to) => {
                (start, at, first, last) = (to, to, None, None);
                continue;
            }
            Segment::Line(to) => ([to; 3], to),
            Segment::Quadratic(a, to) => ([a, a, to], to),
            Segment::Cubic(a, b, to) => ([a, b, to], to),
            Segment::Close => ([start; 3], start),
        };
        let out = stops.iter().find_map(|stop| way(at, *stop));
        let [a, b, _] = stops;
        let into = [b, a, at].iter().find_map(|stop| way(*stop, end));
        turn(last, out);
        first = first.or(out);
        last = into.or(last);
        at = end;
        if matches!(segment, Segment::Close) {
            turn(last, first);
            (first, last) = (None, None);
        }
    }
    found
}

/// The corners for a format that knows no limit of its own, and whether they look the same.
fn unlimited(shape: &Shape, limit: u32) -> (LineJoin, bool) {
    let usual = LineJoin::default();
    let LineJoin::Miter(common) = usual else {
        return (usual, false);
    };
    let points = points(shape);
    let shown = |limit: u32| {
        let longest = f64::from(limit) / 100_000. + 1e-6;
        points.iter().map(move |point| *point <= longest)
    };
    if shown(limit).eq(shown(common)) {
        (usual, true)
    } else if shown(limit).any(|shown| shown) {
        (usual, false)
    } else {
        (LineJoin::Bevel, true)
    }
}

pub(crate) fn project(source: &Snapshot, target: FileFormat) -> Result<Option<(Snapshot, Losses)>> {
    let mut losses = Losses::new();
    let mut changed = false;
    let output = source.project(|tx| {
        tx.change_formats(holder(target, &mut changed, &mut losses))?;
        if matches!(target, FileFormat::Pptx(_)) {
            for id in tx.model().order().to_vec() {
                let design = tx.model().box_design(id)?;
                let role = design.and_then(|design| design.placeholder);
                if role.is_some_and(|role| role.kind.is_for_paper()) {
                    let mut design = design.cloned().unwrap_or_default();
                    design.placeholder = None;
                    design.inherit_frame = false;
                    tx.set_box_design(id, design)?;
                    changed = true;
                    losses.insert((Some(id), PaperRole));
                }
            }
        }
        if matches!(target, FileFormat::Odp(_)) {
            tx.change_fills(|object, fill| {
                if let Some(color) = mean(fill) {
                    // The writer knows a slide only with an opaque background.
                    let color = if object.is_none() {
                        on_paper(color)
                    } else {
                        color
                    };
                    *fill = Fill::Solid(color);
                    changed = true;
                    losses.insert((object, MixedFill));
                }
            })?;
            for id in tx.drop_forms() {
                changed = true;
                losses.insert((Some(id), Outline));
            }
            tx.change_joins(|id, shape, join| {
                let LineJoin::Miter(limit) = *join else {
                    return;
                };
                let (held, exact) = unlimited(shape, limit);
                if held != *join {
                    *join = held;
                    changed = true;
                    if !exact {
                        losses.insert((Some(id), MiterLimit));
                    }
                }
            });
        }
        Ok(())
    })?;
    Ok(changed.then_some((output, losses)))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use eoc_model::{ColorStop, Ligatures, Underline as Line};

    use super::*;
    use crate::{Conformance, OdfVersion};

    /// Word 16.0.20625.20254 shows no ligatures in an ODT file, not even in one that it saved itself, and
    /// PowerPoint forms none.
    #[test]
    fn ligatures_that_a_text_asks_for_are_lost_outside_word_files() {
        let asked = Ligatures {
            standard: true,
            ..Ligatures::default()
        };
        for target in [
            FileFormat::Odt(OdfVersion::V1_4),
            FileFormat::Odp(OdfVersion::V1_4),
            FileFormat::Pptx(Conformance::Transitional),
            FileFormat::Docx(Conformance::Transitional),
        ] {
            let word = matches!(target, FileFormat::Docx(_));
            for (ligatures, lost) in [(asked, !word), (Ligatures::default(), false)] {
                let mut format = Format {
                    ligatures: Some(ligatures),
                    ..Format::default()
                };
                let names = hold(&mut format, target);
                assert_eq!(names.contains(&FormatProperty::Ligatures), lost);
                assert_eq!(format.ligatures, word.then_some(ligatures));
            }
        }
    }

    #[test]
    fn a_mixed_fill_becomes_its_mean_color() {
        let stop = |offset, rgba| ColorStop { offset, rgba };
        let linear = |stops: Vec<ColorStop>| Fill::Linear { angle: 0, stops };
        let (black, white) = ([0, 0, 0, 255], [255; 4]);
        let clear = [255, 0, 0, 0];
        for (fill, expected) in [
            (
                linear(vec![stop(0, black), stop(100_000, white)]),
                [128, 128, 128, 255],
            ),
            // Before the first and after the last stop the color stays.
            (
                linear(vec![stop(80_000, black), stop(80_000, white)]),
                [51, 51, 51, 255],
            ),
            (
                linear(vec![
                    stop(0, black),
                    stop(50_000, white),
                    stop(100_000, black),
                ]),
                [128, 128, 128, 255],
            ),
            // What is clear has no say in the color.
            (
                linear(vec![stop(0, black), stop(100_000, clear)]),
                [0, 0, 0, 128],
            ),
            (
                Fill::Pattern {
                    rows: [0x80, 0, 0x80, 0, 0x80, 0, 0x80, 0xF0],
                    foreground: white,
                    background: black,
                    unit_emu: 1,
                },
                [32, 32, 32, 255],
            ),
        ] {
            assert_eq!(mean(&fill), Some(expected), "{fill:?}");
        }
        assert_eq!(mean(&Fill::Solid(clear)), None);
        assert_eq!(on_paper([0, 0, 0, 128]), [127, 127, 127, 255]);
    }

    #[test]
    fn a_format_keeps_what_the_target_holds_and_names_the_rest() {
        let text = |language: &str, second: &str| Format {
            language: Some(language.into()),
            alt_language: Some(second.into()),
            ..Format::default()
        };
        let odp = FileFormat::Odp(OdfVersion::default());
        for (old, new, lost) in [
            (("en-US", "zh-CN"), ("en-US", Some("zh-CN")), false),
            (("zh-CN", "en-US"), ("en-US", Some("zh-CN")), false),
            (("en-US", "ar-SA"), ("en-US", Some("ar-SA")), false),
            (("en-US", "fr-FR"), ("en-US", None), true),
            (("ja-JP", "not a tag"), ("ja-JP", None), true),
        ] {
            let mut format = text(old.0, old.1);
            let names = hold(&mut format, odp);
            assert_eq!(
                names,
                if lost { vec![AltLanguage] } else { vec![] },
                "{old:?}"
            );
            assert_eq!(format.language.as_deref(), Some(new.0));
            assert_eq!(format.alt_language.as_deref(), new.1);
            assert!(!refuses(&format, odp));
        }
        let mut rich = Format {
            font_size_hundredths_pt: NonZeroU32::new(1_800),
            underline: Some(Line::Wavy),
            baseline: Some(40_000),
            kern: Some(SLIDE_KERN),
            ..Format::default()
        };
        assert!(refuses(&rich, odp));
        assert_eq!(hold(&mut rich, odp), [Baseline]);
        assert_eq!(rich.underline, Some(Line::Wavy));
        assert_eq!(rich.script, Some(Script::Superscript));
        // Stating that text is plain loses nothing.
        let mut plain = Format {
            underline: Some(Line::None),
            baseline: Some(0),
            ..Format::default()
        };
        assert!(hold(&mut plain, FileFormat::Docx(Conformance::Transitional)).is_empty());
        let pptx = FileFormat::Pptx(Conformance::Transitional);
        assert!(hold(&mut rich, pptx).is_empty());
        assert_eq!((rich.script, rich.baseline), (None, Some(SUPERSCRIPT)));
    }

    #[test]
    fn a_miter_limit_is_lost_only_where_a_corner_shows_it() {
        use LineJoin::{Bevel, Miter};
        let usual = Miter(400_000);
        // A triangle that is as high as it is wide times this, with a point at the top.
        let spike = |height: i64| {
            Shape::Path(eoc_model::VectorPath {
                segments: vec![
                    Segment::Move([0, height]),
                    Segment::Line([500, 0]),
                    Segment::Line([1_000, height]),
                    Segment::Close,
                ],
                even_odd: false,
            })
        };
        let corners = points(&spike(1_000));
        // At the top 1 / sin(atan(0.5)), at the bottom 1 / sin(atan(2) / 2).
        assert!((corners[0] - 5f64.sqrt()).abs() < 1e-9 && corners.len() == 3);
        assert!(corners[1..].iter().all(|v| (v - 1.902_113).abs() < 1e-6));
        for (shape, limit, expected) in [
            (Shape::Rectangle, 800_000, (usual, true)),
            (Shape::Rectangle, 100_000, (Bevel, true)),
            (Shape::Ellipse, 800_000, (usual, true)),
            (spike(1_000), 800_000, (usual, true)),
            (spike(1_000), 200_000, (usual, false)),
            (spike(1_000), 150_000, (Bevel, true)),
            // A point six times as long as the line is wide.
            (spike(3_000), 800_000, (usual, false)),
            (spike(3_000), 500_000, (usual, true)),
        ] {
            assert_eq!(unlimited(&shape, limit), expected, "{limit}");
        }
    }
}
