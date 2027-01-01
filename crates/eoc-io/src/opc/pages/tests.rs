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

#[test]
fn new_moved_and_cloned_pages_keep_sections_jumps_custom_shows_and_guide_positions() -> Result<()> {
    use eoc_model::{
        CustomShow,
        SlideGuide::{Horizontal, Vertical},
        SlideSection, SlideSize,
    };
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut source = deck(class)?;
        source.set_comment(Vec::new())?;
        let (office, doc) = Package::open(&source.encode()?)?;
        let start = doc.snapshot()?;
        let first = start.model().slides()[0];
        let second = start.model().slides()[1];
        let sender = start.model().order()[0];
        let size = SlideSize {
            width_emu: 6858000,
            height_emu: 9144000,
        };
        let guides = vec![Horizontal(3429000), Vertical(-1588)];
        let edited = doc.edit(start.version(), |tx| {
            tx.set_slide_size(size)?;
            tx.set_slide_hidden(second, false)?;
            for page in [first, second] {
                tx.set_slide_guides(page, guides.clone())?;
            }
            let empty = tx.insert_slide(1)?;
            assert_eq!(tx.model().slide_guides(empty)?, guides);
            tx.set_slide_link(sender, Some(second))?;
            let copied = tx.duplicate_slide(first)?;
            tx.set_slide_hidden(copied, true)?;
            tx.move_slide(second, 0)?;
            tx.set_slide_sections(vec![
                SlideSection {
                    name: "1".into(),
                    first: second,
                },
                SlideSection {
                    name: "2".into(),
                    first: copied,
                },
            ])?;
            tx.set_custom_shows(vec![CustomShow {
                name: "3".into(),
                slides: vec![copied, second, first],
            }])
        })?;
        let bytes = office.encode(&edited)?;
        let output = Parts::read(&bytes)?;
        assert_eq!(source.bytes("x.xml")?, output.bytes("x.xml")?);
        assert!(output.text(MAIN)?.contains(r#"orient="horz" pos="2160""#));
        assert_eq!(output.text(MAIN)?.matches("<p:extLst").count(), 1);
        for batch in [1, 4] {
            let (mut book, reopened) = Package::open_first_bytes(&bytes, batch)?;
            while let Some(next) = book.prepare_load(batch)? {
                book.publish_load(&reopened, next)?;
            }
            let snap = reopened.snapshot()?;
            let m = snap.model();
            let &[b, a, c, d] = m.slides() else {
                return Err(Error::InvalidSlideIndex);
            };
            assert_eq!(m.slide_size(), Some(size));
            for id in [b, a, c, d] {
                assert_eq!(m.slide_guides(id)?, guides);
                assert_eq!(m.slide_hidden(id)?, id == c);
            }
            assert_eq!(
                m.slide_sections(),
                [
                    SlideSection {
                        name: "1".into(),
                        first: b
                    },
                    SlideSection {
                        name: "2".into(),
                        first: c
                    }
                ]
            );
            assert_eq!(
                m.custom_shows(),
                [CustomShow {
                    name: "3".into(),
                    slides: vec![c, b, a]
                }]
            );
            assert_eq!(m.order().len(), 3);
            assert_eq!(m.slide_link(m.order()[0])?, None);
            for &id in &m.order()[1..] {
                assert_eq!(m.slide_link(id)?, Some(b));
                assert_eq!(textbox(m, id)?.1, "1");
            }
            assert_eq!(book.part("x.xml")?, source.bytes("x.xml")?);
            let changed = reopened.edit(snap.version(), |tx| {
                for &id in &m.order()[1..] {
                    tx.set_slide_link(id, None)?;
                }
                tx.remove_slide(b)?;
                tx.set_slide_sections(Vec::new())?;
                for page in [a, c, d] {
                    tx.move_slide_guide(page, 0, 3175)?;
                    tx.remove_slide_guide(page, 1)?;
                }
                Ok(())
            })?;
            let saved = book.encode(&changed)?;
            let (_, verify) = Package::open(&saved)?;
            let check = verify.snapshot()?;
            assert_eq!(check.model().slides().len(), 3);
            assert!(check.model().slide_sections().is_empty());
            for &page in check.model().slides() {
                assert_eq!(check.model().slide_guides(page)?, [Horizontal(3175)]);
            }
            for &id in check.model().order() {
                assert_eq!(check.model().slide_link(id)?, None);
            }
        }
    }
    Ok(())
}

#[test]
fn guide_edits_preserve_metadata_and_reject_unrepresentable_page_differences() -> Result<()> {
    use eoc_model::SlideGuide::{Horizontal, Vertical};
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut source = deck(class)?;
        let extra = format!(
            r#"<p:extLst><p:ext uri="{{EFAFB233-063F-42B5-8137-9DF3F51BA10A}}"><g:sldGuideLst xmlns:g="http://schemas.microsoft.com/office/powerpoint/2012/main"><g:guide id="46" name="1" pos="1"><g:clr><a:srgbClr xmlns:a="{}" val="002244"/></g:clr></g:guide></g:sldGuideLst></p:ext></p:extLst>"#,
            class.drawing()
        );
        source.set(
            MAIN,
            source
                .text(MAIN)?
                .replace("</p:presentation>", &format!("{extra}</p:presentation>")),
        )?;
        let (office, doc) = Package::open(&source.encode()?)?;
        let initial = doc.snapshot()?;
        let first = initial.model().slides()[0];
        let second = initial.model().slides()[1];
        assert_eq!(initial.model().slide_guides(first)?, [Vertical(1588)]);
        let one = doc.edit(initial.version(), |tx| tx.move_slide_guide(first, 0, 3175))?;
        assert_eq!(office.encode(&one).err(), Some(Error::Unrepresentable));
        let small = doc.edit(one.version(), |tx| {
            for page in [first, second] {
                tx.set_slide_guides(page, vec![Horizontal(99)])?;
            }
            Ok(())
        })?;
        assert_eq!(office.encode(&small).err(), Some(Error::Unrepresentable));
        let both = doc.edit(small.version(), |tx| {
            for page in [first, second] {
                tx.set_slide_guides(page, vec![Horizontal(-3175)])?;
            }
            Ok(())
        })?;
        let saved = office.encode(&both)?;
        let out = Parts::read(&saved)?;
        let xml = out.text(MAIN)?;
        for keep in [
            r#"name="1""#,
            r#"id="46""#,
            r#"val="002244""#,
            r#"pos="-2""#,
        ] {
            assert!(xml.contains(keep));
        }
        let latest = Package::open(&saved)?.1.snapshot()?;
        for &page in latest.model().slides() {
            assert_eq!(latest.model().slide_guides(page)?, [Horizontal(-3175)]);
        }
    }
    Ok(())
}

#[test]
fn shapes_group_connect_detach_and_reopen_with_their_real_anchors() -> Result<()> {
    use eoc_model::{Drawing, DrawingStyle, Fill, Object, Shape, SlideObjectSettings};
    let element = |x, shape| Drawing {
        left_emu: x,
        top_emu: 12700,
        width_emu: 63500,
        height_emu: 38100,
        shape,
    };
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (office, doc) = Package::create(crate::FileFormat::Pptx(class))?;
        let initial = doc.snapshot()?;
        let page = initial.model().slides()[0];
        let first = doc.edit(initial.version(), |tx| {
            let a = tx.insert_on_slide(page, element(12700, Shape::Rectangle))?;
            let b = tx.insert_on_slide(page, element(127000, Shape::Ellipse))?;
            tx.set_drawing_style(
                a,
                DrawingStyle {
                    fill: Some(Fill::Solid([20, 40, 60, 255])),
                    ..Default::default()
                },
            )?;
            tx.set_slide_object_settings(
                b,
                SlideObjectSettings {
                    name: "2".into(),
                    ..Default::default()
                },
            )?;
            let line = tx.connect_objects(a, b)?;
            let members = tx.model().select_objects(page, &[a, b, line])?;
            let group = tx.group_objects(&members)?;
            let selected = tx.model().select_objects(page, &[group])?;
            tx.rotate_objects(&selected, 90 * 60000, None)?;
            tx.move_objects(&selected, [12700, 25400])?;
            tx.lock_objects(&selected, true, false)
        })?;
        let binary = office.encode(&first)?;
        let pack = Parts::read(&binary)?;
        let source = pack.text(FIRST)?;
        assert!(source.contains("<p:grpSp>") || source.contains("<p:grpSp "));
        assert!(source.contains("<a:stCxn") && source.contains("<a:endCxn"));
        assert!(source.contains(r#"rot="5400000""#));
        let (file, reopened) = Package::open(&binary)?;
        let reload = reopened.snapshot()?;
        let model = reload.model();
        let &[a, b, line, group] = model.order() else {
            return Err(Error::InvalidPackage);
        };
        let page = model.slides()[0];
        assert_eq!(
            model.drawing_style(a)?.and_then(|s| s.fill.as_ref()),
            Some(&Fill::Solid([20, 40, 60, 255]))
        );
        assert_eq!(model.slide_object_settings(b)?.name, "2");
        assert!(model.slide_object_settings(group)?.lock_position);
        assert_eq!(model.drawing_style(group)?.unwrap().angle, 90 * 60000);
        let Object::Drawing(drawing) = model.object(group)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(drawing.shape, Shape::Group(vec![a, b, line]));
        let Object::Drawing(drawing) = model.object(line)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(drawing.shape, Shape::Connector { start: a, end: b });
        let staged = reopened.edit(reload.version(), |tx| {
            let selection = tx.model().select_objects(page, &[group])?;
            tx.lock_objects(&selection, false, false)?;
            tx.split_groups(&selection)?;
            tx.reconnect_objects(line, b, a)?;
            Ok(())
        })?;
        let bytes = file.encode(&staged)?;
        let check = Package::open(&bytes)?.1.snapshot()?;
        let m = check.model();
        let &[rect, oval, link] = m.order() else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(m.object(rect)?, staged.model().object(a)?);
        assert_eq!(m.object(oval)?, staged.model().object(b)?);
        assert_eq!(m.slide_object_settings(oval)?.name, "2");
        let Object::Drawing(copy) = m.object(link)? else {
            return Err(Error::InvalidPackage);
        };
        assert_eq!(
            copy.shape,
            Shape::Connector {
                start: oval,
                end: rect
            }
        );
        assert_eq!(
            m.connector_points(link)?,
            staged.model().connector_points(line)?
        );
        let undone = reopened.undo(staged.version())?;
        assert_eq!(file.encode(&undone)?, binary);
    }
    Ok(())
}

#[test]
fn connectors_keep_their_site_numbers_and_new_ones_name_the_nearest() -> Result<()> {
    use eoc_model::{ConnectionSite::*, Drawing, Object, Shape};
    let shape = |left_emu, shape| Drawing {
        left_emu,
        top_emu: 12_700,
        width_emu: 63_500,
        height_emu: 38_100,
        shape,
    };
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (office, document) = Package::create(crate::FileFormat::Pptx(class))?;
        let start = document.snapshot()?;
        let page = start.model().slides()[0];
        let made = document.edit(start.version(), |tx| {
            let a = tx.insert_on_slide(page, shape(12_700, Shape::Rectangle))?;
            let b = tx.insert_on_slide(page, shape(127_000, Shape::Ellipse))?;
            let c = tx.insert_on_slide(page, shape(254_000, Shape::TextBox("A".into())))?;
            tx.connect_objects(a, b)?;
            let line = tx.connect_objects(b, c)?;
            tx.attach_connector(line, [Some(5), Some(2)])
        })?;
        let xml = Parts::read(&office.encode(&made)?)?.text(FIRST)?.to_owned();
        let ends = |xml: &str| -> Vec<String> {
            let ends = xml.split("Cxn id=").skip(1);
            ends.map(|s| s.split('"').nth(3).unwrap().to_owned())
                .collect()
        };
        assert_eq!(ends(&xml), ["3", "2", "5", "2"]);
        // A number the shape does not have, and a shape whose sites are numbered otherwise.
        let mut parts = Parts::read(&office.encode(&made)?)?;
        let odd = xml
            .replacen(r#"idx="3""#, r#"idx="17""#, 1)
            .replacen(r#"prst="rect""#, r#"prst="triangle""#, 2)
            .replacen(r#"prst="triangle""#, r#"prst="rect""#, 1);
        assert_ne!(odd, xml);
        parts.set(FIRST, odd.clone())?;
        let (package, document) = Package::open(&parts.encode()?)?;
        let opened = document.snapshot()?;
        let model = opened.model();
        let &[a, _, _, first, second] = model.order() else {
            return Err(Error::InvalidPackage);
        };
        let sites = |id| model.slide_object_settings(id).map(|s| s.connection);
        assert_eq!(sites(first)?, [Some(Site(17)), Some(Site(2))]);
        assert_eq!(sites(second)?, [Some(Site(5)), Some(Unplaced(2))]);
        let ellipse = model.connection_sites(model.order()[1])?;
        assert_eq!(model.connector_points(first)?[1], ellipse[2]);
        assert_eq!(model.connector_points(second)?[0], ellipse[5]);
        let moved = document.edit(opened.version(), |tx| {
            let selected = tx.model().select_objects(page_of(tx.model()), &[a])?;
            tx.move_objects(&selected, [0, 12_700])
        })?;
        let saved = Parts::read(&package.encode(&moved)?)?;
        assert_eq!(ends(saved.text(FIRST)?), ["17", "2", "5", "2"]);
        let attached = document.edit(moved.version(), |tx| {
            tx.attach_connector(first, [Some(0), Some(6)])
        })?;
        let saved = Parts::read(&package.encode(&attached)?)?;
        assert_eq!(ends(saved.text(FIRST)?), ["0", "6", "5", "2"]);
        let Object::Drawing(line) = attached.model().object(first)? else {
            return Err(Error::InvalidPackage);
        };
        assert!(
            saved
                .text(FIRST)?
                .contains(&format!(r#"<a:off x="{}""#, line.left_emu))
        );
    }
    Ok(())
}

fn page_of(model: &eoc_model::Model) -> eoc_model::SlideId {
    model.slides()[0]
}
