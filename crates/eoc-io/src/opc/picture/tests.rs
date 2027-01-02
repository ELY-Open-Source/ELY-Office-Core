use super::*;
use crate::opc::{TYPES, blank, declaration, verify};
use crate::xml::parse;
use eoc_render::picture_data;

const SLIDE: &str = "ppt/slides/slide1.xml";
const RELS: &str = "ppt/slides/_rels/slide1.xml.rels";
const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";

#[test]
fn crop_parses_exact_percentage_forms_and_only_rewrites_changed_edges() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let source = r#"<fill xmlns:u="urn:1"><blip/><srcRect t="10.5000%" u:x="1" l='2'/></fill>"#;
        let doc = parse(source)?;
        let root = doc.root_element();
        let rect = root.last_element_child();
        assert_eq!(crop(rect)?, Crop::new(2, 10_500, 0, 0)?);
        let expected = Crop::new(2, 10_500, 20_005, 30)?;
        let mut edits = Edits::default();
        update_crop(
            class,
            root.first_element_child().unwrap(),
            rect,
            expected,
            &mut edits,
        )?;
        let updated = edits.apply(source)?;
        assert!(updated.contains(r#"t="10.5000%" u:x="1" l='2'"#));
        assert!(updated.contains(match class {
            Conformance::Strict => r#"r="20.005%" b="0.030%""#,
            Conformance::Transitional => r#"r="20005" b="30""#,
        }));
        assert_eq!(
            crop(parse(&updated)?.root_element().last_element_child())?,
            expected
        );
    }
    for value in ["-1", "0.0001%", "100%", "101000", "0x10", "1.2.3%"] {
        let source = format!(r#"<srcRect r="{value}"/>"#);
        assert_eq!(
            crop(Some(parse(&source)?.root_element())),
            Err(Error::Unsupported)
        );
    }
    Ok(())
}

#[test]
fn append_reserves_existing_identifiers_missing_targets_and_unbound_references() -> Result<()> {
    let class = Conformance::Strict;
    let mut parts = blank(DocumentApp::Show, class)?;
    parts.set(
        RELS,
        parts.text(RELS)?.replace(
            "</Relationships>",
            r#"
<Relationship Id="rIdImage1" Type="urn:1" Target="../media/image1.gif#1"/>
<Relationship Id="test" Type="urn:2" TargetMode="External" Target="https://example.invalid/"/>
</Relationships>"#,
        ),
    )?;
    parts.add_bytes("ppt/media/IMAGE2.GIF", vec![0])?;
    let slide = parts.text(SLIDE)?.replace(
        "</p:spTree>",
        &format!(
            r#"<p:extLst xmlns:k="{}" k:id="rIdImage2"/></p:spTree>"#,
            class.rel()
        ),
    );
    parts.set(SLIDE, slide)?;
    let book = Opc::open(&parts)?;
    let mut out = parts.clone();
    let data = picture_data(GIF.into())?;
    let id = attach(&book, &mut out, SLIDE, &data)?;
    assert_eq!(id, "rIdImage3");
    let next = Opc::open(&out)?;
    assert_eq!(next.related(SLIDE, &id, "image")?, "ppt/media/image3.gif");
    assert_eq!(read(&next, SLIDE, &id)?, data);
    assert_eq!(verify::check(&book, &out, &[]), Err(Error::Unrepresentable));
    let fragment = format!(
        r#"<p:pic xmlns:a="{}" xmlns:r="{}"><p:nvPicPr><p:cNvPr id="2" name="2"/>
<p:cNvPicPr/><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="{id}"/></p:blipFill>
<p:spPr/></p:pic>"#,
        class.drawing(),
        class.rel()
    );
    out.set(
        SLIDE,
        parts
            .text(SLIDE)?
            .replace("<p:extLst ", &format!("{fragment}<p:extLst ")),
    )?;
    verify::check(&book, &out, &[])?;
    for (path, from, to) in [
        (RELS, "example.invalid", "test.invalid"),
        (RELS, "/image\"", "/hyperlink\""),
        (TYPES, "image/gif", "image/jpeg"),
        (SLIDE, "r:embed", "r:link"),
        (SLIDE, "rIdImage3", "rIdImage1"),
        (SLIDE, "k:id=\"rIdImage2\"", "k:id=\"rIdImage3\""),
    ] {
        let mut invalid = out.clone();
        let changed = out.text(path)?.replace(from, to);
        assert_ne!(changed, out.text(path)?);
        invalid.set(path, changed)?;
        assert_eq!(
            verify::check(&book, &invalid, &[]),
            Err(Error::Unrepresentable)
        );
    }
    let mut invalid = out.clone();
    invalid.set_bytes("ppt/media/image3.gif", GIF[..10].to_vec())?;
    assert_eq!(
        verify::check(&book, &invalid, &[]),
        Err(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn first_docx_picture_creates_only_the_required_relationship_part() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let parts = blank(DocumentApp::Doc, class)?;
        let book = Opc::open(&parts)?;
        let mut out = parts.clone();
        let id = attach(&book, &mut out, book.main, &picture_data(GIF.into())?)?;
        let drawing = format!(
            r#"<w:p><w:r><w:drawing xmlns:wp="{}" xmlns:pic="{}" xmlns:a="{}" xmlns:r="{}">
<wp:inline><wp:docPr id="1" name="1"/><a:graphic><a:graphicData uri="{}">
<pic:pic><pic:blipFill><a:blip r:embed="{id}"/></pic:blipFill></pic:pic>
</a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#,
            class.word_drawing(),
            class.picture(),
            class.drawing(),
            class.rel(),
            class.picture()
        );
        out.set(
            book.main,
            parts.text(book.main)?.replace("<w:p/>", &drawing),
        )?;
        verify::check(&book, &out, &[])?;
        assert_eq!(out.entries().len(), parts.entries().len() + 2);
        let next = Opc::open(&out)?;
        assert_eq!(
            next.related(book.main, &id, "image")?,
            "word/media/image1.gif"
        );
        let mut invalid = out.clone();
        invalid.set(
            book.main,
            out.text(book.main)?.replace("pic:pic", "pic:other"),
        )?;
        assert_eq!(
            verify::check(&book, &invalid, &[]),
            Err(Error::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn content_types_answer_like_the_declarations_they_came_from() -> Result<()> {
    let mut parts = blank(DocumentApp::Show, Conformance::Transitional)?;
    let types = parts.text(TYPES)?.replace(
        "</Types>",
        r#"<Default Extension="PNG" ContentType="image/png"/><Default Extension="gif" ContentType="image/gif"/>
<Default Extension="Gif" ContentType="image/gif"/><Default Extension="bin"/>
<Override PartName="/a/own.png" ContentType="image/x-own"/><Override PartName="/a/own.bin" ContentType="x/own"/>
<Override PartName="/a/twice.png" ContentType="a/b"/><Override PartName="/a/twice.png" ContentType="a/b"/>
<Override PartName="/a/own.gif" ContentType="image/x-own"/></Types>"#,
    );
    parts.set(TYPES, types)?;
    let book = Opc::open(&parts)?;
    let xml = parse(book.xml(TYPES)?)?;
    for name in [
        SLIDE,
        RELS,
        book.main,
        "a/b.png",
        "a/b.PNG",
        "a/own.png",
        "a/own.bin",
        "a/b.bin",
        "a/twice.png",
        "a/b.gif",
        "a/own.gif",
        "a/none",
        "a/b.none",
    ] {
        let expected = declaration(xml.root_element(), name)
            .ok()
            .and_then(|node| node.attribute("ContentType"));
        assert_eq!(book.declared_type(name).ok(), expected, "{name}");
    }
    Ok(())
}
