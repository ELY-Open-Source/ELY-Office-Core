use super::*;
use crate::{Conformance, Package, opc, textbox};

const MAIN: &str = "ppt/presentation.xml";
const FIRST: &str = "ppt/slides/slide1.xml";
const SECOND: &str = "ppt/slides/b.xml";
const MAIN_RELS: &str = "ppt/_rels/presentation.xml.rels";
const OTHER: &str = r#"<p:sldId id="257" r:id="s2" xmlns:x="urn:x" x:k="2"/>"#;

fn deck(class: Conformance) -> Result<Parts> {
    let mut parts = opc::blank(DocumentApp::Show, class)?;
    let rel = class.rel();
    let drawing = class.drawing();
    parts.set(
        MAIN,
        parts
            .text(MAIN)?
            .replace("</p:sldIdLst>", &format!("<!--1-->{OTHER}</p:sldIdLst>")),
    )?;
    parts.set(
        MAIN_RELS,
        parts.text(MAIN_RELS)?.replace(
            "</Relationships>",
            &format!(r#"<Relationship Id="s2" Type="{rel}/slide" Target="slides/b.xml"/></Relationships>"#),
        ),
    )?;
    let second_rels = relationship::path(SECOND);
    let first_rels = relationship::path(FIRST);
    parts.add(&second_rels, parts.text(&first_rels)?.into())?;
    let declarations = format!(
        "{}{}{}</Types>",
        opc::override_xml(SECOND, SLIDE)?,
        opc::override_xml(&second_rels, RELS)?,
        opc::override_xml("x.xml", "application/xml")?,
    );
    parts.set(TYPES, parts.text(TYPES)?.replace("</Types>", &declarations))?;
    parts.add("x.xml", "<x/>".into())?;
    let first = parts.text(FIRST)?.replace(
        "</p:spTree>",
        &format!(
            r#"<p:sp xmlns:a="{drawing}"><p:nvSpPr><p:cNvPr id="2" name=""/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>
            <p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1" cy="1"/></a:xfrm></p:spPr>
            <p:txBody><a:bodyPr/><a:p><a:r><a:t>1</a:t></a:r></a:p></p:txBody></p:sp></p:spTree>"#
        ),
    );
    let second = first
        .replace("<p:sld ", r#"<p:sld show="0" "#)
        .replace(">1</a:t>", ">2</a:t>");
    parts.set(FIRST, first)?;
    parts.add(SECOND, second)?;
    parts.set_comment(vec![1, 2])?;
    Ok(parts)
}

fn reopen(parts: &Parts, expected: &[&str]) -> Result<()> {
    let bytes = parts.encode()?;
    let (_, doc) = Package::open(&bytes)?;
    let snapshot = doc.snapshot()?;
    let model = snapshot.model();
    assert_eq!(model.slides().len(), expected.len());
    assert_eq!(model.order().len(), expected.len());
    for (index, &object) in model.order().iter().enumerate() {
        assert_eq!(model.slide_of(object)?, Some(model.slides()[index]));
        assert_eq!(textbox(model, object)?.1, expected[index]);
    }
    let copy = Parts::read(&bytes)?;
    assert_eq!(copy.comment(), parts.comment());
    assert!(copy.names().eq(parts.names()));
    for name in parts.names() {
        assert_eq!(copy.bytes(name)?, parts.bytes(name)?);
    }
    Ok(())
}

#[test]
fn reorder_then_delete_removes_only_the_selected_slide_and_its_records() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut parts = deck(class)?;
        let before = parts.clone();
        reorder(&mut parts, &[1, 0])?;
        let first = r#"<p:sldId id="256" r:id="rId2"/>"#;
        assert_eq!(
            parts.text(MAIN)?,
            before.text(MAIN)?.replace(
                &format!("{first}<!--1-->{OTHER}"),
                &format!("{OTHER}<!--1-->{first}")
            )
        );
        assert!(
            before
                .names()
                .all(|name| name == MAIN || before.unchanged(&parts, name))
        );
        assert!(parts.text(SECOND)?.contains(r#"show="0""#));
        reopen(&parts, &["2", "1"])?;
        reorder(&mut parts, &[1])?;
        reopen(&parts, &["1"])?;
        let rels = relationship::path(SECOND);
        for path in [SECOND, rels.as_str()] {
            assert!(!parts.contains(path));
            assert!(!parts.text(TYPES)?.contains(path));
        }
        assert!(!parts.text(MAIN_RELS)?.contains("s2"));
        assert!(parts.text(MAIN)?.contains(&format!("<!--1-->{first}")));
        assert_eq!(parts.comment(), before.comment());
        for path in before.names() {
            if ![SECOND, rels.as_str(), MAIN, MAIN_RELS, TYPES].contains(&path) {
                assert!(before.unchanged(&parts, path));
            }
        }
    }
    Ok(())
}

fn rejected(parts: &mut Parts, order: &[usize], error: Error) {
    let before = parts.clone();
    assert_eq!(reorder(parts, order), Err(error));
    assert!(before.names().eq(parts.names()));
    assert!(before.names().all(|name| before.unchanged(parts, name)));
    assert_eq!(before.comment(), parts.comment());
}

#[test]
fn referenced_pages_cannot_be_deleted() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut parts = deck(class)?;
        let rel = class.rel();
        let links = relationship::path(FIRST);
        parts.set(
            &links,
            parts.text(&links)?.replace(
                "</Relationships>",
                &format!(
                    r#"<Relationship Id="s" Type="{rel}/slide" Target="./b.xml"/></Relationships>"#
                ),
            ),
        )?;
        rejected(&mut parts, &[0], Error::Unrepresentable);
        reorder(&mut parts, &[1, 0])?;
        reopen(&parts, &["2", "1"])?;
        let mut parts = deck(class)?;
        parts.set(
            MAIN,
            parts.text(MAIN)?.replace(
                "</p:presentation>",
                r#"<p:custShowLst><p:custShow name="1" id="1"><p:sldLst><p:sld r:id="s2"/></p:sldLst></p:custShow></p:custShowLst></p:presentation>"#,
            ),
        )?;
        rejected(&mut parts, &[0], Error::Unrepresentable);
        let mut parts = deck(class)?;
        parts.set(
            MAIN,
            parts.text(MAIN)?.replace(
                "</p:presentation>",
                r#"<p:extLst><p:ext uri="1"><x:sectionLst xmlns:x="urn:x"><x:sldId id="257"/></x:sectionLst></p:ext></p:extLst></p:presentation>"#,
            ),
        )?;
        rejected(&mut parts, &[1, 0], Error::Unrepresentable);
        rejected(&mut parts, &[0], Error::Unrepresentable);
    }
    Ok(())
}

#[test]
fn invalid_indices_and_conflicting_identifiers_are_atomic() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut parts = deck(class)?;
        for indices in [&[][..], &[1, 1], &[2], &[usize::MAX]] {
            rejected(&mut parts, indices, Error::InvalidSlideIndex);
        }
        for (path, from, to) in [
            (MAIN, "257", "0256"),
            (MAIN, "s2", "rId2"),
            (MAIN_RELS, "s2", "rId2"),
            (MAIN_RELS, "slides/b.xml", "slides/slide1.xml"),
            (TYPES, SLIDE, "application/xml"),
        ] {
            let mut invalid = parts.clone();
            invalid.set(path, parts.text(path)?.replace(from, to))?;
            rejected(&mut invalid, &[0], Error::InvalidPackage);
        }
    }
    Ok(())
}
