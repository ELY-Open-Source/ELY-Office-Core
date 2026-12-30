use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use eoc::model::{
    Alignment, EditTarget, Format, Object, ParagraphFormat, Script, Snapshot, TextFormat,
};
use eoc::{
    Conformance, ConversionEffect, ConversionSubject, DocumentApp, FileFormat, ImportFormat, Input,
    OdfVersion, Progress, SaveTarget, Session, Source, probe, probe_file,
};
use eoc_io::{Error, Package, Result};

const TARGETS: [FileFormat; 6] = [
    FileFormat::Docx(Conformance::Strict),
    FileFormat::Docx(Conformance::Transitional),
    FileFormat::Odt(OdfVersion::V1_2),
    FileFormat::Odt(OdfVersion::V1_3),
    FileFormat::Odt(OdfVersion::V1_4),
    FileFormat::Odt(OdfVersion::V1_4Extended),
];

const RICH: &[u8] = concat!(
    r"{\rtf1\ansi\ansicpg1252\deff0\uc1",
    r"{\fonttbl{\f0\fnil\fcharset0 A;}{\f1\fnil\fcharset134 B;}}",
    r"{\colortbl;\red7\green8\blue9;\red255\green255\blue0;}",
    r"\qc\outlinelevel1\fs21\b\cf1 A{\f1\i\b0\highlight2 \'d6\'d0\'ce\'c4}{\super 2}\plain Z\par",
    r"\pard\qr \u20013?\u25991?\tab B\line {\sub 1}\par",
    r"\pard\ql \u-10179?\u-8704?\'e9}",
)
.as_bytes();

fn with_source(
    bytes: &[u8],
    extension: &str,
    run: impl FnOnce(&File) -> Result<()> + std::panic::UnwindSafe,
) -> Result<()> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(format!(
            ".legacy-word-{}-{number}.{extension}",
            std::process::id()
        ));
    let mut writer = File::create_new(&path)?;
    let source = &path;
    let result = std::panic::catch_unwind(move || -> Result<()> {
        writer.write_all(bytes)?;
        drop(writer);
        let mut file = File::open(source)?;
        file.seek(SeekFrom::Start(1))?;
        run(&file)?;
        assert_eq!(file.stream_position()?, 1);
        assert_eq!(std::fs::read(source)?, bytes);
        Ok(())
    });
    std::fs::remove_file(path)?;
    result.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

fn paragraphs(snapshot: &Snapshot, expected: &[&str]) -> Result<()> {
    let model = snapshot.model();
    assert_eq!(model.order().len(), expected.len());
    for (&id, &text) in model.order().iter().zip(expected) {
        assert_eq!(model.object(id)?, &Object::Paragraph(text.into()));
    }
    Ok(())
}

fn same_formatting(before: &Snapshot, current: &Snapshot) -> Result<()> {
    let a = before.model();
    let b = current.model();
    assert_eq!(a.order().len(), b.order().len());
    for (&left, &right) in a.order().iter().zip(b.order()) {
        assert_eq!(a.object(left)?, b.object(right)?);
        assert_eq!(a.paragraph_format(left)?, b.paragraph_format(right)?);
        assert_eq!(a.text_formats(left)?, b.text_formats(right)?);
    }
    Ok(())
}

fn check_rich(snapshot: &Snapshot) -> Result<()> {
    paragraphs(snapshot, &["A中文2Z", "中文\tB\n1", "😀é"])?;
    let model = snapshot.model();
    let first = model.order()[0];
    let second = model.order()[1];
    assert_eq!(
        model.paragraph_format(first)?,
        ParagraphFormat {
            alignment: Some(Alignment::Center),
            heading_level: NonZeroU32::new(2)
        }
    );
    assert_eq!(
        model.paragraph_format(second)?.alignment,
        Some(Alignment::End)
    );
    assert_eq!(
        model.paragraph_format(model.order()[2])?.alignment,
        Some(Alignment::Start)
    );
    let plain = Format {
        font_family: Some("A".into()),
        ..Format::default()
    };
    let strong = Format {
        font_size_hundredths_pt: NonZeroU32::new(1050),
        bold: Some(true),
        color_rgb: Some([7, 8, 9]),
        ..plain.clone()
    };
    let east = Format {
        font_family: Some("B".into()),
        bold: Some(false),
        italic: Some(true),
        highlight_rgb: Some([255, 255, 0]),
        ..strong.clone()
    };
    assert_eq!(
        model.text_formats(first)?,
        &[
            TextFormat {
                bytes: 0..1,
                format: strong.clone()
            },
            TextFormat {
                bytes: 1..7,
                format: east
            },
            TextFormat {
                bytes: 7..8,
                format: Format {
                    script: Some(Script::Superscript),
                    ..strong
                }
            },
            TextFormat {
                bytes: 8..9,
                format: plain.clone()
            },
        ]
    );
    assert_eq!(
        model.text_formats(second)?,
        &[
            TextFormat {
                bytes: 0..9,
                format: plain.clone()
            },
            TextFormat {
                bytes: 9..10,
                format: Format {
                    script: Some(Script::Subscript),
                    ..plain
                }
            },
        ]
    );
    Ok(())
}

#[test]
fn rtf_read_only_source_reopens_as_editable_native_documents_with_original_style_runs() -> Result<()>
{
    with_source(RICH, "rtf", |file| {
        let info = probe_file(file, Some(".rTf"))?;
        assert_eq!(info.content_type, "application/rtf");
        assert_eq!(info.input, Input::Import(ImportFormat::Rtf));
        assert!(!info.extension_conflict);
        assert!(probe(RICH, Some(".docx"))?.extension_conflict);
        let mut session = Session::default();
        let id = session.open(Source {
            file,
            credential: None,
        })?;
        assert_eq!(session.input(id)?, info.input);
        assert!(session.source(id)?.is_none());
        assert_eq!(session.check_source(id, file), Err(Error::NeedsNewFile));
        let doc = session.document(id)?;
        assert!(!doc.is_read_only());
        let original = doc.snapshot()?;
        check_rich(&original)?;
        assert_eq!(
            session.prepare_save(&original, SaveTarget::Original).err(),
            Some(Error::NeedsNewFile)
        );
        let first = original.model().order()[0];
        let edit = doc.edit(original.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(first), &[(1..4, "文")])?;
            tx.set_text_format(
                first,
                7..8,
                Format {
                    script: Some(Script::Subscript),
                    ..Format::default()
                },
            )
        })?;
        paragraphs(&edit, &["A文文2Z", "中文\tB\n1", "😀é"])?;
        assert_eq!(
            edit.model().text_formats(first)?[2].format.script,
            Some(Script::Subscript)
        );
        assert_eq!(
            session.encode(&edit, SaveTarget::Original),
            Err(Error::NeedsNewFile)
        );
        let undone = doc.undo(edit.version())?;
        check_rich(&undone)?;
        let default = session.encode(&undone, SaveTarget::NewFile)?;
        let (copy, reopened) = Package::open(&default)?;
        assert_eq!(
            copy.input(),
            Input::Document(DocumentApp::Doc.default_format())
        );
        check_rich(&reopened.snapshot()?)?;
        let redone = doc.redo(undone.version())?;
        same_formatting(&edit, &redone)?;
        for target in TARGETS {
            let plan = session.plan_conversion(&redone, target)?;
            assert!(!plan.requires_confirmation());
            let (package, doc) = Package::open(&plan.encode()?)?;
            assert_eq!(package.input(), Input::Document(target));
            assert!(!doc.is_read_only());
            let reopened = doc.snapshot()?;
            same_formatting(&redone, &reopened)?;
            let first = reopened.model().order()[0];
            let edited = doc.edit(reopened.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(first), &[(0..1, "B")])
            })?;
            let (_, saved) = Package::open(&package.encode(&edited)?)?;
            let saved = saved.snapshot()?;
            paragraphs(&saved, &["B文文2Z", "中文\tB\n1", "😀é"])?;
            same_formatting(&edited, &saved)?;
        }
        Ok(())
    })
}

#[test]
fn partial_rtf_import_keeps_history_and_reports_each_loss_once_before_export() -> Result<()> {
    let input = br#"{\rtf1\ansi A\par{\header X}{\field{\*\fldinst INCLUDETEXT "file:///X"}{\fldrslt {\b B}}}\par{\*\xyz C}\u20013?}"#;
    let mut session = Session::default();
    let id = session.open_first_bytes(input, 1)?;
    assert_eq!(
        session.load_progress(id)?.body,
        Progress {
            loaded: 1,
            total: 3
        }
    );
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    let first = original.model().order()[0];
    let changed = doc.edit(original.version(), |tx| {
        tx.replace_utf8(EditTarget::Object(first), &[(0..1, "Z")])
    })?;
    assert_eq!(
        session.encode(&changed, SaveTarget::NewFile),
        Err(Error::Incomplete)
    );
    for loaded in 2..=3 {
        let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
        session.publish_load(id, batch)?;
        assert_eq!(
            session.load_progress(id)?.body,
            Progress { loaded, total: 3 }
        );
    }
    let doc = session.document(id)?;
    let complete = doc.snapshot()?;
    paragraphs(&complete, &["Z", "B", "中"])?;
    assert_eq!(
        complete.model().text_formats(complete.model().order()[1])?,
        &[TextFormat {
            bytes: 0..1,
            format: Format {
                bold: Some(true),
                ..Format::default()
            }
        }]
    );
    let undone = doc.undo(complete.version())?;
    paragraphs(&undone, &["A", "B", "中"])?;
    let redone = doc.redo(undone.version())?;
    same_formatting(&complete, &redone)?;
    assert_eq!(
        session.encode(&redone, SaveTarget::NewFile),
        Err(Error::ConfirmationRequired)
    );
    for target in TARGETS {
        let plan = session.plan_conversion(&redone, target)?;
        assert!(plan.requires_confirmation());
        assert_eq!(plan.encode(), Err(Error::ConfirmationRequired));
        let mut losses = Vec::new();
        for diff in plan.differences() {
            if let ConversionSubject::Markup { part, name, bytes } = &diff.subject {
                assert_eq!(part, "rtf");
                losses.push((name.as_str(), diff.effect, &input[bytes.clone()]));
            }
        }
        assert_eq!(
            losses,
            [
                (
                    "header",
                    ConversionEffect::Discard,
                    br"{\header X}".as_slice()
                ),
                (
                    "field",
                    ConversionEffect::Flatten,
                    br#"{\field{\*\fldinst INCLUDETEXT "file:///X"}{\fldrslt {\b B}}}"#.as_slice()
                ),
                ("xyz", ConversionEffect::Discard, br"{\*\xyz C}".as_slice()),
            ]
        );
        let (package, doc) = Package::open(&plan.encode_confirmed()?)?;
        let content = if matches!(target, FileFormat::Docx(_)) {
            "word/document.xml"
        } else {
            "content.xml"
        };
        let xml = str::from_utf8(package.part(content)?).map_err(|_| Error::InvalidXml)?;
        assert!(!xml.contains("file:///X") && !xml.contains("INCLUDETEXT"));
        same_formatting(&redone, &doc.snapshot()?)?;
    }
    Ok(())
}

#[test]
fn equivalent_utf16_text_and_rtf_preserve_new_direct_formatting_after_native_conversion()
-> Result<()> {
    let text: Vec<_> = "\u{feff}A\t中\r\n\r\n😀"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    let rtf = br"{\rtf1 A\tab \u20013?\par\par\u-10179?\u-8704?}";
    for (bytes, kind, extension) in [
        (text.as_slice(), ImportFormat::Txt, "txt"),
        (rtf.as_slice(), ImportFormat::Rtf, "rtf"),
    ] {
        with_source(bytes, extension, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            assert_eq!(session.input(id)?, Input::Import(kind));
            assert!(session.source(id)?.is_none());
            let doc = session.document(id)?;
            let original = doc.snapshot()?;
            paragraphs(&original, &["A\t中", "", "😀"])?;
            let p = original.model().order()[0];
            let change = doc.edit(original.version(), |tx| {
                tx.set_text_format(
                    p,
                    2..5,
                    Format {
                        italic: Some(true),
                        script: Some(Script::Baseline),
                        highlight_rgb: Some([23, 45, 67]),
                        ..Format::default()
                    },
                )
            })?;
            assert_eq!(
                session.prepare_save(&change, SaveTarget::Original).err(),
                Some(Error::NeedsNewFile)
            );
            for target in TARGETS {
                let plan = session.plan_conversion(&change, target)?;
                assert!(!plan.requires_confirmation());
                let (_, doc) = Package::open(&plan.encode()?)?;
                same_formatting(&change, &doc.snapshot()?)?;
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn a_valid_first_paragraph_cannot_hide_a_malformed_rtf_tail() {
    for input in [
        br"{\rtf1 A\par\u-10179?}".as_slice(),
        br"{\rtf1 A\par{\*\x\bin15 U}}",
        br"{\rtf1 A\par\ansicpg936\'d6}",
        br"{\rtf1 A\par\cf2 B}",
    ] {
        assert!(matches!(
            probe(input, Some("rtf")),
            Err(Error::InvalidPackage)
        ));
        let mut session = Session::default();
        assert!(matches!(
            session.open_first_bytes(input, 1),
            Err(Error::InvalidPackage)
        ));
        assert!(matches!(
            session.open_bytes(input),
            Err(Error::InvalidPackage)
        ));
    }
}
