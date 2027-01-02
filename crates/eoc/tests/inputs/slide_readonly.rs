use super::slide_settings::{configured_deck, pages};
use super::*;
use eoc_model::{Capability, DiagnosticKind, Document, Location, SlideSettings};

const TYPES_PART: &str = "[Content_Types].xml";

fn preview(doc: &Document, reason: DiagnosticKind, loaded: usize) -> Result<Snapshot> {
    assert!(doc.is_read_only());
    let snapshot = doc.snapshot()?;
    pages(&snapshot, &[1, 2, 3][..loaded])?;
    let model = snapshot.model();
    let locks: Vec<_> = model
        .diagnostics()
        .filter(|d| d.blocks_save && d.kind != DiagnosticKind::Loading)
        .map(|d| (d.kind, &d.location, d.level))
        .collect();
    assert_eq!(locks, [(reason, &Location::Document, Capability::ReadOnly)]);
    assert_eq!(
        model
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::Loading),
        loaded < 3
    );
    for &object in model.order() {
        assert_eq!(model.capability(object)?, Capability::ReadOnly);
    }
    let slide = model.slides()[0];
    let edit = doc.edit(snapshot.version(), |tx| {
        tx.set_slide_settings(slide, SlideSettings::default())
    });
    assert!(matches!(edit, Err(ModelError::ReadOnly)));
    assert_eq!(doc.mark_saved(&snapshot), Err(ModelError::ReadOnly));
    assert_eq!(doc.snapshot()?.version(), snapshot.version());
    assert!(!doc.is_modified()?);
    Ok(snapshot)
}

fn check_read_only(bytes: &[u8], input: Input, reason: DiagnosticKind) -> Result<()> {
    let (package, doc) = Package::open(bytes)?;
    assert_eq!(package.input(), input);
    package.check_show_comment()?;
    let full = preview(&doc, reason, 3)?;
    assert_eq!(package.encode(&full), Err(Error::ReadOnly));
    for target in formats().filter(|f| f.app() == Show && Input::Document(*f) != input) {
        let refused = package.plan_conversion(&full, target).err();
        assert_eq!(refused, Some(Error::ReadOnly), "{target:?}");
    }

    with_file(bytes, |file| {
        let mut session = Session::default();
        let id = session.open_first(
            Source {
                file,
                credential: None,
            },
            1,
        )?;
        assert_eq!(session.input(id)?, input);
        for loaded in 1..=3 {
            if loaded > 1 {
                let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
                session.publish_load(id, batch)?;
            }
            session.check_show_comment(id)?;
            let snapshot = preview(session.document(id)?, reason, loaded)?;
            for target in [SaveTarget::Original, SaveTarget::NewFile] {
                assert_eq!(session.encode(&snapshot, target), Err(Error::ReadOnly));
            }
        }
        assert!(session.prepare_load(id, 1)?.is_none());
        session.close(id)?;
        Ok(())
    })
}

#[test]
fn signed_presentations_show_the_scoreboard_and_timer_without_unlocking() -> Result<()> {
    for format in formats().filter(|f| f.app() == Show) {
        let bytes = configured_deck(format)?;
        let signed = match format {
            Pptx(_) => {
                let types = part(&bytes, TYPES_PART)?.replace(
                    "</Types>",
                    concat!(
                        r#"<Override PartName="/_xmlsignatures/sig1.xml" "#,
                        r#"ContentType="application/vnd.openxmlformats-package.digital-signature-xmlsignature+xml"/></Types>"#
                    ),
                );
                let signature = br#"<Signature xmlns="http://www.w3.org/2000/09/xmldsig#"/>"#;
                with_parts(
                    &bytes,
                    &[(TYPES_PART, types.as_bytes()), ("_xmlsignatures/sig1.xml", signature)],
                )?
            }
            Odp(_) => with_parts(
                &bytes,
                &[(
                    "META-INF/documentsignatures.xml",
                    br#"<document-signatures xmlns="urn:oasis:names:tc:opendocument:xmlns:digitalsignature:1.0"/>"#,
                )],
            )?,
            _ => unreachable!(),
        };
        check_read_only(
            &signed,
            Input::Document(format),
            DiagnosticKind::SignedDocument,
        )?;
    }
    Ok(())
}

#[test]
fn pptm_shows_the_scoreboard_and_timer_without_unlocking() -> Result<()> {
    let bytes = configured_deck(Pptx(Transitional))?;
    let types = part(&bytes, TYPES_PART)?.replace(
        "application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml",
        "application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml",
    );
    let pptm = with_parts(&bytes, &[(TYPES_PART, types.as_bytes())])?;
    check_read_only(
        &pptm,
        Input::MacroEnabled(Show),
        DiagnosticKind::MacroEnabled,
    )
}
