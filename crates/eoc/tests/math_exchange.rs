use eoc::{
    Conformance::{self, Strict, Transitional},
    FileError, Layout, Session,
    math::{read_mathml, read_omml, write_mathml, write_omml},
    model::{Equation, MathOperator, Model, ModelError, Object},
    render::{
        RenderError,
        math::{self, MathLayout},
    },
    text::{Fonts, TextStyle},
};
use std::num::NonZeroU64;

const STRICT: &str = "http://purl.oclc.org/ooxml/officeDocument/math";
const TRANSITIONAL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
const MATHML: &str = "http://www.w3.org/1998/Math/MathML";
const LATN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const COLOR: [u8; 4] = [26, 47, 78, 255];
const TERM: &[usize] = &[2, 2, 2, 0, 0, 0, 1, 1, 2, 1, 0];

fn atom(value: &str) -> Equation {
    Equation::Atom(value.into())
}

fn add(left: Equation, right: Equation) -> Equation {
    Equation::Row(vec![left, atom("+"), right])
}

fn over(numerator: Equation, denominator: Equation) -> Equation {
    Equation::Fraction {
        numerator: numerator.into(),
        denominator: denominator.into(),
    }
}

fn expression(term: &str) -> Equation {
    let indexed = Equation::Scripts {
        base: atom("x").into(),
        subscript: atom("i").into(),
        superscript: atom("2").into(),
    };
    let square = || Equation::Power {
        base: atom("x").into(),
        exponent: atom("2").into(),
    };
    let inner = over(indexed, add(atom(term), atom("x")));
    let root = Equation::Radical {
        degree: Some(atom("3").into()),
        radicand: over(atom("1"), add(atom("1"), inner)).into(),
    };
    let sub = Equation::Subscript {
        base: atom("x").into(),
        subscript: atom("i").into(),
    };
    let ratio = over(
        sub,
        over(add(atom("i"), atom("x")), add(atom("1"), square())),
    );
    let matrix = Equation::Matrix(vec![
        vec![root, over(square(), add(atom("i"), atom("1")))],
        vec![
            ratio,
            Equation::Radical {
                degree: None,
                radicand: add(atom("i"), atom("x")).into(),
            },
        ],
    ]);
    let group = Equation::Delimiter {
        open: "(".into(),
        close: ")".into(),
        body: matrix.into(),
    };
    let integral = Equation::Nary {
        operator: MathOperator::Integral,
        lower: Some(atom("0").into()),
        upper: Some(atom("1").into()),
        body: Equation::Row(vec![group, atom("d"), atom("x")]).into(),
    };
    let sum = Equation::Nary {
        operator: MathOperator::Sum,
        lower: Some(Equation::Row(vec![atom("i"), atom("="), atom("1")]).into()),
        upper: Some(atom("n").into()),
        body: integral.into(),
    };
    Equation::Row(vec![atom("A"), atom("="), sum])
}

fn encode(eq: &Equation, profile: Option<Conformance>) -> String {
    let (xml, namespace, root) = match profile {
        Some(Strict) => (write_omml(eq, Strict).unwrap(), STRICT, "oMath"),
        Some(Transitional) => (write_omml(eq, Transitional).unwrap(), TRANSITIONAL, "oMath"),
        None => (write_mathml(eq).unwrap(), MATHML, "math"),
    };
    let tree = roxmltree::Document::parse(&xml).unwrap();
    assert!(tree.root_element().has_tag_name((namespace, root)));
    assert!(
        tree.descendants()
            .filter(|n| n.is_element())
            .all(|n| n.tag_name().namespace() == Some(namespace))
    );
    let count = |tag: &str| {
        tree.descendants()
            .filter(|n| n.has_tag_name((namespace, tag)))
            .count()
    };
    if profile.is_some() {
        assert_eq!((count("m"), count("mr"), count("d")), (1, 2, 1));
        assert_eq!((count("f"), count("rad"), count("nary")), (5, 2, 2));
        let ops = tree
            .descendants()
            .filter(|n| n.has_tag_name((namespace, "chr")))
            .map(|n| n.attribute((namespace, "val")).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ops, ["∑", "∫"]);
    } else {
        assert_eq!((count("mtable"), count("mtr"), count("mtd")), (1, 2, 4));
        assert_eq!((count("mfrac"), count("mroot"), count("msqrt")), (5, 1, 1));
        assert_eq!(
            (count("munderover"), count("msubsup"), count("mfenced")),
            (1, 2, 1)
        );
        let ops = tree
            .descendants()
            .filter(|n| n.attribute("largeop") == Some("true"))
            .map(|n| n.text().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(ops, ["∑", "∫"]);
    }
    xml
}

fn decode(xml: &str, profile: Option<Conformance>) -> Equation {
    if profile.is_some() {
        read_omml(xml).unwrap()
    } else {
        read_mathml(xml).unwrap()
    }
}

fn check_node(tree: &Equation, path: &mut Vec<usize>, original: &MathLayout, current: &MathLayout) {
    let b = current.bounds(path).unwrap();
    assert_eq!(Some(b), original.bounds(path));
    assert!(b.left_emu >= 0 && b.left_emu + b.width_emu <= current.width_emu());
    assert!(b.top_emu >= 0 && b.top_emu + b.height_emu <= current.height_emu());
    if matches!(tree, Equation::Atom(_)) {
        let hit = current.hit_test_emu(b.left_emu + b.width_emu / 2, b.top_emu + b.height_emu / 2);
        assert_eq!(hit.as_deref(), Some(path.as_slice()));
    }
    for (i, child) in tree.children().enumerate() {
        path.push(i);
        check_node(child, path, original, current);
        path.pop();
    }
}

fn check_layout(eq: &Equation, original: &MathLayout, current: &MathLayout) {
    assert_eq!(original.baseline_emu(), current.baseline_emu());
    for path in [&[0][..], &[2], &[2, 2], &[2, 2, 2, 2]] {
        assert_eq!(
            current.bounds(path).unwrap().baseline_emu,
            current.baseline_emu()
        );
    }
    for (lower, upper) in [(&[2, 0][..], &[2, 1][..]), (&[2, 2, 0], &[2, 2, 1])] {
        let a = current.bounds(lower).unwrap();
        let b = current.bounds(upper).unwrap();
        assert!(a.top_emu > b.top_emu + b.height_emu);
    }
    let cells = [0, 1, 2, 3].map(|i| current.bounds(&[2, 2, 2, 0, 0, i]).unwrap());
    assert_eq!(cells[0].baseline_emu, cells[1].baseline_emu);
    assert_eq!(cells[2].baseline_emu, cells[3].baseline_emu);
    assert!(cells[0].baseline_emu < cells[2].baseline_emu);
    check_node(eq, &mut Vec::new(), original, current);
    let pixels = current.paint(560, 300, COLOR).unwrap();
    assert!(pixels.rgba.as_chunks::<4>().0.contains(&COLOR));
    assert_eq!(original.paint(560, 300, COLOR).unwrap(), pixels);
}

#[test]
fn five_rounds_in_both_directions_for_every_pair_preserve_the_matrix_and_edited_denominator()
-> Result<(), RenderError> {
    let mut fonts = Fonts::default();
    fonts.add_embedded(LATN.into())?;
    let style = TextStyle::default();
    let page = Layout {
        content_width_emu: NonZeroU64::new(5_334_000).unwrap(),
        content_height_emu: NonZeroU64::new(2_857_500).unwrap(),
    };
    for (source, target) in [
        (Some(Strict), Some(Transitional)),
        (Some(Strict), None),
        (Some(Transitional), None),
    ] {
        let mut expected = expression("k");
        let mut xml = encode(&expected, source);
        for replacement in ["2", "13", "35", "57", "89"] {
            let imported = decode(&xml, source);
            assert_eq!(imported, expected);
            let mut model = Model::default();
            let id = model.insert(Object::Equation(imported))?;
            let mut session = Session::default();
            let document = session.add_document(model, None)?;
            let before = session.bind(document, page)?;
            let initial = before.layout_equation(id, &mut fonts, &style)?;
            let b = initial.bounds(TERM).unwrap();
            let selected = initial
                .hit_test_emu(b.left_emu + b.width_emu / 2, b.top_emu + b.height_emu / 2)
                .unwrap();
            assert_eq!(selected, TERM);
            let next = session
                .document(document)?
                .edit(before.snapshot().version(), |tx| {
                    tx.replace_equation_part(id, &selected, atom(replacement))
                })?;
            let Object::Equation(edited) = next.model().object(id)? else {
                return Err(RenderError::UnsupportedObject(id));
            };
            expected = expression(replacement);
            assert_eq!(edited, &expected);
            let after = session.bind(document, page)?;
            let layout = after.layout_equation(id, &mut fonts, &style)?;
            assert_ne!(
                initial.paint(560, 300, COLOR)?,
                layout.paint(560, 300, COLOR)?
            );
            let exchanged = decode(&encode(edited, target), target);
            assert_eq!(exchanged, expected);
            check_layout(
                &exchanged,
                &layout,
                &math::display(&exchanged, &mut fonts, &style)?,
            );
            xml = encode(&exchanged, source);
            let recovered = decode(&xml, source);
            assert_eq!(recovered, expected);
            assert_eq!(recovered.at(TERM)?, &atom(replacement));
            check_layout(
                &recovered,
                &layout,
                &math::display(&recovered, &mut fonts, &style)?,
            );
        }
    }
    Ok(())
}

#[test]
fn the_last_valid_depth_exchanges_but_excess_depth_and_width_are_errors() {
    let nested = |count| {
        format!(
            r#"<math xmlns="{MATHML}">{}<mi>x</mi>{}</math>"#,
            "<msqrt>".repeat(count),
            "</msqrt>".repeat(count),
        )
    };
    let last = read_mathml(&nested(63)).unwrap();
    assert_eq!(last.at(&[0; 63]).unwrap(), &atom("x"));
    for class in [Strict, Transitional] {
        let xml = write_omml(&last, class).unwrap();
        let imported = read_omml(&xml).unwrap();
        assert_eq!(imported, last);
        assert_eq!(
            read_mathml(&write_mathml(&imported).unwrap()).unwrap(),
            last
        );
    }
    let matrix = (0..63).fold(atom("x"), |cell, _| Equation::Matrix(vec![vec![cell]]));
    assert_eq!(
        read_mathml(&write_mathml(&matrix).unwrap()).unwrap(),
        matrix
    );
    for class in [Strict, Transitional] {
        let xml = write_omml(&matrix, class).unwrap();
        assert_eq!(read_omml(&xml).unwrap(), matrix);
    }
    assert_eq!(read_mathml(&nested(64)), Err(FileError::Limit));
    for ns in [STRICT, TRANSITIONAL] {
        let xml = format!(
            r#"<oMath xmlns="{ns}">{}<r><t>x</t></r>{}</oMath>"#,
            "<d><e>".repeat(64),
            "</e></d>".repeat(64),
        );
        assert_eq!(read_omml(&xml), Err(FileError::Limit));
    }
    let too_deep = Equation::Row(vec![last]);
    let too_wide = Equation::Row(vec![atom("1"); 65_536]);
    for eq in [too_deep, too_wide] {
        assert_eq!(eq.validate(), Err(ModelError::ResourceLimit));
        assert_eq!(write_mathml(&eq), Err(FileError::Limit));
        assert_eq!(write_omml(&eq, Strict), Err(FileError::Limit));
        assert_eq!(write_omml(&eq, Transitional), Err(FileError::Limit));
        assert_eq!(
            math::layout(&eq, &mut Fonts::default(), &TextStyle::default()).unwrap_err(),
            RenderError::Model(ModelError::ResourceLimit),
        );
    }
}

#[test]
fn unsupported_nested_markup_and_lossy_cross_format_encodings_refuse_conversion() {
    for ns in [STRICT, TRANSITIONAL] {
        for fragment in [
            r#"<f><fPr><type q:val="noBar"/></fPr><num><r><t>1</t></r></num><den><r><t>2</t></r></den></f>"#,
            r#"<nary><naryPr><chr q:val="∏"/></naryPr><sub/><sup/><e><r><t>x</t></r></e></nary>"#,
        ] {
            let xml = format!(
                r#"<oMath xmlns="{ns}" xmlns:q="{ns}"><m><mr><e><r><t>1</t></r></e><e>{fragment}</e></mr></m></oMath>"#,
            );
            assert_eq!(read_omml(&xml), Err(FileError::Unsupported));
        }
        let preserved =
            format!(r#"<oMath xmlns="{ns}"><r><t xml:space="preserve"> x </t></r></oMath>"#,);
        let original = read_omml(&preserved).unwrap();
        assert_eq!(original, atom(" x "));
        assert_eq!(write_mathml(&original), Err(FileError::Unrepresentable));
    }
    for fragment in [
        r#"<mtable><mtr><mtd columnspan="2"><mi>x</mi></mtd></mtr></mtable>"#,
        r#"<mfrac linethickness="0"><mi>x</mi><mn>2</mn></mfrac>"#,
        r#"<munderover><mo>∏</mo><mi>i</mi><mi>n</mi></munderover><mi>i</mi>"#,
    ] {
        let xml = format!(r#"<math xmlns="{MATHML}"><msqrt>{fragment}</msqrt></math>"#);
        assert_eq!(read_mathml(&xml), Err(FileError::Unsupported));
    }
    let fence = format!(
        r#"<math xmlns="{MATHML}"><mfenced open="||" close="||"><mi>x</mi></mfenced></math>"#
    );
    let original = read_mathml(&fence).unwrap();
    assert_eq!(
        read_mathml(&write_mathml(&original).unwrap()).unwrap(),
        original
    );
    assert_eq!(
        write_omml(&original, Strict),
        Err(FileError::Unrepresentable)
    );
    assert_eq!(
        write_omml(&original, Transitional),
        Err(FileError::Unrepresentable)
    );
}
