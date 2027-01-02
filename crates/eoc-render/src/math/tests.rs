use super::*;
use eoc_model::{MathOperator, ModelError};
use eoc_text::{FontIssueKind, LayoutError};

const LATN: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
const HANS: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Hans/font.ttf");
const COLOR: [u8; 4] = [49, 177, 221, 193];

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts.add_embedded(LATN.into()).unwrap();
    fonts
}

fn atom(value: &str) -> Equation {
    Equation::Atom(value.into())
}

fn formula(eq: &Equation) -> MathLayout {
    layout(eq, &mut fonts(), &TextStyle::default()).unwrap()
}

fn fraction() -> Equation {
    Equation::Fraction {
        numerator: atom("13").into(),
        denominator: atom("g").into(),
    }
}

fn center(bounds: MathBox) -> i64 {
    bounds.left_emu + bounds.width_emu / 2
}

fn check_atom(f: &MathLayout, path: &[usize]) -> MathBox {
    let bounds = f.bounds(path).unwrap();
    let hit = f.hit_test_emu(center(bounds), bounds.top_emu + bounds.height_emu / 2);
    assert_eq!(hit.as_deref(), Some(path));
    bounds
}

fn ink(image: &ImagePage, left: u32, right: u32, top: u32, bottom: u32) -> usize {
    (top..bottom)
        .map(|y| {
            (left..right)
                .filter(|&x| image.rgba[((y * image.width + x) * 4 + 3) as usize] > 0)
                .count()
        })
        .sum()
}

#[test]
fn real_advances_outlines_and_descenders_share_inline_baseline() {
    let eq = Equation::Row(vec![atom("x"), atom("g"), atom("W")]);
    let mut fonts = fonts();
    let mut style = TextStyle {
        size_emu: 100_000,
        ..TextStyle::default()
    };
    let f = layout(&eq, &mut fonts, &style).unwrap();
    let x = check_atom(&f, &[0]);
    let g = check_atom(&f, &[1]);
    let w = check_atom(&f, &[2]);
    assert_eq!((x.width_emu, x.height_emu), (52_900, 53_600));
    assert_eq!(g.width_emu, 61_500);
    assert_eq!(w.width_emu, 93_000);
    assert_eq!(x.baseline_emu, g.baseline_emu);
    assert_eq!(g.baseline_emu, w.baseline_emu);
    assert_eq!(f.baseline_emu(), w.baseline_emu);
    assert_eq!(f.height_emu() - f.baseline_emu(), 24_000);
    let image = f.paint(415, 191, COLOR).unwrap();
    assert!(ink(&image, 111, 225, 148, 190) > 100);
    assert_eq!(ink(&image, 0, 100, 148, 190), 0);
    assert!(image.rgba.as_chunks::<4>().0.contains(&COLOR));
    assert!(
        image
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| *p == [0; 4] || (p[..3] == COLOR[..3] && p[3] <= COLOR[3]))
    );
    style.style.weight = 900;
    let bold = layout(&eq, &mut fonts, &style).unwrap();
    assert_ne!(bold.paint(415, 191, COLOR).unwrap(), image);
    assert_eq!(f.paint(415, 191, COLOR).unwrap(), image);
}

#[test]
fn fraction_rule_is_between_centered_children_and_has_its_own_hit_area() {
    let f = formula(&fraction());
    let num = check_atom(&f, &[0]);
    let den = check_atom(&f, &[1]);
    assert!(center(num).abs_diff(center(den)) <= 1);
    assert!(num.top_emu + num.height_emu < den.top_emu);
    let image = f.paint(180, 240, COLOR).unwrap();
    let bar_rows = (0..240)
        .filter(|&y| ink(&image, 0, 180, y, y + 1) == 180)
        .collect::<Vec<_>>();
    assert!(bar_rows.len() > 1);
    let y = i64::from(bar_rows[bar_rows.len() / 2]) * f.height_emu() / 240;
    assert!(num.top_emu + num.height_emu < y && y < den.top_emu);
    assert!(y < f.baseline_emu());
    assert_eq!(f.hit_test_emu(f.width_emu() / 2, y), Some(vec![]));
    assert_eq!(f.hit_test_emu(f.width_emu(), y), None);
    assert_eq!(f.bounds(&[1, 0]), None);
}

#[test]
fn vector_ink_uses_the_same_paths_transforms_and_font_as_the_painted_fraction() {
    let mut fonts = fonts();
    let id = fonts.faces().next().unwrap().0;
    let f = layout(&fraction(), &mut fonts, &TextStyle::default()).unwrap();
    let expected = f
        .root
        .ink
        .iter()
        .chain(f.root.children.iter().flat_map(|child| &child.ink));
    let mut paths = Vec::new();
    f.try_for_each_path(|ink| {
        let mut sink = crate::graphic::Outline::default();
        ink.outline(&mut sink);
        paths.push((
            ink.glyph,
            ink.origin_emu,
            ink.scale_emu,
            sink.0.finish().unwrap(),
        ));
        Ok::<_, ()>(())
    })
    .unwrap();
    assert_eq!(paths.len(), 4);
    assert_eq!(paths[0].0, None);
    assert_eq!(paths[0].2[0], f.width_emu() as f64);
    for (index, (source, item)) in expected.zip(&paths).enumerate() {
        assert_eq!(item.3.verbs(), source.path.verbs());
        assert_eq!(item.3.points(), source.path.points());
        if index > 0 {
            let child = if index < 3 { 0 } else { 1 };
            let bounds = f.bounds(&[child]).unwrap();
            assert_eq!(item.0.unwrap().0, id);
            assert!(item.2[0] > 0. && item.2[1] < 0.);
            assert_eq!(item.1[0], bounds.left_emu as f64 + source.x);
            assert_eq!(item.1[1], bounds.baseline_emu as f64 + source.y);
        }
    }
    let mut taken = 0;
    let stopped = f.try_for_each_path(|_| {
        taken += 1;
        if taken == 2 {
            return Err(taken);
        }
        Ok(())
    });
    assert_eq!(stopped, Err(2));
    assert_eq!(taken, 2);
}

#[test]
fn subscript_superscript_and_combined_scripts_leave_clearance() {
    let x = atom("x");
    let eq = Equation::Row(vec![
        Equation::Subscript {
            base: x.clone().into(),
            subscript: atom("1").into(),
        },
        Equation::Power {
            base: x.clone().into(),
            exponent: atom("3").into(),
        },
        Equation::Scripts {
            base: x.into(),
            subscript: fraction().into(),
            superscript: fraction().into(),
        },
    ]);
    let f = formula(&eq);
    let baseline = f.baseline_emu();
    for i in 0..3 {
        assert_eq!(check_atom(&f, &[i, 0]).baseline_emu, baseline);
    }
    assert!(check_atom(&f, &[0, 1]).baseline_emu > baseline);
    assert!(check_atom(&f, &[1, 1]).baseline_emu < baseline);
    let sub = f.bounds(&[2, 1]).unwrap();
    let sup = f.bounds(&[2, 2]).unwrap();
    assert_eq!(sup.left_emu, sub.left_emu);
    assert!(sup.top_emu + sup.height_emu < sub.top_emu);
    let selected = check_atom(&f, &[2, 2, 1]);
    assert_eq!(eq.at(&[2, 2, 1]).unwrap(), &atom("g"));
    assert!(selected.height_emu < check_atom(&f, &[0, 0]).height_emu);
}

#[test]
fn stretch_follows_matrix_extent_with_aligned_rows_and_columns() {
    let wrap = |body: Equation| Equation::Delimiter {
        open: "(".into(),
        close: ")".into(),
        body: body.into(),
    };
    let small = formula(&wrap(atom("1")));
    let eq = wrap(Equation::Matrix(vec![
        vec![atom("1"), atom("W3")],
        vec![atom("gW"), atom("i")],
    ]));
    let f = formula(&eq);
    let matrix = f.bounds(&[0]).unwrap();
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| check_atom(&f, &[0, i]));
    assert_eq!(a.baseline_emu, b.baseline_emu);
    assert_eq!(c.baseline_emu, d.baseline_emu);
    assert!(center(a).abs_diff(center(c)) <= 1);
    assert!(center(b).abs_diff(center(d)) <= 1);
    assert!(a.top_emu + a.height_emu < c.top_emu);
    assert!(matrix.top_emu > 0 && matrix.top_emu + matrix.height_emu < f.height_emu());
    assert!(f.height_emu() > small.height_emu() * 3 / 2);
    let image = f.paint(400, 240, COLOR).unwrap();
    let left = (matrix.left_emu * 400 / f.width_emu()) as u32;
    let right = ((matrix.left_emu + matrix.width_emu) * 400 / f.width_emu()) as u32 + 1;
    for (x1, x2) in [(0, left), (right, 400)] {
        for (y1, y2) in [(0, 24), (105, 135), (216, 240)] {
            assert!(ink(&image, x1, x2, y1, y2) > 0);
        }
    }
}

#[test]
fn roots_keep_degrees_outside_the_radicand_and_extend_the_overbar() {
    for degree in [None, Some(Box::new(atom("3")))] {
        let i = usize::from(degree.is_some());
        let eq = Equation::Radical {
            degree,
            radicand: fraction().into(),
        };
        let f = formula(&eq);
        let base = f.bounds(&[i]).unwrap();
        assert_eq!(base.baseline_emu, f.baseline_emu());
        if i == 1 {
            let index = check_atom(&f, &[0]);
            assert!(index.left_emu + index.width_emu < base.left_emu);
            assert!(index.top_emu < base.baseline_emu);
        }
        check_atom(&f, &[i, 0]);
        let image = f.paint(300, 200, COLOR).unwrap();
        let left = (base.left_emu * 300 / f.width_emu()) as u32;
        let top = (base.top_emu * 200 / f.height_emu()) as u32;
        assert!((0..top).any(|y| ink(&image, left, 299, y, y + 1) == (299 - left) as usize));
        assert!(ink(&image, 0, left, 120, 200) > 0);
    }
}

#[test]
fn sum_and_integral_with_optional_limits_leave_body_on_baseline() {
    for operator in [MathOperator::Sum, MathOperator::Integral] {
        for (lo, hi) in [(false, false), (false, true), (true, false), (true, true)] {
            let eq = Equation::Nary {
                operator,
                lower: lo.then(|| atom("1").into()),
                upper: hi.then(|| atom("n").into()),
                body: atom("x").into(),
            };
            let f = formula(&eq);
            let index = usize::from(lo) + usize::from(hi);
            let body = check_atom(&f, &[index]);
            assert_eq!(body.baseline_emu, f.baseline_emu());
            if lo {
                assert!(check_atom(&f, &[0]).baseline_emu > f.baseline_emu());
            }
            if hi {
                assert!(check_atom(&f, &[usize::from(lo)]).baseline_emu < f.baseline_emu());
            }
            let image = f.paint(300, 250, COLOR).unwrap();
            let end = (body.left_emu * 300 / f.width_emu()) as u32;
            assert!(ink(&image, 0, end, 108, 140) > 0);
            assert!(ink(&image, end, 300, 0, 250) > 0);
        }
    }
}

#[test]
fn unavailable_atom_fails_and_real_fallback_reports_its_tree_path() {
    let eq = Equation::Power {
        base: atom("x").into(),
        exponent: atom("一").into(),
    };
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    assert_eq!(
        layout(&eq, &mut Fonts::default(), &style).unwrap_err(),
        RenderError::Layout(LayoutError::MissingFont)
    );
    let mut fonts = fonts();
    assert_eq!(
        layout(&eq, &mut fonts, &style).unwrap_err(),
        RenderError::UnsupportedGlyph(0)
    );
    let fallback = fonts.add_embedded(HANS.into()).unwrap()[0];
    let f = layout(&eq, &mut fonts, &style).unwrap();
    assert_eq!(f.font_issues().len(), 1);
    let (path, issue) = &f.font_issues()[0];
    assert_eq!(path, &[1]);
    assert_eq!(issue.kind, FontIssueKind::MissingGlyph);
    assert_eq!(issue.used, fallback);
    assert_eq!(issue.bytes, 0.."一".len());
    let image = f.paint(200, 140, COLOR).unwrap();
    let left = (check_atom(&f, &[1]).left_emu * 200 / f.width_emu()) as u32 + 1;
    assert!(ink(&image, left, 200, 0, 140) > 0);
}

#[test]
fn invalid_tree_bad_style_and_large_allocations_are_rejected() {
    let mut fonts = fonts();
    let style = TextStyle::default();
    let bad = Equation::Matrix(vec![vec![atom("1")], vec![]]);
    assert_eq!(
        layout(&bad, &mut fonts, &style).unwrap_err(),
        RenderError::Model(ModelError::InvalidEquation)
    );
    let mut nested = atom("1");
    for _ in 0..64 {
        nested = Equation::Row(vec![nested]);
    }
    assert_eq!(
        layout(&nested, &mut fonts, &style).unwrap_err(),
        RenderError::Model(ModelError::ResourceLimit)
    );
    let huge = Equation::Atom("1".repeat(image::MAX_PIXEL_BYTES / 1024 + 1));
    assert_eq!(
        layout(&huge, &mut fonts, &style).unwrap_err(),
        RenderError::ResourceLimit
    );
    let invalid = TextStyle {
        size_emu: 0,
        ..style
    };
    assert_eq!(
        layout(&fraction(), &mut fonts, &invalid).unwrap_err(),
        RenderError::Layout(LayoutError::InvalidMetric)
    );
    let f = formula(&fraction());
    assert_eq!(f.paint(0, 10, COLOR), Err(RenderError::InvalidGeometry));
    assert_eq!(
        f.paint(u32::MAX, u32::MAX, COLOR),
        Err(RenderError::ResourceLimit)
    );
    assert_eq!(ink(&f.paint(128, 128, [0; 4]).unwrap(), 0, 128, 0, 128), 0);
}

#[test]
fn signs_have_the_room_that_word_gives_them() {
    use super::letters::{Class, shown, space, tokens};
    let em = 1800;
    let line = |value: &str, level| {
        let mut last = Class::Start;
        let mut out = String::new();
        for (index, token) in tokens(value, last).into_iter().enumerate() {
            if index > 0 {
                out.push_str(&format!("[{}]", space(last, token.class, em, level) / 100));
            }
            last = token.class;
            out.push_str(&value[token.bytes]);
        }
        out
    };
    for (value, expected) in [
        ("a+b-c", "a[4]+[4]b[4]-[4]c"),
        ("a=b", "a[5]=[5]b"),
        ("-a=-b", "-[0]a[5]=[5]-[0]b"),
        ("(-a)+b", "([0]-[0]a[0])[4]+[4]b"),
        ("x,y;z", "x[0],[3]y[0];[3]z"),
        ("h/i", "h[0]/[0]i"),
        ("12a3.5b", "12[0]a[0]3.5[0]b"),
    ] {
        assert_eq!(line(value, 0), expected);
    }
    assert_eq!(line("b+c=d", 1), "b[0]+[0]c[0]=[0]d");
    use eoc_model::MathStyle::{Bold, BoldItalic, Upright};
    for (style, expected) in [
        (None, "\u{1d44e}\u{210e}\u{1d434}\u{1d6fc}1\u{2212}\u{2217}"),
        (Some(Upright), "ahA\u{3b1}1\u{2212}\u{2217}"),
        (
            Some(Bold),
            "\u{1d41a}\u{1d421}\u{1d400}\u{1d6c2}\u{1d7cf}\u{2212}\u{2217}",
        ),
        (
            Some(BoldItalic),
            "\u{1d482}\u{1d489}\u{1d468}\u{1d736}\u{1d7cf}\u{2212}\u{2217}",
        ),
    ] {
        assert_eq!(shown("ahA\u{3b1}1-*", style), expected);
    }
}

#[test]
fn a_fraction_is_a_block_with_room_to_its_neighbours() {
    use super::letters::{Class, ends, space};
    let (em, text) = (1800, atom("a"));
    let between = |left: &Equation, right: &Equation, level| {
        let end = ends(left, Class::Start).1;
        space(end, ends(right, end).0, em, level)
    };
    let bracket = |body: Equation| Equation::Delimiter {
        open: "(".into(),
        close: ")".into(),
        body: body.into(),
    };
    assert_eq!(between(&text, &text, 0), 0);
    assert_eq!(between(&fraction(), &fraction(), 0), 300);
    assert_eq!(between(&text, &fraction(), 0), 300);
    assert_eq!(between(&bracket(fraction()), &text, 0), 300);
    assert_eq!(between(&bracket(atom("x")), &text, 0), 0);
    assert_eq!(between(&fraction(), &atom("+"), 0), 400);
    assert_eq!(between(&fraction(), &fraction(), 1), 0);
}

#[test]
fn a_script_stands_at_one_height_on_every_letter_but_follows_a_tall_base() {
    let power = |base: Equation| Equation::Power {
        base: base.into(),
        exponent: atom("2").into(),
    };
    let rise = |base: Equation| {
        let eq = power(base);
        let found = formula(&eq);
        found.baseline_emu() - found.bounds(&[1]).unwrap().baseline_emu
    };
    let low = rise(atom("x"));
    assert!(low > 0);
    assert_eq!(rise(atom("b")), low);
    assert!(rise(fraction()) > low);
}

#[test]
fn parts_keep_the_sizes_that_they_state_and_the_first_one_sets_the_room_around_signs() {
    let points = |n: u32| std::num::NonZeroU32::new(n * 100);
    let style = TextStyle {
        size_emu: 12 * EMU_PER_PT,
        ..TextStyle::default()
    };
    let set = |eq: &Equation, sizes: &EquationSizes| {
        sized(eq, sizes, &mut fonts(), &style, true).unwrap()
    };
    let large = TextStyle {
        size_emu: 20 * EMU_PER_PT,
        ..style.clone()
    };
    let whole = |eq: &Equation| display(eq, &mut fonts(), &large).unwrap();
    let eq = fraction();
    // One size for all is the same as an equation in that size.
    let all = set(&eq, &[points(20); 3]);
    assert!(all.root == whole(&eq).root);
    // Only the letters grow, or only the bar and its distances.
    let runs = set(&eq, &[None, points(20), points(20)]);
    assert_eq!(runs.width_emu(), all.width_emu());
    assert!(runs.height_emu() < all.height_emu());
    let bar = set(&eq, &[points(20), None, None]);
    assert!(bar.width_emu() < all.width_emu());
    assert!(bar.height_emu() > display(&eq, &mut fonts(), &style).unwrap().height_emu());

    let row = Equation::Row(vec![atom("W"), atom("+W")]);
    let first = set(&row, &[None, points(20), None]);
    let last = set(&row, &[None, None, points(20)]);
    let gaps =
        |f: &MathLayout| f.bounds(&[1]).unwrap().left_emu - f.bounds(&[0]).unwrap().width_emu;
    assert_eq!(gaps(&first), gaps(&whole(&row)));
    assert_eq!(
        gaps(&last),
        gaps(&display(&row, &mut fonts(), &style).unwrap())
    );
    assert!(gaps(&first) > gaps(&last));
}

/// Where Word 16 breaks is measured in 36 files.
#[test]
fn a_wide_equation_is_divided_before_operators_and_rather_before_a_relation() {
    let sum = |letters: &str| {
        letters
            .chars()
            .map(String::from)
            .collect::<Vec<_>>()
            .join("+")
    };
    let whole = |text: &str| {
        let eq = atom(text);
        display(&eq, &mut fonts(), &TextStyle::default()).unwrap()
    };
    let em = TextStyle::default().size_emu;
    let text = format!("y={}", sum("abcdefghijkl"));
    let layout = whole(&text);
    let wide = layout.width_emu();
    assert!(layout.divided(wide, wide, em).is_empty());
    assert!(whole("abcdef").divided(1, 1, em).is_empty());

    // "y" alone is no line of its own, except where the others begin further left than it ends.
    let lines = layout.divided(wide * 2 / 3, wide / 2, em * 6);
    assert_eq!(lines.len(), 2);
    assert!(lines[0].width_emu() > wide / 2 && lines[0].width_emu() <= wide * 2 / 3);
    assert!(lines[1].width_emu() <= wide / 2);
    assert!(lines[0].width_emu() + lines[1].width_emu() < wide);
    let lines = layout.divided(wide * 2 / 3, wide, 0);
    assert_eq!(lines[0].width_emu(), whole("y").width_emu());

    // The relation wins over a sign that would fit behind it.
    let late = whole(&format!("{}={}", sum("abcdef"), sum("ghijklmn")));
    let lines = late.divided(late.width_emu() * 2 / 3, late.width_emu(), em);
    assert_eq!(lines[0].width_emu(), whole(&sum("abcdef")).width_emu());

    // The same in parts of a row, whose paths stay, and nothing of the ink is lost.
    let row = Equation::Row(vec![atom("ab"), atom("+cd+"), fraction(), atom("+ef")]);
    let all = display(&row, &mut fonts(), &TextStyle::default()).unwrap();
    let lines = all.divided(1, 1, em);
    assert_eq!(lines.len(), 4);
    let ink = |layout: &MathLayout| {
        let mut count = 0;
        let visit = |_: MathPath<'_>| -> std::result::Result<(), ()> {
            count += 1;
            Ok(())
        };
        layout.try_for_each_path(visit).unwrap();
        count
    };
    assert_eq!(lines.iter().map(ink).sum::<i32>(), ink(&all));
    assert_eq!(
        lines[2].bounds(&[2]).unwrap().width_emu,
        all.bounds(&[2]).unwrap().width_emu
    );
    assert_eq!(lines[0].bounds(&[3]).unwrap().width_emu, 0);
    assert!(lines[2].height_emu() > lines[3].height_emu());
}
