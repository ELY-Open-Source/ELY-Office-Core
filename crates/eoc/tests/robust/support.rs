//! Tries every reported capability, so that a wrong answer in either direction fails.
use std::fs::File;
use std::num::NonZeroU64;

use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::export::show::{self, Output};
use eoc::export::{DocumentOutput, PageSelection};
use eoc::model::{Cell, Drawing, Object, Shape, Snapshot, Table};
use eoc::render::simd::{Backend, Kernels, Operator};
use eoc::render::{DeviceRect, DisplayList, Viewport};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::text::Fonts;
use eoc::{
    Conformance, DocumentApp, Engine, Feature, FileFormat, FormatSupport, ImportFormat, Input,
    InstructionSet, Layout, Limits, SaveTarget, Session, Source, Support, SupportReason, delimited,
    probe,
};

use super::container::{unzip, zip};
use super::{legacy, rng::Rng};

const APPS: [DocumentApp; 3] = [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show];
const OFFICE: &str = "application/vnd.openxmlformats-officedocument";

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    let latin = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(latin.as_slice().into()).unwrap();
    fonts
}

fn created(app: DocumentApp) -> Snapshot {
    let mut session = Session::default();
    let id = session.create(app.default_format()).unwrap();
    session.document(id).unwrap().snapshot().unwrap()
}

fn paints() -> bool {
    let side = NonZeroU64::new(1 << 20).unwrap();
    let layout = Layout {
        content_width_emu: side,
        content_height_emu: side,
    };
    let view = Viewport::new(1, 1, 1., 1.).unwrap();
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 1,
        height: 1,
    };
    DisplayList::new(&created(DocumentApp::Doc), 0, layout, view, &[])
        .and_then(|list| list.paint(area, 4))
        .is_ok()
}

fn printed_sheet(fonts: &mut Fonts) -> Option<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(DocumentApp::Table.default_format()).ok()?;
    let document = session.document(id).ok()?;
    let before = document.snapshot().ok()?;
    let sheet = before.model().order()[0];
    let mut table = Table::new(1_048_576, 16_384).ok()?;
    let cell = Cell {
        text: "A".into(),
        ..Cell::default()
    };
    table.set(0, 0, cell).ok()?;
    let filled = document
        .edit(before.version(), |tx| {
            tx.replace(sheet, Object::Table(table))
        })
        .ok()?;
    let context = Context {
        now: 0.,
        seed: 0,
        cell_limit: 1 << 16,
    };
    let output = SheetOutput::new(&filled, sheet, Locale::EnUs, &context, 1, &mut || false).ok()?;
    SheetPages::new(
        &[output],
        fonts,
        &SheetOptions::default(),
        &PageSelection::default(),
        &mut || false,
    )
    .ok()?
    .pdf(&mut || false)
    .ok()
}

fn pdf(app: DocumentApp) -> Option<Vec<u8>> {
    let mut fonts = fonts();
    match app {
        DocumentApp::Doc => DocumentOutput::new(&created(app), &mut fonts, &Default::default())
            .ok()?
            .select(&PageSelection::default())
            .ok()?
            .pdf(&mut || false)
            .ok(),
        DocumentApp::Table => printed_sheet(&mut fonts),
        DocumentApp::Show => {
            let deck = created(app);
            let pages = deck.model().slides().to_vec();
            Output::new(&deck, &pages, &mut fonts, &show::Options::default())
                .ok()?
                .pdf(&mut || false)
                .ok()
        }
    }
}

#[test]
fn every_feature_is_reported_as_it_works() {
    let engine = Engine::new(Limits::default()).unwrap();
    // The match in `works` stops compiling when a feature is added without a trial.
    let works = |feature| match feature {
        Feature::CpuTiles => paints(),
        Feature::Pdf(app) => pdf(app).is_some_and(|bytes| bytes.starts_with(b"%PDF-")),
        Feature::GpuTiles | Feature::SharedSurface => cfg!(feature = "gpu"),
        Feature::MediaDecoding | Feature::PrinterAccess => false,
    };
    let features = [
        Feature::CpuTiles,
        Feature::GpuTiles,
        Feature::SharedSurface,
        Feature::MediaDecoding,
        Feature::PrinterAccess,
    ];
    for feature in features.into_iter().chain(APPS.map(Feature::Pdf)) {
        let support = engine.support(feature);
        let gap = support == Support::Unavailable(SupportReason::NotImplemented);
        let host = support == Support::Unavailable(SupportReason::HostProvides);
        assert_eq!(works(feature), !gap && !host, "{feature:?} {support:?}");
    }
}

#[test]
fn reported_instructions_are_those_the_kernels_run() {
    let sets = [
        (Backend::Portable, InstructionSet::Scalar),
        (Backend::Sse2, InstructionSet::Sse2),
        (Backend::Avx2, InstructionSet::Avx2),
        (Backend::Avx512, InstructionSet::Avx512),
        (Backend::Neon, InstructionSet::Neon),
    ];
    let info = Engine::new(Limits::default()).unwrap().info().instructions;
    for (backend, set) in sets {
        let runs = Kernels::with(backend).is_ok();
        assert_eq!(info.available.contains(&set), runs, "{set:?}");
        let used = Kernels::active().path(Operator::Blend) == backend;
        assert_eq!(info.active == set, used, "{set:?}");
    }
}

/// A new file with an object to edit, which the empty page of a new deck lacks.
fn native(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(format).unwrap();
    let document = session.document(id).unwrap();
    let mut snapshot = document.snapshot().unwrap();
    if let Some(&page) = snapshot.model().slides().first() {
        let side = 914_400;
        let square = Drawing {
            left_emu: side,
            top_emu: side,
            width_emu: side as u64,
            height_emu: side as u64,
            shape: Shape::Rectangle,
        };
        snapshot = document
            .edit(snapshot.version(), |tx| {
                tx.insert_on_slide(page, square).map(|_| ())
            })
            .unwrap();
    }
    session.encode(&snapshot, SaveTarget::NewFile).unwrap()
}

/// The new file of an app with its declared type replaced.
fn retyped(app: DocumentApp, from: &str, to: &str) -> Vec<u8> {
    edited(&native(app.default_format()), from, to)
}

fn edited(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
    let mut parts = unzip(bytes).unwrap();
    let mut changed = 0;
    for (name, data) in &mut parts {
        if ["[Content_Types].xml", "mimetype", "META-INF/manifest.xml"].contains(&name.as_str()) {
            let text = String::from_utf8(std::mem::take(data)).unwrap();
            changed += text.matches(from).count();
            *data = text.replace(from, to).into_bytes();
        }
    }
    assert!(changed > 0, "{from}");
    zip(&parts, true)
}

fn sample(input: Input) -> Vec<u8> {
    let main = |app| match app {
        DocumentApp::Doc => ("wordprocessingml.document", "word.document"),
        DocumentApp::Table => ("spreadsheetml.sheet", "excel.sheet"),
        DocumentApp::Show => ("presentationml.presentation", "powerpoint.presentation"),
    };
    let mut rng = Rng::new(7);
    match input {
        Input::Document(format) => native(format),
        Input::Template(format) if format == format.app().ooxml(Conformance::Transitional) => {
            let (from, _) = main(format.app());
            let family = from.split_once('.').unwrap().0;
            let to = format!("{family}.template.main+xml");
            edited(&native(format), &format!("{from}.main+xml"), &to)
        }
        Input::Template(format) => {
            let kind = match format.app() {
                DocumentApp::Doc => "text",
                DocumentApp::Table => "spreadsheet",
                DocumentApp::Show => "presentation",
            };
            let from = format!("vnd.oasis.opendocument.{kind}");
            edited(&native(format), &from, &format!("{from}-template"))
        }
        Input::Slideshow(_) => retyped(
            DocumentApp::Show,
            "presentation.main+xml",
            "slideshow.main+xml",
        ),
        Input::MacroEnabled(app) => {
            let (from, to) = main(app);
            let to = format!("application/vnd.ms-{to}.macroEnabled.main+xml");
            retyped(app, &format!("{OFFICE}.{from}.main+xml"), &to)
        }
        Input::Import(ImportFormat::Doc) => legacy::doc(&mut rng).bytes,
        Input::Import(ImportFormat::Xls) => legacy::xls(&mut rng).bytes,
        // Some generated decks have only empty slides, which leave nothing to edit.
        Input::Import(ImportFormat::Ppt) => loop {
            let case = legacy::ppt(&mut rng);
            if !case.expect.is_empty() {
                break case.bytes;
            }
        },
        Input::Import(ImportFormat::Rtf) => br"{\rtf1\ansi A\par}".to_vec(),
        Input::Import(ImportFormat::Txt) => b"A\n".to_vec(),
        Input::Import(ImportFormat::Csv) => b"A,B\n1,2\n".to_vec(),
        Input::Import(ImportFormat::Tsv) => b"A\tB\n1\t2\n".to_vec(),
    }
}

/// What opening, editing and writing back this format really does.
fn tried(input: Input) -> FormatSupport {
    let bytes = sample(input);
    let extension = input.extension();
    assert_eq!(probe(&bytes, Some(extension)).unwrap().input, input);
    let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = folder.join(format!("support-{}.{extension}", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    let file = File::open(&path).unwrap();
    let mut session = Session::default();
    let opened = session.open(Source {
        file: &file,
        credential: None,
    });
    let direct = opened
        .as_ref()
        .is_ok_and(|&id| session.input(id).unwrap() == input);
    let (id, needs_preview) = if direct {
        (opened.unwrap(), false)
    } else {
        let Input::Import(format) = input else {
            panic!("{input:?} {opened:?}")
        };
        let dialect = delimited::Dialect::detect(&bytes, format).unwrap();
        let preview = delimited::Options::new(dialect).preview(&bytes).unwrap();
        (session.import_delimited(preview).unwrap(), true)
    };
    let document = session.document(id).unwrap();
    let before = document.snapshot().unwrap();
    let Some(&first) = before.model().order().first() else {
        panic!("{input:?} opens without an object")
    };
    let edit = document
        .edit(before.version(), |tx| {
            tx.replace(first, before.model().object(first)?.clone())
        })
        .is_ok();
    let current = document.snapshot().unwrap();
    let save = session.encode(&current, SaveTarget::Original).is_ok();
    drop(session);
    drop(file);
    std::fs::remove_file(path).unwrap();
    FormatSupport {
        input,
        // `Session::create` takes document formats only.
        create: matches!(input, Input::Document(format) if Session::default().create(format).is_ok()),
        edit,
        save,
        needs_preview,
    }
}

#[test]
fn every_format_is_reported_as_it_opens_edits_and_saves() {
    let engine = Engine::new(Limits::default()).unwrap();
    let wrong: Vec<_> = engine
        .formats()
        .map(|reported| (reported, tried(reported.input)))
        .filter(|(reported, found)| reported != found)
        .collect();
    assert!(wrong.is_empty(), "reported, found: {wrong:#?}");
}
