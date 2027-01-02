use super::*;
use eoc_model::{Document, Model, Object};

fn atom(value: &str) -> Equation {
    Equation::Atom(value.to_owned())
}

fn read(fragment: &str) -> Result<Equation> {
    read_mathml(&format!(r#"<math xmlns="{MATH}">{fragment}</math>"#))
}

fn five_rounds(original: &Equation) -> Result<()> {
    let mut xml = write_mathml(original)?;
    for _ in 0..5 {
        let next = read_mathml(&xml)?;
        assert_eq!(&next, original);
        let encoded = write_mathml(&next)?;
        assert_eq!(encoded, xml);
        xml = encoded;
    }
    Ok(())
}

#[test]
fn odf_formula_content_allows_a_verified_starmath_annotation_and_an_edit() -> Result<()> {
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<m:math xmlns:m="{MATH}" display="block">
 <m:semantics>
  <m:mstyle displaystyle="true">
   <m:mfrac>
    <m:mrow><m:mi>a</m:mi><m:mo stretchy="false">+</m:mo><m:mi>b</m:mi></m:mrow>
    <m:msup><m:mi>x</m:mi><m:mn>2</m:mn></m:msup>
   </m:mfrac>
  </m:mstyle>
  <m:annotation encoding="StarMath 5.0">{{a + b}} over {{x^2}}</m:annotation>
 </m:semantics>
</m:math>"#
    );
    let formula = read_mathml(&xml)?;
    let fraction = |power| Equation::Fraction {
        numerator: Box::new(Equation::Row(vec![atom("a"), atom("+"), atom("b")])),
        denominator: Box::new(Equation::Power {
            base: Box::new(atom("x")),
            exponent: Box::new(atom(power)),
        }),
    };
    assert_eq!(formula, fraction("2"));
    let mut model = Model::default();
    let id = model.insert(Object::Equation(formula))?;
    let doc = Document::new(model)?;
    let first = doc.snapshot()?;
    let changed = doc.edit(first.version(), |tx| {
        tx.replace_equation_part(id, &[1, 1], atom("3"))
    })?;
    let Object::Equation(result) = changed.model().object(id)? else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(result, &fraction("3"));
    assert_eq!(first.model().object(id)?, &Object::Equation(fraction("2")));
    let out = write_mathml(result)?;
    assert!(out.starts_with(r#"<math:math xmlns:math="http://www.w3.org/1998/Math/MathML">"#));
    assert!(out.contains("<math:mn>3</math:mn>"));
    assert!(!out.contains("x^2"));
    five_rounds(result)
}

#[test]
fn roots_have_base_before_index_and_scripts_keep_all_their_slots() -> Result<()> {
    let eq = read(
        r#"<mroot>
            <msqrt><msub><mi>x</mi><mi>i</mi></msub><mo>+</mo>
            <msubsup><mi>y</mi><mn>1</mn><mn>2</mn></msubsup></msqrt>
            <mn>3</mn>
        </mroot>"#,
    )?;
    let expected = Equation::Radical {
        degree: Some(Box::new(atom("3"))),
        radicand: Box::new(Equation::Radical {
            degree: None,
            radicand: Box::new(Equation::Row(vec![
                Equation::Subscript {
                    base: Box::new(atom("x")),
                    subscript: Box::new(atom("i")),
                },
                atom("+"),
                Equation::Scripts {
                    base: Box::new(atom("y")),
                    subscript: Box::new(atom("1")),
                    superscript: Box::new(atom("2")),
                },
            ])),
        }),
    };
    assert_eq!(eq, expected);
    let xml = write_mathml(&eq)?;
    assert!(xml.contains("</math:msqrt><math:mn>3</math:mn></math:mroot>"));
    five_rounds(&eq)
}

#[test]
fn explicit_fences_and_matrix_cells_keep_inferred_rows_and_empty_slots() -> Result<()> {
    let eq = read(
        r#"<mrow>
            <mo fence="true" stretchy="true" form="prefix">[</mo>
            <mtable columnalign="center center">
             <mtr><mtd><mn>1</mn></mtd><mtd><mi>x</mi><mo>−</mo><mn>2</mn></mtd></mtr>
             <mtr><mtd/><mtd><mn>0</mn></mtd></mtr>
            </mtable>
            <mo fence="true" stretchy="true" form="postfix">]</mo>
        </mrow>"#,
    )?;
    assert_eq!(
        eq,
        Equation::Delimiter {
            open: "[".into(),
            close: "]".into(),
            body: Box::new(Equation::Matrix(vec![
                vec![
                    atom("1"),
                    Equation::Row(vec![atom("x"), atom("−"), atom("2")])
                ],
                vec![Equation::Row(vec![]), atom("0")],
            ])),
        }
    );
    five_rounds(&eq)
}

#[test]
fn fenced_arguments_insert_default_or_repeated_separators_only_between_arguments() -> Result<()> {
    let mut eq = read(r#"<mfenced><mi>x</mi><mi>y</mi></mfenced>"#)?;
    assert_eq!(
        eq,
        Equation::Delimiter {
            open: "(".into(),
            close: ")".into(),
            body: Box::new(Equation::Row(vec![atom("x"), atom(","), atom("y")])),
        }
    );
    five_rounds(&eq)?;
    for (separators, expected) in [(" , ; ", "1,2;3;4"), ("", "1234")] {
        eq = read(&format!(
            r#"<mfenced open=" [" close=")" separators="{separators}"><mn>1</mn><mn>2</mn><mn>3</mn><mn>4</mn></mfenced>"#
        ))?;
        assert_eq!(
            eq,
            Equation::Delimiter {
                open: "[".into(),
                close: ")".into(),
                body: Box::new(Equation::Row(
                    expected.chars().map(|c| atom(&c.to_string())).collect()
                )),
            }
        );
        five_rounds(&eq)?;
    }
    Ok(())
}

#[test]
fn sums_and_integrals_keep_bounds_and_group_the_integrand_without_consuming_relations() -> Result<()>
{
    let eq = read(
        r#"<munderover accent="false" accentunder="false">
            <mo largeop="true" movablelimits="true">∑</mo>
            <mrow><mi>i</mi><mo>=</mo><mn>1</mn></mrow><mi>n</mi>
        </munderover><mi>i</mi><mo>=</mo>
        <msubsup><mo>∫</mo><mn>0</mn><mi>n</mi></msubsup><mi>x</mi><mi>d</mi><mi>x</mi>"#,
    )?;
    assert_eq!(
        eq,
        Equation::Row(vec![
            Equation::Nary {
                operator: MathOperator::Sum,
                lower: Some(Box::new(Equation::Row(vec![
                    atom("i"),
                    atom("="),
                    atom("1")
                ]))),
                upper: Some(Box::new(atom("n"))),
                body: Box::new(atom("i")),
            },
            atom("="),
            Equation::Nary {
                operator: MathOperator::Integral,
                lower: Some(Box::new(atom("0"))),
                upper: Some(Box::new(atom("n"))),
                body: Box::new(Equation::Row(vec![atom("x"), atom("d"), atom("x")])),
            },
        ])
    );
    five_rounds(&eq)?;
    for operator in [MathOperator::Sum, MathOperator::Integral] {
        for flags in 0..4 {
            let op = Equation::Nary {
                operator,
                lower: (flags & 1 != 0).then(|| Box::new(atom("0"))),
                upper: (flags & 2 != 0).then(|| Box::new(atom("n"))),
                body: Box::new(atom("x")),
            };
            five_rounds(&op)?;
        }
    }
    Ok(())
}

#[test]
fn literal_operators_do_not_change_tree_shape_and_xml_characters_are_escaped() -> Result<()> {
    let eq = Equation::Row(vec![
        atom("("),
        atom("∑"),
        atom("x"),
        atom("∫"),
        atom("x"),
        atom(")"),
        Equation::Row(vec![atom("∫"), atom("x")]),
        Equation::Row(vec![atom("("), atom("1"), atom(")")]),
        Equation::Row(vec![atom("x")]),
        Equation::Delimiter {
            open: "<&".into(),
            close: "\"'>".into(),
            body: Box::new(atom("x < y & 2")),
        },
        Equation::Delimiter {
            open: "{".into(),
            close: String::new(),
            body: Box::new(atom("a")),
        },
    ]);
    let xml = write_mathml(&eq)?;
    assert!(xml.contains(r#"open="&lt;&amp;" close="&quot;&apos;&gt;""#));
    assert!(xml.contains("x &lt; y &amp; 2"));
    five_rounds(&eq)
}

#[test]
fn verified_annotations_match_whole_tokens_grouping_and_limit_positions() -> Result<()> {
    for (primary, agreed, conflict) in [
        ("<mi>x</mi>", "x", "xy"),
        (
            "<mfrac><mn>1</mn><mn>2</mn></mfrac>",
            "1 over 2",
            "1 over 20",
        ),
        (
            "<msqrt><mi>a</mi><mo>+</mo><mi>b</mi></msqrt>",
            "sqrt {a+b}",
            "sqrt a+b",
        ),
        (
            "<mroot><mi>x</mi><mn>3</mn></mroot>",
            "nroot 3 x",
            "nroot x 3",
        ),
        (
            "<msubsup><mi>x</mi><mn>1</mn><mn>2</mn></msubsup>",
            "x_1^2",
            "x_2^1",
        ),
        (
            "<mrow><munder><mo>∑</mo><mn>1</mn></munder><mi>i</mi></mrow>",
            "sum from 1 i",
            "sum to 1 i",
        ),
        (
            "<mrow><msup><mo>∫</mo><mi>n</mi></msup><mi>x</mi></mrow>",
            "int to n x",
            "sum to n x",
        ),
        (
            "<mfenced><mi>x</mi></mfenced>",
            "left ( x right )",
            "left [ x right ]",
        ),
        (
            "<mtable><mtr><mtd><mn>1</mn></mtd><mtd><mn>2</mn></mtd></mtr></mtable>",
            "matrix {1 # 2}",
            "matrix {1 ## 2}",
        ),
    ] {
        let annotated = |s| {
            format!(
                r#"<semantics>{primary}<annotation encoding="StarMath 5.0">{s}</annotation></semantics>"#
            )
        };
        assert_eq!(read(&annotated(agreed))?, read(primary)?);
        assert_eq!(read(&annotated(conflict)), Err(Error::Unsupported));
        assert_eq!(
            read(&annotated(&format!("{agreed} + 1"))),
            Err(Error::Unsupported)
        );
    }
    Ok(())
}

#[test]
fn independent_semantics_foreign_content_and_unrepresented_properties_are_never_dropped() {
    for fragment in [
        r#"<semantics><mi>x</mi><annotation encoding="application/x-tex">x</annotation></semantics>"#,
        r#"<semantics><mi>x</mi><annotation-xml encoding="MathML-Content"><ci>y</ci></annotation-xml></semantics>"#,
        r#"<semantics><mi>x</mi><annotation encoding="StarMath 5.0">x</annotation><annotation encoding="StarMath 5.0">x</annotation></semantics>"#,
        r#"<semantics><mi>x</mi><annotation encoding="StarMath 5.0"><mi>x</mi></annotation></semantics>"#,
        r#"<mi xmlns="urn:1">x</mi>"#,
        r#"<mi xmlns:x="http://www.w3.org/1999/xlink" x:href="https://example.invalid/1">x</mi>"#,
        r#"<mi mathvariant="script">x</mi>"#,
        r#"<mfrac linethickness="0"><mi>x</mi><mi>y</mi></mfrac>"#,
        r#"<mover accent="true"><mi>x</mi><mo>→</mo></mover>"#,
        r#"<munderover><mo>∏</mo><mi>i</mi><mi>n</mi></munderover><mi>i</mi>"#,
        r#"<mtable><mtr><mtd columnspan="2"><mn>1</mn></mtd></mtr></mtable>"#,
        r#"<mtable><mlabeledtr><mtd><mn>1</mn></mtd></mlabeledtr></mtable>"#,
        r#"<mrow><mi>x</mi><mphantom><mi>y</mi></mphantom></mrow>"#,
        r#"<mfenced separators="+"><mi>x</mi><mi>y</mi></mfenced>"#,
        r#"<mi>x<mglyph alt="a"/></mi>"#,
        r#"<apply><plus/><ci>x</ci><ci>y</ci></apply>"#,
        r#"<mrow><mi>x</mi>+<mi>y</mi></mrow>"#,
        r#"<mfrac><mi>x</mi><mi>y</mi><mi>z</mi></mfrac>"#,
        r#"<mroot><mi>x</mi></mroot>"#,
        r#"<msub><mi>x</mi></msub>"#,
        r#"<msubsup><mi>x</mi><mi>y</mi></msubsup>"#,
        r#"<mtable><mtr><mtd/></mtr><mtr><mtd/><mtd/></mtr></mtable>"#,
    ] {
        assert_eq!(read(fragment), Err(Error::Unsupported), "{fragment}");
    }
}

#[test]
fn token_normalization_preserves_nonbreaking_spaces_and_never_changes_input_on_write() -> Result<()>
{
    assert_eq!(read("<mi> \n x\t </mi>")?, atom("x"));
    assert_eq!(read("<mtext> 1 \t 2&#160;3  </mtext>")?, atom("1 2\u{a0}3"));
    assert_eq!(read("<mn>1<!--2-->3</mn>")?, atom("13"));
    five_rounds(&atom("1 2\u{a0}3"))?;
    for raw in [" 1", "1 ", "1  2", "1\t2", "1\r2", "\0"] {
        assert_eq!(write_mathml(&atom(raw)), Err(Error::Unrepresentable));
    }
    Ok(())
}

#[test]
fn bounds_and_invalid_structures_refuse_output_before_any_unbounded_recursion() -> Result<()> {
    let mut deep = atom("x");
    for _ in 1..MAX_DEPTH {
        deep = Equation::Radical {
            degree: None,
            radicand: Box::new(deep),
        };
    }
    five_rounds(&deep)?;
    deep = Equation::Row(vec![deep]);
    assert_eq!(write_mathml(&deep), Err(Error::Limit));
    let nested = format!(
        "{}<mi>x</mi>{}",
        "<mrow>".repeat(256),
        "</mrow>".repeat(256)
    );
    assert_eq!(read(&nested), Err(Error::Limit));
    assert_eq!(read(&"<mi>x</mi>".repeat(65_536)), Err(Error::Limit));
    assert_eq!(read_mathml(&"0".repeat(XML_LIMIT + 1)), Err(Error::Limit));
    assert_eq!(
        write_mathml(&Equation::Matrix(vec![vec![]])),
        Err(Error::Unrepresentable)
    );
    let no_fence = Equation::Delimiter {
        open: String::new(),
        close: String::new(),
        body: Box::new(atom("1")),
    };
    assert_eq!(write_mathml(&no_fence), Err(Error::Unrepresentable));
    Ok(())
}

#[test]
fn only_a_well_formed_mathml_root_is_accepted() {
    assert_eq!(
        read_mathml("<math><mi>x</mi></math>"),
        Err(Error::Unsupported)
    );
    let wrong = format!(r#"<mrow xmlns="{MATH}"><mi>x</mi></mrow>"#);
    assert_eq!(read_mathml(&wrong), Err(Error::Unsupported));
    let instruction = format!(
        r#"<?xml-stylesheet href="https://example.invalid/1"?><math xmlns="{MATH}"><mi>x</mi></math>"#
    );
    assert_eq!(read_mathml(&instruction), Err(Error::Unsupported));
    assert_eq!(
        read_mathml("<!DOCTYPE math><math/>"),
        Err(Error::InvalidXml)
    );
    assert_eq!(read("<mi>"), Err(Error::InvalidXml));
}

#[test]
fn names_keep_whether_their_letters_slant() -> Result<()> {
    use eoc_model::MathStyle::{Bold, BoldItalic, Upright};
    let styled = |style, text: &str| Equation::Styled {
        style,
        text: text.into(),
    };
    for (source, expected, written) in [
        ("<mi>x</mi>", atom("x"), "<math:mi>x</math:mi>"),
        (
            "<mi>sin</mi>",
            styled(Upright, "sin"),
            "<math:mi>sin</math:mi>",
        ),
        (
            r#"<mi mathvariant="italic">ab</mi>"#,
            atom("ab"),
            r#"<math:mi mathvariant="italic">ab</math:mi>"#,
        ),
        (
            r#"<mi mathvariant="normal">d</mi>"#,
            styled(Upright, "d"),
            r#"<math:mi mathvariant="normal">d</math:mi>"#,
        ),
        (
            r#"<mi mathvariant="bold">v</mi>"#,
            styled(Bold, "v"),
            r#"<math:mi mathvariant="bold">v</math:mi>"#,
        ),
        (
            r#"<mi mathvariant="bold-italic">v</mi>"#,
            styled(BoldItalic, "v"),
            r#"<math:mi mathvariant="bold-italic">v</math:mi>"#,
        ),
    ] {
        let eq = read(source)?;
        assert_eq!(eq, expected, "{source}");
        let xml = write_mathml(&eq)?;
        assert!(xml.contains(written), "{xml}");
        assert_eq!(read_mathml(&xml)?, eq, "{source}");
    }
    Ok(())
}
