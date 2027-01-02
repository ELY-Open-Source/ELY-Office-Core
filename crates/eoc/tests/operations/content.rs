use std::fs::{self, File};
use std::sync::{Arc, Mutex};

use eoc::doc::{Pagination, PaginationError, PrintOptions};
use eoc::export::PageSelection;
use eoc::model::{
    CalculatedValue, CalculationState, Capability, CellAddress, CellRange, CellValue, Comment,
    CommentTarget, ContentControl, DocumentId, Object, ParagraphProperties,
};
use eoc::table::calculation::{self, Calculator, Command};
use eoc::table::edit;
use eoc::table::eval::Context;
use eoc::text::TextStyle;
use eoc::{
    ActionState, Conformance, ConversionEffect, ConversionSubject, DocumentApp, EventFeed,
    EventKind, ExportError, FileError, FileFormat, Fingerprint, OdfVersion, OpenOptions,
    OutputTarget, QueryError, Queue, ReviewItem, SavePlan, SaveTarget, Session, Source, TaskError,
};

use super::{engine, load_latin};

fn text_file(paragraphs: &[&str]) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(DocumentApp::Doc.default_format()).unwrap();
    let document = session.document(id).unwrap();
    let edited = document
        .edit(document.snapshot().unwrap().version(), |tx| {
            for value in paragraphs {
                tx.insert(Object::Paragraph((*value).into()))?;
            }
            Ok(())
        })
        .unwrap();
    session.encode(&edited, SaveTarget::NewFile).unwrap()
}

fn append(session: &Session<'_>, id: DocumentId, value: &str) -> eoc::model::Snapshot {
    let document = session.document(id).unwrap();
    document
        .edit(document.snapshot().unwrap().version(), |tx| {
            tx.insert(Object::Paragraph(value.into())).map(drop)
        })
        .unwrap()
}

#[test]
fn documents_open_in_a_task_and_report_type_revision_permission_and_events() {
    let engine = engine(2);
    let bytes: Arc<[u8]> = text_file(&["EOC", "2026"]).into();
    let mut session = Session::default();
    let mut feed = EventFeed::new();
    assert!(feed.poll(&session).unwrap().is_empty());
    let broken = engine
        .open_bytes(Queue::Standard, bytes[..40].into(), OpenOptions::default())
        .unwrap();
    assert!(matches!(broken.wait(), Err(TaskError::Failed(_))));
    let task = engine
        .open_bytes(Queue::Interactive, bytes.clone(), OpenOptions::default())
        .unwrap();
    let opened = task.wait().unwrap();
    let held = engine.usage().memory_bytes;
    assert!(held > bytes.len() as u64);
    let probe = eoc::probe(&bytes, Some("docx")).unwrap();
    assert_eq!(opened.input(), probe.input);
    let id = session.attach_opened(opened, None).unwrap();
    assert_eq!(engine.usage().memory_bytes, held);
    assert!(session.document_ids().eq([id]));
    let info = session.document_info(id).unwrap();
    assert_eq!(info.app(), Some(DocumentApp::Doc));
    assert_eq!(info.input, Some(probe.input));
    assert_eq!((info.modified, info.has_source), (false, false));
    assert_eq!(info.edit, ActionState::Available);
    assert!(info.diagnostics.is_empty() && info.encryption.is_none());
    let events = feed.poll(&session).unwrap();
    assert!(matches!(events[0].kind, EventKind::Attached));

    let edited = append(&session, id, "EOC");
    let info = session.document_info(id).unwrap();
    assert_eq!(info.version, edited.version());
    assert!(info.modified);
    let events = feed.poll(&session).unwrap();
    assert_eq!((events.len(), events[0].sequence), (1, 2));
    assert!(matches!(events[0].kind, EventKind::Committed(_)));
    assert_eq!(events[0].version, edited.version());
    append(&session, id, "EOC");
    append(&session, id, "EOC");
    let events = feed.poll(&session).unwrap();
    assert!(matches!(events[0].kind, EventKind::Resynchronize));
    let latest = events[0].snapshot.as_ref().unwrap();
    session.document(id).unwrap().mark_saved(latest).unwrap();
    let events = feed.poll(&session).unwrap();
    assert!(
        matches!(events[0].kind, EventKind::Saved { revision } if revision == latest.version().revision)
    );

    let first = engine
        .open_bytes(
            Queue::Standard,
            bytes,
            OpenOptions {
                first_units: Some(1),
                ..OpenOptions::default()
            },
        )
        .unwrap()
        .wait()
        .unwrap();
    let partial = session.attach_opened(first, None).unwrap();
    let loading = session.document_info(partial).unwrap().loading.unwrap();
    assert!(loading.body.loaded < loading.body.total);
    let snapshot = session.document(partial).unwrap().snapshot().unwrap();
    let refused = session.output_job(&snapshot, OutputTarget::NewFile);
    assert_eq!(refused.err(), Some(FileError::Incomplete));
    feed.poll(&session).unwrap();
    let batch = session.prepare_load(partial, usize::MAX).unwrap().unwrap();
    session.publish_load(partial, batch).unwrap();
    let events = feed.poll(&session).unwrap();
    assert!(
        events
            .iter()
            .any(|e| matches!(e.kind, EventKind::Loaded(p) if p.body.loaded == p.body.total))
    );

    session.close(id).unwrap();
    let events = feed.poll(&session).unwrap();
    assert!(matches!(events[0].kind, EventKind::Closed));
    assert_eq!(events[0].document, id);
    assert!(session.document_info(id).is_err());
}

#[test]
fn text_and_table_queries_carry_versions_and_never_wait_for_a_calculation() {
    let engine = engine(2);
    load_latin(&engine);
    let mut session = Session::default();
    let id = session.create(DocumentApp::Doc.default_format()).unwrap();
    for _ in 0..200 {
        append(&session, id, "EOC 2026");
    }
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let paragraph = *snapshot.model().order().last().unwrap();
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    let fonts = engine.document_fonts(&session, id).unwrap();
    let laid_out = engine
        .paginate(
            Queue::Standard,
            snapshot.clone(),
            (Pagination::default(), fonts),
            options,
            None,
        )
        .unwrap()
        .wait()
        .unwrap();
    let total = laid_out.pagination.progress().total.unwrap();
    assert!(total > 1);
    let page = session
        .page_bounds(snapshot.version(), &laid_out.pagination, total)
        .unwrap();
    assert_eq!(page.version, snapshot.version());
    let content = page.value.content.unwrap();
    assert_eq!(content.end, (paragraph, 8));
    assert!(page.value.width > 0 && page.value.height > page.value.width);
    let commented = session
        .insert_comment(
            snapshot.version(),
            Comment {
                target: CommentTarget::Text {
                    paragraph,
                    bytes: 0..3,
                },
                author: "EOC".into(),
                created_unix_ms: 1,
                text: "2026".into(),
            },
        )
        .unwrap();
    let items = session.review_items(commented.version()).unwrap();
    assert_eq!(items.version, commented.version());
    assert!(
        matches!(&items.value[..], [ReviewItem::Comment { comment, .. }] if comment.text == "2026")
    );
    assert!(matches!(
        session.page_bounds(commented.version(), &laid_out.pagination, 1),
        Err(QueryError::Pagination(PaginationError::StaleLayout))
    ));

    let book = session.create(DocumentApp::Table.default_format()).unwrap();
    let document = session.shared_document(book).unwrap();
    let blank = document.snapshot().unwrap();
    let sheet = blank.model().order()[0];
    let cell = |column| CellAddress {
        table: sheet,
        row: 0,
        column,
    };
    let entered = document
        .edit(blank.version(), |tx| {
            edit::set_value(tx, cell(0), CellValue::Number(3.0))?;
            edit::set_value(tx, cell(1), CellValue::Formula("=A1*2".into()))
        })
        .unwrap();
    let range = CellRange {
        table: sheet,
        first_row: 0,
        first_column: 0,
        row_count: 2,
        column_count: 3,
    };
    let region = session.region(entered.version(), range).unwrap();
    assert_eq!(region.value.cells.len(), 2);
    assert_eq!(region.value.cells[1].state, CalculationState::Uncomputed);
    let calculator = Arc::new(Mutex::new(Calculator::default()));
    assert!(matches!(
        session.dependencies(entered.version(), &calculator, cell(1)),
        Err(QueryError::NotCalculated)
    ));
    let recalculate = |version| {
        let context = Context {
            now: 45_000.0,
            seed: 1,
            cell_limit: 64,
        };
        engine
            .recalculate(
                Queue::Standard,
                document.clone(),
                calculator.clone(),
                version,
                (Command::Recalculate, context),
            )
            .unwrap()
    };
    {
        let _calculating = calculator.lock().unwrap();
        assert!(matches!(
            session.dependencies(entered.version(), &calculator, cell(1)),
            Err(QueryError::Calculating)
        ));
        assert!(session.region(entered.version(), range).is_ok());
    }
    let report = recalculate(entered.version()).wait().unwrap();
    let version = report.snapshot.version();
    assert_eq!(calculator.lock().unwrap().parallelism, None);
    let region = session.region(version, range).unwrap();
    let result = &region.value.cells[1];
    assert_eq!(region.version, version);
    assert_eq!(result.result, Some(CalculatedValue::Number(6.0)));
    assert_eq!(result.state, CalculationState::Calculated);
    assert_eq!(result.capability, Capability::Editable);
    let input = session.dependencies(version, &calculator, cell(0)).unwrap();
    assert!(input.value.read_by.contains(&cell(1)) && input.value.reads.is_empty());
    let formula = session.dependencies(version, &calculator, cell(1)).unwrap();
    assert_eq!(formula.value.reads.len(), 1);
    assert!(!formula.value.pending);
    assert!(matches!(
        recalculate(entered.version()).wait(),
        Err(TaskError::Failed(calculation::Error::Model(_)))
    ));
    assert_eq!(document.snapshot().unwrap().version(), version);
}

#[test]
fn storage_returns_written_revision_fingerprint_differences_and_refusals() {
    let engine = engine(2);
    load_latin(&engine);
    let path = std::env::temp_dir().join(format!("eoc-operations-{}.docx", std::process::id()));
    fs::write(&path, text_file(&["EOC"])).unwrap();
    let file = File::open(&path).unwrap();
    let mut session = Session::default();
    let opened = engine
        .open_file(
            Queue::Standard,
            file.try_clone().unwrap(),
            OpenOptions::default(),
        )
        .unwrap()
        .wait()
        .unwrap();
    let id = session
        .attach_opened(
            opened,
            Some(Source {
                file: &file,
                credential: None,
            }),
        )
        .unwrap();
    assert!(session.document_info(id).unwrap().has_source);
    let start = session.document(id).unwrap().snapshot().unwrap();
    let encode = |session: &Session<'_>, snapshot: &_, target| {
        let job = session.output_job(snapshot, target).unwrap();
        engine.encode_output(Queue::Standard, job).unwrap().wait()
    };
    let unchanged = encode(&session, &start, OutputTarget::Original).unwrap();
    assert_eq!(unchanged.content, SavePlan::Unchanged);
    assert!(unchanged.fingerprint.is_none() && !unchanged.plan.needs_write);

    let edited = append(&session, id, "2026");
    let job = session.output_job(&edited, OutputTarget::Original).unwrap();
    let controlled = *edited.model().order().last().unwrap();
    let document = session.document(id).unwrap();
    let later = document
        .edit(edited.version(), |tx| {
            let control = ContentControl {
                bytes: 0..1,
                tag: "1".into(),
                alias: None,
                lock_content: false,
                lock_control: false,
            };
            let properties = ParagraphProperties {
                controls: vec![control],
                ..Default::default()
            };
            tx.set_paragraph_properties(controlled, properties)
        })
        .unwrap();
    let before = engine.usage().memory_bytes;
    let written = engine
        .encode_output(Queue::Standard, job)
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(written.plan.version, edited.version());
    assert_ne!(written.plan.version, later.version());
    let SavePlan::Write(bytes) = &written.content else {
        panic!("nothing to write")
    };
    assert_eq!(written.fingerprint, Some(Fingerprint::of(bytes)));
    assert_eq!(written.held_bytes(), bytes.len() as u64);
    let mut reopened = Session::default();
    let copy = reopened.open_bytes(bytes).unwrap();
    let copy = reopened.document(copy).unwrap().snapshot().unwrap();
    assert_eq!(copy.model().order().len(), edited.model().order().len());
    assert_eq!(engine.usage().memory_bytes, before + bytes.len() as u64);
    drop(written);
    assert_eq!(engine.usage().memory_bytes, before);

    let odt = FileFormat::Odt(OdfVersion::V1_4);
    let convert = |confirmed| OutputTarget::Convert {
        format: odt,
        confirmed,
    };
    let job = session.output_job(&later, convert(false)).unwrap();
    let plan = engine
        .preflight_output(Queue::Standard, job)
        .unwrap()
        .wait()
        .unwrap();
    assert!(plan.needs_confirmation && plan.needs_write);
    assert!(plan.differences.iter().any(|difference| {
        difference.effect == ConversionEffect::LoseEditability
            && matches!(
                difference.subject,
                ConversionSubject::ContentControl { object, .. } if object == controlled
            )
    }));
    assert_eq!(
        encode(&session, &later, convert(false)).err(),
        Some(TaskError::Failed(FileError::ConfirmationRequired))
    );
    let converted = encode(&session, &later, convert(true)).unwrap();
    assert_eq!(converted.plan.differences, plan.differences);
    let SavePlan::Write(bytes) = &converted.content else {
        panic!("nothing to write")
    };
    let probe = eoc::probe(bytes, Some("odt")).unwrap();
    assert_eq!(probe.input, eoc::Input::Document(odt));

    fs::write(&path, b"replaced").unwrap();
    let refused = encode(&session, &later, OutputTarget::Original);
    assert_eq!(
        refused.err(),
        Some(TaskError::Failed(FileError::SourceChanged))
    );
    let new = session
        .create(FileFormat::Docx(Conformance::Transitional))
        .unwrap();
    let blank = session.document(new).unwrap().snapshot().unwrap();
    assert_eq!(
        session.output_job(&blank, OutputTarget::Original).err(),
        Some(FileError::NeedsNewFile)
    );

    let export = |pages| {
        let options = PrintOptions {
            default_style: TextStyle {
                families: vec!["EOC-Latn".into()],
                ..TextStyle::default()
            },
            ..PrintOptions::default()
        };
        let selection = PageSelection {
            ranges: vec![pages],
            ..PageSelection::default()
        };
        let fonts = engine.document_fonts(&session, id).unwrap();
        engine
            .export_document_pdf(
                Queue::Background,
                later.clone(),
                fonts,
                options,
                selection,
                Default::default(),
            )
            .unwrap()
            .wait()
    };
    let pdf = export(1..=1).unwrap();
    assert!(pdf.bytes.starts_with(b"%PDF-"));
    assert_eq!((pdf.version, &pdf.pages[..]), (later.version(), &[1][..]));
    assert_eq!(pdf.fingerprint, Fingerprint::of(&pdf.bytes));
    assert!(pdf.embedding.replaced.is_empty());
    assert!(matches!(
        export(9..=9),
        Err(TaskError::Failed(ExportError::Output(_)))
    ));
    drop(file);
    fs::remove_file(&path).unwrap();
}
