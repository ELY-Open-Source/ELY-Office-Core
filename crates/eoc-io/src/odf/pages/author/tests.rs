use super::*;
use crate::odf::MANIFEST;
use crate::{OdfVersion, Package, textbox};
use eoc_model::{Drawing, Object, Shape, SlideSection};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn sample(version: OdfVersion) -> Result<Parts> {
    let mut parts = crate::odf::blank(DocumentApp::Show, version)?;
    let mut pages = String::new();
    for i in 1..=3 {
        let object = format!(
            r#"<draw:frame xml:id="s{i}" svg:width="1cm" svg:height="2cm"><draw:text-box><text:p>{i}</text:p></draw:text-box></draw:frame>"#
        );
        let frame = if i == 1 {
            format!(r##"<draw:a x:href="#p%203" x:type="simple">{object}</draw:a>"##)
        } else {
            object
        };
        pages.push_str(&format!(r#"<draw:page draw:name="p {i}" draw:style-name="dp1" draw:master-page-name="Default" xml:id="a{i}" draw:id="a{i}" draw:nav-order="s{i}">
{frame}<anim:par smil:targetElement="s{i}" smil:begin="s{i}.click+0.2s"/>
<p:notes><u:v u:n="{i}"/></p:notes></draw:page>"#));
    }
    let content = parts.text(CONTENT)?.replace(
        "<office:body>",
        &format!(r#"<office:automatic-styles xmlns:s="{STYLE}" xmlns:p="{PRESENTATION}" xmlns:u="urn:1">
<s:style s:name="dp1" s:family="drawing-page"><s:drawing-page-properties u:k="1" p:visibility="hidden"/></s:style>
</office:automatic-styles><office:body>"#),
    ).replace(
        "<office:presentation>",
        &format!(r#"<office:presentation xmlns:p="{PRESENTATION}" xmlns:x="{XLINK}" xmlns:u="urn:1" xmlns:smil="{SMIL}" xmlns:anim="urn:oasis:names:tc:opendocument:xmlns:animation:1.0">"#),
    ).replace(slides::blank(), &format!(r#"{pages}<p:settings p:show="m" u:v="1"><p:show p:name="m" u:k="2" p:pages="p 3,p 1"/></p:settings>"#));
    parts.set(CONTENT, content)?;
    Ok(parts)
}

#[test]
fn a_shared_layout_and_visibility_are_edited_without_overwriting_the_originals() -> Result<()> {
    for version in VERSIONS {
        let parts = sample(version)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let model = start.model();
        let ids = model.slides();
        assert_eq!(
            model.slide_size(),
            Some(SlideSize {
                width_emu: 9_144_000,
                height_emu: 6_858_000
            })
        );
        assert!(model.slide_hidden(ids[0])?);
        assert_eq!(model.slide_link(model.order()[0])?, Some(ids[2]));
        assert_eq!(model.custom_shows()[0].slides, [ids[2], ids[0]]);
        let portrait = SlideSize {
            width_emu: 6_858_001,
            height_emu: 9_144_003,
        };
        let edited = doc.edit(start.version(), |tx| {
            tx.set_slide_size(portrait)?;
            tx.set_slide_hidden(ids[1], false)?;
            tx.set_custom_shows(vec![CustomShow {
                name: "m".into(),
                slides: vec![ids[1], ids[2], ids[1]],
            }])?;
            tx.set_slide_link(model.order()[0], Some(ids[1]))?;
            tx.move_slide(ids[2], 0)
        })?;
        let bytes = package.encode(&edited)?;
        let out = Parts::read(&bytes)?;
        let styles = out.text(STYLES)?;
        assert!(styles.contains(r#"style:print-orientation="portrait""#));
        assert!(styles.contains(r#"style:print-orientation="landscape""#));
        let content = out.text(CONTENT)?;
        assert_eq!(content.matches(r#"u:k="1""#).count(), 2);
        assert!(content.contains(r#"u:k="2" p:pages="p 2,p 3,p 2""#));
        assert!(content.contains(r##"x:href="#p%202""##));
        let (_, reopened) = Package::open(&bytes)?;
        let final_state = reopened.snapshot()?;
        let current = final_state.model();
        assert_eq!(current.slide_size(), Some(portrait));
        let pages = current.slides();
        assert!(current.slide_hidden(pages[0])?);
        assert!(current.slide_hidden(pages[1])?);
        assert!(!current.slide_hidden(pages[2])?);
        assert_eq!(current.slide_link(current.order()[1])?, Some(pages[2]));
        assert_eq!(
            current.custom_shows()[0].slides,
            [pages[2], pages[0], pages[2]]
        );
        let undo = doc.undo(edited.version())?;
        assert_eq!(undo.content_id(), start.content_id());
        assert_eq!(
            Parts::read(&package.encode(&undo)?)?.text(CONTENT)?,
            parts.text(CONTENT)?
        );
    }
    Ok(())
}

#[test]
fn the_deck_number_survives_reordering_pages_with_different_master_numbers() -> Result<()> {
    for version in VERSIONS {
        for (original, other, expected) in [
            ("17", "continue", 17),
            ("17", "29", 17),
            ("17", "", 17),
            ("continue", "29", 1),
            ("continue", "1", 1),
        ] {
            let mut parts = crate::odf::blank(DocumentApp::Show, version)?;
            let content = parts.text(CONTENT)?.replace(
                "</office:presentation>",
                r#"<draw:page draw:name="Slide 2" draw:master-page-name="Other"/></office:presentation>"#,
            );
            parts.set(CONTENT, content)?;
            let other_number = if other.is_empty() {
                String::new()
            } else {
                format!(r#" style:first-page-number="{other}""#)
            };
            let styles = parts.text(STYLES)?
                .replace(
                    "<style:page-layout-properties ",
                    &format!(r#"<style:page-layout-properties style:first-page-number="{original}" "#),
                )
                .replace(
                    "</office:automatic-styles>",
                    &format!(r#"<style:page-layout style:name="second"><style:page-layout-properties xmlns:fo="{FO}" fo:page-width="25.4cm" fo:page-height="19.05cm"{other_number}/></style:page-layout></office:automatic-styles>"#),
                )
                .replace(
                    "</office:master-styles>",
                    r#"<style:master-page style:name="Other" style:page-layout-name="second"/></office:master-styles>"#,
                );
            parts.set(STYLES, styles)?;
            let mut bytes = parts.encode()?;
            for first_master in ["Other", "Default"] {
                let (package, doc) = Package::open(&bytes)?;
                let start = doc.snapshot()?;
                let [a, b] = *start.model().slides() else {
                    panic!()
                };
                assert_eq!(start.model().slide_setup().first_number, expected);
                let moved = doc.edit(start.version(), |tx| tx.move_slide(b, 0))?;
                assert_eq!(moved.model().slides(), &[b, a]);
                bytes = package.encode(&moved)?;
                let out = Parts::read(&bytes)?;
                let written = out.text(STYLES)?;
                assert!(written.contains(r#"style:name="Default" style:page-layout-name="pm1""#));
                assert!(written.contains(&format!(r#"style:first-page-number="{original}""#)));
                if first_master == "Default" || other == "1" {
                    assert_eq!(written, parts.text(STYLES)?);
                }
                let reopened = Package::open(&bytes)?.1.snapshot()?;
                let model = reopened.model();
                let [first, second] = *model.slides() else {
                    panic!()
                };
                assert_eq!(
                    model.page_design(first)?.layout.as_deref(),
                    Some(first_master)
                );
                assert_eq!(model.slide_setup().first_number, expected);
                assert_eq!(model.slide_number(first)?, i64::from(expected));
                assert_eq!(model.slide_number(second)?, i64::from(expected) + 1);
                assert_eq!(model.slide_size(), start.model().slide_size());
                parts = out;
            }
        }
    }
    Ok(())
}

#[test]
fn new_and_copied_pages_get_new_identifiers_and_rebound_local_actions() -> Result<()> {
    for version in VERSIONS {
        let parts = sample(version)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let original = start.model().slides()[0];
        let source_frame = start.model().order()[0];
        let updated = doc.edit(start.version(), |tx| {
            let dest = tx.duplicate_slide(original)?;
            let copy_id = tx.model().page_objects()?[&dest][0];
            tx.set_slide_link(copy_id, Some(dest))?;
            tx.set_slide_link(source_frame, None)?;
            let inserted = tx.insert_slide(0)?;
            let new_box = tx.insert_on_slide(
                inserted,
                Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 360_000,
                    height_emu: 360_000,
                    shape: Shape::TextBox("27".into()),
                },
            )?;
            tx.set_slide_link(new_box, Some(original))?;
            tx.move_slide(dest, 1)?;
            tx.set_custom_shows(vec![CustomShow {
                name: "m".into(),
                slides: vec![dest, inserted],
            }])
        })?;
        let encoded = package.encode(&updated)?;
        let out = Parts::read(&encoded)?;
        let tree = parse(out.text(CONTENT)?)?;
        let root = body(tree.root_element(), DocumentApp::Show)?;
        let pages = units(root, DocumentApp::Show).collect::<Vec<_>>();
        assert_eq!(pages.len(), 5);
        let first_copy = pages[1];
        assert_ne!(first_copy.attribute((DRAW, "name")), Some("p 1"));
        assert_ne!(first_copy.attribute((XML, "id")), Some("a1"));
        assert_eq!(
            first_copy.attribute((XML, "id")),
            first_copy.attribute((DRAW, "id"))
        );
        let frame = first_copy
            .descendants()
            .find(|n| n.has_tag_name((DRAW, "frame")))
            .ok_or(Error::InvalidXml)?;
        let key = frame.attribute((XML, "id")).ok_or(Error::InvalidXml)?;
        assert_ne!(key, "s1");
        assert_eq!(first_copy.attribute((DRAW, "nav-order")), Some(key));
        let timing = first_copy
            .children()
            .find(|n| n.has_attribute((SMIL, "begin")))
            .ok_or(Error::InvalidXml)?;
        assert_eq!(timing.attribute((SMIL, "targetElement")), Some(key));
        assert_eq!(
            timing.attribute((SMIL, "begin")).unwrap(),
            format!("{key}.click+0.2s")
        );
        assert_eq!(out.text(CONTENT)?.matches(r#"<u:v u:n="1"/>"#).count(), 2);
        let (reopened, document) = Package::open(&encoded)?;
        let state = document.snapshot()?;
        let model = state.model();
        let ids = model.slides();
        assert_eq!(textbox(model, model.order()[0])?.1, "27");
        assert_eq!(model.slide_link(model.order()[0])?, Some(ids[2]));
        assert_eq!(model.slide_link(model.order()[1])?, Some(ids[1]));
        assert_eq!(model.slide_link(model.order()[2])?, None);
        assert_eq!(model.custom_shows()[0].slides, [ids[1], ids[0]]);
        let next = document.edit(state.version(), |tx| {
            tx.set_slide_link(model.order()[0], None)?;
            tx.remove_slide(ids[2])?;
            tx.move_slide(ids[1], 0)
        })?;
        let (_, final_doc) = Package::open(&reopened.encode(&next)?)?;
        let current = final_doc.snapshot()?;
        let model = current.model();
        assert_eq!(model.slides().len(), 4);
        assert_eq!(model.slide_link(model.order()[0])?, Some(model.slides()[0]));
        assert_eq!(model.custom_shows()[0].slides, model.slides()[..2]);
    }
    Ok(())
}

#[test]
fn late_navigation_binds_the_first_batch_to_the_final_page_and_preserves_event_actions()
-> Result<()> {
    for version in VERSIONS {
        let mut parts = sample(version)?;
        let start = r##"<draw:a x:href="#p%203" x:type="simple">"##;
        let content = parts.text(CONTENT)?.replace(start, "").replace("</draw:a>", "")
            .replace(r#"xml:id="s1" svg:width="1cm" svg:height="2cm">"#,
                r##"xml:id="s1" svg:width="1cm" svg:height="2cm"><office:event-listeners><p:event-listener p:action="show" x:href="#p%203"/></office:event-listeners>"##);
        parts.set(CONTENT, content)?;
        let (mut package, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
        let first = doc.snapshot()?;
        let object = first.model().order()[0];
        assert!(first.model().slide_hidden(first.model().slides()[0])?);
        assert!(first.model().custom_shows().is_empty());
        assert_eq!(first.model().slide_link(object)?, None);
        while let Some(batch) = package.prepare_load(1)? {
            package.publish_load(&doc, batch)?;
        }
        let loaded = doc.snapshot()?;
        let ids = loaded.model().slides();
        assert_eq!(loaded.model().slide_link(object)?, Some(ids[2]));
        assert_eq!(loaded.model().custom_shows()[0].slides, [ids[2], ids[0]]);
        let edit = doc.edit(loaded.version(), |tx| {
            tx.set_slide_link(object, Some(ids[1]))
        })?;
        let out = Parts::read(&package.encode(&edit)?)?;
        assert!(
            out.text(CONTENT)?
                .contains(r##"<p:event-listener p:action="show" x:href="#p%202"/>"##)
        );
        assert_eq!(first.model().slide_link(object)?, None);
    }
    Ok(())
}

#[test]
fn unsupported_sections_and_dangling_foreign_references_do_not_publish_partial_changes()
-> Result<()> {
    let mut parts = sample(OdfVersion::V1_4)?;
    let content = parts.text(CONTENT)?.replace(
        "</office:presentation>",
        r##"<u:v x:href="#p%202"/></office:presentation>"##,
    );
    parts.set(CONTENT, content)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let start = doc.snapshot()?;
    let ids = start.model().slides();
    let with_section = doc.edit(start.version(), |tx| {
        tx.set_slide_sections(vec![SlideSection {
            name: "1".into(),
            first: ids[0],
        }])
    })?;
    assert_eq!(package.encode(&with_section), Err(Error::Unrepresentable));
    let restored = doc.undo(with_section.version())?;
    let removed = doc.edit(restored.version(), |tx| {
        tx.set_slide_hidden(ids[0], false)?;
        tx.remove_slide(ids[1])
    })?;
    assert_eq!(package.encode(&removed), Err(Error::Unrepresentable));
    assert_eq!(
        Parts::read(&package.encode(&start)?)?.text(CONTENT)?,
        parts.text(CONTENT)?
    );
    assert!(matches!(
        start.model().object(start.model().order()[0])?,
        Object::Drawing(_)
    ));
    Ok(())
}

#[test]
fn shared_guides_use_native_view_settings_preserve_points_and_survive_paging() -> Result<()> {
    use eoc_model::SlideGuide::{Horizontal, Vertical};
    for version in VERSIONS {
        let (package, doc) = Package::create(crate::FileFormat::Odp(version))?;
        let start = doc.snapshot()?;
        let first = start.model().slides()[0];
        let initial = doc.edit(start.version(), |tx| {
            tx.set_slide_guides(first, vec![Vertical(7939 * 360), Horizontal(1139 * 360)])?;
            tx.duplicate_slide(first)?;
            Ok(())
        })?;
        let mut parts = Parts::read(&package.encode(&initial)?)?;
        let manifest = parse(parts.text(INDEX)?)?;
        let entry = crate::odf::manifest_entry(manifest.root_element(), "settings.xml")?;
        assert_eq!(entry.attribute((MANIFEST, "media-type")), Some("text/xml"));
        let settings = parts.text("settings.xml")?;
        assert!(
            settings.contains(r#"config:name="SnapLinesDrawing" config:type="string">V7939H1139<"#)
        );
        let notes = r#"<config:config-item config:name="SnapLinesNotes" config:type="string">H1V2</config:config-item>"#;
        let settings = settings
            .replace("V7939H1139", "V+7939P0001,-2H-1139")
            .replace(
                "</config:config-item-map-entry>",
                &format!("{notes}</config:config-item-map-entry>"),
            )
            .replace("xmlns:ooo=", "xmlns:o1=")
            .replace("ooo:view-settings", "o1:view-settings");
        parts.set("settings.xml", settings.clone())?;
        let (mut package, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
        let start = doc.snapshot()?;
        let original = [Vertical(7939 * 360), Horizontal(-1139 * 360)];
        assert_eq!(
            start.model().slide_guides(start.model().slides()[0])?,
            original
        );
        let batch = package.prepare_load(1)?.unwrap();
        package.publish_load(&doc, batch)?;
        let loaded = doc.snapshot()?;
        let [a, b] = loaded.model().slides()[..] else {
            unreachable!()
        };
        assert_eq!(loaded.model().slide_guides(b)?, original);
        let moved = doc.edit(loaded.version(), |tx| {
            for slide in [a, b] {
                tx.move_slide_guide(slide, 1, -360)?;
                tx.add_slide_guide(slide, Vertical(0))?;
            }
            let added = tx.insert_slide(1)?;
            assert_eq!(tx.model().slide_guides(added)?, tx.model().slide_guides(a)?);
            tx.move_slide(b, 0)
        })?;
        let bytes = package.encode(&moved)?;
        let out = Parts::read(&bytes)?;
        assert_eq!(
            out.text("settings.xml")?,
            settings.replace("H-1139", "H-1V0")
        );
        let (package, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        assert_eq!(state.model().slides().len(), 3);
        for &slide in state.model().slides() {
            assert_eq!(
                state.model().slide_guides(slide)?,
                [Vertical(7939 * 360), Horizontal(-360), Vertical(0)]
            );
        }
        let cleared = doc.edit(state.version(), |tx| {
            for &page in state.model().slides() {
                tx.set_slide_guides(page, vec![])?;
            }
            Ok(())
        })?;
        let saved = Parts::read(&package.encode(&cleared)?)?;
        assert_eq!(
            saved.text("settings.xml")?,
            settings.replace("V+7939P0001,-2H-1139", "P0001,-2")
        );
        assert_eq!(
            start.model().slide_guides(start.model().slides()[0])?,
            original
        );
    }
    Ok(())
}

#[test]
fn per_slide_or_fractional_guides_do_not_change_the_package() -> Result<()> {
    use eoc_model::SlideGuide::{Horizontal, Vertical};
    let (package, doc) = Package::create(crate::FileFormat::Odp(OdfVersion::V1_4))?;
    let initial = doc.snapshot()?;
    let slide = initial.model().slides()[0];
    let edits = doc.edit(initial.version(), |tx| {
        tx.set_slide_guides(slide, vec![Horizontal(1)])
    })?;
    assert_eq!(package.encode(&edits), Err(Error::Unrepresentable));
    let undo = doc.undo(edits.version())?;
    let edited = doc.edit(undo.version(), |tx| {
        let copy = tx.duplicate_slide(slide)?;
        tx.set_slide_guides(copy, vec![Vertical(360)])
    })?;
    assert_eq!(package.encode(&edited), Err(Error::Unrepresentable));
    let reverted = doc.undo(edited.version())?;
    assert_eq!(reverted.content_id(), initial.content_id());
    assert!(!Parts::read(&package.encode(&reverted)?)?.contains("settings.xml"));
    Ok(())
}

#[test]
fn unknown_snap_types_and_multiple_views_are_preserved_until_a_conflicting_edit() -> Result<()> {
    use eoc_model::SlideGuide::Vertical;
    let (package, doc) = Package::create(crate::FileFormat::Odp(OdfVersion::V1_3))?;
    let start = doc.snapshot()?;
    let slide = start.model().slides()[0];
    let ready = doc.edit(start.version(), |tx| {
        tx.set_slide_guides(slide, vec![Vertical(720)])
    })?;
    let parts = Parts::read(&package.encode(&ready)?)?;
    let source = parts.text("settings.xml")?;
    for unknown in [
        source.replace("V2", "X2"),
        source.replace("V2", "V2147483648"),
        source.replace(
            "</config:config-item-map-indexed>",
            r#"<config:config-item-map-entry/></config:config-item-map-indexed>"#,
        ),
    ] {
        let mut input = parts.clone();
        input.set("settings.xml", unknown.clone())?;
        let (package, doc) = Package::open(&input.encode()?)?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let other = doc.edit(start.version(), |tx| tx.set_slide_hidden(page, true))?;
        assert_eq!(
            Parts::read(&package.encode(&other)?)?.text("settings.xml")?,
            unknown
        );
        let edit = doc.edit(other.version(), |tx| {
            tx.set_slide_guides(page, vec![Vertical(360)])
        })?;
        assert_eq!(package.encode(&edit), Err(Error::Unrepresentable));
        assert_eq!(package.part("settings.xml")?, unknown.as_bytes());
    }
    Ok(())
}
