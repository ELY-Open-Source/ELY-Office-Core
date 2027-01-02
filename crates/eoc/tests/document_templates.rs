use std::fs::{self, File};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicUsize, Ordering};

use eoc::doc::{PageContext, Template, page_text};
use eoc::model::{
    Alignment, CharacterStyle, DocumentId, Field, Format, HeaderRun, Model, ModelError, NamedStyle,
    Object, Snapshot, Style, StyleKind,
};
use eoc::{
    Conformance::{Strict, Transitional},
    EditTarget, FileError, FileFormat,
    FileFormat::{Docx, Odt},
    Input,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    Progress, SavePlan, SaveTarget, Session, Source,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

type Result<T> = std::result::Result<T, FileError>;
const FORMATS: [FileFormat; 6] = [
    Docx(Strict),
    Docx(Transitional),
    Odt(V1_2),
    Odt(V1_3),
    Odt(V1_4),
    Odt(V1_4Extended),
];

fn letter() -> Template<'static> {
    Template::Letter {
        date: "2026",
        recipient: "1\r\n2",
        subject: "EOC",
        body: "形式\n\n形势",
        signature: "3",
    }
}

fn paragraphs(model: &Model, text: &[&str]) -> Result<()> {
    assert_eq!(model.order().len(), text.len());
    for (&id, &expected) in model.order().iter().zip(text) {
        assert_eq!(model.object(id)?, &Object::Paragraph(expected.into()));
    }
    Ok(())
}

fn title(model: &Model, index: usize, size: u32) -> Result<()> {
    let id = model.order()[index];
    let [run] = model.text_formats(id)? else {
        return Err(FileError::InvalidPackage);
    };
    assert_eq!(run.bytes, 0..EditTarget::Object(id).text(model)?.len());
    assert_eq!(run.format.bold, Some(true));
    assert_eq!(run.format.font_size_hundredths_pt, NonZeroU32::new(size));
    let flow = &model.paragraph_properties(id)?.flow;
    assert_eq!(
        (flow.after, flow.keep_next, flow.widow_control),
        (Some(240), Some(true), Some(true))
    );
    Ok(())
}

fn check_report(model: &Model) -> Result<()> {
    paragraphs(model, &["EOC", "0", "1", "形式", "形势", "2", "EOC"])?;
    let ids = model.order();
    title(model, 0, 2200)?;
    for i in [0, 1] {
        assert_eq!(
            model.paragraph_format(ids[i])?.alignment,
            Some(Alignment::Center)
        );
    }
    for i in [2, 5] {
        title(model, i, 1600)?;
        assert_eq!(
            model.paragraph_format(ids[i])?.heading_level,
            NonZeroU32::new(1)
        );
    }
    let section = model
        .paragraph_properties(ids[0])?
        .section
        .as_ref()
        .unwrap();
    assert_eq!(
        section.footer.odd.as_deref(),
        Some([HeaderRun::Field(Field::Page)].as_slice())
    );
    let page = page_text(
        model,
        ids[6],
        &PageContext {
            physical: 2,
            total: 3,
            starts: &Default::default(),
            date: "2026",
            references: &Default::default(),
        },
    )
    .unwrap();
    assert_eq!(page.footer, "2");
    Ok(())
}

fn check_letter(model: &Model, body: &str) -> Result<()> {
    paragraphs(model, &["2026", "1", "2", "EOC", body, "", "形势", "3"])?;
    let ids = model.order();
    for i in [0, 7] {
        assert_eq!(
            model.paragraph_format(ids[i])?.alignment,
            Some(Alignment::End)
        );
    }
    assert_eq!(
        model.paragraph_format(ids[3])?.alignment,
        Some(Alignment::Center)
    );
    title(model, 3, 1400)?;
    assert_eq!(model.paragraph_properties(ids[5])?.flow.after, Some(120));
    Ok(())
}

fn copy(session: &Session<'_>, snapshot: &Snapshot) -> Result<Vec<u8>> {
    assert_eq!(
        session.prepare_save(snapshot, SaveTarget::Original),
        Err(FileError::NeedsNewFile)
    );
    let SavePlan::Write(bytes) = session.prepare_save(snapshot, SaveTarget::NewFile)? else {
        return Err(FileError::InvalidPackage);
    };
    Ok(bytes)
}

fn initial(session: &Session<'_>, id: DocumentId, format: FileFormat) -> Result<Snapshot> {
    assert_eq!(session.input(id)?, Input::Document(format));
    assert!(session.source(id)?.is_none());
    let doc = session.document(id)?;
    let snapshot = doc.snapshot()?;
    assert!(!doc.is_read_only() && !doc.is_modified()?);
    assert_eq!(doc.saved_revision()?, snapshot.version().revision);
    assert_eq!(
        doc.undo(snapshot.version()).err(),
        Some(ModelError::NothingToUndo)
    );
    Ok(snapshot)
}

#[test]
fn built_in_templates_start_as_clean_independent_documents_with_no_setup_history() -> Result<()> {
    for format in FORMATS {
        let mut session = Session::default();
        let blank = session.create(format)?;
        let report = session.create_from_template(
            format,
            Template::Report {
                title: "EOC",
                author: "0",
                chapters: &[("1", "形式\r\n形势"), ("2", "EOC")],
            },
        )?;
        let mail = session.create_from_template(format, letter())?;
        for id in [report, mail, blank] {
            let created = initial(&session, id, format)?;
            let bytes = copy(&session, &created)?;
            let reopened = session.open_bytes(&bytes)?;
            let saved = initial(&session, reopened, format)?;
            for snapshot in [&created, &saved] {
                let model = snapshot.model();
                if id == report {
                    check_report(model)?;
                } else if id == mail {
                    check_letter(model, "形式")?;
                } else {
                    paragraphs(model, &[""])?;
                    let p = model.order()[0];
                    assert!(model.text_formats(p)?.is_empty());
                    let section = model.paragraph_properties(p)?.section.as_deref();
                    let page = eoc::model::Section::default();
                    assert_eq!(section, matches!(format, Docx(_)).then_some(&page));
                    assert!(model.object_style(p)?.is_none());
                }
            }
        }
        for other in [FileFormat::Xlsx(Strict), FileFormat::Odp(V1_4)] {
            assert_eq!(
                session.create_from_template(other, letter()),
                Err(FileError::Unsupported)
            );
        }
    }
    Ok(())
}

fn local_template(format: FileFormat) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create_from_template(format, letter())?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let ids = before.model().order();
    let styled = doc.edit(before.version(), |tx| {
        let p = tx.insert_named_style(
            NamedStyle::new("EOC1", StyleKind::Paragraph),
            Style {
                parent: None,
                format: Format {
                    italic: Some(true),
                    ..Default::default()
                },
            },
        )?;
        let c = tx.insert_named_style(
            NamedStyle::new("EOC2", StyleKind::Character),
            Style {
                parent: None,
                format: Format {
                    color_rgb: Some([1, 2, 3]),
                    ..Default::default()
                },
            },
        )?;
        tx.set_style(ids[4], Some(p))?;
        let mut props = before.model().paragraph_properties(ids[7])?.clone();
        props.characters = vec![CharacterStyle {
            bytes: 0..1,
            style: c,
        }];
        tx.set_paragraph_properties(ids[7], props)
    })?;
    let encoded = copy(&session, &styled)?;
    let mut check = Session::default();
    let key = check.open_bytes(&encoded)?;
    let reopened = check.document(key)?.snapshot()?;
    check_styled(&reopened, "形式")?;
    let mut archive = ZipArchive::new(Cursor::new(encoded))?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let name = file.name()?.into_owned();
        let (from, to) = match name.as_str() {
            "[Content_Types].xml" => (
                "wordprocessingml.document.main+xml",
                "wordprocessingml.template.main+xml",
            ),
            "mimetype" | "META-INF/manifest.xml" => (
                "application/vnd.oasis.opendocument.text",
                "application/vnd.oasis.opendocument.text-template",
            ),
            _ => {
                zip.raw_copy_file(file)?;
                continue;
            }
        };
        let mut xml = String::new();
        file.read_to_string(&mut xml)?;
        assert_eq!(xml.matches(from).count(), 1);
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
        )?;
        zip.write_all(xml.replace(from, to).as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn with_file(bytes: &[u8], extension: &str, run: impl FnOnce(&File) -> Result<()>) -> Result<()> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let path =
        std::env::current_exe()?.with_extension(format!("{}-{id}.{extension}", std::process::id()));
    let mut created = File::create_new(&path)?;
    let result = (|| {
        created.write_all(bytes)?;
        drop(created);
        let mut file = File::open(&path)?;
        file.seek(SeekFrom::Start(11))?;
        run(&file)?;
        assert_eq!(file.stream_position()?, 11);
        assert_eq!(fs::read(&path)?, bytes);
        Ok(())
    })();
    fs::remove_file(path)?;
    result
}

#[track_caller]
fn check_styled(snapshot: &Snapshot, text: &str) -> Result<()> {
    let model = snapshot.model();
    check_letter(model, text)?;
    let ids = model.order();
    let p = model.style_by_key("EOC1").unwrap();
    let c = model.style_by_key("EOC2").unwrap();
    assert_eq!(model.object_style(ids[4])?, Some(p));
    assert_eq!(model.resolve_style(p)?.italic, Some(true));
    assert_eq!(
        model.paragraph_properties(ids[7])?.characters,
        [CharacterStyle {
            bytes: 0..1,
            style: c
        }]
    );
    assert_eq!(model.resolve_style(c)?.color_rgb, Some([1, 2, 3]));
    Ok(())
}

#[test]
fn local_dotx_and_ott_detach_each_instance_and_save_only_the_requested_revision() -> Result<()> {
    for format in FORMATS {
        let (source, target) = if matches!(format, Docx(_)) {
            ("dotx", "docx")
        } else {
            ("ott", "odt")
        };
        with_file(&local_template(format)?, source, |file| {
            let mut session = Session::default();
            let id = session.open_first(
                Source {
                    file,
                    credential: None,
                },
                1,
            )?;
            let peer = session.open(Source {
                file,
                credential: None,
            })?;
            assert_ne!(id, peer);
            for key in [id, peer] {
                assert_eq!(session.input(key)?, Input::Template(format));
                assert!(session.source(key)?.is_none());
                assert_eq!(
                    session.check_source(key, file),
                    Err(FileError::NeedsNewFile)
                );
            }
            assert_eq!(
                session.load_progress(id)?.body,
                Progress {
                    loaded: 1,
                    total: 8
                }
            );
            let partial = session.document(id)?.snapshot()?;
            assert_eq!(
                session.prepare_save(&partial, SaveTarget::NewFile),
                Err(FileError::Incomplete)
            );
            let batch = session.prepare_load(id, 7)?.ok_or(FileError::Incomplete)?;
            session.publish_load(id, batch)?;
            let doc = session.document(id)?;
            let before = doc.snapshot()?;
            assert!(!doc.is_modified()?);
            check_styled(&before, "形式")?;
            let styles = session
                .parts(id)?
                .find(|p| p.name == "styles.xml" || p.name.starts_with("word/styles"))
                .ok_or(FileError::InvalidPackage)?
                .name;
            let body = EditTarget::Object(before.model().order()[4]);
            let changed = doc.edit(before.version(), |tx| {
                tx.replace_utf8(body, &[(0.."形式".len(), "形势")])
            })?;
            let bytes = copy(&session, &changed)?;
            assert!(doc.is_modified()?);
            let later = doc.edit(changed.version(), |tx| {
                tx.replace_utf8(body, &[(0.."形势".len(), "EOC")])
            })?;
            with_file(&bytes, target, |saved| {
                let mut copy = Session::default();
                let opened = copy.open(Source {
                    file: saved,
                    credential: None,
                })?;
                assert_eq!(copy.input(opened)?, Input::Document(format));
                assert!(std::ptr::eq(copy.source(opened)?.unwrap().file, saved));
                let snapshot = copy.document(opened)?.snapshot()?;
                check_styled(&snapshot, "形势")?;
                assert_eq!(copy.part(opened, styles)?, session.part(id, styles)?);
                assert_eq!(
                    copy.prepare_save(&snapshot, SaveTarget::Original)?,
                    SavePlan::Unchanged
                );
                Ok(())
            })?;
            doc.mark_saved(&changed)?;
            assert_eq!(doc.saved_revision()?, changed.version().revision);
            assert!(doc.is_modified()?);
            check_styled(&doc.snapshot()?, "EOC")?;
            let at_save = doc.undo(later.version())?;
            assert!(!doc.is_modified()?);
            check_styled(&at_save, "形势")?;
            assert_eq!(
                session.prepare_save(&at_save, SaveTarget::Original),
                Err(FileError::NeedsNewFile)
            );
            let original = doc.undo(at_save.version())?;
            assert!(doc.is_modified()?);
            check_styled(&original, "形式")?;
            check_styled(&doc.redo(original.version())?, "形势")?;
            assert!(!doc.is_modified()?);
            assert!(!session.document(peer)?.is_modified()?);
            check_styled(&session.document(peer)?.snapshot()?, "形式")?;
            Ok(())
        })?;
    }
    Ok(())
}
