use super::MC;
use crate::xml::{children, parent, parse, selected};
use crate::{Conformance, Error, Result};

fn document(body: &str) -> String {
    let word = Conformance::Transitional.word();
    let drawing = Conformance::Strict.drawing();
    format!(
        r#"<w:body xmlns:w="{word}" xmlns:a="{drawing}" xmlns:m="{MC}" xmlns:x="urn:x">{body}</w:body>"#
    )
}

fn check(body: &str, expected: &[&str]) -> Result<()> {
    let source = document(body);
    let tree = parse(&source)?;
    let root = tree.root_element();
    let visible = children(root)
        .filter(|n| n.is_element())
        .map(|n| {
            assert_eq!(parent(n), Some(root));
            assert!(selected(n));
            n.attribute("id").unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(visible, expected);
    for node in root.descendants().filter(|n| n.has_attribute("id")) {
        let id = node.attribute("id").unwrap();
        assert_eq!(selected(node), expected.contains(&id));
    }
    Ok(())
}

#[test]
fn first_choice_requiring_only_understood_namespaces_wins() -> Result<()> {
    check(
        r#"<m:AlternateContent>
            <m:Choice Requires="w x"><w:p id="1"/></m:Choice>
            <m:Choice Requires=" a  w "><w:p id="2"/></m:Choice>
            <m:Choice Requires="w"><w:p id="3"/></m:Choice>
            <m:Fallback><w:p id="4"/></m:Fallback>
        </m:AlternateContent>"#,
        &["2"],
    )
}

#[test]
fn requires_resolves_prefixes_on_each_choice() -> Result<()> {
    let word = Conformance::Strict.word();
    check(
        &format!(
            r#"<m:AlternateContent>
                <m:Choice xmlns:a="urn:a" Requires="a"><w:p id="1"/></m:Choice>
                <m:Choice xmlns:x="{word}" Requires="x"><w:p id="2"/></m:Choice>
            </m:AlternateContent>
            <m:AlternateContent>
                <m:Choice Requires="x"><w:p id="3"/></m:Choice>
                <m:Fallback><w:p id="4"/></m:Fallback>
            </m:AlternateContent>"#
        ),
        &["2", "4"],
    )
}

#[test]
fn unmatched_without_fallback_contributes_no_children() -> Result<()> {
    check(
        r#"<w:p id="1"/><m:AlternateContent>
            <m:Choice Requires="x"><w:p id="2"/></m:Choice>
        </m:AlternateContent><w:p id="3"/>"#,
        &["1", "3"],
    )
}

#[test]
fn nested_fallback_flattens_in_order_and_skips_inactive_requirements() -> Result<()> {
    check(
        r#"<w:p id="1"/><m:AlternateContent>
            <m:Choice Requires="x" m:MustUnderstand="x">
                <m:AlternateContent><m:Choice Requires="w"><w:p id="2"/></m:Choice></m:AlternateContent>
            </m:Choice>
            <m:Fallback m:MustUnderstand="w a">
                <m:AlternateContent>
                    <m:Choice Requires="w"><w:p id="3"/><w:p id="4"/></m:Choice>
                    <m:Fallback><w:p m:MustUnderstand="x" id="5"/></m:Fallback>
                </m:AlternateContent>
                <w:p id="6"/>
            </m:Fallback>
        </m:AlternateContent><w:p id="7"/>"#,
        &["1", "3", "4", "6", "7"],
    )
}

#[test]
fn invalid_branch_structure_and_unbound_prefixes_fail() {
    for body in [
        "",
        "<m:Fallback/>",
        "<m:Choice/>",
        r#"<m:Choice Requires=" "/>"#,
        r#"<m:Choice Requires="x z"/>"#,
        r#"<m:Choice Requires="w"/><m:Choice Requires="z"/>"#,
        r#"<m:Choice Requires="w"/>1"#,
        r#"<m:Choice Requires="w"/><w:p/>"#,
        r#"<m:Choice Requires="w"/><m:Fallback Requires="x"/>"#,
        r#"<m:Choice Requires="w"/><m:Fallback/><m:Fallback/>"#,
        r#"<m:Choice Requires="x"/><m:Fallback/><m:Choice Requires="w"/>"#,
    ] {
        let xml = document(&format!("<m:AlternateContent>{body}</m:AlternateContent>"));
        assert!(matches!(parse(&xml), Err(Error::InvalidXml)), "{body}");
    }
    for body in [
        r#"<m:Choice Requires="w"/>"#,
        "<m:Fallback/>",
        r#"<Choice xmlns="http://schemas.openxmlformats.org/markup-compatibility/2006" Requires="w"/>"#,
        r#"<Fallback xmlns="http://schemas.openxmlformats.org/markup-compatibility/2006"/>"#,
        r#"<w:p m:MustUnderstand="z"/>"#,
    ] {
        assert!(matches!(parse(&document(body)), Err(Error::InvalidXml)));
    }
}

#[test]
fn must_understand_is_enforced_on_the_entire_active_path() {
    for body in [
        r#"<m:AlternateContent m:MustUnderstand="x"><m:Choice Requires="w"/></m:AlternateContent>"#,
        r#"<m:AlternateContent><m:Choice Requires="w" m:MustUnderstand="w x"/></m:AlternateContent>"#,
        r#"<m:AlternateContent><m:Choice Requires="x"/><m:Fallback m:MustUnderstand="x"/></m:AlternateContent>"#,
        r#"<m:AlternateContent><m:Choice Requires="w"><w:p m:MustUnderstand="x"/></m:Choice></m:AlternateContent>"#,
    ] {
        assert!(matches!(parse(&document(body)), Err(Error::Unsupported)));
    }
}
