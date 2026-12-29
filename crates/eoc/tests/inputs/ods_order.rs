use super::*;

const GRID: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";

#[test]
fn ods_inline_table_style_and_each_sheet_name_follow_their_objects() -> Result<()> {
    let [_, _, (format, input)] = two_sheet_inputs()?;
    let styles = r#"<o:automatic-styles xmlns:s="urn:oasis:names:tc:opendocument:xmlns:style:1.0">
        <s:style s:name="t1" s:family="table"><s:table-properties b:display="true"/></s:style>
        </o:automatic-styles>"#;
    let content = part(&input, "content.xml")?
        .replace("<o:body>", &format!("{styles}<o:body>"))
        .replacen(
            "<b:table b:name=",
            r#"<b:table b:style-name="t1" b:name="#,
            1,
        );
    let bytes = with_parts(&input, &[("content.xml", content.as_bytes())])?;
    let (expanded, reduced) = sheet_order::copy_edit_delete(&bytes, format)?;
    let copy = format!("{ORIGINAL}2");
    for (data, names) in [
        (expanded, vec![copy.as_str(), ORIGINAL, REVISED]),
        (reduced, vec![copy.as_str(), REVISED]),
    ] {
        let content = part(&data, "content.xml")?;
        assert!(content.contains(styles));
        let doc = roxmltree::Document::parse(&content).map_err(|_| Error::InvalidXml)?;
        let sheets: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name((GRID, "table")))
            .collect();
        assert_eq!(sheets.len(), names.len());
        for (sheet, name) in sheets.into_iter().zip(names) {
            assert_eq!(sheet.attribute((GRID, "name")), Some(name));
            assert_eq!(
                sheet.attribute((GRID, "style-name")),
                (name != REVISED).then_some("t1")
            );
        }
        for name in ["mimetype", "META-INF/manifest.xml", "styles.xml"] {
            assert_eq!(part(&data, name)?, part(&input, name)?);
        }
    }
    Ok(())
}

#[test]
fn ods_external_hidden_style_survives_changes_to_a_different_sheet() -> Result<()> {
    let [_, _, (format, input)] = two_sheet_inputs()?;
    let marker = format!(r#"b:style-name="t2" b:name="{REVISED}""#);
    let content = part(&input, "content.xml")?.replace(&format!(r#"b:name="{REVISED}""#), &marker);
    let styles = part(&input, "styles.xml")?.replace("<o:automatic-styles>", &format!(
        r#"<o:styles><s:style s:name="t2" s:family="table">
        <s:table-properties xmlns:b="{GRID}" b:display="false"/></s:style></o:styles><o:automatic-styles>"#
    ));
    let bytes = with_parts(
        &input,
        &[
            ("content.xml", content.as_bytes()),
            ("styles.xml", styles.as_bytes()),
        ],
    )?;
    let saved = sheet_order::keep_hidden(&bytes, format)?;
    assert_eq!(part(&saved, "styles.xml")?, styles);
    assert_eq!(part(&saved, "content.xml")?.matches(&marker).count(), 1);
    Ok(())
}
