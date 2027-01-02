//! Formats of paragraphs that hold fields.
use super::*;
use eoc_model::{Alignment, EditTarget, Format, ParagraphFormat, Transaction};

const PAGE: &str = r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#;

fn letter(text: &str) -> String {
    format!("<w:r><w:t>{text}</w:t></w:r>")
}

fn bold() -> Format {
    Format {
        bold: Some(true),
        ..Format::default()
    }
}

/// Edits one paragraph, saves, checks the formats after reopening, and takes the edit back.
fn saved(
    body: &str,
    index: usize,
    edit: impl Fn(&mut Transaction<'_>, ObjectId) -> std::result::Result<(), eoc_model::ModelError>,
) -> Result<String> {
    let mut texts = Vec::new();
    for class in [Strict, Transitional] {
        let (package, doc) = Package::open(&fixture(class, body)?.encode()?)?;
        let base = doc.snapshot()?;
        let id = base.model().order()[index];
        let edited = doc.edit(base.version(), |tx| edit(tx, id))?;
        let bytes = package.encode(&edited);
        let bytes = bytes.inspect_err(|_| eprintln!("paragraph {index} of {body}"))?;
        let (copy, reopened) = Package::open(&bytes)?;
        let again = reopened.snapshot()?;
        let new = again.model().order()[index];
        let (a, b) = (edited.model(), again.model());
        assert_eq!(a.text_formats(id)?, b.text_formats(new)?);
        assert_eq!(a.paragraph_format(id)?, b.paragraph_format(new)?);
        assert_eq!(model_text(a, id)?, model_text(b, new)?);
        assert_eq!(
            a.paragraph_properties(id)?.references,
            b.paragraph_properties(new)?.references
        );
        let undone = doc.undo(edited.version())?;
        let (restored, _) = Package::open(&package.encode(&undone)?)?;
        assert_eq!(package.part(MAIN)?, restored.part(MAIN)?);
        texts.push(markup(&copy, MAIN)?.to_owned());
    }
    texts.pop().ok_or(Error::InvalidPackage)
}

#[test]
fn a_format_over_a_field_reaches_its_marks_and_one_beside_it_does_not() -> Result<()> {
    let body = format!("<w:p>{}{PAGE}{}</w:p>", letter("A"), letter("B"));
    let all = saved(&body, 0, |tx, id| tx.set_text_format(id, 0..3, bold()))?;
    assert_eq!(all.matches("<w:bCs").count(), 7);
    let result = saved(&body, 0, |tx, id| tx.set_text_format(id, 1..2, bold()))?;
    assert_eq!(result.matches("<w:bCs").count(), 5);
    let beside = saved(&body, 0, |tx, id| tx.set_text_format(id, 0..1, bold()))?;
    assert_eq!(beside.matches("<w:bCs").count(), 1);
    assert!(beside.contains(PAGE));
    // A part of a result leaves the marks alone.
    let long = body.replace("<w:t>1</w:t>", "<w:t>12</w:t>");
    let part = saved(&long, 0, |tx, id| tx.set_text_format(id, 0..2, bold()))?;
    assert_eq!(part.matches("<w:bCs").count(), 2);
    let simple = format!(
        r#"<w:p>{}<w:fldSimple w:instr=" PAGE ">{}</w:fldSimple></w:p>"#,
        letter("A"),
        letter("1")
    );
    let all = saved(&simple, 0, |tx, id| tx.set_text_format(id, 0..2, bold()))?;
    assert_eq!(all.matches("<w:bCs").count(), 2);
    Ok(())
}

#[test]
fn paragraphs_with_fields_of_any_kind_take_an_alignment_and_text_in_one_save() -> Result<()> {
    let right = || ParagraphFormat {
        alignment: Some(Alignment::End),
        ..ParagraphFormat::default()
    };
    let unknown = PAGE.replace(" PAGE ", " DOCPROPERTY Title ");
    let (first, last) = PAGE.split_at(PAGE.find("<w:r><w:t>1").unwrap());
    for (body, index) in [
        (format!("<w:p>{}{PAGE}</w:p>", letter("A")), 0),
        (format!("<w:p>{}{unknown}</w:p>", letter("A")), 0),
        (
            format!("<w:p>{}{first}</w:p><w:p>{last}</w:p>", letter("A")),
            0,
        ),
        (
            format!("<w:p>{}{first}</w:p><w:p>{last}</w:p>", letter("A")),
            1,
        ),
    ] {
        let inner = &body["<w:p>".len()..body.find("</w:p>").unwrap()];
        let moved = saved(&body, index, |tx, id| tx.set_paragraph_format(id, right()))?;
        assert!(moved.contains("<w:jc") && moved.contains(inner));
        let typed = saved(&body, index, |tx, id| {
            let end = EditTarget::Object(id).text(tx.model())?.len();
            tx.replace_utf8(EditTarget::Object(id), &[(end..end, "x")])?;
            tx.set_text_format(id, end..end + 1, bold())?;
            tx.set_paragraph_format(id, right())
        })?;
        assert!(typed.contains("<w:jc") && typed.contains("<w:bCs"));
    }
    Ok(())
}
