use std::collections::BTreeMap;

use eoc::doc::{ReferenceError, fill_merge_fields};
use eoc_model::{Capability, EditTarget, FieldCode, ReferenceKind, TextReference};

use super::*;

const MAIN: &str = "word/document.xml";
const SIMPLE: &str = r#"<w:fldSimple w:instr=' MERGEFIELD "A D" \* MERGEFORMAT '><w:r w:rsidR="00000001"><w:rPr><w:b/></w:rPr><w:t>形势</w:t></w:r></w:fldSimple>"#;
const START: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:rPr><w:i/></w:rPr><w:instrText xml:space="preserve"> MERGE</w:instrText></w:r><w:r><w:instrText xml:space="preserve">FIELD D \* MERGEFORMAT </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>"#;
const END: &str = r#"<w:r><w:fldChar w:fldCharType="end"/></w:r>"#;
const SPLIT: &str = r#"<w:r><w:rPr><w:i/></w:rPr><w:t>1</w:t></w:r><w:r><w:t>2</w:t></w:r>"#;
const PAGE: &str = r#"<w:fldSimple w:instr=' PAGE '><w:r><w:t>3</w:t></w:r></w:fldSimple>"#;
const LINK: &str = r#"<w:bookmarkStart w:id="2" w:name="EOC"/><w:hyperlink w:anchor="EOC" w:history="1"><w:r><w:t>&#x41;</w:t></w:r></w:hyperlink><w:bookmarkEnd w:id="2"/>"#;
const EMPTY: &str = r#"<w:fldSimple w:instr="MERGEFIELD A"/>"#;

fn template(class: Conformance, inner: &str) -> Result<Vec<u8>> {
    let (blank, _) = blank_and_first(Docx(class), ORIGINAL)?;
    let body =
        format!(r#"<w:p w:rsidR="00000001">{inner}</w:p><w:p><w:r><w:t>4</w:t></w:r></w:p>"#);
    let main = part(&blank, MAIN)?.replace("<w:p/>", &body);
    with_parts(&blank, &[(MAIN, main.as_bytes())])
}

fn first(snapshot: &Snapshot) -> Result<(&str, &[TextReference])> {
    let model = snapshot.model();
    let id = model.order()[0];
    let Object::Paragraph(value) = model.object(id)? else {
        return Err(Error::InvalidPackage);
    };
    Ok((value, &model.paragraph_properties(id)?.references))
}

fn code(entry: &TextReference) -> Option<FieldCode<'_>> {
    match &entry.kind {
        ReferenceKind::Field(field) => field.code(),
        _ => None,
    }
}

#[test]
fn ordinary_edits_preserve_split_instructions_and_merged_results_retain_styles_and_links()
-> Result<()> {
    for class in [Strict, Transitional] {
        let body = format!("<w:r><w:t>形式</w:t></w:r>{SIMPLE}{START}{SPLIT}{END}{PAGE}{LINK}");
        let input = template(class, &body)?;
        let mut session = Session::default();
        let owner = session.open_bytes(&input)?;
        let doc = session.document(owner)?;
        let original = doc.snapshot()?;
        let id = original.model().order()[0];
        let (value, refs) = first(&original)?;
        assert_eq!(value, "形式形势123A");
        assert_eq!(refs[0].bytes, 6..12);
        assert_eq!(refs[1].bytes, 12..14);
        assert_eq!(code(&refs[0]), Some(FieldCode::Merge("A D")));
        assert_eq!(code(&refs[1]), Some(FieldCode::Merge("D")));
        let edited = doc.edit(original.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(0..6, "EOC")])
        })?;
        let preserved = session.encode(&edited, SaveTarget::NewFile)?;
        assert_eq!(
            part(&preserved, MAIN)?,
            part(&input, MAIN)?.replace(">形式<", ">EOC<")
        );
        let data = BTreeMap::from([("A D", "1 & 2"), ("D", "形式")]);
        let merged = fill_merge_fields(doc, &edited, &data).unwrap();
        let saved = session.encode(&merged, SaveTarget::NewFile)?;
        let xml = part(&saved, MAIN)?;
        assert!(!xml.contains("MERGE") && !xml.contains("instrText") && !xml.contains("fldChar"));
        assert!(xml.contains(PAGE) && xml.contains(LINK));
        assert!(xml.contains(
            r#"<w:r w:rsidR="00000001"><w:rPr><w:b/></w:rPr><w:t>1 &amp; 2</w:t></w:r>"#
        ));
        assert!(xml.contains("<w:r><w:rPr><w:i/></w:rPr><w:t>形式</w:t></w:r>"));
        let (package, reopened) = Package::open(&saved)?;
        assert_eq!(package.input(), Input::Document(Docx(class)));
        let after = reopened.snapshot()?;
        let p = after.model().order()[0];
        let (text, refs) = first(&after)?;
        assert_eq!(text, "EOC1 & 2形式3A");
        assert_eq!(refs, first(&merged)?.1);
        assert_eq!(refs.len(), 3);
        assert_eq!(code(&refs[0]), Some(FieldCode::Page));
        assert_eq!(refs[0].bytes, 14..15);
        assert_eq!(refs[1].bytes, 15..16);
        assert_eq!(refs[2].bytes, 15..16);
        let formats = after.model().text_formats(p)?;
        assert_eq!(formats, merged.model().text_formats(id)?);
        assert_eq!(formats[0].bytes, 3..8);
        assert_eq!(formats[0].format.bold, Some(true));
        assert_eq!(formats[1].bytes, 8..14);
        assert_eq!(formats[1].format.italic, Some(true));
        let updated = reopened.edit(after.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(p), &[(14..15, "5")])
        })?;
        assert_eq!(
            part(&package.encode(&updated)?, MAIN)?,
            xml.replace(">3<", ">5<")
        );
        let undo = doc.undo(merged.version())?;
        assert_eq!(
            part(&session.encode(&undo, SaveTarget::NewFile)?, MAIN)?,
            part(&preserved, MAIN)?
        );
        let redo = doc.redo(undo.version())?;
        assert_eq!(
            part(&session.encode(&redo, SaveTarget::NewFile)?, MAIN)?,
            xml
        );
        assert_eq!(
            part(&session.encode(&original, SaveTarget::NewFile)?, MAIN)?,
            part(&input, MAIN)?
        );
    }
    Ok(())
}

#[test]
fn empty_results_and_static_values_in_adjacent_fields_follow_the_merge_transaction() -> Result<()> {
    for class in [Strict, Transitional] {
        let blank = format!("{START}{END}");
        let result = format!("{START}<w:r><w:t>形势</w:t></w:r>{END}");
        for (body, data, value) in [
            (EMPTY.to_owned(), vec![("A", "形式")], "形式"),
            (blank.clone(), vec![("D", "1\n2\t3")], "1\n2\t3"),
            (format!("{PAGE}{EMPTY}"), vec![("A", "EOC")], "3EOC"),
            (format!("{EMPTY}{PAGE}"), vec![("A", "形势")], "形势3"),
            (
                format!("{EMPTY}{blank}"),
                vec![("A", "形式"), ("D", "形势")],
                "形式形势",
            ),
            (
                format!("{PAGE}{EMPTY}{blank}"),
                vec![("A", "形式"), ("D", "形势")],
                "3形式形势",
            ),
            (
                format!("{EMPTY}{result}"),
                vec![("A", "1"), ("D", "2")],
                "12",
            ),
            (result, vec![("D", "形势")], "形势"),
            (SIMPLE.to_owned(), vec![("A D", "")], ""),
        ] {
            let bytes = template(class, &body)?;
            let mut session = Session::default();
            let owner = session.open_bytes(&bytes)?;
            let doc = session.document(owner)?;
            let before = doc.snapshot()?;
            let merged = fill_merge_fields(doc, &before, &data.into_iter().collect()).unwrap();
            let saved = session.encode(&merged, SaveTarget::NewFile)?;
            let xml = part(&saved, MAIN)?;
            assert!(
                !xml.contains("MERGE") && !xml.contains("instrText") && !xml.contains("fldChar")
            );
            assert_eq!(xml.contains(PAGE), body.contains(PAGE));
            let (_, copy) = Package::open(&saved)?;
            let after = copy.snapshot()?;
            assert_eq!(first(&after)?.0, value);
            assert_eq!(first(&after)?.1, first(&merged)?.1);
        }
    }
    Ok(())
}

#[test]
fn control_nodes_sharing_a_run_do_not_consume_its_adjacent_text_or_formatting() -> Result<()> {
    let start = r#"<w:r w:rsidR="00000001"><w:rPr><w:b/></w:rPr><w:t>1</w:t>"#;
    let code = r#"<w:fldChar w:fldCharType="begin"/><w:instrText>MERGE</w:instrText><w:instrText>FIELD D</w:instrText><w:fldChar w:fldCharType="separate"/>"#;
    let end = r#"<w:fldChar w:fldCharType="end"/>"#;
    let suffix = "<w:t>2</w:t></w:r>";
    for class in [Strict, Transitional] {
        let input = template(class, &format!("{start}{code}<w:t>形势</w:t>{end}{suffix}"))?;
        let mut session = Session::default();
        let owner = session.open_bytes(&input)?;
        let doc = session.document(owner)?;
        let original = doc.snapshot()?;
        let id = original.model().order()[0];
        let editing = doc.edit(original.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(id), &[(1..7, "EOC")])
        })?;
        let saved = session.encode(&editing, SaveTarget::NewFile)?;
        assert_eq!(
            part(&saved, MAIN)?,
            part(&input, MAIN)?.replace("形势", "EOC")
        );
        let data = BTreeMap::from([("D", "形式")]);
        let bound = fill_merge_fields(doc, &editing, &data).unwrap();
        let output = session.encode(&bound, SaveTarget::NewFile)?;
        assert_eq!(
            part(&output, MAIN)?,
            part(&input, MAIN)?
                .replace(code, "")
                .replace(end, "")
                .replace("形势", "形式")
        );
        let (_, reopened) = Package::open(&output)?;
        let after = reopened.snapshot()?;
        assert_eq!(first(&after)?, ("1形式2", &[][..]));
        let formats = after.model().text_formats(after.model().order()[0])?;
        assert_eq!(formats.len(), 1);
        assert_eq!(formats[0].bytes, 0..8);
        assert_eq!(formats[0].format.bold, Some(true));
    }
    Ok(())
}

#[test]
fn unsupported_or_locked_fields_cannot_be_flattened_by_a_sibling_merge_field() -> Result<()> {
    for class in [Strict, Transitional] {
        let locked = SIMPLE.replace("w:instr=", r#"w:fldLock="true" w:instr="#);
        let bytes = template(class, &locked)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        assert!(matches!(
            fill_merge_fields(doc, &before, &BTreeMap::from([("A D", "1")])),
            Err(ReferenceError::LockedField(_))
        ));
        assert_eq!(doc.snapshot()?.version(), before.version());
        // A field that is not understood stays as it is when the one beside it is filled in. One that
        // does not end refuses the save.
        let odd = r#"<w:fldSimple w:instr="MERGEFIELD D \x"/>"#;
        for (broken, saves) in [(START, false), (odd, true)] {
            let bytes = template(class, &format!("{SIMPLE}{broken}"))?;
            let (package, doc) = Package::open(&bytes)?;
            let snapshot = doc.snapshot()?;
            let id = snapshot.model().order()[0];
            assert_eq!(snapshot.model().capability(id)?, Capability::Editable);
            let references = first(&snapshot)?.1;
            assert!(references.last().is_some_and(|last| last.is_opaque()));
            let values = BTreeMap::from([("A D", "1")]);
            let merged = fill_merge_fields(&doc, &snapshot, &values).unwrap();
            match package.encode(&merged) {
                Ok(bytes) => assert!(saves && part(&bytes, MAIN)?.contains(broken)),
                Err(error) => assert!(!saves && error == Error::Unrepresentable),
            }
        }
        let unknown = SIMPLE.replace("w:instr=", r#"xmlns:x="urn:x" x:k="1" w:instr="#);
        let bytes = template(class, &unknown)?;
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let merged = fill_merge_fields(doc, &before, &BTreeMap::from([("A D", "1")])).unwrap();
        assert_eq!(
            session.encode(&merged, SaveTarget::NewFile),
            Err(Error::Unrepresentable)
        );
        assert_eq!(
            part(&session.encode(&before, SaveTarget::NewFile)?, MAIN)?,
            part(&bytes, MAIN)?
        );
    }
    Ok(())
}
