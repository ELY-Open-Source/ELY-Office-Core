use super::*;

#[test]
fn odt_preserves_heading_level_and_extension_on_different_paragraphs_across_undo() -> Result<()> {
    let main = "content.xml";
    let heading = format!(r#"<text:h text:outline-level="2">{ORIGINAL}</text:h>"#);
    let other = "<text:p>0</text:p>";
    let marked = format!(r#"<text:p xmlns:x="urn:x" x:k="A">{ORIGINAL}<x:z x:n='B'/></text:p>"#);
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        let format = Odt(version);
        let (base, _) = blank_and_first(format, ORIGINAL)?;
        let xml = part(&base, main)?;
        let input = xml.replace("<text:p/>", &format!("{heading}{other}{marked}"));
        let output = xml.replace(
            "<text:p/>",
            &format!(
                "{}{}{other}",
                marked.replace(ORIGINAL, REVISED),
                heading.replace(ORIGINAL, "1")
            ),
        );
        let bytes = with_parts(&base, &[(main, input.as_bytes())])?;
        word_order::check_order(&bytes, format, main, &output)?;
    }
    Ok(())
}
