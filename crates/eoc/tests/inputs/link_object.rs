use super::*;
use eoc::ExternalKind;

const SLIDE: &str = "view/p.xml";
const RELATIONS: &str = "view/_rels/p.xml.rels";
const PREVIEW: &str = "view/preview.svg";
const FIRST: &str = "https://example.invalid/1.xlsx";
const SECOND: &str = "https://example.invalid/2.xlsx";
const EMBED: &str = r#"r:embed="preview""#;
const NO_EMBED: &str = r#"cstate="print""#;
const TALL: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="8"/>"#;
const WIDE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"/>"#;

fn linked_deck(class: Conformance, cache: &[u8], second: Option<&str>) -> Result<Vec<u8>> {
    let data = openxml(
        Show,
        class,
        "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
    )?;
    let (rel, ole) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
            "http://purl.oclc.org/ooxml/presentationml/ole",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
            "http://schemas.openxmlformats.org/presentationml/2006/ole",
        ),
    };
    let frame = |id: u32, key: &str, blip: Option<&str>| {
        let pic = blip.map_or_else(String::new, |attr| {
            format!(
                r#"<pic><nvPicPr><cNvPr id="{}" name=""/><cNvPicPr/><nvPr/></nvPicPr>
                <blipFill><g:blip {attr}/><g:stretch><g:fillRect/></g:stretch></blipFill>
                <spPr><g:prstGeom prst="rect"><g:avLst/></g:prstGeom></spPr></pic>"#,
                id + 1
            )
        });
        format!(
            r#"<graphicFrame xmlns:r="{rel}"><nvGraphicFramePr><cNvPr id="{id}" name=""/>
            <cNvGraphicFramePr/><nvPr/></nvGraphicFramePr>
            <xfrm><g:off x="{}" y="0"/><g:ext cx="76200" cy="76200"/></xfrm>
            <g:graphic><g:graphicData uri="{ole}"><oleObj r:id="{key}">
            <link updateAutomatic="0"/>{pic}</oleObj></g:graphicData></g:graphic></graphicFrame>"#,
            id * 76200
        )
    };
    let first = frame(4, "ole1", Some(EMBED));
    let second = frame(6, "ole2", second);
    let slide = part(&data, SLIDE)?.replace("</spTree>", &format!("{first}{second}</spTree>"));
    let rels = part(&data, RELATIONS)?.replace(
        "</k:Relationships>",
        &format!(
            r#"<k:Relationship Id="ole2" Type="{rel}/oleObject" TargetMode="External" Target="{SECOND}"/>
            <k:Relationship Id="ole1" Type="{rel}/oleObject" TargetMode="External" Target="{FIRST}"/>
            <k:Relationship Id="preview" Type="{rel}/image" Target="preview.svg"/></k:Relationships>"#
        ),
    );
    let types = part(&data, "[Content_Types].xml")?.replace(
        "</m:Types>",
        r#"<m:Override PartName="/view/preview.svg" ContentType="image/svg+xml"/></m:Types>"#,
    );
    with_parts(
        &data,
        &[
            (SLIDE, slide.as_bytes()),
            (RELATIONS, rels.as_bytes()),
            ("[Content_Types].xml", types.as_bytes()),
            (PREVIEW, cache),
        ],
    )
}

#[test]
fn linked_object_grants_update_only_their_own_preview() -> Result<()> {
    for class in [Strict, Transitional] {
        let poster = POSTER.as_bytes();
        for (cache, attr, other) in [
            (poster, NO_EMBED, None),
            (b"", NO_EMBED, None),
            (poster, EMBED, Some(poster)),
        ] {
            let data = linked_deck(class, cache, Some(attr))?;
            let mut session = Session::default();
            let id = session.open_bytes(&data)?;
            let doc = session.document(id)?;
            let initial = doc.snapshot()?;
            let links = session.external_links(&initial)?;
            assert_eq!(links.len(), 2);
            for link in &links {
                assert_eq!(link.kind, ExternalKind::LinkedObject);
                assert_eq!(link.part, SLIDE);
            }
            assert_eq!((links[0].source, links[1].source), (FIRST, SECOND));
            assert_eq!((links[0].cache, links[1].cache), (Some(cache), other));
            let (a, b) = (links[0].id, links[1].id);
            assert_ne!(a, b);
            let first = session.authorize_external(id, a)?;
            let one = first.update(initial.version(), TALL)?;
            assert_eq!(one.model().external(a)?, Some(TALL));
            assert_eq!(one.model().external(b)?, other);
            let second = session.authorize_external(id, b)?;
            let notice = second.notify_changed()?;
            assert_eq!((notice.id, notice.version), (b, one.version()));
            assert!(matches!(
                second.update(initial.version(), WIDE),
                Err(Error::SourceChanged)
            ));
            assert_eq!(doc.snapshot()?.version(), one.version());
            let two = second.update(one.version(), WIDE)?;
            assert_eq!(two.model().external(a)?, Some(TALL));
            assert_eq!(two.model().external(b)?, Some(WIDE));
            let undo = doc.undo(two.version())?;
            assert_eq!(undo.model().external(a)?, Some(TALL));
            assert_eq!(undo.model().external(b)?, other);
            let restored = doc.undo(undo.version())?;
            assert_eq!(restored.model().external(a)?, Some(cache));
            assert_eq!(restored.model().external(b)?, other);
            assert!(!doc.is_modified()?);
            let redo = doc.redo(restored.version())?;
            let both = doc.redo(redo.version())?;
            for (snapshot, expected) in [
                (&restored, [Some(cache), other]),
                (&redo, [Some(TALL), other]),
                (&both, [Some(TALL), Some(WIDE)]),
            ] {
                let bytes = session.encode(snapshot, SaveTarget::NewFile)?;
                let mut reopened = Session::default();
                let saved = reopened.open_bytes(&bytes)?;
                assert_eq!(reopened.input(saved)?, Input::Document(Pptx(class)));
                let current = reopened.document(saved)?.snapshot()?;
                let result = reopened.external_links(&current)?;
                assert_eq!(result.len(), 2);
                let sources = [FIRST, SECOND].into_iter().zip(expected);
                for (link, (source, value)) in result.iter().zip(sources) {
                    assert_eq!(link.kind, ExternalKind::LinkedObject);
                    assert_eq!(link.source, source);
                    assert_eq!(link.cache, value);
                }
            }
            assert_eq!(session.part(id, PREVIEW)?, cache);
        }
    }
    Ok(())
}

#[test]
fn linked_objects_refuse_non_images_and_missing_preview_anchors() -> Result<()> {
    for class in [Strict, Transitional] {
        let data = linked_deck(class, POSTER.as_bytes(), None)?;
        let mut session = Session::default();
        let id = session.open_bytes(&data)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let links = session.external_links(&initial)?;
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].cache, Some(POSTER.as_bytes()));
        assert_eq!(links[1].cache, None);
        for (link, value) in [(&links[0], ORIGINAL.as_bytes()), (&links[1], WIDE)] {
            let grant = session.authorize_external(id, link.id)?;
            assert!(matches!(
                grant.update(initial.version(), value),
                Err(Error::Unrepresentable)
            ));
            assert_eq!(doc.snapshot()?.version(), initial.version());
            assert!(!doc.is_modified()?);
        }
        assert!(matches!(
            doc.undo(initial.version()),
            Err(ModelError::NothingToUndo)
        ));
        let encoded = session.encode(&doc.snapshot()?, SaveTarget::NewFile)?;
        for path in [SLIDE, RELATIONS, PREVIEW, "[Content_Types].xml"] {
            assert_eq!(part(&encoded, path)?, part(&data, path)?);
        }
    }
    Ok(())
}
