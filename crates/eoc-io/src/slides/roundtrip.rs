use super::*;
use crate::{DocumentApp, Package};

const PATH: &str = "ppt/slides/slide1.xml";
const RELS: &str = "ppt/slides/_rels/slide1.xml.rels";

fn shape(id: u32, text: &str) -> String {
    format!(
        r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="{id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr>
<p:spPr><a:xfrm><a:off x="{id}" y="0"/><a:ext cx="3" cy="4"/></a:xfrm></p:spPr>
<p:txBody><a:bodyPr/><a:p><a:r><a:t>{text}</a:t></a:r></a:p></p:txBody></p:sp>"#
    )
}

fn input(class: Conformance, shapes: &str, tail: &str) -> Result<Parts> {
    let mut parts = crate::opc::blank(DocumentApp::Show, class)?;
    let a = class.drawing();
    let r = class.rel();
    let slide = parts
        .text(PATH)?
        .replace(
            "<p:sld ",
            &format!(r#"<p:sld xmlns:a="{a}" xmlns:k="{r}" xmlns:mc="{MC}" xmlns:u="urn:1" "#),
        )
        .replace("</p:spTree>", &format!("{shapes}</p:spTree>"))
        .replace("</p:sld>", &format!("{tail}</p:sld>"));
    parts.set(PATH, slide)?;
    Ok(parts)
}

#[test]
fn moved_hidden_shape_and_edited_copy_keep_metadata_and_references() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let first = shape(2, "初版往返校验文本")
            .replace(
                r#"name="2"/>"#,
                r#"name="2" hidden="1" u:n="2"><a:hlinkClick k:id="ext"/></p:cNvPr>"#,
            )
            .replace(
                "</p:sp>",
                r#"<p:extLst><p:ext uri="urn:2"><u:data v="1"/></p:ext></p:extLst></p:sp>"#,
            );
        let second = shape(3, "2");
        let original = format!("{first}{second}{}", shape(4, "3"));
        let target = r#"<p:timing><p:bldLst><p:bldP spid="2" grpId="0"/></p:bldLst></p:timing>"#;
        let mut parts = input(class, &original, target)?;
        parts.set(RELS, parts.text(RELS)?.replace("</Relationships>", &format!(
            r#"<Relationship Id="ext" Type="{}/hyperlink" Target="https://example.invalid/1" TargetMode="External"/></Relationships>"#, class.rel()
        )))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let initial = doc.snapshot()?;
        let ids = initial.model().order();
        let next = doc.edit(initial.version(), |tx| {
            tx.move_to(ids[1], 0)?;
            let copy = tx.duplicate(ids[0])?;
            tx.move_to(copy, 1)?;
            tx.remove(ids[2])?;
            let Object::Drawing(mut drawing) = tx.model().object(copy)?.clone() else {
                unreachable!()
            };
            drawing.shape = Shape::TextBox("修订后往返校验文本".into());
            tx.replace(copy, Object::Drawing(drawing))
        })?;
        let bytes = package.encode(&next)?;
        let output = Parts::read(&bytes)?;
        let copy = first
            .replace(r#"id="2""#, r#"id="5""#)
            .replace("初版往返校验文本", "修订后往返校验文本");
        assert_eq!(
            output.text(PATH)?,
            parts
                .text(PATH)?
                .replace(&original, &format!("{second}{copy}{first}"))
        );
        for name in parts.names().filter(|&name| name != PATH) {
            assert_eq!(output.bytes(name)?, parts.bytes(name)?);
        }
        let loaded = Package::open(&bytes)?.1.snapshot()?;
        assert_eq!(loaded.model().order().len(), 3);
        for (&expected, &id) in next.model().order().iter().zip(loaded.model().order()) {
            assert_eq!(next.model().object(expected)?, loaded.model().object(id)?);
        }
        let undo = doc.undo(next.version())?;
        assert_eq!(
            Parts::read(&package.encode(&undo)?)?.text(PATH)?,
            parts.text(PATH)?
        );
    }
    Ok(())
}

#[test]
fn linked_text_box_delete_keeps_part_and_copy_checks_target() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let linked = shape(2, "1").replace(
            r#"name="2"/>"#,
            r#"name="2"><a:hlinkClick k:id="link"/></p:cNvPr>"#,
        );
        let mut parts = input(class, &format!("{linked}{}", shape(3, "2")), "")?;
        for kind in ["", "missing.xml", "../slideLayouts/slideLayout1.xml"] {
            if !kind.is_empty() {
                let rels = crate::opc::blank(DocumentApp::Show, class)?;
                parts.set(RELS, rels.text(RELS)?.replace("</Relationships>", &format!(
                    r#"<Relationship Id="link" Type="{}/hyperlink" Target="{kind}"/></Relationships>"#, class.rel()
                )))?;
            }
            let bytes = parts.encode()?;
            let (package, doc) = Package::open(&bytes)?;
            let snap = doc.snapshot()?;
            let id = snap.model().order()[0];
            let copied = doc.edit(snap.version(), |tx| tx.duplicate(id).map(|_| ()))?;
            let saved = package.encode(&copied);
            if kind.starts_with("../") {
                assert_eq!(
                    Parts::read(&saved?)?
                        .text(PATH)?
                        .matches("k:id=\"link\"")
                        .count(),
                    2
                );
            } else {
                assert_eq!(saved, Err(Error::Unrepresentable));
            }
            let undo = doc.undo(copied.version())?;
            assert_eq!(
                Parts::read(&package.encode(&undo)?)?.text(PATH)?,
                parts.text(PATH)?
            );
            let deleted = doc.edit(undo.version(), |tx| tx.remove(id).map(|_| ()))?;
            let result = Parts::read(&package.encode(&deleted)?)?;
            assert_eq!(result.text(PATH)?, parts.text(PATH)?.replace(&linked, ""));
            assert_eq!(result.text(RELS)?, parts.text(RELS)?);
        }
    }
    Ok(())
}

#[test]
fn refuse_to_lose_connection_animation_or_unknown_anchors() -> Result<()> {
    let first = shape(2, "1");
    let connection = r#"<p:cxnSp><p:nvCxnSpPr><p:cNvPr id="3" name="3"/><p:cNvCxnSpPr>
<a:stCxn id="2" idx="0"/></p:cNvCxnSpPr><p:nvPr/></p:nvCxnSpPr><p:spPr/></p:cxnSp>"#;
    let animation = r#"<p:timing><p:bldLst><p:bldP spid="2" grpId="0"/></p:bldLst></p:timing>"#;
    for (shapes, tail) in [
        (format!("{first}{connection}"), ""),
        (first.clone(), animation),
        (
            first.clone(),
            r##"<p:extLst><p:ext uri="urn:1"><u:n ref="#2"/></p:ext></p:extLst>"##,
        ),
        (
            format!(
                r#"{first}<mc:AlternateContent><mc:Choice Requires="u"><u:n/></mc:Choice></mc:AlternateContent>"#
            ),
            "",
        ),
        (format!("{first}{first}"), ""),
    ] {
        let parts = input(Conformance::Strict, &shapes, tail)?;
        let book = Opc::open(&parts)?;
        let mut before = Model::default();
        let mut remaining = crate::MAX_EXPANDED_BYTES;
        read(&book, 0..1, &mut before, &mut remaining)?;
        let mut editable = Model::default();
        editable.begin_slide()?;
        for &id in before.order() {
            editable.insert(before.object(id)?.clone())?;
        }
        let doc = eoc_model::Document::new(editable)?;
        let start = doc.snapshot()?;
        let cleared = doc.edit(start.version(), |tx| {
            for &id in start.model().order() {
                tx.remove(id)?;
            }
            Ok(())
        })?;
        assert_eq!(start.model().slides(), cleared.model().slides());
        let mut out = parts.clone();
        assert_eq!(
            write(&book, start.model(), cleared.model(), &mut out),
            Err(Error::Unrepresentable)
        );
        assert_eq!(out.text(PATH)?, parts.text(PATH)?);
    }
    Ok(())
}

#[test]
fn a_deleted_object_takes_its_unknown_markup_with_it() -> Result<()> {
    let (first, second) = (shape(2, "1"), shape(3, "2"));
    let marked = first.replace("<p:sp>", r#"<p:sp u:key="1">"#);
    let parts = input(Conformance::Strict, &format!("{marked}{second}"), "")?;
    let book = Opc::open(&parts)?;
    let mut before = Model::default();
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    read(&book, 0..1, &mut before, &mut remaining)?;
    let doc = eoc_model::Document::new(before)?;
    let start = doc.snapshot()?;
    let gone = start.model().order()[0];
    let left = doc.edit(start.version(), |tx| tx.remove(gone).map(drop))?;
    let mut out = parts.clone();
    write(&book, start.model(), left.model(), &mut out)?;
    assert_eq!(out.text(PATH)?, parts.text(PATH)?.replace(&marked, ""));
    Ok(())
}

#[test]
fn nested_choices_only_decode_diagnose_and_patch_the_active_run() -> Result<()> {
    let active = shape(2, "1").replace(
        "<a:r><a:t>1</a:t></a:r>",
        r#"<mc:AlternateContent><mc:Choice Requires="a"><a:r><a:t>1</a:t></a:r></mc:Choice>
<mc:Fallback><a:r><a:rPr><a:hlinkClick k:id="missing"/></a:rPr><a:t>3</a:t></a:r></mc:Fallback></mc:AlternateContent>"#,
    );
    let inactive = shape(2, "2").replace(
        r#"<p:cNvSpPr txBox="1"/>"#,
        r#"<p:cNvSpPr><a:spLocks noTextEdit="1"/></p:cNvSpPr>"#,
    );
    let choices = format!(
        r#"<mc:AlternateContent><mc:Choice Requires="u">{inactive}</mc:Choice>
<mc:Fallback>{active}</mc:Fallback></mc:AlternateContent>"#
    );
    let parts = input(Conformance::Transitional, &choices, "")?;
    let book = Opc::open(&parts)?;
    let (_, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    assert_eq!(before.model().order().len(), 1);
    assert_eq!(before.model().diagnostics().count(), 0);
    let id = before.model().order()[0];
    assert_eq!(textbox(before.model(), id)?.1, "1");
    let edited = doc.edit(before.version(), |tx| {
        let Object::Drawing(mut drawing) = tx.model().object(id)?.clone() else {
            unreachable!()
        };
        drawing.shape = Shape::TextBox("4".into());
        tx.replace(id, Object::Drawing(drawing))
    })?;
    let mut out = parts.clone();
    write(&book, before.model(), edited.model(), &mut out)?;
    assert_eq!(
        out.text(PATH)?,
        parts.text(PATH)?.replace("<a:t>1</a:t>", "<a:t>4</a:t>")
    );
    let copied = doc.edit(edited.version(), |tx| tx.duplicate(id).map(|_| ()))?;
    assert_eq!(
        write(&book, before.model(), copied.model(), &mut out),
        Err(Error::Unrepresentable)
    );
    Ok(())
}
