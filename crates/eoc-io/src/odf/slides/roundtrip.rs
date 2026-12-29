use super::*;
use crate::odf::{STYLES, XLINK};
use crate::{OdfVersion, Package, Parts};

fn input(version: OdfVersion, pages: &str) -> Result<Parts> {
    let mut parts = crate::odf::blank(DocumentApp::Show, version)?;
    let content = parts
        .text(CONTENT)?
        .replace(
            "<office:presentation>",
            &format!(
                r#"<office:presentation xmlns:u="urn:1" xmlns:x="{XLINK}" xmlns:anim="{ANIM}"
xmlns:smil="urn:oasis:names:tc:opendocument:xmlns:smil-compatible:1.0">"#
            ),
        )
        .replace(blank(), pages);
    parts.set(CONTENT, content)?;
    Ok(parts)
}

fn frame(attrs: &str, value: &str) -> String {
    format!(
        r#"<draw:frame {attrs} svg:width="2cm" svg:height="1cm"><draw:text-box><text:p>{value}</text:p></draw:text-box></draw:frame>"#
    )
}

fn page(name: u32, children: &str) -> String {
    format!(
        r#"<draw:page draw:name="{name}" draw:master-page-name="Default">{children}</draw:page>"#
    )
}

#[test]
fn duplicate_preserves_hidden_layer_and_links_while_reordering_z_indices() -> Result<()> {
    let layer =
        r#"<draw:layer-set><draw:layer draw:name="2" draw:display="none"/></draw:layer-set>"#;
    let first = frame(
        r#"draw:name="eoc1" xml:id="s1" draw:id="s1" draw:layer="2" draw:z-index="10" u:n="2""#,
        "初版往返校验文本",
    )
    .replace("</draw:frame>", r#"<u:data v="1"/></draw:frame>"#);
    let second = frame(r#"xml:id="s2" draw:z-index="20""#, "2");
    let third = frame(r#"xml:id="s3" draw:z-index="30""#, "3");
    let original = format!("{first}{second}{third}");
    let animation = r#"<anim:par smil:targetElement="s1"/>"#;
    let source = page(1, &format!("{layer}{original}{animation}"));
    for version in [
        OdfVersion::V1_2,
        OdfVersion::V1_3,
        OdfVersion::V1_4,
        OdfVersion::V1_4Extended,
    ] {
        let parts = input(version, &source)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let ids = before.model().order();
        let next = doc.edit(before.version(), |tx| {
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
        let out = Parts::read(&bytes)?;
        let duplicate = first
            .replace("s1", "eoc2")
            .replace("eoc1", "eoc2")
            .replace("初版往返校验文本", "修订后往返校验文本")
            .replace(r#"z-index="10""#, r#"z-index="20""#);
        let reordered = format!(
            "{}{duplicate}{}",
            second.replace(r#"z-index="20""#, r#"z-index="10""#),
            first.replace(r#"z-index="10""#, r#"z-index="30""#)
        );
        assert_eq!(
            out.text(CONTENT)?,
            parts.text(CONTENT)?.replace(&original, &reordered)
        );
        for name in [STYLES, crate::odf::INDEX, crate::odf::MIME] {
            assert_eq!(out.bytes(name)?, parts.bytes(name)?);
        }
        let loaded = Package::open(&bytes)?.1.snapshot()?;
        assert_eq!(loaded.model().order().len(), 3);
        for (&a, &b) in next.model().order().iter().zip(loaded.model().order()) {
            assert_eq!(next.model().object(a)?, loaded.model().object(b)?);
        }
    }
    Ok(())
}

#[test]
fn copies_of_anonymous_frames_get_distinct_xml_ids() -> Result<()> {
    let source = frame(r#"svg:x="1cm""#, "1");
    let parts = input(OdfVersion::V1_4, &page(1, &source))?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let before = doc.snapshot()?;
    let first = before.model().order()[0];
    let copies = doc.edit(before.version(), |tx| {
        let second = tx.duplicate(first)?;
        tx.duplicate(second)?;
        Ok(())
    })?;
    let out = Parts::read(&package.encode(&copies)?)?;
    let a = source.replace("<draw:frame ", r#"<draw:frame xml:id="eoc1" "#);
    let b = source.replace("<draw:frame ", r#"<draw:frame xml:id="eoc2" "#);
    assert_eq!(
        out.text(CONTENT)?,
        parts
            .text(CONTENT)?
            .replace(&source, &format!("{source}{a}{b}"))
    );
    Ok(())
}

#[test]
fn deletion_cannot_orphan_references_on_other_pages() -> Result<()> {
    let first = page(1, &frame(r#"xml:id="s1" draw:name="2""#, "1"));
    for edge in [
        r##"<draw:a x:href="#s%31"><draw:rect/></draw:a>"##,
        r#"<draw:connector draw:start-shape="s1"/>"#,
        r#"<anim:par smil:targetElement="s1"/>"#,
        r#"<anim:par smil:begin="s1.click"/>"#,
        r#"<anim:par smil:begin="1s;s1.click+0.5s"/>"#,
        r#"<draw:frame draw:copy-of="2"/>"#,
    ] {
        let source = format!("{first}{}", page(3, edge));
        let parts = input(OdfVersion::V1_3, &source)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let mut editable = Model::default();
        editable.begin_slide()?;
        let id = editable.insert(before.model().object(before.model().order()[0])?.clone())?;
        editable.begin_slide()?;
        let editable = eoc_model::Document::new(editable)?;
        let start = editable.snapshot()?;
        let cleared = editable.edit(start.version(), |tx| tx.remove(id).map(|_| ()))?;
        assert_eq!(start.model().slides(), cleared.model().slides());
        let mut edits = Edits::default();
        let xml = crate::xml::parse(parts.text(CONTENT)?)?;
        let body = super::super::body(xml.root_element(), DocumentApp::Show)?;
        assert_eq!(
            write(body, start.model(), cleared.model(), &mut edits),
            Err(Error::Unrepresentable)
        );
        assert_eq!(package.part(CONTENT)?, parts.bytes(CONTENT)?);
    }
    Ok(())
}

#[test]
fn refuse_cross_page_moves_ambiguous_stacking_or_duplicate_anchors() -> Result<()> {
    let one = frame(r#"xml:id="s1" draw:z-index="2""#, "1");
    let two = frame(r#"xml:id="s2""#, "2");
    for pages in [
        format!("{}{}", page(1, &one), page(2, &two)),
        page(1, &format!("{one}{two}")),
        page(1, &format!("{one}{one}")),
        page(
            1,
            &format!(
                r#"{two}{}<anim:par smil:targetElement="3"/>"#,
                frame(r#"xml:id="s1""#, "1")
            ),
        ),
    ] {
        let parts = input(OdfVersion::V1_4, &pages)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let last = before.model().order()[1];
        let moved = doc.edit(before.version(), |tx| tx.move_to(last, 0))?;
        assert_eq!(package.encode(&moved), Err(Error::Unrepresentable));
        assert_eq!(package.part(CONTENT)?, parts.bytes(CONTENT)?);
    }
    Ok(())
}
