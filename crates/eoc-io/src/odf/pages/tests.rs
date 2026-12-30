use super::*;
use crate::odf::{blank, slides};
use crate::{FileFormat, Input, OdfVersion, Package, textbox};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn page(index: usize) -> String {
    let visible = if index == 3 { "hidden" } else { "visible" };
    format!(
        r#"<draw:page draw:name="p{index}" xml:id="a{index}" draw:id="a{index}" draw:master-page-name="Default" p:visibility="{visible}" draw:nav-order="s{index}">
<draw:frame xml:id="s{index}" svg:width="2cm" svg:height="1cm"><draw:text-box><text:p>{index}</text:p></draw:text-box></draw:frame>
<anim:par smil:targetElement="s{index}" smil:begin="s{index}.click+0.2s"/>
<p:notes><draw:frame><draw:image x:href="Pictures/1.svg"/></draw:frame><u:v u:n="{index}"/></p:notes>
</draw:page>"#
    )
}

fn input(version: OdfVersion, tail: &str) -> Result<Parts> {
    let mut parts = blank(DocumentApp::Show, version)?;
    let content = parts.text(CONTENT)?.replace(
        "<office:presentation>",
        &format!(r#"<office:presentation xmlns:p="{PRESENTATION}" xmlns:x="{XLINK}" xmlns:smil="{SMIL}" xmlns:u="urn:1" xmlns:anim="urn:oasis:names:tc:opendocument:xmlns:animation:1.0">"#),
    ).replace(slides::blank(), &format!("{}<!--1-->{}{}{}", page(1), page(2), page(3), tail));
    parts.set(CONTENT, content)?;
    let manifest = parts.text(INDEX)?.replace(
        "</manifest:manifest>",
        r#"<manifest:file-entry manifest:full-path="Pictures/1.svg" manifest:media-type="image/svg+xml"/></manifest:manifest>"#,
    );
    parts.set(INDEX, manifest)?;
    parts.add(
        "Pictures/1.svg",
        r#"<svg xmlns="http://www.w3.org/2000/svg"/>"#.into(),
    )?;
    Ok(parts)
}

fn check_output(parts: &Parts, bytes: &[u8], version: OdfVersion, order: &[usize]) -> Result<()> {
    let out = Parts::read(bytes)?;
    assert!(parts.names().eq(out.names()));
    for part in parts.names().filter(|name| *name != CONTENT) {
        assert_eq!(parts.bytes(part)?, out.bytes(part)?);
    }
    let original = format!("{}<!--1-->{}{}", page(1), page(2), page(3));
    let mut expected = page(order[0]);
    expected.push_str("<!--1-->");
    for &index in &order[1..] {
        expected.push_str(&page(index));
    }
    assert_eq!(
        out.text(CONTENT)?,
        parts.text(CONTENT)?.replace(&original, &expected)
    );
    let (package, doc) = Package::open(bytes)?;
    assert_eq!(package.input(), Input::Document(FileFormat::Odp(version)));
    let loaded = doc.snapshot()?;
    let model = loaded.model();
    assert_eq!(model.slides().len(), order.len());
    assert_eq!(model.order().len(), order.len());
    for (slot, &id) in model.order().iter().enumerate() {
        assert_eq!(model.slide_of(id)?, Some(model.slides()[slot]));
        assert_eq!(textbox(model, id)?.1, order[slot].to_string());
    }
    Ok(())
}

#[test]
fn whole_pages_follow_slide_identity_through_move_delete_and_undo() -> Result<()> {
    let settings = r##"<p:settings p:show="m"><p:show p:name="m" p:pages="p3,p1"/></p:settings><u:data x:href="#p%31"/>"##;
    for version in VERSIONS {
        let parts = input(version, settings)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let ids = before.model().slides();
        let moved = doc.edit(before.version(), |tx| tx.move_slide(ids[2], 0))?;
        check_output(&parts, &package.encode(&moved)?, version, &[3, 1, 2])?;
        let removed = doc.edit(moved.version(), |tx| tx.remove_slide(ids[1]))?;
        check_output(&parts, &package.encode(&removed)?, version, &[3, 1])?;
        let restored = doc.undo(removed.version())?;
        check_output(&parts, &package.encode(&restored)?, version, &[3, 1, 2])?;
        let referenced = doc.edit(restored.version(), |tx| tx.remove_slide(ids[2]))?;
        let encoded = package.encode(&referenced)?;
        let out = Parts::read(&encoded)?;
        assert!(
            out.text(CONTENT)?
                .contains(r#"<p:show p:name="m" p:pages="p1"/>"#)
        );
        let (_, reopened) = Package::open(&encoded)?;
        let snapshot = reopened.snapshot()?;
        let model = snapshot.model();
        assert_eq!(model.slides().len(), 2);
        assert_eq!(
            model.custom_shows(),
            &[eoc_model::CustomShow {
                name: "m".into(),
                slides: vec![model.slides()[0]],
            }]
        );
        check_output(&parts, &package.encode(&before)?, version, &[1, 2, 3])?;
    }
    Ok(())
}

fn refuses(parts: &mut Parts, indices: &[usize], error: Error) {
    let before = parts.clone();
    assert_eq!(reorder(parts, indices), Err(error));
    assert!(before.names().eq(parts.names()));
    assert!(before.names().all(|name| before.unchanged(parts, name)));
    assert_eq!(before.comment(), parts.comment());
}

#[test]
fn page_and_shape_edges_are_checked_before_publishing() -> Result<()> {
    for version in VERSIONS {
        for tail in [
            r#"<p:settings p:start-page="p2"/>"#,
            r#"<p:settings><p:show p:name="m" p:pages="p1, p2"/></p:settings>"#,
            r##"<draw:a x:href="#p%32"/>"##,
            r#"<u:n x:href="./content.xml#s2"/>"#,
            r#"<anim:par smil:begin="0.3s;s2.click"/>"#,
            r#"<anim:par smil:targetElement="s2"/>"#,
            r#"<draw:connector draw:end-shape="s2"/>"#,
            r#"<u:n u:idref="a2"/>"#,
            r#"<draw:page-thumbnail draw:page-number="2"/>"#,
        ] {
            refuses(&mut input(version, tail)?, &[2, 0], Error::Unrepresentable);
        }
        let mut parts = input(version, "")?;
        parts.add(
            "manifest.rdf",
            format!(
                r#"<r:RDF xmlns:r="{RDF}"><r:Description r:about="content.xml#p%32"/></r:RDF>"#
            ),
        )?;
        refuses(&mut parts, &[0, 2], Error::Unrepresentable);
    }
    Ok(())
}

#[test]
fn invalid_positions_and_ambiguous_anchors_do_not_mutate_parts() -> Result<()> {
    let mut parts = input(OdfVersion::V1_3, "")?;
    for indices in [&[][..], &[1, 1], &[3], &[usize::MAX]] {
        refuses(&mut parts, indices, Error::InvalidSlideIndex);
    }
    for (old, new) in [
        (r#"draw:name="p2""#, r#"draw:name="p1""#),
        (r#"xml:id="s2""#, r#"xml:id="s1""#),
        (r#"draw:id="a2""#, r#"draw:id="a3""#),
        (
            "<text:p>1</text:p>",
            r#"<text:p><text:bookmark-start text:name="b"/>1</text:p>"#,
        ),
    ] {
        let mut broken = parts.clone();
        broken.set(CONTENT, parts.text(CONTENT)?.replace(old, new))?;
        refuses(&mut broken, &[2, 0], Error::Unrepresentable);
    }
    Ok(())
}
