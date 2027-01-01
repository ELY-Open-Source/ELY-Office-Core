use std::num::{NonZeroU64, NonZeroUsize};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::channel;
use std::thread;

use eoc::doc::{PaginationError, PrintOptions, paginate};
use eoc::model::tasks::{
    self, Queue, Scheduler, Task, TaskContext, TaskError, TaskSpec, mark_interface_thread,
};
use eoc::model::{CellValue, Model, ModelError, Object, ObjectId};
use eoc::render::Viewport;
use eoc::table::calculation::Calculator;
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::text::Fonts;
use eoc::{
    BoundSnapshot, Conformance, FileError, FileFormat, Layout, RequestError, SavePlan, SaveTarget,
    Session, Source, View, ViewTask,
};

const XLSX: FileFormat = FileFormat::Xlsx(Conformance::Transitional);
const FIXED: Context = Context {
    now: 45_888.25,
    seed: 7,
    cell_limit: 16_384,
};

fn slots(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}

fn layout(width: u64) -> Layout {
    Layout {
        content_width_emu: NonZeroU64::new(width).unwrap(),
        content_height_emu: NonZeroU64::new(2_857_500).unwrap(),
    }
}

fn viewport(width: u32) -> Viewport {
    Viewport::new(width, 100, 1.0, 1.0).unwrap()
}

fn text() -> Object {
    Object::Paragraph("task".into())
}

fn count(_: &TaskContext, bound: &BoundSnapshot) -> Result<usize, TaskError<ModelError>> {
    Ok(bound.snapshot().model().order().len())
}

fn ask(session: &Session<'_>, view: &mut View) -> ViewTask<usize, ModelError> {
    let request = session.request(view, Queue::Visible, &[], count).unwrap();
    request.wait_finished().unwrap();
    request
}

#[test]
fn only_the_newest_request_of_an_unchanged_view_is_shown() -> Result<(), ModelError> {
    let mut session = Session::with_scheduler(Scheduler::new(slots(2)));
    let mut model = Model::default();
    model.insert(text())?;
    let id = session.add_document(model, None)?;
    let mut view = session.attach_view(id, layout(5_334_000))?;
    let mut peer = session.attach_view(id, layout(5_334_000))?;
    let old = ask(&session, &mut view);
    let kept = old.clone();
    let other = ask(&session, &mut peer);
    assert_eq!(session.accept(&view, &old), Ok(Some(Ok(1))));
    let new = ask(&session, &mut view);
    assert_eq!(session.accept(&view, &old), Err(RequestError::Stale));
    assert_eq!(session.accept(&view, &new), Ok(Some(Ok(1))));
    // Another view's request and a further consumer of the old one are untouched.
    assert_eq!(session.accept(&peer, &other), Ok(Some(Ok(1))));
    assert_eq!(session.accept(&view, &other), Err(RequestError::Stale));
    drop(old);
    assert_eq!(kept.result(), Some(Ok(1)));

    view.set_layout(layout(4_000_000));
    assert_eq!(session.accept(&view, &new), Err(RequestError::Stale));
    let resized = ask(&session, &mut view);
    session.resources_changed()?;
    assert_eq!(session.accept(&view, &resized), Err(RequestError::Stale));
    let current = ask(&session, &mut view);
    let doc = session.document(id)?;
    doc.edit(doc.snapshot()?.version(), |tx| tx.insert(text()).map(drop))?;
    assert_eq!(session.accept(&view, &current), Err(RequestError::Stale));
    let first = ask(&session, &mut view);
    assert!(view.set_viewport(viewport(100)));
    assert_eq!(session.accept(&view, &first), Err(RequestError::Stale));
    let edited = ask(&session, &mut view);
    assert_eq!(session.accept(&view, &edited), Ok(Some(Ok(2))));
    session.close(id)?;
    assert!(session.accept(&view, &edited).is_err());

    let mut plain = Session::default();
    let id = plain.add_document(Model::default(), None)?;
    let mut view = plain.attach_view(id, layout(1))?;
    let refused = plain.request(&mut view, Queue::Visible, &[], count);
    assert_eq!(refused.err(), Some(RequestError::NoScheduler));
    Ok(())
}

#[test]
fn closing_a_document_stops_its_tasks_only() -> Result<(), ModelError> {
    let scheduler = Scheduler::new(slots(2));
    let mut session = Session::with_scheduler(scheduler.clone());
    let ids = [(); 2].map(|()| session.add_document(Model::default(), None).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let (entered, running) = channel();
    let [first, second] = ids.map(|id| {
        let (stop, entered) = (stop.clone(), entered.clone());
        let task: Task<(), ModelError> = scheduler
            .submit(
                TaskSpec::new(Queue::Standard).document(id),
                &[],
                move |context| {
                    entered.send(()).unwrap();
                    while !stop.load(SeqCst) {
                        context.check()?;
                    }
                    Ok(())
                },
            )
            .unwrap();
        task
    });
    running.recv().unwrap();
    running.recv().unwrap();
    session.close(ids[0])?;
    assert_eq!(first.wait(), Err(TaskError::Cancelled));
    stop.store(true, SeqCst);
    assert_eq!(second.wait(), Ok(()));
    Ok(())
}

fn fill(session: &Session<'_>, id: eoc::model::DocumentId) -> ObjectId {
    let doc = session.document(id).unwrap();
    let before = doc.snapshot().unwrap();
    let table = before.model().order()[0];
    doc.edit(before.version(), |tx| {
        for row in 0..300 {
            let at = |column| eoc::model::CellAddress { table, row, column };
            set_value(tx, at(0), CellValue::Number(f64::from(row) * 0.1))?;
            let source = format!("=A{}*3", row + 1);
            set_value(tx, at(1), CellValue::Formula(source))?;
        }
        Ok(())
    })
    .unwrap();
    table
}

#[test]
fn saving_and_reopening_nest_in_one_slot_and_write_the_same_bytes_for_every_limit() {
    let mut expected = None;
    for limit in [1, 2, 8] {
        let scheduler = Scheduler::new(slots(limit));
        let mut session = Session::with_scheduler(scheduler.clone());
        let id = session.create(XLSX).unwrap();
        fill(&session, id);
        let version = session.document(id).unwrap().snapshot().unwrap().version();
        let mut calculator = Calculator::default();
        // A count of its own makes the calculator use threads on a small sheet.
        calculator.parallelism = Some(slots(8));
        let (report, plan) = session
            .prepare_workbook_save(
                version,
                SaveTarget::NewFile,
                &mut calculator,
                FIXED,
                Arc::default(),
            )
            .unwrap();
        assert_eq!(report.blocks.max_threads, limit.min(5));
        let SavePlan::Write(bytes) = plan else {
            panic!("a new file is always written");
        };
        session.open_bytes(&bytes).unwrap();
        assert_eq!(scheduler.stats().peak, limit.min(5));
        assert_eq!(scheduler.stats().running, 0);
        assert!(expected.get_or_insert_with(|| bytes.clone()) == &bytes);
    }
}

#[test]
fn pagination_and_parsing_make_room_for_input_and_stop_when_cancelled() {
    let scheduler = Scheduler::new(slots(1));
    let mut session = Session::default();
    let id = session.create(XLSX).unwrap();
    fill(&session, id);
    let package = {
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        session.encode(&snapshot, SaveTarget::NewFile).unwrap()
    };
    let layout = |_: &TaskContext| -> Result<(), TaskError<PaginationError>> {
        let doc = eoc::model::Document::new(Model::default()).unwrap();
        let snapshot = doc.snapshot().unwrap();
        loop {
            paginate(&snapshot, &mut Fonts::default(), &PrintOptions::default())?;
        }
    };
    let parse = move |_: &TaskContext| -> Result<(), TaskError<FileError>> {
        loop {
            Session::default().open_bytes(&package)?;
        }
    };
    // Neither body checks for cancellation itself. Both only end through the kernel's checkpoints.
    let spec = TaskSpec::new(Queue::Standard);
    let paginating = scheduler.submit(spec, &[], layout).unwrap();
    let parsing = scheduler.submit(spec, &[], parse).unwrap();
    for cancel in [&*paginating as &tasks::Handle, &*parsing] {
        let input: Task<(), ModelError> = scheduler
            .submit(TaskSpec::new(Queue::Interactive), &[], |_| Ok(()))
            .unwrap();
        input.wait().unwrap();
        cancel.cancel();
        cancel.wait_finished().unwrap();
        assert_eq!(cancel.status().state, tasks::TaskState::Cancelled);
    }
}

#[test]
fn the_interface_thread_edits_and_selects_but_never_reads_parses_or_encodes() {
    let bytes = {
        let mut session = Session::default();
        let id = session.create(XLSX).unwrap();
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        session.encode(&snapshot, SaveTarget::NewFile).unwrap()
    };
    thread::spawn(move || {
        mark_interface_thread();
        let refused = ModelError::Task(tasks::Error::InterfaceThread);
        let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
        let file = std::fs::File::open(manifest).unwrap();
        for mut session in [
            Session::default(),
            Session::with_scheduler(Scheduler::new(slots(1))),
        ] {
            let failure = Some(FileError::Model(refused));
            assert_eq!(session.open_bytes(&bytes).err(), failure);
            let source = Source {
                file: &file,
                credential: None,
            };
            assert_eq!(session.open(source).err(), failure);
            assert_eq!(eoc::probe_file(&file, None).err(), failure);
            let mut model = Model::default();
            let object = model.insert(text()).unwrap();
            let id = session.add_document(model, None).unwrap();
            let mut view = session.attach_view(id, layout(1)).unwrap();
            session.select(&mut view, Some(object)).unwrap();
            let doc = session.document(id).unwrap();
            let edited = doc
                .edit(doc.snapshot().unwrap().version(), |tx| {
                    tx.insert(text()).map(drop)
                })
                .unwrap();
            let pages = paginate(&edited, &mut Fonts::default(), &PrintOptions::default());
            assert!(matches!(pages, Err(PaginationError::Model(error)) if error == refused));
            session.close(id).unwrap();
        }
    })
    .join()
    .unwrap();
}
