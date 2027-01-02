use super::*;
use Conformance::{Strict, Transitional};
use Equation::{Atom, Delimiter, Fraction, Matrix, Nary, Power, Radical, Row, Scripts, Subscript};

fn atom(s: &str) -> Equation {
    Atom(s.into())
}

fn expr(ns: &str, content: &str) -> String {
    format!(r#"<oMath xmlns="{ns}" xmlns:q="{ns}">{content}</oMath>"#)
}

fn roundtrip(eq: &Equation) -> Result<()> {
    for (class, ns) in [(Strict, STRICT), (Transitional, TRANSITIONAL)] {
        let encoded = write_omml(eq, class)?;
        let tree = parse(&encoded)?;
        assert!(tree.root_element().has_tag_name((ns, "oMath")));
        for n in tree.descendants().filter(Node::is_element) {
            assert_eq!(n.tag_name().namespace(), Some(ns));
            for attr in n.attributes() {
                assert!(
                    (attr.namespace() == Some(ns) && attr.name() == "val")
                        || (attr.namespace() == Some(SPACE.0) && attr.name() == SPACE.1)
                );
            }
        }
        assert_eq!(&read_omml(&encoded)?, eq);
    }
    Ok(())
}

#[test]
fn a_single_math_paragraph_preserves_argument_order_and_explicit_scripts() -> Result<()> {
    let expected = Fraction {
        numerator: Box::new(Row(vec![atom("1"), atom("+"), atom("2")])),
        denominator: Box::new(Radical {
            degree: Some(Box::new(atom("3"))),
            radicand: Box::new(Scripts {
                base: Box::new(atom("7")),
                subscript: Box::new(atom("4")),
                superscript: Box::new(atom("5")),
            }),
        }),
    };
    for ns in [STRICT, TRANSITIONAL] {
        let xml = format!(
            r#"<q:oMathPara xmlns:q="{ns}" xmlns="{ns}"><oMathParaPr/><oMath>
              <f><fPr><type q:val="bar"/><ctrlPr/></fPr>
                <num><r><t>1</t></r><r><t>+</t></r><r><t>2</t></r></num>
                <den><rad><deg><r><t>3</t></r></deg><e>
                  <sSubSup><sSubSupPr><alnScr q:val="false"/></sSubSupPr>
                    <e><r><t>7</t></r></e><sub><r><t>4</t></r></sub><sup><r><t>5</t></r></sup>
                  </sSubSup>
                </e></rad></den>
              </f>
            </oMath></q:oMathPara>"#
        );
        assert_eq!(read_omml(&xml)?, expected);
    }
    roundtrip(&expected)
}

#[test]
fn a_matrix_uses_rows_and_cells_with_stretching_delimiters() -> Result<()> {
    let xml = expr(
        TRANSITIONAL,
        r#"<d><dPr><begChr q:val="["/><endChr q:val="]"/><grow q:val="on"/></dPr>
          <e><m><mPr><mcs><mc><mcPr><count q:val="2"/><mcJc q:val="center"/></mcPr></mc></mcs></mPr>
            <mr><e><r><t>1</t></r></e><e><r><t>2</t></r></e></mr>
            <mr><e><r><t>3</t></r></e><e><r><t>4</t></r></e></mr>
          </m></e></d>"#,
    );
    let expected = Delimiter {
        open: "[".into(),
        close: "]".into(),
        body: Box::new(Matrix(vec![
            vec![atom("1"), atom("2")],
            vec![atom("3"), atom("4")],
        ])),
    };
    assert_eq!(read_omml(&xml)?, expected);
    assert_eq!(
        read_omml(&xml.replace(TRANSITIONAL, STRICT)),
        Err(Error::InvalidXml)
    );
    assert_eq!(
        read_omml(&xml.replace(r#"count q:val="2""#, r#"count q:val="3""#)),
        Err(Error::InvalidXml)
    );
    roundtrip(&expected)
}

#[test]
fn empty_arguments_and_hidden_arguments_are_distinct() -> Result<()> {
    let xml = expr(
        STRICT,
        r#"<nary><naryPr><subHide/><supHide q:val="true"/></naryPr>
          <sub/><sup/><e><rad><radPr><degHide/></radPr><deg/><e><r><t>9</t></r></e></rad></e>
        </nary>"#,
    );
    let root = Radical {
        degree: None,
        radicand: Box::new(atom("9")),
    };
    let mut expected = Nary {
        operator: MathOperator::Integral,
        lower: None,
        upper: None,
        body: Box::new(root),
    };
    assert_eq!(read_omml(&xml)?, expected);
    roundtrip(&expected)?;
    let encoded = write_omml(&expected, Strict)?;
    assert!(encoded.contains("</m:naryPr><m:sub/><m:sup/><m:e>"));
    assert!(encoded.contains("</m:radPr><m:deg/><m:e>"));
    let Nary { lower, .. } = &mut expected else {
        unreachable!()
    };
    *lower = Some(Box::new(Row(vec![])));
    assert_eq!(read_omml(&xml.replace("<subHide/>", ""))?, expected);
    roundtrip(&expected)
}

#[test]
fn sums_partial_limits_and_nested_groups_roundtrip_without_flattening() -> Result<()> {
    let sum = expr(
        STRICT,
        r#"<nary><naryPr><chr q:val="&#x2211;"/><limLoc q:val="undOvr"/><supHide/></naryPr>
           <sub><r><t>0</t></r></sub><sup/><e><r><t>2</t></r></e></nary>"#,
    );
    let expected = Nary {
        operator: MathOperator::Sum,
        lower: Some(Box::new(atom("0"))),
        upper: None,
        body: Box::new(atom("2")),
    };
    assert_eq!(read_omml(&sum)?, expected);
    roundtrip(&expected)?;
    roundtrip(&Row(vec![
        Row(vec![Power {
            base: Box::new(atom("2")),
            exponent: Box::new(atom("3")),
        }]),
        atom("+"),
        Nary {
            operator: MathOperator::Sum,
            lower: Some(Box::new(atom("1"))),
            upper: Some(Box::new(atom("7"))),
            body: Box::new(Subscript {
                base: Box::new(Row(vec![atom("1"), atom("+"), atom("2")])),
                subscript: Box::new(atom("3")),
            }),
        },
        Row(vec![atom("−"), atom("1")]),
    ]))
}

#[test]
fn split_text_cdata_entities_and_significant_spaces_survive_escaping() -> Result<()> {
    let xml = expr(
        STRICT,
        r#"<r><rPr><scr q:val="roman"/><sty q:val="i"/></rPr>
        <t xml:space="preserve"> 1&lt;<![CDATA[2]]><!--0-->&amp;</t><t>3&#13;&#9;</t></r>"#,
    );
    let expected = atom(" 1<2&3\r\t");
    assert_eq!(read_omml(&xml)?, expected);
    let out = write_omml(&expected, Strict)?;
    assert!(out.contains(r#"xml:space="preserve""#));
    assert!(out.contains("1&lt;2&amp;3&#13;"));
    roundtrip(&Delimiter {
        open: "<".into(),
        close: ">".into(),
        body: Box::new(Row(vec![expected])),
    })?;
    roundtrip(&Delimiter {
        open: "".into(),
        close: "⟩".into(),
        body: Box::new(atom("𝜋")),
    })
}

#[test]
fn font_settings_leave_an_equation_readable_and_the_first_one_is_returned() -> Result<()> {
    let class = Transitional;
    let word = class.word();
    let cambria = r#"<w:rPr><w:rFonts w:ascii="Cambria Math"/><w:i/></w:rPr>"#;
    for (control, run, first) in [
        ("", "", None),
        ("", r#"<rPr><sty q:val="i"/></rPr>"#, None),
        (cambria, "", Some("<w:rPr>")),
        ("", cambria, Some("<w:rPr>")),
        ("", r#"<rPr><sty q:val="bi"/></rPr>"#, None),
        ("", r#"<rPr><scr q:val="script"/></rPr>"#, Some("<rPr>")),
        ("", r#"<rPr><nor/></rPr>"#, Some("<rPr>")),
    ] {
        let content = format!(
            "<f><fPr><ctrlPr>{control}</ctrlPr></fPr><num><r>{run}<t>1</t></r></num><den><r><t>2</t></r></den></f>"
        );
        let xml = expr(TRANSITIONAL, &content).replacen(
            "<oMath ",
            &format!(r#"<oMath xmlns:w="{word}" "#),
            1,
        );
        let doc = parse(&xml)?;
        let (equation, sizes, look) = read_omml_node(doc.root_element(), class)?;
        let styled = |style| Equation::Styled {
            style,
            text: "1".into(),
        };
        let numerator = match run {
            _ if run.contains("bi") => styled(MathStyle::BoldItalic),
            _ if run.contains("nor") => styled(MathStyle::Upright),
            _ => atom("1"),
        };
        let expected = Fraction {
            numerator: Box::new(numerator),
            denominator: Box::new(atom("2")),
        };
        assert_eq!(equation, expected);
        assert_eq!(sizes, [None; 3]);
        assert!(
            look.map(|n| &xml[n.range()])
                .map(|s| s.split_inclusive('>').next())
                == first.map(Some)
        );
        assert_eq!(read_omml(&xml).is_ok(), first.is_none());
    }
    // Anywhere else, or around other content, it stays unread.
    for content in [
        format!("<f>{cambria}<num/><den/></f>"),
        "<r><w:br/><t>1</t></r>".to_owned(),
    ] {
        let xml = expr(TRANSITIONAL, &content).replacen(
            "<oMath ",
            &format!(r#"<oMath xmlns:w="{word}" "#),
            1,
        );
        let doc = parse(&xml)?;
        assert!(matches!(
            read_omml_node(doc.root_element(), class),
            Err(Error::Unsupported)
        ));
    }
    Ok(())
}

#[test]
fn unsupported_properties_foreign_markup_and_hidden_content_never_disappear() {
    for content in [
        "<phant><e/></phant>",
        "<box><boxPr><diff/></boxPr><e/></box>",
        r#"<f><fPr><type q:val="noBar"/></fPr><num/><den/></f>"#,
        r#"<d><dPr><grow q:val="0"/></dPr><e/></d>"#,
        "<d><e/><e/></d>",
        r#"<r><rPr><scr q:val="script"/></rPr><t>1</t></r>"#,
        r#"<r><t xmlns="urn:1">1</t></r>"#,
        r#"<r><t q:val="1">1</t></r>"#,
        r#"<r><t>1<r/>2</t></r>"#,
        r#"<nary><naryPr><chr q:val="∏"/></naryPr><sub/><sup/><e/></nary>"#,
        r#"<nary><naryPr><subHide/></naryPr><sub><r><t>1</t></r></sub><sup/><e/></nary>"#,
        r#"<rad><radPr><degHide/></radPr><deg><r><t>3</t></r></deg><e/></rad>"#,
        r#"<m><mPr><baseJc q:val="top"/></mPr><mr><e/></mr></m>"#,
    ] {
        assert_eq!(read_omml(&expr(STRICT, content)), Err(Error::Unsupported));
    }
    let multiple = format!(r#"<oMathPara xmlns="{STRICT}"><oMath/><oMath/></oMathPara>"#);
    assert_eq!(read_omml(&multiple), Err(Error::Unsupported));
    let mixed = expr(STRICT, &format!(r#"<r xmlns="{TRANSITIONAL}"/>"#));
    assert_eq!(read_omml(&mixed), Err(Error::Unsupported));
    let pi = format!("<?xml-stylesheet?>{}", expr(STRICT, "<r/>"));
    assert_eq!(read_omml(&pi), Err(Error::Unsupported));
}

#[test]
fn malformed_structure_and_unrepresentable_values_are_rejected() {
    for content in [
        "<f><den/><num/></f>",
        "<sSup><e/></sSup>",
        "<sSubSup><e/><sup/><sub/></sSubSup>",
        "<m><mr><e/></mr><mr><e/><e/></mr></m>",
        "<rad><e/></rad>",
        "<nary><sub/><e/></nary>",
        r#"<rad><radPr><degHide q:val="2"/></radPr><deg/><e/></rad>"#,
        r#"<f><fPr><type val="bar"/></fPr><num/><den/></f>"#,
        "<r>1</r>",
    ] {
        assert_eq!(read_omml(&expr(STRICT, content)), Err(Error::InvalidXml));
    }
    let dtd = format!("<!DOCTYPE oMath>{}", expr(STRICT, "<r/>"));
    assert_eq!(read_omml(&dtd), Err(Error::InvalidXml));
    for eq in [
        atom("\0"),
        Matrix(vec![vec![]]),
        Delimiter {
            open: "((".into(),
            close: ")".into(),
            body: Box::new(atom("1")),
        },
    ] {
        assert_eq!(write_omml(&eq, Strict), Err(Error::Unrepresentable));
    }
}

#[test]
fn depth_and_node_count_are_bounded_on_both_paths() -> Result<()> {
    let nested = |n: usize| {
        expr(
            STRICT,
            &format!(
                "{}<r><t>1</t></r>{}",
                "<d><e>".repeat(n),
                "</e></d>".repeat(n)
            ),
        )
    };
    let limit = read_omml(&nested(63))?;
    roundtrip(&limit)?;
    assert_eq!(read_omml(&nested(64)), Err(Error::Limit));
    assert_eq!(write_omml(&Row(vec![limit]), Strict), Err(Error::Limit));
    let wide = expr(STRICT, &"<r/>".repeat(65_536));
    assert_eq!(read_omml(&wide), Err(Error::Limit));
    assert_eq!(
        write_omml(&Row(vec![atom("1"); 65_536]), Strict),
        Err(Error::Limit)
    );
    Ok(())
}

#[test]
fn the_style_of_letters_is_read_and_written() -> Result<()> {
    for (value, style) in [
        ("p", MathStyle::Upright),
        ("b", MathStyle::Bold),
        ("bi", MathStyle::BoldItalic),
    ] {
        let run = format!(r#"<r><rPr><sty q:val="{value}"/></rPr><t>sin</t></r>"#);
        let expected = Equation::Styled {
            style,
            text: "sin".into(),
        };
        assert_eq!(read_omml(&expr(STRICT, &run))?, expected);
        let written = write_omml(&expected, Strict)?;
        assert!(written.contains(&format!(r#"<m:sty m:val="{value}"/>"#)));
        roundtrip(&expected)?;
    }
    Ok(())
}
