use super::*;
use crate::opc::{self, TYPES, relationship, table};
use crate::{Conformance, DocumentApp};

fn source(class: Conformance) -> Result<Parts> {
    let base = opc::blank(DocumentApp::Table, class)?;
    let book = Opc::open(&base)?;
    let mut out = base.clone();
    let ns = class.sheet();
    let data = format!(
        "<?xml version=\"1.0\"?>\n<!--1-->\n<x:calcChain xmlns:x=\"{ns}\"><x:c i=\"1\" r=\"A1\"/></x:calcChain>"
    );
    opc::attach_part(
        &book,
        &mut out,
        book.main,
        "calcChain",
        "xml",
        &table::content("calcChain"),
        data.into_bytes(),
    )?;
    Ok(out)
}

fn immutable(book: &Opc<'_>, mut candidate: Parts) {
    let original = candidate.clone();
    assert_eq!(discard(book, &mut candidate), Err(Error::Unrepresentable));
    assert!(candidate.names().eq(original.names()));
    for path in original.names() {
        assert!(original.unchanged(&candidate, path), "{path}");
    }
}

#[test]
fn staged_replacements_and_new_consumers_are_checked_before_removing_anything() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let input = source(class)?;
        let book = Opc::open(&input)?;
        let path = book.single_related(book.main, "calcChain")?.unwrap();
        let links = relationship::path(book.main);
        let mut replacement = input.clone();
        replacement.set(&path, input.text(&path)?.replace("A1", "B1"))?;
        immutable(&book, replacement);
        let mut alias = input.clone();
        let node = format!(r#"<Relationship Id="rId90" Type="urn:eoc" Target="/{path}"/>"#);
        alias.set(
            &links,
            input
                .text(&links)?
                .replace("</Relationships>", &format!("{node}</Relationships>")),
        )?;
        immutable(&book, alias);
        let mut altered = input.clone();
        altered.set(
            TYPES,
            input
                .text(TYPES)?
                .replace(&table::content("calcChain"), "application/xml"),
        )?;
        immutable(&book, altered);

        let mut output = input.clone();
        discard(&book, &mut output)?;
        assert!(!output.contains(&path));
        let next = Opc::open(&output)?;
        assert_eq!(next.single_related(book.main, "calcChain")?, None);
        let baseline = opc::blank(DocumentApp::Table, class)?;
        for name in [TYPES, &links, book.main] {
            assert_eq!(output.text(name)?, baseline.text(name)?);
        }
    }
    Ok(())
}
