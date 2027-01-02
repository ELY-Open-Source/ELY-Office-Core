//! The host keeps no copy of a key that it sent. The worker forbids others to read its memory, so a
//! test in src/server.rs looks there.
#![cfg(target_os = "linux")]
#[path = "common/memory.rs"]
mod memory;
#[allow(dead_code)]
#[path = "common/paper.rs"]
mod paper;

use std::path::Path;

use eoc::desk::{Answer, Basis, Command, Operation, Query, Question};
use eoc::model::ObjectId;
use eoc::{Conformance, Credential, FileFormat};
use eoc_worker::{DocumentHandle, SessionHandle, Start, Worker, local_handshake};

fn sheet(worker: &mut Worker, session: SessionHandle, document: DocumentHandle) -> ObjectId {
    let question = Question {
        basis: Basis::revision(0),
        query: Query::Objects { first: 0, count: 1 },
    };
    match worker.ask(session, document, &question).unwrap() {
        Answer::Objects(objects) => objects[0].id,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_key_leaves_the_memory_of_the_host_with_its_request() {
    let program = Path::new(env!("CARGO_BIN_EXE_eoc-worker"));
    let mut worker = Worker::start(program, Start::OnDemand, local_handshake()).unwrap();
    let session = worker.open_session().unwrap();
    let format = FileFormat::Xlsx(Conformance::Transitional);
    // The second request is too large for one frame, and the third fails.
    for (number, size, lifts) in [(1, 1, false), (2, 100_000, false), (3, 1, true)] {
        let document = worker.create_document(session, format).unwrap();
        let sheet = sheet(&mut worker, session, document);
        let (key, trace) = memory::key(number);
        assert!(trace.found(), "the search finds a key that is there");
        let protect = |protect, key| Operation::ProtectSheet {
            sheet,
            protect,
            key: Some(key),
        };
        let mut steps = vec![memory::padding(sheet, size)];
        if lifts {
            steps.push(protect(true, Credential::new(b"other".to_vec())));
        }
        steps.push(protect(!lifts, key));
        let request = paper::request(0, Command::Transaction(steps));
        let done = worker.apply(session, document, &request);
        assert_eq!(done.is_err(), lifts, "{done:?}");
        drop(request);
        assert!(trace.vanishes(), "{number}");
    }
    worker.shutdown().unwrap();
}
