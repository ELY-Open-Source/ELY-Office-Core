use eoc_model::{
    BatchEdit, DiagnosticKind, Document, EditTarget, Location, ModelError, Object, Snapshot,
};

use super::super::paragraph;
use super::*;
use crate::odf::{self, CONTENT, STYLE};
use crate::{DocumentApp, OdfVersion, Package};

fn open(body: &str) -> Result<(Package, Document)> {
    let mut parts = odf::blank(DocumentApp::Doc, OdfVersion::V1_4)?;
    let source = parts
        .text(CONTENT)?
        .replace(
            "<office:body>",
            &format!(
                r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:f="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0">
                <s:style s:family="text" s:name="A"><s:text-properties f:font-family="A"/></s:style>
                <s:style s:family="text" s:name="B"><s:text-properties f:font-family="B"/></s:style>
                </office:automatic-styles><office:body>"#
            ),
        )
        .replace("<office:text>", &format!(r#"<office:text xmlns:t="{TEXT}" xmlns:x="urn:x">"#))
        .replace("<text:p/>", body);
    parts.set(CONTENT, source)?;
    Package::open(&parts.encode()?)
}

fn check(package: &Package, snapshot: &Snapshot, body: &str, value: &str) -> Result<Snapshot> {
    let (copy, doc) = Package::open(&package.encode(snapshot)?)?;
    let expected = open(body)?.0;
    assert_eq!(copy.part(CONTENT)?, expected.part(CONTENT)?);
    let reopened = doc.snapshot()?;
    let model = reopened.model();
    assert_eq!(paragraph(model, model.order()[0])?, value);
    Ok(reopened)
}

#[test]
fn two_matches_keep_nested_spans_and_untouched_entities_across_undo_and_redo() -> Result<()> {
    let body = r#"<t:h t:outline-level="2">0<t:span t:style-name='A'>&#49;2<t:span t:style-name="B">34</t:span>56</t:span><t:span t:style-name="B">7&#x38;</t:span>&#57;</t:h>"#;
    let (package, doc) = open(body)?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let target = EditTarget::Object(id);
    let edited = doc.edit_batch(
        initial.version(),
        &[
            BatchEdit::Text {
                target,
                bytes: 6..8,
                value: "&",
            },
            BatchEdit::Text {
                target,
                bytes: 2..5,
                value: "初",
            },
        ],
    )?;
    let expected = body
        .replace("&#49;2", "&#49;初")
        .replace("34", "")
        .replace("56", "5&amp;")
        .replace("7&#x38;", "&#x38;");
    check(&package, &edited, &expected, "01初5&89")?;
    let undone = doc.undo(edited.version())?;
    check(&package, &undone, body, "0123456789")?;
    let redone = doc.redo(undone.version())?;
    check(&package, &redone, &expected, "01初5&89")?;
    Ok(())
}

#[test]
fn unchanged_paragraph_text_can_still_move_between_repeated_styled_runs() -> Result<()> {
    let body =
        r#"<t:p><t:span t:style-name="A">11</t:span><t:span t:style-name="B">11</t:span></t:p>"#;
    let (package, doc) = open(body)?;
    let initial = doc.snapshot()?;
    let target = EditTarget::Object(initial.model().order()[0]);
    let moved = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(target, &[(0..2, ""), (4..4, "11")])
    })?;
    let expected = body.replacen("11", "", 1).replace("11", "1111");
    check(&package, &moved, &expected, "1111")?;
    let inserted = doc.edit(moved.version(), |tx| {
        tx.replace_utf8(target, &[(0..0, "2")])
    })?;
    check(
        &package,
        &inserted,
        &expected.replace("1111", "21111"),
        "21111",
    )?;
    Ok(())
}

#[test]
fn replacement_uses_the_first_selected_style_and_insertion_uses_the_left_style() -> Result<()> {
    let body =
        r#"<t:p><t:span t:style-name="A">12</t:span><t:span t:style-name="B">34</t:span></t:p>"#;
    let (package, doc) = open(body)?;
    let initial = doc.snapshot()?;
    let target = EditTarget::Object(initial.model().order()[0]);
    let edited = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(target, &[(1..3, "5")])
    })?;
    let inserted = doc.edit(edited.version(), |tx| {
        tx.replace_utf8(target, &[(2..2, "6")])
    })?;
    let expected = body.replace("12", "156").replace("34", "4");
    let reopened = check(&package, &inserted, &expected, "1564")?;
    for snapshot in [inserted, reopened] {
        let issues = snapshot.diagnostics(&Default::default())?;
        let id = snapshot.model().order()[0];
        assert_eq!(issues.len(), 2);
        for (issue, (family, bytes)) in issues.iter().zip([("A", 0..3), ("B", 3..4)]) {
            assert_eq!(issue.kind, DiagnosticKind::MissingFont);
            assert_eq!(
                issue.location,
                Location::Text {
                    object: id,
                    bytes,
                    family: family.into()
                }
            );
        }
    }
    Ok(())
}

#[test]
fn split_grapheme_and_explicit_controls_keep_the_local_namespace() -> Result<()> {
    let body = r#"<t:p xmlns:text="urn:x"><t:span t:style-name="A">1e</t:span><t:span t:style-name="B">&#x301;</t:span>🙂2<t:s t:c="2"/><t:tab/><t:line-break/>3</t:p>"#;
    let (package, doc) = open(body)?;
    let initial = doc.snapshot()?;
    let target = EditTarget::Object(initial.model().order()[0]);
    let invalid = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(target, &[(1..2, "")])
    });
    assert!(matches!(invalid, Err(ModelError::InvalidLocation)));
    assert_eq!(doc.snapshot()?.version(), initial.version());
    let edited = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(target, &[(1.."1e\u{301}🙂".len(), " &\t\n")])
    })?;
    let expected = body
        .replace("1e", &format!(r#"1<text:s xmlns:text="{TEXT}" text:c="1"/>&amp;<text:tab xmlns:text="{TEXT}"/><text:line-break xmlns:text="{TEXT}"/>"#))
        .replace("&#x301;", "")
        .replace('🙂', "");
    check(&package, &edited, &expected, "1 &\t\n2  \t\n3")?;
    Ok(())
}

#[test]
fn folded_spaces_belong_to_their_source_and_do_not_reappear_after_editing() -> Result<()> {
    let body = r#"<t:p>1  <t:span t:style-name="A">  23   </t:span>  <t:span t:style-name="B"> 45</t:span>   </t:p>"#;
    let (package, doc) = open(body)?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let target = EditTarget::Object(id);
    assert_eq!(paragraph(initial.model(), id)?, "1 23 45");
    assert_eq!(
        initial.model().text_edits(id).unwrap(),
        &[(0..2, 0..2), (2..5, 2..5), (5..7, 5..7)]
    );
    let edited = doc.edit(initial.version(), |tx| {
        tx.replace_utf8(target, &[(1..3, "6")])
    })?;
    let expected = r#"<t:p>16<t:span t:style-name="A">3<text:s text:c="1"/></t:span><t:span t:style-name="B">45</t:span>   </t:p>"#;
    check(&package, &edited, expected, "163 45")?;
    let deleted = doc.edit(edited.version(), |tx| {
        tx.replace_utf8(target, &[(4..6, "")])
    })?;
    let end = expected
        .replace("45", "")
        .replace("</t:span><t:span", "</t:span>  <t:span");
    check(&package, &deleted, &end, "163 ")?;
    Ok(())
}

#[test]
fn no_inferred_cross_span_or_anchored_edit_without_proof() -> Result<()> {
    let body =
        r#"<t:p><t:span t:style-name="A">12</t:span><t:span t:style-name="B">34</t:span></t:p>"#;
    let (package, doc) = open(body)?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let whole = doc.edit(initial.version(), |tx| {
        tx.replace(id, Object::Paragraph("14".into()))
    })?;
    assert!(whole.model().text_edits(id).is_none());
    assert_eq!(package.encode(&whole), Err(Error::Unrepresentable));
    check(&package, &doc.undo(whole.version())?, body, "1234")?;
    for gap in ["<x:z/>", "<!--1-->"] {
        let body = format!(
            r#"<t:p><t:span t:style-name="A">11</t:span>{gap}<t:span t:style-name="B">11</t:span></t:p>"#
        );
        let (package, doc) = open(&body)?;
        let initial = doc.snapshot()?;
        let target = EditTarget::Object(initial.model().order()[0]);
        let edited = doc.edit(initial.version(), |tx| {
            tx.replace_utf8(target, &[(1..3, "")])
        })?;
        assert_eq!(package.encode(&edited), Err(Error::Unrepresentable));
        check(&package, &doc.undo(edited.version())?, &body, "1111")?;
    }
    Ok(())
}

#[test]
fn paired_spans_keep_a_point_bookmark_across_a_replacement() -> Result<()> {
    let (package, doc) =
        open(r#"<t:p><t:span>1</t:span><t:bookmark t:name="1"/><t:span>2</t:span></t:p>"#)?;
    let first = doc.snapshot()?;
    let id = first.model().order()[0];
    let edited = doc.edit(first.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..2, "3")])
    })?;
    let (_, copy) = Package::open(&package.encode(&edited)?)?;
    let reopened = copy.snapshot()?;
    let id = reopened.model().order()[0];
    assert_eq!(paragraph(reopened.model(), id)?, "3");
    let refs = &reopened.model().paragraph_properties(id)?.references;
    assert_eq!(
        refs.as_slice(),
        [eoc_model::TextReference {
            bytes: 1..1,
            kind: eoc_model::ReferenceKind::Bookmark("1".into())
        }]
    );
    Ok(())
}

#[test]
fn hyperlinks_and_ranges_covering_other_paragraphs_are_preserve_only() -> Result<()> {
    let middle =
        r#"<t:p><t:span t:style-name="A">1</t:span><t:span t:style-name="B">2</t:span></t:p>"#;
    for (start, end) in [
        (
            r#"<t:change-start t:change-id="1"/>"#,
            r#"<t:change-end t:change-id="1"/>"#,
        ),
        (
            r#"<office:annotation office:name="1"/>"#,
            r#"<office:annotation-end office:name="1"/>"#,
        ),
    ] {
        let body = format!("<t:p>{start}</t:p>{middle}<t:p>{end}</t:p>{middle}");
        let (package, doc) = open(&body)?;
        let initial = doc.snapshot()?;
        let order = initial.model().order();
        let denied = doc.edit(initial.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(order[1]), &[(0..2, "3")])
        });
        assert!(matches!(denied, Err(ModelError::Restricted { .. })));
        assert_eq!(doc.snapshot()?.version(), initial.version());
        let edited = doc.edit(initial.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(order[3]), &[(0..2, "3")])
        })?;
        let (copy, _) = Package::open(&package.encode(&edited)?)?;
        let xml = std::str::from_utf8(copy.part(CONTENT)?).unwrap();
        assert!(xml.contains(&format!("<t:p>{start}</t:p>{middle}<t:p>{end}</t:p>")));
    }
    for gap in [
        r#"<t:a xmlns:l="http://www.w3.org/1999/xlink" l:href="https://example.invalid">1</t:a>"#,
        r#"<t:change t:change-id="1"/>"#,
        r#"<office:annotation office:name="1"/>"#,
        r#"<t:bookmark-start t:name="1"/>"#,
        r#"<t:tab x:k="1"/>"#,
    ] {
        let (_, doc) = open(&format!(
            "<t:p><t:span>1</t:span>{gap}<t:span>2</t:span></t:p>"
        ))?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let end = paragraph(before.model(), id)?.len();
        let denied = doc.edit(before.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..end, "3")])
        });
        assert!(
            matches!(denied, Err(ModelError::Restricted { .. })),
            "gap={gap}"
        );
        assert_eq!(doc.snapshot()?.version(), before.version());
    }
    Ok(())
}
