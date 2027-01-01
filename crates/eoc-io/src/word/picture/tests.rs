mod layout;
mod notes;

use eoc_model::{Alignment, Capability, DiagnosticKind, Model, ModelError, ParagraphFormat};
use eoc_render::picture_data;

use super::*;
use crate::Conformance::{Strict, Transitional};
use crate::{DocumentApp, FileFormat, Package, Parts};

const MAIN: &str = "word/document.xml";
const RELS: &str = "word/_rels/document.xml.rels";
const SOURCE: &str = "word/media/original.gif";
const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
const SVG: &[u8] =
    br#"<svg xmlns="http://www.w3.org/2000/svg" width="4096" height="2160"><circle r="1"/></svg>"#;

fn picture(bytes: &[u8], x: i64, crop: Crop) -> Result<Object> {
    Ok(Object::Drawing(Drawing {
        left_emu: x,
        top_emu: if x == 0 { 0 } else { 200 },
        width_emu: 250_000,
        height_emu: 700_000,
        shape: Shape::Picture(Picture {
            data: picture_data(bytes.into())?,
            crop,
            alt_text: "27 & <1>\n\t".into(),
        }),
    }))
}

fn image(model: &Model, index: usize) -> Result<&Picture> {
    let Object::Drawing(Drawing {
        shape: Shape::Picture(p),
        ..
    }) = model.object(model.order()[index])?
    else {
        return Err(Error::InvalidPackage);
    };
    Ok(p)
}

fn assert_objects(left: &Model, right: &Model) -> Result<()> {
    assert_eq!(left.order().len(), right.order().len());
    for (&a, &b) in left.order().iter().zip(right.order()) {
        assert_eq!(left.object(a)?, right.object(b)?);
    }
    Ok(())
}

fn fixture(class: Conformance, body: &str) -> Result<Parts> {
    let mut parts = crate::opc::blank(DocumentApp::Doc, class)?;
    let (w, wp, a, pic, r) = (
        class.word(),
        class.word_drawing(),
        class.drawing(),
        class.picture(),
        class.rel(),
    );
    let xml = format!(
        r#"<w:document xmlns:w="{w}" xmlns:wp="{wp}" xmlns:a="{a}" xmlns:pic="{pic}" xmlns:r="{r}" xmlns:x="urn:test"><w:body>{body}<w:sectPr/></w:body></w:document>"#
    );
    parts.set(MAIN, xml)?;
    parts.add(RELS, format!(
        r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Type="{r}/image" Id="img" Target="media/original.gif"/></Relationships>"#
    ))?;
    let types = crate::opc::TYPES;
    let mime = parts.text(types)?.replace(
        "</Types>",
        r#"<Default Extension="gif" ContentType="image/gif"/></Types>"#,
    );
    parts.set(types, mime)?;
    parts.add_bytes(SOURCE, GIF.to_vec())?;
    Ok(parts)
}

fn frame(class: Conformance, key: u32) -> String {
    let pic = class.picture();
    let l = if class == Strict { "2.125%" } else { "2125" };
    format!(
        r#"<w:drawing><wp:inline distT="0"><wp:extent cx="120000" cy="65000"/><wp:docPr id="{key}" name="7" descr="9 &amp; 8" x:attr="U"/>
<a:graphic><a:graphicData uri="{pic}"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="1"/><pic:cNvPicPr/></pic:nvPicPr>
<pic:blipFill><a:blip r:embed='img'/><a:srcRect l='{l}' x:k="1"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
<pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="120000" cy="65000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>
</wp:inline></w:drawing>"#
    )
}

#[test]
fn opening_parses_the_main_part_once_and_decodes_pictures_alike_on_any_thread_count() -> Result<()>
{
    let threads = |n| std::num::NonZeroUsize::new(n).unwrap();
    let class = Transitional;
    let body: String = (1..=6)
        .map(|key| {
            let drawing = frame(class, key).replace("'img'", &format!("'img{key}'"));
            format!("<w:p><w:r><w:t>{key}</w:t>{drawing}</w:r></w:p>")
        })
        .collect();
    let mut parts = fixture(class, &body)?;
    let kind = format!("{}/image", class.rel());
    let links: String = (1..=6)
        .map(|n| format!(r#"<Relationship Type="{kind}" Id="img{n}" Target="media/{n}.gif"/>"#))
        .collect();
    let rels = parts
        .text(RELS)?
        .replace("</Relationships>", &(links + "</Relationships>"));
    parts.set(RELS, rels)?;
    for n in 1..=6 {
        parts.add_bytes(&format!("word/media/{n}.gif"), GIF.to_vec())?;
    }
    let bytes = parts.encode()?;
    let main = parts.text(MAIN)?.len();
    let open = |n, bytes: &[u8]| {
        eoc_model::parallel::with_limit(threads(n), || {
            xml::PARSED.with_borrow_mut(Vec::clear);
            Package::open(bytes)
        })
    };
    let (_, serial) = open(1, &bytes)?;
    let (_, spread) = open(4, &bytes)?;
    let parses = xml::PARSED.with_borrow(|list| list.iter().filter(|&&n| n == main).count());
    assert_eq!(parses, 1);
    assert_eq!(serial.snapshot()?.model().order().len(), 12);
    assert_objects(serial.snapshot()?.model(), spread.snapshot()?.model())?;

    let mut broken = parts.clone();
    broken.set_bytes("word/media/5.gif", GIF[..20].to_vec())?;
    let broken = broken.encode()?;
    let error = open(1, &broken).err();
    assert!(matches!(error, Some(Error::Image(_))), "{error:?}");
    assert_eq!(open(4, &broken).err(), error);
    Ok(())
}

#[test]
fn new_inline_and_floating_pictures_keep_original_bytes_layers_and_dimensions() -> Result<()> {
    for class in [Strict, Transitional] {
        let (package, doc) = Package::create(FileFormat::Docx(class))?;
        let initial = doc.snapshot()?;
        let inline = picture(GIF, 0, Crop::default())?;
        let anchored = picture(SVG, -300, Crop::new(5100, 9020, 13845, 22000)?)?;
        let changed = doc.edit(initial.version(), |tx| {
            tx.insert(anchored)?;
            let first = tx.insert(inline)?;
            tx.move_to(first, 0)?;
            tx.set_paragraph_format(
                initial.model().order()[0],
                ParagraphFormat {
                    alignment: Some(Alignment::End),
                    ..ParagraphFormat::default()
                },
            )
        })?;
        let (copy, reopened) = Package::open(&package.encode(&changed)?)?;
        let snapshot = reopened.snapshot()?;
        let model = snapshot.model();
        assert_objects(changed.model(), model)?;
        assert_eq!(copy.input(), package.input());
        assert_eq!(model.diagnostics().count(), 0);
        assert_eq!(
            model.paragraph_format(model.order()[1])?.alignment,
            Some(Alignment::End)
        );
        let data = &image(model, 2)?.data;
        assert_eq!((data.width_px(), data.height_px()), (4096, 2160));
        assert_eq!(data.bytes(), SVG);
        let xml = std::str::from_utf8(copy.part(MAIN)?).unwrap();
        let body = xml::parse(xml)?;
        let rels = xml::parse(std::str::from_utf8(copy.part(RELS)?).unwrap())?;
        let embeds: Vec<_> = body
            .descendants()
            .filter(|n| n.has_tag_name((class.drawing(), "blip")))
            .map(|n| n.attribute((class.rel(), "embed")).unwrap())
            .collect();
        assert_eq!(embeds.len(), 2);
        assert_ne!(embeds[0], embeds[1]);
        for (id, original) in embeds.into_iter().zip([GIF, SVG]) {
            let rel = rels
                .root_element()
                .children()
                .find(|n| n.attribute("Id") == Some(id))
                .unwrap();
            assert_eq!(
                rel.attribute("Type").unwrap(),
                format!("{}/image", class.rel())
            );
            let target = rel.attribute("Target").unwrap().strip_prefix('/').unwrap();
            assert!(target.starts_with("word/media/"));
            assert_eq!(copy.part(target)?, original);
        }
        assert!(xml.contains("<wp:inline>") && xml.contains("<wp:anchor "));
        assert!(xml.contains("<wp:posOffset>-300</wp:posOffset>"));
        assert!(xml.contains(if class == Strict { "13.845%" } else { "13845" }));
        let undo = doc.undo(changed.version())?;
        let (restored, _) = Package::open(&package.encode(&undo)?)?;
        assert_eq!(package.part(MAIN)?, restored.part(MAIN)?);
        assert!(
            !restored
                .parts()
                .any(|part| part.name.starts_with("word/media/"))
        );
        let redo = doc.redo(undo.version())?;
        let (_, replayed) = Package::open(&package.encode(&redo)?)?;
        assert_objects(changed.model(), replayed.snapshot()?.model())?;
    }
    Ok(())
}

#[test]
fn shared_image_edits_replace_only_the_selected_embedded_reference_and_crop_edges() -> Result<()> {
    for class in [Strict, Transitional] {
        let first = frame(class, 1);
        let other = frame(class, 2);
        let body = format!(
            r#"<w:p><w:r><w:t>1</w:t>{first}<w:t>2</w:t></w:r></w:p><w:p><w:r>{other}</w:r></w:p>"#
        );
        let parts = fixture(class, &body)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let original = doc.snapshot()?;
        let ids = original.model().order();
        assert_eq!(ids.len(), 3);
        assert_eq!(
            original.model().object(ids[0])?,
            &Object::Paragraph("12".into())
        );
        assert_eq!(image(original.model(), 1)?.alt_text, "9 & 8");
        assert_eq!(image(original.model(), 1)?.crop.left(), 2125);
        let crop = Crop::new(2125, 8000, 9, 2000)?;
        let cropped = doc.edit(original.version(), |tx| tx.crop_picture(ids[1], crop))?;
        let (copy, edited) = Package::open(&package.encode(&cropped)?)?;
        assert_eq!(copy.part(RELS)?, parts.bytes(RELS)?);
        assert_eq!(copy.part(SOURCE)?, GIF);
        assert_objects(cropped.model(), edited.snapshot()?.model())?;
        let expected = std::str::from_utf8(copy.part(MAIN)?).unwrap();
        assert!(expected.contains(&other));
        assert!(expected.contains(r#"x:k="1""#));
        let replacement = picture_data(SVG.into())?;
        let replaced = doc.edit(cropped.version(), |tx| {
            tx.replace_picture(ids[1], replacement)
        })?;
        let (copy, edited) = Package::open(&package.encode(&replaced)?)?;
        assert_eq!(
            copy.part(MAIN)?,
            expected
                .replacen("r:embed='img'", "r:embed='rIdImage1'", 1)
                .as_bytes()
        );
        assert_eq!(copy.part(SOURCE)?, GIF);
        assert_eq!(copy.part("word/media/image1.svg")?, SVG);
        assert_objects(replaced.model(), edited.snapshot()?.model())?;
        let deleted = doc.edit(replaced.version(), |tx| tx.remove(ids[1]).map(|_| ()))?;
        let (copy, edited) = Package::open(&package.encode(&deleted)?)?;
        assert_eq!(
            copy.part(MAIN)?,
            parts.text(MAIN)?.replace(&first, "").as_bytes()
        );
        assert_eq!(copy.part(SOURCE)?, GIF);
        assert_eq!(copy.part(RELS)?, parts.bytes(RELS)?);
        assert_objects(deleted.model(), edited.snapshot()?.model())?;
    }
    Ok(())
}

#[test]
fn pure_picture_duplication_allocates_distinct_properties_and_deletion_keeps_the_shared_part()
-> Result<()> {
    for class in [Strict, Transitional] {
        let content = format!("<w:p><w:r>{}</w:r></w:p>", frame(class, 1));
        let parts = fixture(class, &content)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[0];
        let doubled = doc.edit(start.version(), |tx| tx.duplicate(id).map(|_| ()))?;
        let (copy, edited) = Package::open(&package.encode(&doubled)?)?;
        assert_objects(doubled.model(), edited.snapshot()?.model())?;
        let text = std::str::from_utf8(copy.part(MAIN)?).unwrap();
        assert_eq!(text.matches("r:embed='img'").count(), 2);
        assert!(text.contains(r#"<wp:docPr id="2""#));
        assert_eq!(copy.part(RELS)?, parts.bytes(RELS)?);
        let snap = edited.snapshot()?;
        let deleted = edited.edit(snap.version(), |tx| {
            tx.remove(snap.model().order()[0]).map(|_| ())
        })?;
        let (kept, reopened) = Package::open(&copy.encode(&deleted)?)?;
        assert_objects(deleted.model(), reopened.snapshot()?.model())?;
        assert_eq!(kept.part(SOURCE)?, GIF);
        assert_eq!(kept.part(RELS)?, parts.bytes(RELS)?);
    }
    Ok(())
}

#[test]
fn deleting_one_of_two_images_in_a_bare_run_keeps_its_empty_paragraph() -> Result<()> {
    for class in [Strict, Transitional] {
        let source = format!(
            "<w:p><w:r>{}{}</w:r></w:p>",
            frame(class, 4),
            frame(class, 5)
        );
        let parts = fixture(class, &source)?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let before = doc.snapshot()?;
        let ids = before.model().order();
        assert_eq!(ids.len(), 3);
        assert_eq!(
            before.model().object(ids[0])?,
            &Object::Paragraph(String::new())
        );
        let deleted = doc.edit(before.version(), |tx| tx.remove(ids[1]).map(|_| ()))?;
        let (copy, reopened) = Package::open(&package.encode(&deleted)?)?;
        assert_objects(deleted.model(), reopened.snapshot()?.model())?;
        let text = std::str::from_utf8(copy.part(MAIN)?).unwrap();
        assert!(text.contains(&frame(class, 5)));
        assert!(!text.contains(&frame(class, 4)));
        assert_eq!(copy.part(SOURCE)?, GIF);
    }
    Ok(())
}

#[test]
fn protected_late_picture_stays_lazy_and_cannot_be_edited() -> Result<()> {
    for class in [Strict, Transitional] {
        let image = frame(class, 7);
        let body = format!(
            r#"<w:p/><w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r>{image}</w:r></w:p></w:sdtContent></w:sdt>"#
        );
        let parts = fixture(class, &body)?;
        let (mut package, doc) = Package::open_first_bytes(&parts.encode()?, 1)?;
        let first = doc.snapshot()?;
        assert_eq!(first.model().order().len(), 1);
        assert_eq!(package.load_progress().body.total, 2);
        assert!(!package.parts().find(|p| p.name == SOURCE).unwrap().loaded);
        assert_eq!(package.encode(&first), Err(Error::Incomplete));
        let batch = package.prepare_load(1)?.unwrap();
        package.publish_load(&doc, batch)?;
        let full = doc.snapshot()?;
        let id = full.model().order()[1];
        assert_eq!(full.model().capability(id)?, Capability::ReadOnly);
        let err = doc.edit(full.version(), |tx| {
            tx.crop_picture(id, Crop::new(1, 2, 3, 4)?)
        });
        assert!(matches!(
            err,
            Err(ModelError::Restricted {
                reason: DiagnosticKind::ProtectedRegion,
                ..
            })
        ));
        assert_eq!(doc.snapshot()?.version(), full.version());
        assert_eq!(first.model().order().len(), 1);
        assert_eq!(package.part(SOURCE)?, GIF);
    }
    Ok(())
}

#[test]
fn ambiguous_alternatives_stay_preserved_and_malformed_insertions_refuse_output() -> Result<()> {
    for class in [Strict, Transitional] {
        let linked = frame(class, 1).replace(
            "<a:blip r:embed='img'/>",
            r#"<a:blip r:embed='img'><a:extLst><a:ext uri="1"><x:svgBlip r:embed="img"/></a:ext></a:extLst></a:blip>"#,
        );
        let parts = fixture(class, &format!("<w:p><w:r>{linked}</w:r></w:p><w:p/>"))?;
        let (package, doc) = Package::open(&parts.encode()?)?;
        let start = doc.snapshot()?;
        let ids = start.model().order();
        assert_eq!(ids.len(), 2);
        assert_eq!(start.model().capability(ids[0])?, Capability::Preserve);
        let updated = doc.edit(start.version(), |tx| {
            tx.replace(ids[1], Object::Paragraph("7".into()))
        })?;
        let (copy, _) = Package::open(&package.encode(&updated)?)?;
        assert!(
            std::str::from_utf8(copy.part(MAIN)?)
                .unwrap()
                .contains(&linked)
        );
        let (package, doc) = Package::create(FileFormat::Docx(class))?;
        let mut obj = picture(GIF, 0, Crop::default())?;
        let Object::Drawing(Drawing {
            shape: Shape::Picture(ref mut p),
            ..
        }) = obj
        else {
            unreachable!()
        };
        p.data = PictureData::new(GIF.into(), 900, 300)?;
        let changed = doc.edit(doc.snapshot()?.version(), |tx| tx.insert(obj).map(|_| ()))?;
        assert_eq!(
            package.encode(&changed),
            Err(Error::Image(eoc_render::ImageError::DimensionMismatch))
        );
    }
    Ok(())
}
