use std::collections::BTreeSet;
use std::sync::mpsc;
use std::time::Duration;

use eoc::model::memory::{Category, Exceeded, MemoryError, Quota};
use eoc::{
    DocumentApp, EngineError, Feature, FontSource, InstructionSet, Limits, Queue, RenderBackend,
    SaveTarget, Session, Support, SupportReason, TaskError, TaskState,
};

use super::{engine, latin, load_latin};

const LONG: Duration = Duration::from_secs(60);

#[cfg(not(feature = "gpu"))]
const NO_GPU: SupportReason = SupportReason::NotImplemented;
#[cfg(feature = "gpu")]
const NO_GPU: SupportReason = SupportReason::NoDevice;

#[test]
fn engine_reports_what_it_uses_and_closes_once() {
    let invalid = Limits {
        memory_bytes: 0,
        ..Limits::default()
    };
    assert_eq!(
        eoc::Engine::new(invalid).err(),
        Some(EngineError::InvalidLimit)
    );
    let engine = engine(2);
    let info = engine.info();
    assert_eq!(info.version, env!("CARGO_PKG_VERSION"));
    assert_eq!(info.backend, RenderBackend::Cpu);
    assert_eq!(info.limits.parallelism.get(), 2);
    assert_eq!(info.limits, engine.limits());
    assert_eq!(info.input_limits.xml_depth, 256);
    assert!(
        info.instructions
            .available
            .contains(&InstructionSet::Scalar)
    );
    assert!(
        info.instructions
            .available
            .contains(&info.instructions.active)
    );
    assert_eq!(engine.support(Feature::CpuTiles), Support::Available);
    assert_eq!(
        engine.support(Feature::MediaDecoding),
        Support::Unavailable(SupportReason::HostProvides)
    );
    assert_eq!(
        engine.support(Feature::SharedSurface),
        Support::Unavailable(NO_GPU)
    );

    let formats: Vec<_> = engine.formats().collect();
    let names: BTreeSet<_> = formats.iter().map(|f| f.input.extension()).collect();
    assert_eq!((formats.len(), names.len()), (23, 23));
    let mut session = Session::default();
    for format in formats.iter().filter(|f| f.create) {
        let eoc::Input::Document(kind) = format.input else {
            panic!("{:?}", format.input)
        };
        let id = session.create(kind).unwrap();
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        let bytes = session.encode(&snapshot, SaveTarget::NewFile).unwrap();
        let probe = eoc::probe(&bytes, Some(format.input.extension())).unwrap();
        assert_eq!(probe.input, format.input);
        assert!(!probe.extension_conflict && !probe.read_only && format.edit && format.save);
    }

    load_latin(&engine);
    let missing = latin().with_file_name("absent.ttf");
    let failed = engine
        .load_fonts(Queue::Standard, FontSource::File(missing))
        .unwrap()
        .wait();
    assert!(matches!(failed, Err(TaskError::Failed(_))));
    let sources = engine.font_sources();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].source, FontSource::File(latin()));
    let id = session.create(DocumentApp::Doc.default_format()).unwrap();
    let fonts = engine.document_fonts(&session, id).unwrap();
    assert_eq!(fonts.faces().count(), sources[0].faces.len());

    let (started, running) = mpsc::channel();
    let active = engine
        .submit::<(), ()>(Queue::Standard, move |context| {
            started.send(()).unwrap();
            while !context.cancelled() {
                std::thread::yield_now();
            }
            Err(TaskError::Cancelled)
        })
        .unwrap();
    running.recv_timeout(LONG).unwrap();
    engine.close();
    assert!(engine.is_closed());
    assert_eq!(active.status().state, TaskState::Cancelled);
    assert_eq!(engine.usage().running_tasks, 0);
    let late = engine.submit::<(), ()>(Queue::Standard, |_| Ok(()));
    assert_eq!(late.err(), Some(EngineError::Closed));
    engine.close();
}

#[test]
fn tasks_report_queue_progress_time_usage_and_one_final_state() {
    let engine = engine(1);
    let (release, gate) = mpsc::channel::<()>();
    let (started, running) = mpsc::channel();
    let first = engine
        .submit::<u32, ()>(Queue::Background, move |context| {
            let held = context.reserve(1000)?;
            context.progress(1, Some(3));
            started.send(()).unwrap();
            gate.recv().unwrap();
            assert_eq!(held.bytes(), 1000);
            context.progress(3, Some(3));
            Ok(7)
        })
        .unwrap();
    running.recv_timeout(LONG).unwrap();
    let mut watch = first.subscribe();
    let seen = watch.next(LONG).unwrap();
    assert_eq!((seen.id, seen.queue), (first.id(), Queue::Background));
    assert_eq!(seen.state, TaskState::Running);
    assert_eq!((seen.progress.done, seen.progress.total), (1, Some(3)));
    assert_eq!((seen.usage.held_bytes, seen.usage.peak_bytes), (1000, 1000));
    assert_eq!(engine.usage().memory_bytes, 1000);

    let order = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let submit = |queue, name| {
        let order = order.clone();
        engine
            .submit::<(), ()>(queue, move |_| {
                order.lock().unwrap().push(name);
                Ok(())
            })
            .unwrap()
    };
    let background = submit(Queue::Background, "background");
    let interactive = submit(Queue::Interactive, "interactive");
    let withdrawn = submit(Queue::Interactive, "withdrawn");
    assert_eq!(background.status().state, TaskState::Queued);
    assert_eq!(engine.usage().queued_tasks, 3);
    withdrawn.cancel();
    assert_eq!(withdrawn.status().state, TaskState::Cancelled);
    assert_eq!(withdrawn.wait(), Err(TaskError::Cancelled));
    assert_eq!(engine.usage().queued_tasks, 2);

    release.send(()).unwrap();
    let mut last = seen;
    while !last.state.is_final() {
        last = watch.next(LONG).unwrap();
    }
    assert_eq!(last.state, TaskState::Completed);
    assert_eq!(last.progress.done, 3);
    assert_eq!((last.usage.held_bytes, last.usage.peak_bytes), (0, 1000));
    assert!(last.ran > Duration::ZERO);
    assert_eq!(watch.next(Duration::ZERO), None);
    first.cancel();
    assert_eq!(first.status().state, TaskState::Completed);
    assert_eq!(first.wait(), Ok(7));
    background.wait().unwrap();
    interactive.wait().unwrap();
    assert_eq!(*order.lock().unwrap(), ["interactive", "background"]);

    let panicked = engine
        .submit::<(), ()>(Queue::Standard, |_| panic!("test"))
        .unwrap();
    assert_eq!(panicked.wait(), Err(TaskError::InternalError));
    let limit = engine.limits().memory_bytes;
    let greedy = engine
        .submit::<(), ()>(Queue::Standard, move |context| {
            context.reserve(limit + 1).map(drop)
        })
        .unwrap();
    assert_eq!(
        greedy.wait(),
        Err(TaskError::Memory(MemoryError::Limit(Exceeded {
            quota: Quota::Process,
            category: Category::Scratch,
            limit,
            before: 0,
            after: limit + 1,
        })))
    );

    // The only worker waits for work queued behind it and closes its own engine.
    let engine = std::sync::Arc::new(engine);
    let nested = engine.clone();
    let outer = engine
        .submit::<u32, ()>(Queue::Standard, move |_| {
            let inner = nested
                .submit::<u32, ()>(Queue::Background, |_| Ok(5))
                .unwrap();
            let value = inner.wait().unwrap();
            nested.close();
            Ok(value + 1)
        })
        .unwrap();
    assert_eq!(outer.wait(), Ok(6));
    assert!(engine.is_closed());
}

#[cfg(feature = "gpu")]
#[test]
fn a_named_device_is_reported_until_it_is_lost_or_withdrawn() {
    use eoc::render::gpu::{Gpu, GpuError, Options};
    let gpu = match Gpu::open(&Options::default()) {
        Ok(gpu) => gpu,
        Err(GpuError::NoAdapter | GpuError::SoftwareAdapter) => {
            println!("NOT RUN: no graphics adapter");
            return;
        }
        Err(error) => panic!("{error}"),
    };
    let engine = engine(1);
    let gpu_features = [Feature::GpuTiles, Feature::SharedSurface];
    let expect = |support| {
        for feature in gpu_features {
            assert_eq!(engine.support(feature), support);
        }
        let drawn = engine.info().backend != RenderBackend::Cpu;
        assert_eq!(drawn, support == Support::Available);
    };
    expect(Support::Unavailable(SupportReason::NoDevice));
    engine.use_gpu(Some(&gpu));
    println!("{:?}", engine.info().backend);
    expect(Support::Available);
    engine.use_gpu(None);
    expect(Support::Unavailable(SupportReason::NoDevice));
    engine.use_gpu(Some(&gpu));
    gpu.loss().report();
    expect(Support::Unavailable(SupportReason::NoDevice));
    assert_eq!(engine.support(Feature::CpuTiles), Support::Available);
}
