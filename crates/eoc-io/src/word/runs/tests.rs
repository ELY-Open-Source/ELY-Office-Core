use std::ops::Range;

use eoc_model::{DiagnosticKind, Document, EditTarget, Location, ModelError};

use crate::Conformance::{self, Strict, Transitional};
use crate::word::model_text;
use crate::{DocumentApp, Error, Package, Result};

const MAIN: &str = "word/document.xml";

fn document(class: Conformance, body: &str) -> String {
    let w = class.word();
    format!(r#"<w:document xmlns:w="{w}" xmlns:x="urn:x"><w:body>{body}</w:body></w:document>"#)
}

fn open(class: Conformance, body: &str) -> Result<(Package, Document)> {
    let mut parts = crate::opc::blank(DocumentApp::Doc, class)?;
    parts.set(MAIN, document(class, body))?;
    Package::open(&parts.encode()?)
}

fn roundtrip(
    class: Conformance,
    body: &str,
    batches: &[&[(Range<usize>, &str)]],
    expected: &str,
) -> Result<()> {
    let (package, doc) = open(class, body)?;
    let mut snapshot = doc.snapshot()?;
    let id = snapshot.model().order()[0];
    let mut value = model_text(snapshot.model(), id)?.to_owned();
    for &batch in batches {
        snapshot = doc.edit(snapshot.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), batch)
        })?;
        for (range, replacement) in batch.iter().rev() {
            value.replace_range(range.clone(), replacement);
        }
    }
    let (copy, reopened) = Package::open(&package.encode(&snapshot)?)?;
    assert_eq!(copy.part(MAIN)?, document(class, expected).as_bytes());
    let reloaded = reopened.snapshot()?;
    let model = reloaded.model();
    assert_eq!(model_text(model, model.order()[0])?, value);
    Ok(())
}

#[test]
fn independent_matches_keep_styled_gaps_entity_spelling_and_xml_margins() -> Result<()> {
    let body = r#"<w:p><w:pPr><w:jc w:val="left"/></w:pPr>
        <w:r w:rsidR="00213213"><w:rPr><w:b/></w:rPr><w:t>  &#x41;ab</w:t></w:r>
        <w:r><w:rPr><w:i/></w:rPr><w:t>c</w:t></w:r>
        <w:r><w:rPr><w:color w:val="C60000"/></w:rPr><w:t>d&#38;Z </w:t></w:r>
        <x:hint/><w:r><w:rPr><w:u w:val="single"/></w:rPr><w:t>keep</w:t></w:r>
        <w:r><w:rPr><w:i/></w:rPr><w:t>ababM</w:t></w:r></w:p>"#;
    let expected = body
        .replace("&#x41;ab", "&#x41;新")
        .replace(">c<", "><")
        .replace("d&#38;", "&#38;")
        .replace("ababM", "α二M");
    let batch = [(1..5, "新"), (11..13, "α"), (13..15, "二")];
    for class in [Strict, Transitional] {
        roundtrip(class, body, &[&batch], &expected)?;
    }
    Ok(())
}

#[test]
fn split_graphemes_tabs_breaks_and_exposed_spaces_use_their_own_runs() -> Result<()> {
    let body = r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>左e</w:t></w:r>
        <w:r><w:rPr><w:i/></w:rPr><w:t>&#x301;</w:t><w:t>🙂 右</w:t></w:r></w:p>"#;
    let expected = body
        .replace(
            "<w:t>左e</w:t>",
            r#"<w:t xml:space="preserve">左 &amp; </w:t><w:tab/><w:t xml:space="preserve">行</w:t><w:br/>"#,
        )
        .replace("&#x301;", "")
        .replace("<w:t>🙂 右", r#"<w:t xml:space="preserve"> 右"#);
    let span = "左".len().."左e\u{301}🙂".len();
    for class in [Strict, Transitional] {
        roundtrip(class, body, &[&[(span.clone(), " & \t行\n")]], &expected)?;
    }
    Ok(())
}

#[test]
fn script_fonts_agree_before_and_after_reopening_a_cross_run_replacement() -> Result<()> {
    let body = r#"<w:p>
        <w:r><w:rPr><w:rFonts w:ascii="A" w:eastAsia="B"/></w:rPr><w:t>Xabc</w:t></w:r>
        <w:r><w:rPr><w:rFonts w:ascii="C"/></w:rPr><w:t>def</w:t></w:r>
        <w:r><w:rPr><w:rFonts w:ascii="D"/></w:rPr><w:t>ghiY</w:t></w:r></w:p>"#;
    let (package, doc) = open(Strict, body)?;
    let before = doc.snapshot()?;
    let target = EditTarget::Object(before.model().order()[0]);
    let edited = doc.edit(before.version(), |tx| {
        tx.replace_utf8(target, &[(1..10, "新")])
    })?;
    let (_, reopened) = Package::open(&package.encode(&edited)?)?;
    for snapshot in [edited, reopened.snapshot()?] {
        let id = snapshot.model().order()[0];
        assert_eq!(model_text(snapshot.model(), id)?, "X新Y");
        let issues = snapshot.diagnostics(&Default::default())?;
        assert_eq!(issues.len(), 3);
        for (issue, (family, bytes)) in issues.iter().zip([("A", 0..1), ("B", 1..4), ("D", 4..5)]) {
            assert_eq!(issue.kind, DiagnosticKind::MissingFont);
            assert_eq!(
                issue.location,
                Location::Text {
                    object: id,
                    bytes,
                    family: family.into(),
                }
            );
        }
    }
    Ok(())
}

#[test]
fn overlapping_revisions_keep_the_final_suffix_in_its_original_run() -> Result<()> {
    let body = r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>aa</w:t><w:t>bb</w:t></w:r>
        <w:r><w:rPr><w:i/></w:rPr><w:t>cc</w:t><w:cr/><w:t>end</w:t></w:r></w:p>"#;
    let expected = body
        .replace(">aa<", ">aX-<")
        .replace(">bb<", "><")
        .replace(">cc<", ">c<")
        .replace("<w:cr/>", r#"<w:cr/><w:t xml:space="preserve">追加</w:t>"#);
    roundtrip(
        Strict,
        body,
        &[&[(1..3, "XYZ")], &[(2..6, "-")], &[(5..5, "追加")]],
        &expected,
    )
}

#[test]
fn identical_text_and_insertions_at_style_boundaries_follow_actual_selection() -> Result<()> {
    let body = r#"<w:p><w:r><w:rPr><w:b/></w:rPr><w:t>同</w:t></w:r>
        <w:r><w:rPr><w:i/></w:rPr><w:t>同</w:t></w:r></w:p>"#;
    roundtrip(Strict, body, &[&[(0..3, "")]], &body.replacen('同', "", 1))?;
    let shifted = body.replacen('同', "", 1).replace('同', "同同");
    roundtrip(Strict, body, &[&[(0..3, ""), (6..6, "同")]], &shifted)?;
    roundtrip(
        Transitional,
        body,
        &[&[(3..3, "加")]],
        &body.replacen('同', "同加", 1),
    )
}

#[test]
fn replacing_an_explicit_page_break_removes_it_and_undo_restores_it() -> Result<()> {
    let body = r#"<w:p><w:r><w:t>a</w:t></w:r><w:r><w:br w:type="page"/></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>b</w:t></w:r></w:p>"#;
    let (package, doc) = open(Strict, body)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    assert_eq!(
        start.model().paragraph_properties(id)?.breaks,
        [(1, eoc_model::Break::Page)]
    );
    let edited = doc.edit(start.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..3, "x")])
    })?;
    let (_, reopened) = Package::open(&package.encode(&edited)?)?;
    let value = reopened.snapshot()?;
    let key = value.model().order()[0];
    assert_eq!(model_text(value.model(), key)?, "x");
    assert!(value.model().paragraph_properties(key)?.breaks.is_empty());
    let restored = doc.undo(edited.version())?;
    let (copy, _) = Package::open(&package.encode(&restored)?)?;
    assert_eq!(copy.part(MAIN)?, document(Strict, body).as_bytes());
    Ok(())
}

#[test]
fn empty_revision_between_runs_protects_the_whole_edit_and_retains_the_original_bytes() -> Result<()>
{
    let body = "<w:p><w:r><w:t>a</w:t></w:r><w:r><w:rPr><w:rPrChange/></w:rPr></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>b</w:t></w:r></w:p>";
    let (package, doc) = open(Strict, body)?;
    let before = doc.snapshot()?;
    let id = before.model().order()[0];
    let result = doc.edit(before.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(id), &[(0..2, "x")])
    });
    assert!(
        matches!(result,Err(ModelError::Restricted{object:Some(at),reason:DiagnosticKind::UnsupportedObject,..}) if at==id)
    );
    assert_eq!(doc.snapshot()?.version(), before.version());
    let (copy, _) = Package::open(&package.encode(&before)?)?;
    assert_eq!(copy.part(MAIN)?, document(Strict, body).as_bytes());
    Ok(())
}

#[test]
fn cross_run_edits_cannot_discard_anchors_or_special_breaks() -> Result<()> {
    for gap in [
        r#"<w:bookmarkStart w:name="X" w:id="1"/>"#,
        r#"<x:ref x:id="1"/>"#,
        "<w:r><w:instrText>FIELD</w:instrText></w:r>",
        r#"<w:r><w:br w:type="page" x:id="1"/></w:r>"#,
    ] {
        let body = format!(
            "<w:p><w:r><w:t>a</w:t></w:r>{gap}<w:r><w:rPr><w:b/></w:rPr><w:t>b</w:t></w:r></w:p>"
        );
        let (package, doc) = open(Strict, &body)?;
        let before = doc.snapshot()?;
        let id = before.model().order()[0];
        let end = model_text(before.model(), id)?.len();
        let updated = doc.edit(before.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..end, "x")])
        })?;
        assert_eq!(package.encode(&updated), Err(Error::Unrepresentable));
        let restored = doc.undo(updated.version())?;
        let (copy, _) = Package::open(&package.encode(&restored)?)?;
        assert_eq!(copy.part(MAIN)?, document(Strict, &body).as_bytes());
    }
    Ok(())
}

#[test]
fn tracked_edits_do_not_bypass_document_restrictions_or_multiparagraph_fields() -> Result<()> {
    for (start, end, reason) in [
        (
            r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent>"#,
            "</w:sdtContent></w:sdt>",
            DiagnosticKind::ProtectedRegion,
        ),
        ("<w:ins>", "</w:ins>", DiagnosticKind::UnsupportedObject),
        (
            "<w:fldSimple>",
            "</w:fldSimple>",
            DiagnosticKind::UnsupportedObject,
        ),
    ] {
        let body = format!("<w:p>{start}<w:r><w:t>a</w:t></w:r><w:r><w:t>b</w:t></w:r>{end}</w:p>");
        let (_, doc) = open(Strict, &body)?;
        let before = doc.snapshot()?;
        let target = EditTarget::Object(before.model().order()[0]);
        let result = doc.edit(before.version(), |tx| {
            tx.replace_utf8(target, &[(0..2, "x")])
        });
        assert!(matches!(
            result,
            Err(ModelError::Restricted { reason: found, .. }) if found == reason
        ));
        assert_eq!(doc.snapshot()?.version(), before.version());
    }
    let body = r#"<w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r></w:p>
        <w:p><w:r><w:t>a</w:t></w:r><w:r><w:t>b</w:t></w:r></w:p>
        <w:p><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>"#;
    let (package, doc) = open(Strict, body)?;
    let before = doc.snapshot()?;
    let target = EditTarget::Object(before.model().order()[1]);
    let updated = doc.edit(before.version(), |tx| {
        tx.replace_utf8(target, &[(0..2, "x")])
    })?;
    assert_eq!(package.encode(&updated), Err(Error::Unrepresentable));
    Ok(())
}
