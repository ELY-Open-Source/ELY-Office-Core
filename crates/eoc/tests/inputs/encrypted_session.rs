use std::num::NonZeroU64;

use super::*;
use eoc::desk::{Answer, Basis, Clipboard, Command, Desk, Query, Question, Request, Update};
use eoc::model::DocumentId;
use eoc::{EditTarget, Encryption, Layout, SavePlan};
use msoffice_crypto::{EncryptParams, encrypt_ooxml_with_params};

pub(super) const PASSWORD: &str = "test-only-SDK-文件🔏";
pub(super) const OTHER: &str = "test-only-SDK-other";

pub(super) fn profile(format: FileFormat) -> Encryption {
    match format {
        Docx(_) | Xlsx(_) | Pptx(_) => Encryption::OfficeAgile,
        Odt(_) | Ods(_) | Odp(_) => Encryption::OpenDocument { can_save: true },
    }
}

pub(super) fn encrypt(plain: &[u8], format: FileFormat, password: &str) -> Vec<u8> {
    match profile(format) {
        Encryption::OfficeAgile => {
            let params = EncryptParams {
                spin_count: 1000,
                ..EncryptParams::default()
            };
            encrypt_ooxml_with_params(plain, password, params).unwrap()
        }
        Encryption::OpenDocument { .. } => {
            let params = odf_crypto::Argon2Params::new(2, 128, 2).unwrap();
            odf_crypto::encrypt_with_params(plain, password, params).unwrap()
        }
    }
}

fn reopen(bytes: &[u8], format: FileFormat) -> Result<Snapshot> {
    let mut session = Session::default();
    assert_eq!(session.open_bytes(bytes), Err(Error::CredentialRequired));
    assert_eq!(
        session.open_encrypted_bytes(bytes, OTHER.as_bytes()),
        Err(Error::InvalidCredential)
    );
    let id = session.open_encrypted_bytes(bytes, PASSWORD.as_bytes())?;
    assert_eq!(session.input(id)?, Input::Document(format));
    assert_eq!(session.encryption(id)?, Some(profile(format)));
    assert!(session.source(id)?.is_none());
    let doc = session.document(id)?;
    assert!(!doc.is_read_only() && !doc.is_modified()?);
    let snapshot = doc.snapshot()?;
    assert_eq!(
        session.encode(&snapshot, SaveTarget::Original).err(),
        Some(Error::NeedsNewFile)
    );
    Ok(snapshot)
}

#[test]
fn protected_slide_ranges_keep_the_original_authorization_and_reject_a_change_of_family()
-> Result<()> {
    let pptx = Pptx(Strict);
    let odp = Odp(OdfVersion::V1_4);
    for (format, incompatible) in [(pptx, odp), (odp, pptx)] {
        let plain = slide_settings::configured_deck(format)?;
        let bytes = encrypt(&plain, format, PASSWORD);
        let mut session = Session::default();
        let id = session.open_encrypted_bytes(&bytes, PASSWORD.as_bytes())?;
        assert_eq!(session.encryption(id)?, Some(profile(format)));
        let doc = session.document(id)?;
        let original = doc.snapshot()?;
        let saved = doc.saved_revision()?;
        let model = original.model();
        assert_eq!(model.slides().len(), 3);
        assert_eq!(model.order().len(), 2);
        assert_eq!(model.object(model.order()[0])?, &object(Show, ORIGINAL)?);
        assert_eq!(model.object(model.order()[1])?, &object(Show, REVISED)?);
        let selected = [model.slides()[2]];
        assert_eq!(model.slide_of(model.order()[1])?, Some(selected[0]));
        let options = eoc::SlideRangeOptions::default();
        assert_eq!(
            session
                .plan_slide_range(&original, &selected, incompatible, options)
                .err(),
            Some(Error::ProtectionRequired)
        );
        let plan = session.plan_slide_range(&original, &selected, format, options)?;
        assert_eq!(plan.slides(), selected);
        assert!(plan.dependencies().is_empty());
        let output = plan.encode()?;
        let copy = reopen(&output, format)?;
        slide_settings::pages(&copy, &[3])?;
        assert_eq!(doc.snapshot()?.version(), original.version());
        assert_eq!(doc.saved_revision()?, saved);
        assert!(!doc.is_modified()?);
        assert!(!doc.can_undo(original.version())?);
    }
    Ok(())
}

#[test]
fn file_credentials_and_encrypted_saves_stay_with_the_opening_session() -> Result<()> {
    for format in [Docx(Strict), Odt(OdfVersion::V1_4)] {
        let (_, plain) = blank_and_first(format, ORIGINAL)?;
        let bytes = encrypt(&plain, format, PASSWORD);
        with_file(&bytes, |file| {
            let modified = file.metadata()?.modified()?;
            let credential = PASSWORD.as_bytes();
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: Some(credential),
            })?;
            let bound = session.source(id)?.unwrap();
            assert!(std::ptr::eq(bound.file, file));
            assert!(std::ptr::eq(bound.credential.unwrap(), credential));
            assert_eq!(session.encryption(id)?, Some(profile(format)));
            session.check_source(id, file)?;
            for (credential, expected) in [
                (None, Error::CredentialRequired),
                (Some(OTHER.as_bytes()), Error::InvalidCredential),
            ] {
                assert_eq!(session.open(Source { file, credential }), Err(expected));
            }
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            assert_eq!(
                session.prepare_save(&before, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            let (paragraph, value) = revision(&before, Doc)?;
            let edited = doc.edit(before.version(), |tx| tx.replace(paragraph, value))?;

            let mut other = Session::default();
            let second = encrypt(&plain, format, OTHER);
            with_file(&second, |current| {
                assert_eq!(session.check_source(id, current), Err(Error::SourceChanged));
                Ok(())
            })?;
            let memory = other.open_encrypted_bytes(&second, OTHER.as_bytes())?;
            assert!(other.source(memory)?.is_none());
            assert_eq!(other.check_source(memory, file), Err(Error::NeedsNewFile));
            assert_eq!(other.source(id).err(), Some(ModelError::WrongDocument));
            let wrong = Error::Model(ModelError::WrongDocument);
            assert_eq!(other.check_source(id, file), Err(wrong));
            assert_eq!(session.encryption(memory), Err(wrong));
            for target in [SaveTarget::Original, SaveTarget::NewFile] {
                assert_eq!(other.encode(&edited, target).err(), Some(wrong));
                let SavePlan::Write(output) = session.prepare_save(&edited, target)? else {
                    return Err(Error::Unrepresentable);
                };
                check_contents(&reopen(&output, format)?, Doc, Some(REVISED))?;
            }
            assert_eq!(doc.snapshot()?.version(), edited.version());
            assert!(doc.is_modified()?);
            assert_eq!(doc.saved_revision()?, 0);
            session.check_source(id, file)?;
            session.close(id)?;
            assert_eq!(session.source(id).err(), Some(ModelError::WrongDocument));
            assert_eq!(
                session.encode(&edited, SaveTarget::NewFile).err(),
                Some(wrong)
            );
            assert_eq!(file.metadata()?.modified()?, modified);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn progressive_open_checks_the_original_ciphertext_even_when_plain_content_matches() -> Result<()> {
    for (format, plain) in two_sheet_inputs()? {
        let bytes = encrypt(&plain, format, PASSWORD);
        let replacement = encrypt(&plain, format, PASSWORD);
        assert!(bytes != replacement);
        with_path(&bytes, |file, path| {
            let mut session = Session::default();
            let source = |credential| Source { file, credential };
            assert_eq!(
                session.open_first(source(None), 1),
                Err(Error::CredentialRequired)
            );
            let id = session.open_first(source(Some(PASSWORD.as_bytes())), 1)?;
            assert_eq!(session.encryption(id)?, Some(profile(format)));
            session.check_source(id, file)?;
            let partial = session.document(id)?.snapshot()?;
            check_first_sheet(&partial, format, ORIGINAL)?;
            assert_eq!(
                session.prepare_save(&partial, SaveTarget::Original).err(),
                Some(Error::Incomplete)
            );
            let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
            session.publish_load(id, batch)?;
            let full = session.document(id)?.snapshot()?;
            revision(&full, Table)?;
            assert_eq!(
                session.prepare_save(&full, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            std::fs::write(path, &replacement)?;
            assert_eq!(session.check_source(id, file), Err(Error::SourceChanged));
            assert_eq!(
                session.prepare_save(&full, SaveTarget::Original).err(),
                Some(Error::SourceChanged)
            );
            assert_eq!(
                session.encode(&full, SaveTarget::Original).err(),
                Some(Error::SourceChanged)
            );
            let copy = session.encode(&full, SaveTarget::NewFile)?;
            revision(&reopen(&copy, format)?, Table)?;
            assert!(std::fs::read(path)? == replacement);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn encrypted_templates_save_only_as_protected_native_documents() -> Result<()> {
    for (app, family, kind) in [
        (Doc, "wordprocessingml", "text"),
        (Table, "spreadsheetml", "spreadsheet"),
        (Show, "presentationml", "presentation"),
    ] {
        let office =
            format!("application/vnd.openxmlformats-officedocument.{family}.template.main+xml");
        let mime = format!("application/vnd.oasis.opendocument.{kind}");
        for (format, plain) in [
            (app.ooxml(Strict), openxml(app, Strict, &office)?),
            (app.odf(OdfVersion::V1_4), odf(app, &mime, "1.4")?),
        ] {
            let bytes = encrypt(&plain, format, PASSWORD);
            with_file(&bytes, |file| {
                let modified = file.metadata()?.modified()?;
                let mut session = Session::default();
                let id = session.open(Source {
                    file,
                    credential: Some(PASSWORD.as_bytes()),
                })?;
                assert_eq!(session.input(id)?, Input::Template(format));
                assert_eq!(session.encryption(id)?, Some(profile(format)));
                assert!(session.source(id)?.is_none());
                let doc = session.document(id)?;
                let before = doc.snapshot()?;
                let (object, value) = revision(&before, app)?;
                let edited = doc.edit(before.version(), |tx| tx.replace(object, value))?;
                assert_eq!(
                    session.prepare_save(&edited, SaveTarget::Original).err(),
                    Some(Error::NeedsNewFile)
                );
                assert_eq!(
                    session.encode(&edited, SaveTarget::Original).err(),
                    Some(Error::NeedsNewFile)
                );
                let output = session.encode(&edited, SaveTarget::NewFile)?;
                if matches!(format, Odt(_) | Ods(_) | Odp(_)) {
                    assert_eq!(part(&output, "mimetype")?, mime);
                }
                let saved = reopen(&output, format)?;
                let (old, new) = (edited.model(), saved.model());
                assert_eq!(old.order().len(), new.order().len());
                for (&a, &b) in old.order().iter().zip(new.order()) {
                    assert_eq!(old.object(a)?, new.object(b)?);
                }
                assert!(doc.is_modified()?);
                assert_eq!(doc.saved_revision()?, 0);
                assert_eq!(file.metadata()?.modified()?, modified);
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn confirmed_unsigned_copy_keeps_protection_after_closing_the_signed_source() -> Result<()> {
    for (format, plain, signature) in [
        (
            Docx(Strict),
            signature::signed_docx(Strict, "")?,
            "_xmlsignatures/sig.xml",
        ),
        (
            Odt(OdfVersion::V1_4),
            signature::signed_odt()?,
            "META-INF/documentsignatures.xml",
        ),
    ] {
        let bytes = encrypt(&plain, format, PASSWORD);
        with_file(&bytes, |file| {
            let modified = file.metadata()?.modified()?;
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: Some(PASSWORD.as_bytes()),
            })?;
            let original = session.document(id)?;
            assert!(original.is_read_only());
            let before = original.snapshot()?;
            assert_eq!(
                session.encode(&before, SaveTarget::Original).err(),
                Some(Error::ReadOnly)
            );
            let plan = session.plan_unsigned_copy(&before)?;
            assert_eq!(
                session.open_unsigned_copy(plan, false),
                Err(Error::ConfirmationRequired)
            );
            let plan = session.plan_unsigned_copy(&before)?;
            assert!(plan.changes().iter().any(|change| {
                change.part == signature && change.action == eoc::CleanAction::Remove
            }));
            let copy = session.open_unsigned_copy(plan, true)?;
            assert_ne!(copy, id);
            assert!(session.source(copy)?.is_none());
            assert_eq!(session.check_source(copy, file), Err(Error::NeedsNewFile));
            assert_eq!(session.encryption(copy)?, Some(profile(format)));
            assert!(!session.parts(copy)?.any(|part| part.name == signature));
            assert!(session.part(id, signature)? == part(&plain, signature)?.as_bytes());
            let original = session.document(id)?;
            assert!(original.is_read_only() && !original.is_modified()?);
            let after = original.snapshot()?;
            assert_eq!(after.version(), before.version());
            check_contents(&after, Doc, Some(ORIGINAL))?;
            session.check_source(id, file)?;
            session.close(id)?;

            let doc = session.document(copy)?;
            let start = doc.snapshot()?;
            let (paragraph, value) = revision(&start, Doc)?;
            let edited = doc.edit(start.version(), |tx| tx.replace(paragraph, value))?;
            assert_eq!(
                session.encode(&edited, SaveTarget::Original).err(),
                Some(Error::NeedsNewFile)
            );
            let output = session.encode(&edited, SaveTarget::NewFile)?;
            check_contents(&reopen(&output, format)?, Doc, Some(REVISED))?;
            assert_eq!(file.metadata()?.modified()?, modified);
            Ok(())
        })?;
    }
    Ok(())
}

fn step(
    (desk, session, id): (&mut Desk, &Session<'_>, DocumentId),
    clipboard: &mut Clipboard,
    command: Command,
) -> Update {
    let request = Request {
        basis: Basis::revision(0),
        view: (!matches!(command, Command::HoldClip(_))).then_some(1),
        command,
    };
    desk.apply(session, id, clipboard, &request, &|| false)
        .unwrap()
}

#[test]
fn a_clip_says_that_its_source_was_encrypted_wherever_it_goes() -> Result<()> {
    for format in [Docx(Strict), Odt(OdfVersion::V1_4), Pptx(Strict)] {
        let (_, plain) = blank_and_first(format, ORIGINAL)?;
        for protected in [false, true] {
            let mut session = Session::default();
            let id = if protected {
                let bytes = encrypt(&plain, format, PASSWORD);
                session.open_encrypted_bytes(&bytes, PASSWORD.as_bytes())?
            } else {
                session.open_bytes(&plain)?
            };
            let object = *session
                .document(id)?
                .snapshot()?
                .model()
                .order()
                .last()
                .unwrap();
            let (mut desk, mut clipboard) = (Desk::default(), Clipboard::default());
            let attach = Command::AttachView(Layout {
                content_width_emu: NonZeroU64::new(9_525_000).unwrap(),
                content_height_emu: NonZeroU64::new(19_050_000).unwrap(),
            });
            let select = Command::SelectTargets(vec![EditTarget::Object(object)]);
            for command in [attach, select] {
                step((&mut desk, &session, id), &mut clipboard, command);
            }
            let copied = step((&mut desk, &session, id), &mut clipboard, Command::Copy).copied;
            let copied = copied.unwrap();
            assert_eq!(copied.confidential, protected, "{format:?}");
            let question = Question {
                basis: Basis::revision(0),
                query: Query::ClipPackage(copied.clip),
            };
            let answer = desk
                .ask(&session, id, &clipboard, &question, &|| false)
                .unwrap();
            let Answer::ClipPackage(data) = answer else {
                panic!("a package")
            };

            // The next session reads it without a credential and still knows.
            let mut other = Session::default();
            let second = other.create(format)?;
            let (mut desk, mut clipboard) = (Desk::default(), Clipboard::default());
            let hold = Command::HoldClip(data);
            let held = step((&mut desk, &other, second), &mut clipboard, hold).copied;
            assert_eq!(held.unwrap().confidential, protected);
        }
    }
    Ok(())
}
