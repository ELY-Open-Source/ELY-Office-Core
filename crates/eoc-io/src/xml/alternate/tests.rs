use super::{MC, sync};
use crate::{Conformance, Error, Result};

const OLD: &str = "初版往返校验文本";
const NEW: &str = "修订后往返校验文本";

fn document(requires: &str, choice: &str, fallback: &str) -> String {
    let word = Conformance::Transitional.word();
    format!(
        r#"<w:body xmlns:m="{MC}" xmlns:w="{word}" xmlns:q="{word}" xmlns:x="urn:x">
            <w:p/><m:AlternateContent>
                <m:Choice Requires="{requires}">{choice}</m:Choice>
                <m:Fallback>{fallback}</m:Fallback>
            </m:AlternateContent><w:p/>
        </w:body>"#
    )
}

#[test]
fn both_directions_preserve_aliases_unknown_attributes_and_siblings() -> Result<()> {
    for (requires, prefix) in [("w", "w"), ("x", "q")] {
        let source = document(
            requires,
            &format!(r#"<w:r x:a='1'><w:t>{OLD}</w:t><w:t>2</w:t></w:r>"#),
            &format!(r#"<q:r><!--1--><q:t x:a='2'>{OLD}</q:t><q:t>2</q:t></q:r>"#),
        );
        let updated = source.replace(
            &format!("{OLD}</{prefix}:t>"),
            &format!("{NEW}&amp;&lt;</{prefix}:t>"),
        );
        assert_eq!(
            sync(&source, &updated)?,
            Some(source.replace(OLD, &format!("{NEW}&amp;&lt;")))
        );
    }
    Ok(())
}

#[test]
fn nested_branches_share_the_same_logical_positions() -> Result<()> {
    let source = document(
        "w",
        r#"<w:r><m:AlternateContent>
            <m:Choice Requires="x"><w:t>1</w:t></m:Choice>
            <m:Choice Requires="w"><w:t>1</w:t></m:Choice>
            <m:Fallback><q:t>1</q:t></m:Fallback>
        </m:AlternateContent><w:t>2</w:t></w:r>"#,
        "<q:r><q:t>1</q:t><q:t>2</q:t></q:r>",
    );
    let updated = source.replace(r#"Requires="w"><w:t>1"#, r#"Requires="w"><w:t>3"#);
    assert_eq!(sync(&source, &updated)?, Some(source.replace(">1<", ">3<")));
    Ok(())
}

#[test]
fn empty_text_expands_without_losing_the_inactive_space_attribute() -> Result<()> {
    let source = document("w", "<w:t/>", r#"<q:t x:a='1' xml:space='default'/>"#);
    let updated = source.replace("<w:t/>", r#"<w:t xml:space="preserve"> 1</w:t>"#);
    let expected = updated.replace("xml:space='default'/>", r#"xml:space="preserve"> 1</q:t>"#);
    assert_eq!(sync(&source, &updated)?, Some(expected));
    Ok(())
}

#[test]
fn unrelated_edits_do_not_require_equivalent_representations() -> Result<()> {
    let source = document("w", "<w:t>1</w:t>", "<w:r/>");
    assert_eq!(sync(&source, &source)?, None);
    assert_eq!(
        sync(&source, &source.replace("<w:p/>", "<w:p x:a='1'/>"))?,
        None
    );
    Ok(())
}

#[test]
fn mismatched_values_missing_or_ambiguous_positions_are_not_overwritten() {
    for other in [
        "<q:t>2</q:t>",
        "<q:r><q:t>1</q:t></q:r>",
        "<q:t>1</q:t><q:t>1</q:t>",
        "<x:t>1</x:t>",
        "<q:t>1<!--2--></q:t>",
        "",
    ] {
        let source = document("w", "<w:t>1</w:t>", other);
        let updated = source.replace("<w:t>1", "<w:t>3");
        assert_eq!(sync(&source, &updated), Err(Error::Unrepresentable));
    }
}

#[test]
fn unequal_shape_and_link_anchors_block_ambiguous_text_updates() {
    for c in [Conformance::Strict, Conformance::Transitional] {
        let shape = format!(
            r#"<p:sp xmlns:p="{}" xmlns:r="{}" xmlns:a="{}"><p:nvSpPr><p:cNvPr id="7"/></p:nvSpPr><a:r><a:rPr><a:hlinkClick r:id="r1"/></a:rPr><a:t>1</a:t></a:r></p:sp>"#,
            c.presentation(),
            c.rel(),
            c.drawing(),
        );
        for other in [shape.replace("7\"", "8\""), shape.replace("r1", "r2")] {
            let source = document("w", &shape, &other);
            let updated = source.replacen(">1<", ">2<", 1);
            assert_eq!(sync(&source, &updated), Err(Error::Unrepresentable));
        }
    }
}

#[test]
fn lost_moved_and_modified_anchors_and_inactive_changes_fail() {
    let source = document("w", "<w:t>1</w:t>", "<q:t>1</q:t>");
    for updated in [
        "<body/>".to_owned(),
        source.replace("<q:t>1", "<q:t>2"),
        source.replace("<w:t>1", "<w:t x:a='1'>2"),
        source.replace("<w:t>1</w:t>", ""),
        source.replace(r#"<m:Choice Requires="w"><w:t>1</w:t></m:Choice>"#, ""),
        source.replace(r#"Requires="w""#, r#"Requires="x""#),
    ] {
        assert_eq!(sync(&source, &updated), Err(Error::Unrepresentable));
    }
    // A paragraph beside it says nothing about it.
    assert_eq!(sync(&source, &source.replacen("<w:p/>", "", 1)), Ok(None));
}
