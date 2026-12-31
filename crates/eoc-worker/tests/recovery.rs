mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use common::stop_own_child;
use eoc::model::Object;
use eoc::recovery::{Evidence, Hooks, Limits, RecoveryLog, Schedule, Store, Uncovered, Verdict};
use eoc::{Conformance, FileFormat, Fingerprint, Session};
use eoc_worker::{
    Command::{InsertAtom, Inspect},
    DocumentApp::Doc,
    IdlePool, Instance, Reclaim,
};

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("{error}");
        }
    }
}

fn point(session: &Session<'_>, log: &RecoveryLog, text: &str) {
    let document = session.document(log.document()).unwrap();
    let base = document.snapshot().unwrap();
    let first = base.model().order()[0];
    let snapshot = document
        .edit(base.version(), |tx| {
            tx.replace(first, Object::Paragraph(text.into()))
        })
        .unwrap();
    let capture = session.capture_recovery(log, &snapshot, None).unwrap();
    let schedule = Schedule {
        first_edit_ms: 0,
        due_ms: 0,
        queued_ms: 0,
    };
    let hooks = Hooks {
        progress: &|_| {},
        monotonic_ms: &|| 0,
        wall_ms: &|| 0,
    };
    log.write(&capture.unwrap(), schedule, hooks, &AtomicBool::new(false))
        .unwrap();
}

#[test]
fn a_lost_worker_with_100_documents_is_recovered_from_disk_around_a_damaged_one() {
    const DAMAGED: usize = 37;
    let folder = Folder(std::env::temp_dir().join(format!("eoc-worker-{}", std::process::id())));
    let store = Store::open(&folder.0).unwrap();
    let program = Path::new(env!("CARGO_BIN_EXE_eoc-worker"));
    let pool = IdlePool::new(program, 0, &[Doc], None).unwrap();
    let mut instance = Instance::start(&pool, Doc).unwrap();
    let mut session = Session::default();
    let mut logs = Vec::new();
    for n in 0..100 {
        let key = instance.open().unwrap();
        let ticket = instance.enqueue(key, 0, InsertAtom(n.to_string())).unwrap();
        assert_eq!(instance.run_next().unwrap().unwrap().ticket, ticket);
        let id = session
            .create(FileFormat::Docx(Conformance::Transitional))
            .unwrap();
        let log = session
            .start_recovery(id, &store, None, None, Limits::default())
            .unwrap();
        instance.bind_recovery(key, log.branch()).unwrap();
        point(&session, &log, &n.to_string());
        logs.push(log);
    }
    stop_own_child(instance.pid().unwrap()).unwrap();
    for log in &logs {
        log.release().unwrap();
    }
    drop(session);
    let packs = folder
        .0
        .join(logs[DAMAGED].branch().to_string())
        .join("packs");
    for entry in fs::read_dir(packs).unwrap() {
        fs::write(entry.unwrap().path(), [0; 40]).unwrap();
    }

    let affected = instance.take_affected().unwrap();
    assert_eq!(affected.len(), 100);
    let mut session = Session::default();
    let mut lost = Vec::new();
    for (n, report) in affected.iter().enumerate() {
        let branch = report.recovery.unwrap();
        assert_eq!(branch, logs[n].branch());
        let evidence = Evidence {
            last_revision: Some(report.revision + 1),
            outcome: &|_| None,
            observe: &Fingerprint::at,
            branches: &[],
        };
        let recovery = store.inspect(branch, &evidence).unwrap();
        assert_eq!(instance.begin_recovery().unwrap(), Some(report.session));
        let state = instance.finish_recovery().unwrap();
        assert_eq!(state.last, Some(n.to_string()));
        if recovery.finding().verdict == Verdict::Lost {
            lost.push(n);
            continue;
        }
        assert_eq!(recovery.finding().verdict, Verdict::Recover);
        assert_eq!(
            recovery.finding().uncovered,
            Some(Uncovered {
                first: 2,
                last: Some(2)
            })
        );
        let restored = recovery.restore(&mut session, None).unwrap();
        let snapshot = session
            .document(restored.document)
            .unwrap()
            .snapshot()
            .unwrap();
        let model = snapshot.model();
        assert_eq!(
            model.object(model.order()[0]).unwrap(),
            &Object::Paragraph(n.to_string())
        );
        let read = instance
            .enqueue(report.session, state.revision, Inspect)
            .unwrap();
        assert!(instance.is_current(read).unwrap());
        assert_eq!(instance.run_next().unwrap().unwrap().ticket, read);
    }
    assert_eq!(lost, [DAMAGED]);
    assert_eq!(instance.begin_recovery().unwrap(), None);
    instance.shutdown().unwrap();
    pool.reclaim(Reclaim::Logout).unwrap();
}
