use super::*;
use eoc::ExternalKind;

const DOCUMENT: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
const PAGE: &str = "entry/body.xml";
const MAIN_RELS: &str = "entry/_rels/body.xml.rels";
const REF: &str = "https://example.invalid/link.svg";
const BEFORE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="3"/>"#;
const AFTER: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="3" height="2"/>"#;

fn image_source(class: Conformance, source: &str, cached: bool, shared: bool) -> Result<Vec<u8>> {
    let data = openxml(Doc, class, DOCUMENT)?;
    let (rel, drawing) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
            "http://purl.oclc.org/ooxml/drawingml/main",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
            "http://schemas.openxmlformats.org/drawingml/2006/main",
        ),
    };
    let embed = if cached { r#" r:embed="preview""# } else { "" };
    let extra = if shared {
        r#"<a:blip r:embed="preview"/>"#
    } else {
        ""
    };
    let xml=part(&data,PAGE)?.replace("</d:p>",&format!(r#"<d:r><d:drawing xmlns:a="{drawing}" xmlns:r="{rel}"><a:blip r:link="image"{embed}/>{extra}</d:drawing></d:r></d:p>"#));
    let preview = if cached {
        format!(r#"<Relationship Id="preview" Type="{rel}/image" Target="../assets/old.svg"/>"#)
    } else {
        String::new()
    };
    let rels = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="image" Type="{rel}/image" Target="{source}" TargetMode="External"/>{preview}</Relationships>"#
    );
    let mut changes = vec![(PAGE, xml.as_bytes()), (MAIN_RELS, rels.as_bytes())];
    let types = part(&data, "[Content_Types].xml")?.replace(
        "</m:Types>",
        r#"<m:Override PartName="/assets/old.svg" ContentType="image/svg+xml"/></m:Types>"#,
    );
    if cached {
        changes.push(("assets/old.svg", BEFORE));
        changes.push(("[Content_Types].xml", types.as_bytes()));
    }
    with_parts(&data, &changes)
}

#[test]
fn linked_image_uses_the_exact_source_and_an_undoable_host_cache() -> Result<()> {
    for class in [Strict, Transitional] {
        for (cached, shared) in [(false, false), (true, false), (true, true)] {
            let bytes = image_source(class, REF, cached, shared)?;
            with_file(&bytes, |file| {
                let mut session = Session::default();
                let id = session.open(Source {
                    file,
                    credential: None,
                })?;
                let doc = session.document(id)?;
                let initial = doc.snapshot()?;
                let links = session.external_links(&initial)?;
                assert_eq!(links.len(), 1);
                let original = &links[0];
                assert_eq!(original.source, REF);
                assert_eq!(original.kind, ExternalKind::Image);
                assert_eq!(original.part, PAGE);
                assert_eq!(original.cache, cached.then_some(BEFORE));
                let grant = session.authorize_external(id, original.id)?;
                let event = grant.notify_changed()?;
                assert_eq!((event.id, event.version), (original.id, initial.version()));
                assert_eq!(doc.snapshot()?.version(), initial.version());
                assert_eq!(
                    session.prepare_save(&initial, SaveTarget::Original)?,
                    eoc::SavePlan::Unchanged
                );
                assert!(grant.update(initial.version(), b"0").is_err());
                assert_eq!(doc.snapshot()?.version(), initial.version());
                let changed = grant.update(initial.version(), AFTER)?;
                assert_eq!(changed.version().external, initial.version().external + 1);
                assert_eq!(changed.version().revision, initial.version().revision + 1);
                assert!(doc.is_modified()?);
                assert_eq!(session.external_links(&changed)?[0].cache, Some(AFTER));
                assert_eq!(session.external_links(&initial)?[0].cache, original.cache);
                assert!(grant.update(initial.version(), BEFORE).is_err());
                assert_eq!(grant.notify_changed()?.version, changed.version());
                let undo = doc.undo(changed.version())?;
                assert_eq!(session.external_links(&undo)?[0].cache, original.cache);
                assert!(!doc.is_modified()?);
                assert_eq!(
                    session.prepare_save(&undo, SaveTarget::Original)?,
                    eoc::SavePlan::Unchanged
                );
                let redo = doc.redo(undo.version())?;
                let encoded = session.encode(&redo, SaveTarget::NewFile)?;
                let (pkg, reopened) = Package::open(&encoded)?;
                let new = reopened.snapshot()?;
                let saved = pkg.external_links(&new)?;
                assert_eq!(saved.len(), 1);
                assert_eq!(saved[0].cache, Some(AFTER));
                assert_eq!(saved[0].source, REF);
                assert!(part(&encoded, MAIN_RELS)?.contains(REF));
                if shared {
                    assert_eq!(pkg.part("assets/old.svg")?, BEFORE);
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn grants_do_not_transfer_to_same_uri_in_another_document_or_session() -> Result<()> {
    let bytes = image_source(Strict, REF, true, false)?;
    let mut a = Session::default();
    let mut b = Session::default();
    let doc = a.open_bytes(&bytes)?;
    let other = a.open_bytes(&bytes)?;
    let foreign = b.open_bytes(&bytes)?;
    let sa = a.document(doc)?.snapshot()?;
    let sb = b.document(foreign)?.snapshot()?;
    let key = a.external_links(&sa)?[0].id;
    assert!(a.authorize_external(other, key).is_err());
    assert!(b.authorize_external(foreign, key).is_err());
    assert!(
        a.authorize_external(doc, key)?
            .update(sb.version(), AFTER)
            .is_err()
    );
    assert_eq!(b.document(foreign)?.snapshot()?.version(), sb.version());
    a.close(doc)?;
    assert!(a.authorize_external(doc, key).is_err());
    Ok(())
}

#[test]
fn grant_rejects_action_schemes_and_does_not_load_the_link() -> Result<()> {
    for target in ["macro:1", "vnd.sun.star.script:1", "data:1"] {
        let bytes = image_source(Transitional, target, false, false)?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let snapshot = session.document(id)?.snapshot()?;
        let links = session.external_links(&snapshot)?;
        assert_eq!(links[0].source, target);
        assert_eq!(links[0].cache, None);
        assert!(session.authorize_external(id, links[0].id).is_err());
        assert_eq!(
            session.document(id)?.snapshot()?.version(),
            snapshot.version()
        );
    }
    Ok(())
}

#[test]
fn field_cache_and_identity_survive_postponed_loading_and_save() -> Result<()> {
    for class in [Strict, Transitional] {
        let data = openxml(Doc, class, DOCUMENT)?;
        let source = "https://example.invalid/v";
        let xml=part(&data,PAGE)?.replace("<d:sectPr/>",&format!(r#"<d:p><d:fldSimple d:instr="INCLUDETEXT &quot;{source}&quot;"><d:r><d:t>{ORIGINAL}</d:t></d:r></d:fldSimple></d:p><d:sectPr/>"#));
        let bytes = with_parts(&data, &[(PAGE, xml.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        let first = session.document(id)?.snapshot()?;
        assert!(matches!(
            session.external_links(&first),
            Err(Error::Incomplete)
        ));
        let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
        session.publish_load(id, batch)?;
        assert!(matches!(
            session.external_links(&first),
            Err(Error::Incomplete)
        ));
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let links = session.external_links(&before)?;
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].kind, ExternalKind::Field);
        assert_eq!(links[0].source, source);
        assert_eq!(links[0].cache, Some(ORIGINAL.as_bytes()));
        let grant = session.authorize_external(id, links[0].id)?;
        let update = grant.update(before.version(), REVISED.as_bytes())?;
        let encoded = session.encode(&update, SaveTarget::NewFile)?;
        let (pkg, reopened) = Package::open(&encoded)?;
        let next = reopened.snapshot()?;
        assert_eq!(
            pkg.external_links(&next)?[0].cache,
            Some(REVISED.as_bytes())
        );
        let model = next.model();
        assert_eq!(
            model.object(model.order()[1])?,
            &Object::Paragraph(REVISED.into())
        );
        let conversion = session.plan_conversion(&update, Odt(OdfVersion::V1_4))?;
        assert!(conversion.requires_confirmation());
        assert!(matches!(
            conversion.encode(),
            Err(Error::ConfirmationRequired)
        ));
        let (_, converted) = Package::open(&conversion.encode_confirmed()?)?;
        let current = converted.snapshot()?;
        let contents = current.model();
        assert_eq!(
            contents.object(contents.order()[1])?,
            &Object::Paragraph(REVISED.into())
        );
        let undo = doc.undo(update.version())?;
        assert_eq!(
            session.external_links(&undo)?[0].cache,
            Some(ORIGINAL.as_bytes())
        );
    }
    Ok(())
}

#[test]
fn linked_image_updates_only_accept_passive_content() -> Result<()> {
    let input = image_source(Strict, REF, true, false)?;
    let (pkg, doc) = Package::open(&input)?;
    let before = doc.snapshot()?;
    let id = pkg.external_links(&before)?[0].id;
    let grant = pkg.authorize_external(&doc, id)?;
    for content in [
        "<set/>",
        "<animateMotion/>",
        "<style/>",
        "<foreignObject/>",
        r#"<use href="https://example.invalid/x.svg"/>"#,
        r#"<path fill="url(1)"/>"#,
        "<?xml-stylesheet?>",
    ] {
        let image = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{content}</svg>"#);
        assert!(grant.update(before.version(), image.as_bytes()).is_err());
        assert_eq!(doc.snapshot()?.version(), before.version());
        assert_eq!(pkg.external_links(&before)?[0].cache, Some(BEFORE));
    }
    Ok(())
}

#[test]
fn changing_an_images_media_type_binds_a_new_part_without_mislabeling_it() -> Result<()> {
    let gif =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;";
    for class in [Strict, Transitional] {
        let input = image_source(class, REF, true, false)?;
        let (package, doc) = Package::open(&input)?;
        let snapshot = doc.snapshot()?;
        let id = package.external_links(&snapshot)?[0].id;
        let grant = package.authorize_external(&doc, id)?;
        let updated = grant.update(snapshot.version(), gif)?;
        let bytes = package.encode(&updated)?;
        let (output, opened) = Package::open(&bytes)?;
        assert_eq!(
            output.external_links(&opened.snapshot()?)?[0].cache,
            Some(gif.as_slice())
        );
        assert_eq!(output.part("assets/old.svg")?, BEFORE);
        assert!(part(&bytes, "[Content_Types].xml")?.contains("image/gif"));
        let next = grant.update(updated.version(), AFTER)?;
        let (output, opened) = Package::open(&package.encode(&next)?)?;
        assert_eq!(
            output.external_links(&opened.snapshot()?)?[0].cache,
            Some(AFTER)
        );
    }
    Ok(())
}
