use super::*;

const INDEX: &str = r#"<w:p><w:r><w:t>Text</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE "</w:instrText></w:r><w:r><w:instrText>one</w:instrText></w:r><w:r><w:instrText xml:space="preserve">" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t>end</w:t></w:r></w:p>
<w:p><w:r><w:t>Before</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c "2" \z "1033" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r></w:p>
<w:p><w:pPr><w:keepNext/></w:pPr><w:r><w:rPr><w:noProof/></w:rPr><w:t>one</w:t></w:r><w:r><w:rPr><w:noProof/></w:rPr><w:t>, 1</w:t></w:r></w:p>
<w:p><w:r><w:t>two, 7</w:t></w:r></w:p>
<w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
<w:p><w:r><w:t>After</w:t></w:r></w:p>"#;

/// Types at the end of one paragraph, saves and reads the text of every paragraph again.
fn type_into(parts: &Parts, index: usize) -> Result<(Package, Vec<String>)> {
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[index];
    let text = format!("{}1", model_text(start.model(), id)?);
    let edited = doc.edit(start.version(), |tx| {
        tx.replace(id, Object::Paragraph(text))
    })?;
    let (copy, reopened) = Package::open(&package.encode(&edited)?)?;
    let found = reopened.snapshot()?;
    let texts = found
        .model()
        .order()
        .iter()
        .map(|&id| Ok(model_text(found.model(), id)?.to_owned()))
        .collect::<Result<_>>()?;
    Ok((copy, texts))
}

#[test]
fn the_entries_of_an_index_are_edited_without_touching_its_field() -> Result<()> {
    let plain = ["Textend", "Before", "one, 1", "two, 7", "", "After"];
    for class in [Strict, Transitional] {
        let parts = fixture(class, INDEX)?;
        for (index, old, new) in [
            (2, "<w:t>, 1</w:t>", "<w:t>, 11</w:t>"),
            (3, "<w:t>two, 7</w:t>", "<w:t>two, 71</w:t>"),
            (5, "<w:t>After</w:t>", "<w:t>After1</w:t>"),
        ] {
            let (copy, texts) = type_into(&parts, index)?;
            let mut expected = plain.map(str::to_owned);
            expected[index].push('1');
            assert_eq!(texts, expected);
            let source = parts.text(MAIN)?;
            assert_eq!(source.matches(old).count(), 1);
            assert_eq!(markup(&copy, MAIN)?, source.replace(old, new));
        }
    }
    Ok(())
}

#[test]
fn text_inside_a_field_code_that_spans_paragraphs_is_not_rewritten() -> Result<()> {
    let body = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> QUOTE "</w:instrText></w:r></w:p>
<w:p><w:r><w:t>code</w:t></w:r></w:p>
<w:p><w:r><w:instrText>" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>result</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
<w:p><w:r><w:t>After</w:t></w:r></w:p>"#;
    for class in [Strict, Transitional] {
        let parts = fixture(class, body)?;
        assert_eq!(type_into(&parts, 1).err(), Some(Error::Unrepresentable));
        let (_, texts) = type_into(&parts, 3)?;
        assert_eq!(texts.last().map(String::as_str), Some("After1"));
    }
    Ok(())
}
