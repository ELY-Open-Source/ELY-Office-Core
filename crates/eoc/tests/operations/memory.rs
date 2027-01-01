use std::sync::Arc;
use std::time::Duration;

use eoc::export::image::{ImageOptions, PageError, PageSet};
use eoc::export::print::{Medium, PrintPlan, Ticket};
use eoc::export::{DocumentOutput, PageSelection};
use eoc::model::memory::{Category, Exceeded, Limits as Quotas, MemoryError, Quota};
use eoc::model::{Model, ModelError, Object};
use eoc::render::{Draw, Layer, Viewport};
use eoc::text::Fonts;
use eoc::{
    DocumentApp, Engine, FileError, FontSource, OpenOptions, OutputTarget, Queue, RenderArea,
    RenderRequest, SavePlan, SaveTarget, Session, TaskError,
};

use super::{engine, latin, layout, load_latin, rectangle};

fn file(paragraphs: usize) -> Arc<[u8]> {
    let mut session = Session::default();
    let id = session.create(DocumentApp::Doc.default_format()).unwrap();
    let document = session.document(id).unwrap();
    let edited = document
        .edit(document.snapshot().unwrap().version(), |tx| {
            for index in 0..paragraphs {
                tx.insert(Object::Paragraph(format!("EOC {index} ").repeat(30)))?;
            }
            Ok(())
        })
        .unwrap();
    session.encode(&edited, SaveTarget::NewFile).unwrap().into()
}

/// Leaves no room beyond what is held, except for `reserved` bytes.
fn fill(engine: &Engine, reserved: u64) -> u64 {
    let used = engine.ledger().usage().bytes;
    engine
        .ledger()
        .set_limits(Quotas {
            process: used + reserved,
            high: used,
            low: used,
            reserved,
            ..Quotas::default()
        })
        .unwrap();
    used
}

fn open(engine: &Engine, bytes: &Arc<[u8]>) -> Result<eoc::Opened, TaskError<FileError>> {
    engine
        .open_bytes(Queue::Standard, bytes.clone(), OpenOptions::default())
        .unwrap()
        .wait()
}

#[test]
fn an_engine_and_its_sessions_keep_one_account() {
    let engine = engine(2);
    let bytes = file(50);
    let mut session = engine.session();
    assert!(session.ledger().same(engine.ledger()));
    let task = engine
        .open_bytes(Queue::Standard, bytes.clone(), OpenOptions::default())
        .unwrap();
    let mut watch = task.subscribe();
    let mut status = task.status();
    while !status.state.is_final() {
        status = watch.next(Duration::from_secs(60)).unwrap();
    }
    // The work counted toward the task, and its result now belongs to the document.
    assert_eq!(status.usage.held_bytes, 0);
    assert!(status.usage.peak_bytes > 2 * bytes.len() as u64);
    let opened = task.wait().unwrap();
    let held = engine.usage().memory_bytes;
    let id = session.attach_opened(opened, None).unwrap();
    let usage = session.ledger().usage();
    assert_eq!((usage.bytes, usage.documents.len()), (held, 1));
    assert_eq!(usage.documents[0].bytes, held);
    let same = session.open_bytes(&bytes).unwrap();
    assert_eq!(engine.usage().memory_bytes, 2 * held);
    session.close(same).unwrap();
    session.close(id).unwrap();
    session.wait_released();
    assert_eq!(engine.usage().memory_bytes, 0);
}

#[test]
fn tiles_count_once_for_their_document_until_the_token_is_released() {
    let engine = engine(2);
    let mut session = engine.session();
    let mut model = Model::default();
    let shape = model.insert(rectangle(10, 10)).unwrap();
    let id = session.add_document(model, None).unwrap();
    let mut view = session.attach_view(id, layout(400, 300)).unwrap();
    view.set_viewport(Viewport::new(400, 300, 1.0, 1.0).unwrap());
    let draws = [Draw::Drawing {
        id: shape,
        angle: 0,
        rgba: [255; 4],
    }];
    let frame = session.view_frame(&mut view, &draws, &mut Fonts::default());
    let request = RenderRequest {
        frame: Arc::new(frame.unwrap()),
        base: None,
        area: RenderArea::Viewport,
        layer: Layer::All,
    };
    let render = || {
        engine
            .render(Queue::Interactive, request.clone())
            .unwrap()
            .wait()
    };
    let before = engine.usage().memory_bytes;
    let whole = render().unwrap();
    let pixels = 400 * 300 * 4;
    let usage = engine.ledger().usage();
    assert_eq!(usage.bytes, before + pixels);
    assert_eq!(usage.documents[0].category(Category::Tiles), pixels);
    let tokens: u64 = whole.tiles.iter().map(|t| t.token.held_bytes()).sum();
    assert_eq!(tokens, pixels);
    let (images, tokens): (Vec<_>, Vec<_>) = whole
        .tiles
        .into_iter()
        .map(|tile| (tile.pixels, tile.token))
        .unzip();
    drop(images);
    assert_eq!(engine.usage().memory_bytes, before + pixels);
    drop(tokens);
    assert_eq!(engine.usage().memory_bytes, before);

    let used = fill(&engine, 0);
    let Err(TaskError::Memory(MemoryError::Limit(error))) = render() else {
        panic!("the tile was painted")
    };
    let Exceeded {
        quota,
        category,
        before,
        after,
        ..
    } = error;
    assert_eq!((quota, category), (Quota::Process, Category::Tiles));
    assert_eq!(before, used);
    assert!(after > used);
    assert_eq!(engine.usage().memory_bytes, used);
}

#[test]
fn a_full_engine_refuses_new_documents_and_still_encodes_the_unsaved_one() {
    let engine = engine(1);
    let bytes = file(200);
    let mut session = engine.session();
    let opened = open(&engine, &bytes).unwrap();
    let id = session.attach_opened(opened, None).unwrap();
    let document = session.document(id).unwrap();
    let edited = document
        .edit(document.snapshot().unwrap().version(), |tx| {
            tx.insert(Object::Paragraph("unsaved".into())).map(drop)
        })
        .unwrap();
    let encode = || {
        let job = session.output_job(&edited, OutputTarget::NewFile).unwrap();
        engine.encode_output(Queue::Standard, job).unwrap().wait()
    };
    let expected = encode().unwrap().content;
    let used = fill(&engine, 8 << 20);
    assert!(matches!(
        open(&engine, &bytes),
        Err(TaskError::Memory(MemoryError::Limit(Exceeded {
            quota: Quota::Process,
            ..
        })))
    ));
    assert_eq!(engine.usage().memory_bytes, used);
    let written = encode().unwrap();
    assert_eq!(written.content, expected);
    let SavePlan::Write(bytes) = &written.content else {
        panic!("nothing to write")
    };
    assert_eq!(written.held_bytes(), bytes.len() as u64);
    drop(written);
    fill(&engine, 1);
    assert!(matches!(
        encode(),
        Err(TaskError::Memory(MemoryError::Limit(_)))
    ));
    assert_eq!(engine.usage().memory_bytes, used);
    let current = document.snapshot().unwrap();
    assert_eq!(current.version(), edited.version());
    assert!(document.is_modified().unwrap());
}

#[test]
fn fonts_of_the_engine_outlive_the_documents_that_use_them() {
    let engine = engine(1);
    load_latin(&engine);
    let size = latin().metadata().unwrap().len();
    let mut session = engine.session();
    let id = session.create(DocumentApp::Doc.default_format()).unwrap();
    let mut fonts = engine.document_fonts(&session, id).unwrap();
    let area = eoc::text::Paragraph::new(1_000_000, 100_000);
    let style = eoc::text::TextStyle::default();
    fonts.layout("EOC", &style, &[], &area).unwrap();
    let usage = engine.ledger().usage();
    let block = usage
        .blocks
        .iter()
        .find(|b| b.category == Category::Fonts)
        .unwrap();
    assert_eq!((block.bytes, block.holders.as_slice()), (size, &[None][..]));
    drop(fonts);
    session.close(id).unwrap();
    session.wait_released();
    let usage = engine.ledger().usage();
    assert_eq!(usage.bytes, size);
    assert!(usage.documents.is_empty());
}

#[test]
fn page_images_and_print_sides_are_charged_to_their_document() {
    let engine = engine(1);
    engine
        .load_fonts(Queue::Standard, FontSource::File(latin()))
        .unwrap()
        .wait()
        .unwrap();
    let mut session = engine.session();
    let id = session.create(DocumentApp::Doc.default_format()).unwrap();
    let document = session.document(id).unwrap();
    let snapshot = document
        .edit(document.snapshot().unwrap().version(), |tx| {
            tx.insert(Object::Paragraph("EOC".into())).map(drop)
        })
        .unwrap();
    let mut fonts = engine.document_fonts(&session, id).unwrap();
    let output = DocumentOutput::new(&snapshot, &mut fonts, &Default::default()).unwrap();
    let mut pages = PageSet::document(&output, &PageSelection::default()).unwrap();
    let options = ImageOptions {
        dpi: 72,
        ..Default::default()
    };
    let tiles = || {
        let usage = engine.ledger().usage();
        assert_eq!(
            usage.documents[0].category(Category::Tiles),
            usage.category(Category::Tiles)
        );
        usage.category(Category::Tiles)
    };
    let image = pages.image(0, &options, &mut || false).unwrap();
    let size = image.pixels.capacity() as u64;
    assert!(size >= image.stride() as u64 * u64::from(image.height));
    assert_eq!(tiles(), size);
    let copy = image.clone();
    assert_eq!(copy, image);
    assert_eq!(tiles(), 2 * size);
    drop((copy, image));
    assert_eq!(tiles(), 0);

    let page = pages.pages()[0];
    let ticket = Ticket::new(Medium {
        size: [page.width_emu, page.height_emu],
        unprintable: [0; 4],
        tray: None,
    });
    let plan = PrintPlan::new(&pages, ticket).unwrap();
    let side = plan.sides().next().unwrap();
    let printed = plan.render(&mut pages, &side, 72, &mut || false).unwrap();
    assert_eq!(tiles(), printed.image.pixels.capacity() as u64);
    drop(printed);
    assert_eq!(tiles(), 0);
    assert!(matches!(
        pages.image(0, &options, &mut || true),
        Err(PageError::Cancelled)
    ));
    let used = fill(&engine, 0);
    for refused in [
        pages.image(0, &options, &mut || false).err(),
        plan.render(&mut pages, &side, 72, &mut || false).err(),
    ] {
        assert!(
            matches!(
                &refused,
                Some(PageError::Memory(MemoryError::Limit(Exceeded {
                    quota: Quota::Process,
                    category: Category::Tiles,
                    limit,
                    before,
                    ..
                }))) if *limit == used && *before <= used
            ),
            "{refused:?}"
        );
    }
    // The shaping cache was given up before the first refusal.
    assert!(engine.usage().memory_bytes <= used);
    // Room for the text would only come from the caches, and they are gone by now.
    let room = (used - engine.usage().memory_bytes) as usize;
    let text = "more".repeat(4096 + room / 4);
    let refused = document.edit(snapshot.version(), |tx| {
        tx.insert(Object::Paragraph(text)).map(drop)
    });
    assert!(matches!(refused.err(), Some(ModelError::Memory(_))));
}
