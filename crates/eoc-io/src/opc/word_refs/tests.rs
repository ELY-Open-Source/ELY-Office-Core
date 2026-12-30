use super::*;
use crate::opc::blank;
use crate::{Conformance, DocumentApp};

const OLD: &str = "初版往返校验文本";
const NEW: &str = "修订后往返校验文本";

fn compare(before: &str, after: &str) -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut input = blank(DocumentApp::Doc, class)?;
        let main = "word/document.xml";
        let source = input.text(main)?.to_owned();
        input.set(main, source.replace("<w:p/>", before))?;
        let mut out = input.clone();
        out.set(main, source.replace("<w:p/>", after))?;
        check(
            &Opc::open(&input)?,
            &out,
            &Model::default(),
            &Model::default(),
        )?;
    }
    Ok(())
}

#[test]
fn protect_numbering_notes_comments_bookmarks_and_field_targets() {
    for reference in [
        r#"<w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr>"#,
        r#"<w:r><w:footnoteReference w:id="1"/></w:r>"#,
        r#"<w:r><w:endnoteReference w:id="1"/></w:r>"#,
        r#"<w:r><w:commentReference w:id="1"/></w:r>"#,
        r#"<w:bookmarkStart w:id="0" w:name="A1"/><w:bookmarkEnd w:id="0"/>"#,
        r#"<w:hyperlink w:anchor="A1"/>"#,
        r#"<w:fldSimple w:instr="REF A1"/>"#,
        "<w:r><w:instrText>REF A1</w:instrText></w:r>",
    ] {
        let original = format!("<w:p>{reference}</w:p>");
        for altered in [
            original.replace('1', "2"),
            original.repeat(2),
            "<w:p/>".into(),
        ] {
            assert_eq!(compare(&original, &altered), Err(Error::Unrepresentable));
        }
    }
}

#[test]
fn closed_ranges_keep_their_contents_not_their_absolute_offsets() -> Result<()> {
    let paragraph = format!("<w:p><w:r><w:t>{OLD}</w:t></w:r></w:p>");
    for kind in ["bookmark", "commentRange", "moveFromRange", "perm"] {
        let start = format!(r#"<w:p><w:{kind}Start w:id="0"/></w:p>"#);
        let end = format!(r#"<w:p><w:{kind}End w:id="0"/></w:p>"#);
        let span = format!("{start}{paragraph}{end}");
        compare(&span, &format!("<w:p/>{span}"))?;
        let crossed = format!("{start}{end}{paragraph}");
        assert_eq!(compare(&span, &crossed), Err(Error::Unrepresentable));
        assert_eq!(
            compare(&span, &span.replace(&end, "")),
            Err(Error::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn plain_paragraphs_do_not_inherit_unrelated_defects() -> Result<()> {
    let link = r#"<w:p><w:hyperlink w:anchor="A"/><w:bookmarkEnd w:id="2"/></w:p>"#;
    let old = format!("<w:p><w:r><w:t>{OLD}</w:t></w:r></w:p>");
    let new = old.replace(OLD, NEW);
    let before = format!("{link}{old}{new}");
    compare(&before, &format!("{link}{new}{old}{old}"))?;
    compare(&before, &format!("{link}{new}"))
}

#[test]
fn use_only_selected_branch_for_word_references() -> Result<()> {
    let before = r#"<w:p><mc:AlternateContent xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006">
        <mc:Choice Requires="w"><w:hyperlink w:anchor="A"/></mc:Choice>
        <mc:Fallback><w:hyperlink w:anchor="B"/></mc:Fallback>
        </mc:AlternateContent></w:p>"#;
    compare(before, &before.replace(r#""B""#, r#""C""#))?;
    assert_eq!(
        compare(before, &before.replace(r#""A""#, r#""C""#)),
        Err(Error::Unrepresentable)
    );
    Ok(())
}
