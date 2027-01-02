//! The outlines of preset shapes. bench/office/powerpoint_presets.py measures them in PDF files of
//! PowerPoint and powerpoint_adjustments.py how they follow their adjustments. In presets.txt:
//! `@name`, `a adjustment default lowest highest`, `= guide formula`, `t left top right bottom`,
//! `p shade stroked steps`. All numbers are parts of 100000. A place such as `w50000+s-12500*1` is
//! half the width less an eighth of the shorter side times the first adjustment. `c` is a part as
//! `p`, but in a square of 100000 that is stretched to the shape.
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use eoc_model::{Form, FormPath, FormShade, FormStep, Operand};

static BLOCKS: LazyLock<BTreeMap<&str, &str>> = LazyLock::new(|| {
    let blocks = include_str!("presets.txt").split('@').skip(1);
    blocks.filter_map(|block| block.split_once('\n')).collect()
});
static DEFAULTS: LazyLock<BTreeMap<&str, Arc<Form>>> = LazyLock::new(|| {
    let forms = BLOCKS
        .iter()
        .map(|(&name, lines)| Some((name, Arc::new(parse(lines, &[])?))));
    forms.flatten().collect()
});

/// An adjustment that a shape states for itself.
pub(in crate::slides) type Adjustment<'a> = (&'a str, i64);

/// The outline with these adjustments, and whether it follows all of them. None for a preset that
/// is not measured.
pub(in crate::slides) fn preset(name: &str, own: &[Adjustment<'_>]) -> Option<(Arc<Form>, bool)> {
    let usual = DEFAULTS.get(name).cloned()?;
    if own.is_empty() {
        return Some((usual, true));
    }
    let known = |adjustment: &str| {
        let mut lines = BLOCKS[name]
            .lines()
            .filter_map(|line| line.strip_prefix("a "));
        lines.any(|line| line.split(' ').next() == Some(adjustment))
    };
    if !own.iter().all(|(adjustment, _)| known(adjustment)) {
        return Some((usual, false));
    }
    let form = parse(BLOCKS[name], own).map(Arc::new);
    Some(form.map_or((usual, false), |form| (form, true)))
}

/// Outlines whose corners PowerPoint 16.0.20625 never rounds: they look the same with `round` and with
/// `miter`. It still cuts them off for `bevel` and for a low limit.
const POINTED: [&str; 24] = [
    "bentUpArrow",
    "chevron",
    "cube",
    "downArrow",
    "ellipseRibbon",
    "ellipseRibbon2",
    "leftArrowCallout",
    "leftRightArrowCallout",
    "leftUpArrow",
    "moon",
    "notchedRightArrow",
    "plus",
    "quadArrowCallout",
    "rightArrow",
    "star16",
    "star24",
    "star32",
    "star4",
    "star5",
    "star8",
    "stripedRightArrow",
    "upArrow",
    "upDownArrow",
    "upDownArrowCallout",
];

pub(in crate::slides) fn pointed(name: &str) -> bool {
    POINTED.contains(&name)
}

/// Adds the adjustment as the guide `x1`, `x2` and so on, within the limits of PowerPoint.
fn adjust(form: &mut Form, line: &str, own: &[Adjustment<'_>], number: usize) -> Option<()> {
    let words: Vec<_> = line.split(' ').collect();
    let &[name, usual, lowest, highest] = words.as_slice() else {
        return None;
    };
    let value = match own.iter().find(|(stated, _)| *stated == name) {
        Some((_, value)) => *value,
        None => usual.parse().ok()?,
    };
    let limited = format!("x{number}");
    if (lowest, highest) == ("-", "-") {
        return form.guide(&limited, &format!("val {value}"));
    }
    let side = match highest {
        "w" => Some("w"),
        "h" => Some("h"),
        "w/2" => Some("wd2"),
        "h/2" => Some("hd2"),
        _ => None,
    };
    let highest = match side {
        Some(side) => {
            let bound = format!("m{number}");
            form.guide(&bound, &format!("*/ 100000 {side} ss"))?;
            bound
        }
        None => highest.to_owned(),
    };
    form.guide(&limited, &format!("pin {lowest} {value} {highest}"))
}

fn place(form: &mut Form, text: &str) -> Option<Operand> {
    if let Some(known) = form.operand(text) {
        return Some(known);
    }
    let mut sum: Option<String> = None;
    for term in text.split('+') {
        let (axis, rest) = term.split_at_checked(1)?;
        let side = if axis == "s" { "ss" } else { axis };
        let mut factors = rest.split('*');
        let share = factors.next()?;
        let mut name = format!("{axis}{share}");
        if form.operand(&name).is_none() {
            form.guide(&name, &format!("*/ {side} {share} 100000"))?;
        }
        for adjustment in factors {
            let next = format!("{name}*{adjustment}");
            if form.operand(&next).is_none() {
                form.guide(&next, &format!("*/ {name} x{adjustment} 100000"))?;
            }
            name = next;
        }
        sum = Some(match sum {
            None => name,
            Some(before) => {
                let both = format!("{before}+{name}");
                if form.operand(&both).is_none() {
                    form.guide(&both, &format!("+- {before} {name} 0"))?;
                }
                both
            }
        });
    }
    form.operand(&sum?)
}

fn path(form: &mut Form, line: &str, size: [u64; 2]) -> Option<FormPath> {
    let mut words = line.split(' ');
    let shade = match words.next()? {
        "none" => FormShade::None,
        "norm" => FormShade::Normal,
        "lighten" => FormShade::Lighten,
        "lightenLess" => FormShade::LightenLess,
        "darken" => FormShade::Darken,
        "darkenLess" => FormShade::DarkenLess,
        _ => return None,
    };
    let stroked = words.next()? == "1";
    let mut steps = Vec::new();
    while let Some(step) = words.next() {
        let mut point = || -> Option<[Operand; 2]> {
            Some([place(form, words.next()?)?, place(form, words.next()?)?])
        };
        steps.push(match step {
            "M" => FormStep::Move(point()?),
            "L" => FormStep::Line(point()?),
            "C" => FormStep::Cubic([point()?, point()?, point()?]),
            "A" => {
                let (radii, [start, sweep]) = (point()?, point()?);
                FormStep::Arc {
                    radii,
                    start,
                    sweep,
                }
            }
            "Z" => FormStep::Close,
            _ => return None,
        });
    }
    Some(FormPath {
        size,
        shade,
        stroked,
        steps,
    })
}

fn parse(lines: &str, own: &[Adjustment<'_>]) -> Option<Form> {
    let mut form = Form::default();
    let mut adjustments = 0;
    for line in lines.lines() {
        let (kind, rest) = line.split_once(' ')?;
        match kind {
            "a" => {
                adjustments += 1;
                adjust(&mut form, rest, own, adjustments)?;
            }
            "=" => {
                let (guide, formula) = rest.split_once(' ')?;
                form.guide(guide, formula)?;
            }
            "t" => {
                let places = rest.split(' ').map(|text| place(&mut form, text));
                let places: Vec<_> = places.collect::<Option<_>>()?;
                form.text = Some(places.try_into().ok()?);
            }
            "p" | "c" => {
                let size = if kind == "c" { [100_000; 2] } else { [0; 2] };
                let path = path(&mut form, rest, size)?;
                form.paths.push(path);
            }
            _ => return None,
        }
    }
    Some(form)
}

#[cfg(test)]
mod tests {
    use eoc_model::Segment::{Close, Line, Move};

    use super::*;

    #[test]
    fn every_measured_preset_is_read_and_has_an_outline_at_any_size() {
        assert_eq!((BLOCKS.len(), DEFAULTS.len()), (136, 136));
        for (name, form) in DEFAULTS.iter() {
            for size in [[1, 1], [9_144_000, 12_700], [12_700, 6_858_000]] {
                let layout = form.layout(size).unwrap();
                assert!(!layout.parts.is_empty(), "{name} {size:?}");
            }
        }
        assert!(preset("unknownShape", &[]).is_none());
    }

    #[test]
    fn outlines_and_text_areas_have_the_numbers_of_powerpoint() {
        // PowerPoint's PDF of a shape of 157.5 by 48 points, in points.
        const PT: i64 = 12_700;
        let layout = |name| {
            preset(name, &[])
                .unwrap()
                .0
                .layout([2_000_250, 609_600])
                .unwrap()
        };
        let arrow = layout("rightArrow");
        let expected = [
            [0., 12.],
            [133.5, 12.],
            [133.5, 0.],
            [157.5, 24.],
            [133.5, 48.],
            [133.5, 36.],
            [0., 36.],
            [0., 12.],
        ];
        let found: Vec<_> = arrow.parts[0]
            .path
            .segments
            .iter()
            .filter_map(|segment| match segment {
                Move(at) | Line(at) => Some(at.map(|v| v as f64 / PT as f64)),
                Close => None,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(found, expected);
        for (name, area) in [
            ("rightArrow", [0., 12., 145.5, 36.]),
            ("hexagon", [17.13, 5.22, 140.38, 42.78]),
            ("parallelogram", [18.13, 5.52, 139.38, 42.48]),
            ("trapezoid", [8., 2.44, 149.5, 48.]),
            ("plus", [0., 12., 157.5, 36.]),
            ("chevron", [24., 0., 133.5, 48.]),
            ("roundRect", [2.34, 2.34, 155.16, 45.66]),
        ] {
            for (found, expected) in layout(name).text.into_iter().zip(area) {
                let off = (found as f64 / PT as f64 - expected).abs();
                assert!(off < 0.12, "{name} {found} {expected}");
            }
        }
    }

    #[test]
    fn adjustments_are_limited_and_followed_as_in_powerpoint() {
        // Shapes in pixels, their adjustments, then points of the outline and the area for text
        // from PowerPoint's PDF, in points.
        type Case<'a> = (
            &'a str,
            [u64; 2],
            &'a [Adjustment<'a>],
            &'a [[f64; 2]],
            [f64; 4],
        );
        let cases: [Case<'_>; 12] = [
            // The usual look, a head longer than the arrow allows, and a band wider than its head.
            (
                "circularArrow",
                [165, 137],
                &[
                    ("adj1", 11_314),
                    ("adj2", 1_121_741),
                    ("adj3", 20_506_698),
                    ("adj4", 8_709_592),
                    ("adj5", 14_459),
                ],
                &[
                    [21.99, 79.14],
                    [120.02, 37.25],
                    [108.89, 51.76],
                    [90.31, 37.00],
                    [98.33, 37.07],
                ],
                [24.52, 21.44, 99.14, 81.31],
            ),
            (
                "circularArrow",
                [202, 147],
                &[
                    ("adj1", 24_046),
                    ("adj2", 18_396_364),
                    ("adj3", 10_808_526),
                    ("adj4", 13_677_651),
                    ("adj5", 65_383),
                ],
                &[
                    [44.18, 20.11],
                    [53.90, 46.89],
                    [118.17, 42.05],
                    [1.22, 63.12],
                    [42.88, 50.29],
                ],
                [32.30, 26.26, 119.18, 83.99],
            ),
            (
                "circularArrow",
                [172, 103],
                &[
                    ("adj1", 14_147),
                    ("adj2", 1_065_678),
                    ("adj3", 20_595_865),
                    ("adj4", 8_574_563),
                    ("adj5", 9_517),
                ],
                &[
                    [26.11, 67.65],
                    [121.71, 23.69],
                    [121.62, 39.65],
                    [106.26, 23.42],
                    [106.26, 23.42],
                ],
                [20.23, 12.65, 108.73, 64.60],
            ),
            // As slanted as it is long, the longest that its adjustment reaches.
            (
                "parallelogram",
                [185, 80],
                &[("adj", 300_000)],
                &[[0., 60.], [138.75, 0.], [138.75, 0.], [0., 60.]],
                [69.38, 30., 69.38, 30.],
            ),
            (
                "rightArrow",
                [176, 87],
                &[("adj1", -2_311), ("adj2", 116_256)],
                &[
                    [0., 32.62],
                    [56.14, 32.62],
                    [56.14, 0.],
                    [132., 32.62],
                    [56.14, 65.25],
                ],
                [0., 32.63, 132., 32.63],
            ),
            (
                "rightArrow",
                [174, 133],
                &[("adj1", 123_205), ("adj2", -29_410)],
                &[
                    [0., 0.],
                    [130.5, 0.],
                    [130.5, 0.],
                    [130.5, 49.88],
                    [130.5, 99.75],
                ],
                [0., 0., 130.5, 99.75],
            ),
            (
                "chevron",
                [157, 101],
                &[("adj", -25_534)],
                &[
                    [0., 0.],
                    [117.75, 0.],
                    [117.75, 37.87],
                    [117.75, 75.75],
                    [0., 75.75],
                ],
                [0., 0., 117.75, 75.75],
            ),
            // Lines of the curved arrow up, whose last part begins at the far end of its band.
            (
                "curvedUpArrow",
                [81, 85],
                &[],
                &[[34.17, 63.75], [0., 0.], [34.17, 63.75]],
                [0., 0., 60.75, 63.75],
            ),
            (
                "noSmoking",
                [124, 156],
                &[("adj", 18_750)],
                &[[0., 58.5], [72.04, 78.09], [20.96, 38.91]],
                [13.62, 17.13, 79.37, 99.87],
            ),
            // The tip of a speech bubble to the right, and inside an ellipse.
            (
                "wedgeRectCallout",
                [108, 80],
                &[("adj1", 73_200), ("adj2", -24_800)],
                &[
                    [0., 0.],
                    [47.25, 0.],
                    [47.25, 0.],
                    [67.5, 0.],
                    [81., 0.],
                    [81., 10.],
                    [99.79, 15.12],
                    [81., 25.],
                ],
                [0., 0., 81., 60.],
            ),
            (
                "wedgeEllipseCallout",
                [71, 126],
                &[("adj1", -11_824), ("adj2", 14_080)],
                &[[9.5, 83.43], [5.93, 76.97]],
                [7.8, 13.84, 45.45, 80.66],
            ),
            (
                "borderCallout1",
                [144, 86],
                &[
                    ("adj1", 88_525),
                    ("adj2", -28_437),
                    ("adj3", 113_897),
                    ("adj4", 22_398),
                ],
                &[[-30.71, 57.1], [24.19, 73.46]],
                [0., 0., 108., 64.5],
            ),
        ];
        let close = |found: i64, expected: f64| (found as f64 / 12_700. - expected).abs() < 0.03;
        for (name, size, own, points, area) in cases {
            let (form, exact) = preset(name, own).unwrap();
            assert!(exact, "{name}");
            let layout = form.layout(size.map(|v| v * 9_525)).unwrap();
            let part = layout.parts.last().unwrap();
            let found = part
                .path
                .segments
                .iter()
                .filter_map(|segment| match segment {
                    Move(at) | Line(at) => Some(*at),
                    _ => None,
                });
            for (at, expected) in found.zip(points) {
                let near = close(at[0], expected[0]) && close(at[1], expected[1]);
                assert!(near, "{name} {at:?} {expected:?}");
            }
            for (at, expected) in layout.text.into_iter().zip(area) {
                // The area is read from where PowerPoint puts a small letter, which is less exact.
                let off = (at as f64 / 12_700. - expected).abs();
                assert!(off < 0.12, "{name} {:?}", layout.text);
            }
        }
        // Half the shorter side is the roundest corner.
        let round = preset("roundRect", &[("adj", 90_000)]).unwrap().0;
        let half = preset("roundRect", &[("adj", 50_000)]).unwrap().0;
        let size = [2_000_000, 1_000_000];
        assert_eq!(round.layout(size), half.layout(size));
        // An adjustment of a preset without measured adjustments, and a name that it does not have.
        assert!(!preset("moon", &[("adj", 1)]).unwrap().1);
        assert!(!preset("roundRect", &[("adj2", 1)]).unwrap().1);
    }
}
