use eoc_model::{BodyField, Capability, EditTarget, FieldCode, ReferenceKind, TextReference};

use super::*;

const MAIN: &str = "content.xml";
const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];
const NAMED: &str = r#"<text:database-display text:table-name='Data' text:column-name="A D" text:database-name="EOC" text:table-type="table">形势</text:database-display>"#;
const LINKED: &str = r#"<text:database-display text:table-name="Data" text:column-name="形式" text:table-type="query"><form:connection-resource xmlns:form="urn:oasis:names:tc:opendocument:xmlns:form:1.0" xmlns:x="http://www.w3.org/1999/xlink" x:href="https://example.invalid/1?a=1&amp;b=2"/>形势</text:database-display>"#;
const REST: &str = r#"<text:bookmark text:name="EOC"/><text:page-number text:select-page="current">2</text:page-number></text:p><text:p><text:span>4</text:span></text:p>"#;

fn template(version: OdfVersion, body: &str) -> Result<Vec<u8>> {
    let (blank, _) = blank_and_first(Odt(version), ORIGINAL)?;
    let xml = part(&blank, MAIN)?.replace("<text:p/>", body);
    with_parts(&blank, &[(MAIN, xml.as_bytes())])
}

fn field(entry: &TextReference) -> Option<FieldCode<'_>> {
    match &entry.kind {
        ReferenceKind::Field(body) => body.code(),
        _ => None,
    }
}

fn is_merge(entry: &TextReference) -> bool {
    matches!(field(entry), Some(FieldCode::Merge(_)))
}

fn first(snapshot: &Snapshot) -> Result<(&str, &[TextReference])> {
    let model = snapshot.model();
    let id = model.order()[0];
    let Object::Paragraph(value) = model.object(id)? else {
        return Err(Error::InvalidPackage);
    };
    Ok((value, &model.paragraph_properties(id)?.references))
}

#[test]
fn database_values_are_explicit_utf8_ranges_and_merged_copies_are_static() -> Result<()> {
    let body = format!(
        r#"<text:p xmlns:k="urn:x" k:n='A'>形式<text:span>{NAMED}</text:span>1{LINKED}{REST}"#
    );
    for version in VERSIONS {
        let bytes = template(version, &body)?;
        let mut session = Session::default();
        let owner = session.open_bytes(&bytes)?;
        let doc = session.document(owner)?;
        let original = doc.snapshot()?;
        let id = original.model().order()[0];
        let (value, refs) = first(&original)?;
        assert_eq!(value, "形式形势1形势2");
        assert_eq!(refs.len(), 4);
        assert_eq!(refs[0].bytes, 6..12);
        assert_eq!(field(&refs[0]), Some(FieldCode::Merge("A D")));
        assert_eq!(refs[1].bytes, 13..19);
        assert_eq!(field(&refs[1]), Some(FieldCode::Merge("形式")));
        assert_eq!(original.model().capability(id)?, Capability::Editable);
        let edited = doc.edit(original.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..6, "EOC")])
        })?;
        let preserved = session.encode(&edited, SaveTarget::NewFile)?;
        assert_eq!(
            part(&preserved, MAIN)?,
            part(&bytes, MAIN)?.replace(">形式<", ">EOC<")
        );
        let mut output = Session::default();
        let source = output.open_bytes(&preserved)?;
        let copy = output.document(source)?;
        let before = copy.snapshot()?;
        let p = before.model().order()[0];
        let (_, refs) = first(&before)?;
        assert_eq!(refs[0].bytes, 3..9);
        assert_eq!(refs[1].bytes, 10..16);
        let mut props = before.model().paragraph_properties(p)?.clone();
        props.references.retain(|entry| !is_merge(entry));
        let merged = copy.edit(before.version(), |tx| {
            tx.set_paragraph_properties(p, props)?;
            tx.replace_utf8(
                EditTarget::Object(p),
                &[
                    (refs[0].bytes.clone(), "A & D"),
                    (refs[1].bytes.clone(), "1\n2\t3"),
                ],
            )
        })?;
        let saved = output.encode(&merged, SaveTarget::NewFile)?;
        let content = part(&saved, MAIN)?;
        assert!(!content.contains("database-display"));
        assert!(!content.contains("connection-resource"));
        assert!(!content.contains("example.invalid"));
        assert!(content.contains(REST));
        assert!(content.contains(r#"<text:p xmlns:k="urn:x" k:n='A'>EOC<text:span>A"#));
        assert!(content.contains("&amp;"));
        assert_eq!(
            part(&saved, "META-INF/manifest.xml")?,
            part(&bytes, "META-INF/manifest.xml")?
        );
        let (package, reopened) = Package::open(&saved)?;
        assert_eq!(package.input(), Input::Document(Odt(version)));
        let after = reopened.snapshot()?;
        let (value, refs) = first(&after)?;
        assert_eq!(value, "EOCA & D11\n2\t32");
        assert_eq!(refs, first(&merged)?.1);
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].bytes, 14..14);
        assert_eq!(refs[1].bytes, 14..15);
        assert_eq!(field(&refs[1]), Some(FieldCode::Page));
        let undo = copy.undo(merged.version())?;
        assert_eq!(
            part(&output.encode(&undo, SaveTarget::NewFile)?, MAIN)?,
            part(&preserved, MAIN)?
        );
        assert_eq!(
            part(&session.encode(&original, SaveTarget::NewFile)?, MAIN)?,
            part(&bytes, MAIN)?
        );
    }
    Ok(())
}

#[test]
fn a_changed_cache_and_column_keep_the_native_connection_verbatim() -> Result<()> {
    let input = template(OdfVersion::V1_3, &format!("<text:p>1{LINKED}2</text:p>"))?;
    let mut session = Session::default();
    let id = session.open_bytes(&input)?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let p = before.model().order()[0];
    let mut props = before.model().paragraph_properties(p)?.clone();
    let ReferenceKind::Field(body) = &mut props.references[0].kind else {
        return Err(Error::InvalidPackage);
    };
    body.instruction = r#"MERGEFIELD "A D""#.into();
    let edited = doc.edit(before.version(), |tx| {
        tx.set_paragraph_properties(p, props)?;
        tx.replace_utf8(EditTarget::Object(p), &[(1..7, "EOC")])
    })?;
    let output = session.encode(&edited, SaveTarget::NewFile)?;
    let expected = part(&input, MAIN)?
        .replace("形势", "EOC")
        .replace("形式", "A D");
    assert_eq!(part(&output, MAIN)?, expected);
    let (_, reopened) = Package::open(&output)?;
    let current = reopened.snapshot()?;
    let (value, refs) = first(&current)?;
    assert_eq!(value, "1EOC2");
    assert_eq!(field(&refs[0]), Some(FieldCode::Merge("A D")));
    assert_eq!(refs[0].bytes, 1..4);
    Ok(())
}

#[test]
fn empty_caches_bind_inside_their_original_span_and_identical_values_still_remove_the_field()
-> Result<()> {
    for (result, value) in [("", "形式"), ("形式", "形式"), ("形式", "")] {
        let tag = format!(
            r#"<text:database-display text:table-name="Data" text:column-name="A">{result}</text:database-display>"#
        );
        let input = template(
            OdfVersion::V1_4,
            &format!("<text:p>1<text:span>{tag}</text:span>2</text:p>"),
        )?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let p = before.model().order()[0];
        let mut props = before.model().paragraph_properties(p)?.clone();
        let bytes = props.references.remove(0).bytes;
        assert_eq!(bytes, 1..1 + result.len());
        let edited = doc.edit(before.version(), |tx| {
            tx.set_paragraph_properties(p, props)?;
            tx.replace_utf8(EditTarget::Object(p), &[(bytes, value)])
        })?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        assert_eq!(
            part(&saved, MAIN)?,
            part(&input, MAIN)?.replace(&tag, value)
        );
        let (_, reopened) = Package::open(&saved)?;
        let current = reopened.snapshot()?;
        let (text, refs) = first(&current)?;
        assert_eq!(text, format!("1{value}2"));
        assert!(refs.is_empty());
    }
    Ok(())
}

#[test]
fn adjacent_database_fields_share_one_edit_without_duplicating_empty_results() -> Result<()> {
    let empty = NAMED.replace("形势", "");
    let empty_link = LINKED.replace("形势", "");
    let page = r#"<text:page-number text:select-page="current">2</text:page-number>"#;
    for version in VERSIONS {
        for (body, first_value, second_value, expected) in [
            (format!("{empty}{empty_link}"), "1", "形式", "1形式"),
            (format!("{page}{empty}{empty_link}"), "1", "形式", "21形式"),
            (format!("{empty}{LINKED}"), "EOC", "形式", "EOC形式"),
            (format!("{empty}{LINKED}"), "形势", "", "形势"),
            (format!("{NAMED}{empty_link}"), "", "EOC", "EOC"),
            (format!("{empty}1{empty_link}"), "形式", "形势", "形式1形势"),
            (format!("{NAMED}{LINKED}"), "", "", ""),
        ] {
            let bytes = template(version, &format!("<text:p>{body}</text:p>"))?;
            let mut session = Session::default();
            let owner = session.open_bytes(&bytes)?;
            let doc = session.document(owner)?;
            let before = doc.snapshot()?;
            let values =
                std::collections::BTreeMap::from([("A D", first_value), ("形式", second_value)]);
            let bound = eoc::doc::fill_merge_fields(doc, &before, &values).unwrap();
            let output = session.encode(&bound, SaveTarget::NewFile)?;
            let markup = part(&output, MAIN)?;
            assert!(
                !markup.contains("database-display") && !markup.contains("connection-resource")
            );
            assert_eq!(markup.contains(page), body.contains(page));
            let (_, copy) = Package::open(&output)?;
            let after = copy.snapshot()?;
            let (value, refs) = first(&after)?;
            assert_eq!(value, expected);
            assert_eq!(refs, first(&bound)?.1);
        }
    }
    Ok(())
}

#[test]
fn malformed_connections_are_preserved_and_unbound_fields_do_not_invent_a_database() -> Result<()> {
    for field in [
        NAMED.replace(" text:table-name='Data'", ""),
        NAMED.replace("A D", "&quot;"),
        NAMED.replace("形势", "<text:span>形势</text:span>"),
        LINKED.replace(
            "text:table-name=",
            r#"text:database-name="EOC" text:table-name="#,
        ),
        LINKED.replace("x:href", "x:actuate"),
    ] {
        let input = template(
            OdfVersion::V1_3,
            &format!("<text:p>{field}</text:p><text:p>2</text:p>"),
        )?;
        let mut session = Session::default();
        let id = session.open_bytes(&input)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let [p, q] = before.model().order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(before.model().capability(*p)?, Capability::Preserve);
        assert!(first(&before)?.1.is_empty());
        let next = doc.edit(before.version(), |tx| {
            tx.replace(*q, Object::Paragraph("3".into()))
        })?;
        let unchanged = session.encode(&next, SaveTarget::NewFile)?;
        assert_eq!(
            part(&unchanged, MAIN)?,
            part(&input, MAIN)?.replace(">2<", ">3<")
        );
    }
    let input = template(OdfVersion::V1_4, "<text:p>形式</text:p>")?;
    let mut session = Session::default();
    let id = session.open_bytes(&input)?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let p = before.model().order()[0];
    let mut props = before.model().paragraph_properties(p)?.clone();
    props.references.push(TextReference {
        bytes: 0..6,
        kind: ReferenceKind::Field(BodyField {
            instruction: r#"MERGEFIELD "A D""#.into(),
            locked: false,
            dirty: false,
        }),
    });
    let edited = doc.edit(before.version(), |tx| tx.set_paragraph_properties(p, props))?;
    assert_eq!(
        session.encode(&edited, SaveTarget::NewFile),
        Err(Error::Unrepresentable)
    );
    Ok(())
}
