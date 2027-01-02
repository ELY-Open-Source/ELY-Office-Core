//! The outlines of preset shapes with their default adjustments. bench/office/powerpoint_presets.py
//! measures them in PDF files of PowerPoint and writes presets.txt:
//! `@name`, `= guide formula`, `t left top right bottom`, `p shade stroked steps`.
//! A place such as `w50000+s-12500` is half the width less an eighth of the shorter side.
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use eoc_model::{Form, FormPath, FormShade, FormStep, Operand};

static PRESETS: LazyLock<BTreeMap<&str, Arc<Form>>> =
    LazyLock::new(|| parse(include_str!("presets.txt")).unwrap_or_default());

/// None for a preset that is not measured.
pub(in crate::slides) fn preset(name: &str) -> Option<Arc<Form>> {
    PRESETS.get(name).cloned()
}

fn place(form: &mut Form, text: &str) -> Option<Operand> {
    if let Some(known) = form.operand(text) {
        return Some(known);
    }
    let mut sum = None;
    for term in text.split('+') {
        let (axis, share) = term.split_at_checked(1)?;
        let side = if axis == "s" { "ss" } else { axis };
        if form.operand(term).is_none() {
            form.guide(term, &format!("*/ {side} {share} 100000"))?;
        }
        sum = Some(match sum {
            None => term.to_owned(),
            Some(before) => {
                let name = format!("{before}+{term}");
                if form.operand(&name).is_none() {
                    form.guide(&name, &format!("+- {before} {term} 0"))?;
                }
                name
            }
        });
    }
    form.operand(&sum?)
}

fn path(form: &mut Form, line: &str) -> Option<FormPath> {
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
            "Z" => FormStep::Close,
            _ => return None,
        });
    }
    Some(FormPath {
        size: [0; 2],
        shade,
        stroked,
        steps,
    })
}

fn parse(text: &str) -> Option<BTreeMap<&str, Arc<Form>>> {
    let mut all = BTreeMap::new();
    for block in text.split('@').skip(1) {
        let (name, lines) = block.split_once('\n')?;
        let mut form = Form::default();
        for line in lines.lines() {
            let (kind, rest) = line.split_once(' ')?;
            match kind {
                "=" => {
                    let (guide, formula) = rest.split_once(' ')?;
                    form.guide(guide, formula)?;
                }
                "t" => {
                    let places = rest.split(' ').map(|text| place(&mut form, text));
                    let places: Vec<_> = places.collect::<Option<_>>()?;
                    form.text = Some(places.try_into().ok()?);
                }
                "p" => {
                    let path = path(&mut form, rest)?;
                    form.paths.push(path);
                }
                _ => return None,
            }
        }
        all.insert(name, Arc::new(form));
    }
    Some(all)
}

#[cfg(test)]
mod tests {
    use eoc_model::Segment::{Close, Line, Move};

    use super::*;

    #[test]
    fn every_measured_preset_is_read_and_has_an_outline_at_any_size() {
        let all = parse(include_str!("presets.txt")).unwrap();
        assert_eq!(all.len(), 129);
        for (name, form) in &all {
            for size in [[1, 1], [9_144_000, 12_700], [12_700, 6_858_000]] {
                let layout = form.layout(size).unwrap();
                assert!(!layout.parts.is_empty(), "{name} {size:?}");
            }
        }
        assert!(preset("rightArrow").is_some() && preset("circularArrow").is_none());
    }

    #[test]
    fn outlines_and_text_areas_have_the_numbers_of_powerpoint() {
        // PowerPoint's PDF of a shape of 157.5 by 48 points, in points.
        const PT: i64 = 12_700;
        let layout = |name| preset(name).unwrap().layout([2_000_250, 609_600]).unwrap();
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
}
