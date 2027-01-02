//! Typing and Enter at the edges of changed text and of fields that begin in an earlier paragraph.
use super::ends::{by, deleted, open, run};
use super::*;
use eoc_model::EditTarget;

const BOLD: &str = r#"<w:b/>"#;

fn changed(text: &str, before: &str) -> String {
    let change = format!(
        "<w:rPrChange {}><w:rPr>{before}</w:rPr></w:rPrChange>",
        by("First")
    );
    format!(r#"<w:r><w:rPr>{BOLD}{change}</w:rPr><w:t xml:space="preserve">{text}</w:t></w:r>"#)
}

fn text(model: &Model) -> Result<Vec<String>> {
    let mut all = Vec::new();
    for &id in model.order() {
        all.push(model_text(model, id)?.to_owned());
    }
    Ok(all)
}

/// Saves an edited state and compares everything about its changes with what comes back.
fn same(book: &Package, state: &eoc_model::Snapshot, name: &str) -> Result<String> {
    let saved = book.encode(state);
    let saved = saved.unwrap_or_else(|error| panic!("{name}: {error:?}"));
    let (copy, again) = Package::open(&saved)?;
    let found = again.snapshot()?;
    assert_eq!(text(found.model())?, text(state.model())?, "{name}");
    for (&a, &b) in state.model().order().iter().zip(found.model().order()) {
        let marks = |model: &Model, id| -> Result<Vec<_>> {
            let all = model.revisions(id)?.iter();
            Ok(all
                .map(|r| (r.bytes.clone(), r.end, r.kind.clone()))
                .collect())
        };
        assert_eq!(marks(found.model(), b)?, marks(state.model(), a)?, "{name}");
    }
    Ok(part(&copy, MAIN)?.to_owned())
}

#[test]
fn enter_at_the_end_of_text_with_a_changed_format_is_saved() -> Result<()> {
    for before in ["", "<w:i/>"] {
        let mark = format!(
            "<w:pPr><w:rPr>{BOLD}<w:rPrChange {}><w:rPr>{before}</w:rPr></w:rPrChange></w:rPr></w:pPr>",
            by("First")
        );
        let body = format!(
            "<w:p>{mark}{}{}</w:p><w:p>{}</w:p>",
            changed("AA", before),
            changed("BB", before),
            run("End")
        );
        let (book, doc) = open(&body)?;
        for at in [0, 2, 3, 4] {
            let base = doc.snapshot()?;
            let id = base.model().order()[0];
            let cut = doc.edit(base.version(), |tx| tx.split_paragraph(id, at).map(drop))?;
            same(&book, &cut, &format!("{before} at {at}"))?;
            doc.undo(cut.version())?;
        }
    }
    Ok(())
}

#[test]
fn text_typed_into_a_removed_paragraph_is_saved_behind_the_removed_text() -> Result<()> {
    let mark = format!("<w:pPr><w:rPr><w:del {}/></w:rPr></w:pPr>", by("First"));
    let body = format!(
        "<w:p>{mark}{}</w:p><w:p>{}</w:p>",
        deleted("gone"),
        run("End")
    );
    let (book, doc) = open(&body)?;
    for tracked in [false, true] {
        let base = doc.snapshot()?;
        let id = base.model().order()[0];
        let typed = match tracked {
            true => doc.track_text(base.version(), id, 0..0, "x", AUTHOR, Some(TIME))?,
            false => doc.edit(base.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(id), &[(0..0, "x")])
            })?,
        };
        let xml = same(&book, &typed, &format!("tracked {tracked}"))?;
        let (gone, new) = (xml.find("gone"), xml.find(">x<"));
        assert!(gone.is_some() && gone < new, "{xml}");
        // The new text takes the markup of the text that it follows.
        assert_eq!(xml.matches("shimmer").count(), 3, "{xml}");
        doc.undo(typed.version())?;
    }
    Ok(())
}

#[test]
fn enter_behind_the_end_of_an_earlier_field_leaves_that_end_in_front() -> Result<()> {
    let sign = |kind: &str| format!(r#"<w:r><w:fldChar w:fldCharType="{kind}"/></w:r>"#);
    let code = |text: &str| {
        format!(r#"<w:r><w:instrText xml:space="preserve"> {text} </w:instrText></w:r>"#)
    };
    let page = [
        sign("begin"),
        code("PAGE"),
        sign("separate"),
        run("1"),
        sign("end"),
    ]
    .concat();
    let body = format!(
        "<w:p>{}{}{}{}</w:p><w:p>{}{}{page}{}</w:p>",
        sign("begin"),
        code("QUOTE"),
        sign("separate"),
        run("A"),
        sign("end"),
        run(" / "),
        run(" / ")
    );
    let (book, doc) = open(&body)?;
    for at in [1, 3, 4, 5] {
        let base = doc.snapshot()?;
        let id = base.model().order()[1];
        let cut = doc.edit(base.version(), |tx| tx.split_paragraph(id, at).map(drop));
        let Ok(cut) = cut else {
            panic!("at {at}: {:?}", cut.err());
        };
        let xml = same(&book, &cut, &format!("at {at}"))?;
        assert_eq!(xml.matches(r#"w:fldCharType="end""#).count(), 2, "{xml}");
        doc.undo(cut.version())?;
    }
    Ok(())
}
