//! Requests that can be stopped, and documents whose bytes the host stores itself.

use std::cell::Cell;

use eoc::desk::Scope;
use eoc::model::CellRange;
use eoc_worker::ErrorCode;

use super::*;

/// A formula chain that takes long enough to be stopped or lost, and the request that calculates it.
fn chain(host: &mut Instance<'_>, key: SessionKey) -> Request {
    const ROWS: u32 = 20_000;
    let CellAddress { table, .. } = first_table(host, key);
    let column = |first_row, row_count| CellRange {
        table,
        first_row,
        first_column: 0,
        row_count,
        column_count: 1,
    };
    let set = |row, value| Operation::SetCell {
        cell: CellAddress {
            table,
            row,
            column: 0,
        },
        value,
    };
    let formula = "=A1+1+0*SUM(SEQUENCE(200,1,A1))".to_owned();
    for operation in [
        set(0, CellValue::Number(1.)),
        set(1, CellValue::Formula(formula)),
        Operation::FillCells {
            source: column(1, 1),
            destination: column(1, ROWS - 1),
        },
    ] {
        change(host, key, operation).unwrap();
    }
    Request {
        basis: Basis::revision(host.revision(key).unwrap()),
        view: None,
        command: Command::Calculate {
            scope: Scope::Recalculate,
            now: 45_888.,
            seed: 1,
        },
    }
}

fn refusal(error: KeepError) -> ErrorCode {
    match error {
        KeepError::Refused(failure) => failure.code,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_stopped_calculation_changes_nothing_and_a_lost_one_is_unknown() {
    let mut room = Room::new();
    room.app = DocumentApp::Table;
    let mut host = room.host();
    let mut session = Session::default();
    let id = session.create(DocumentApp::Table.default_format()).unwrap();
    let blank = session.document(id).unwrap().snapshot().unwrap();
    let data = session.encode(&blank, SaveTarget::NewFile).unwrap();
    let key = host.open_untitled(&data, 0).unwrap();
    let request = chain(&mut host, key);
    room.points(&mut host);

    let before = host.version(key).unwrap();
    let asked = Cell::new(0);
    let second = || {
        asked.set(asked.get() + 1);
        asked.get() > 1
    };
    let stopped = host.apply_until(key, &request, &second).unwrap_err();
    assert_eq!(refusal(stopped), ErrorCode::Cancelled);
    assert_eq!(host.version(key).unwrap(), before);

    let pid = host.pid().unwrap();
    let killing = || {
        stop_own_child(pid).ok();
        false
    };
    let lost = host.apply_until(key, &request, &killing).unwrap_err();
    assert_eq!(refusal(lost), ErrorCode::CommitUnknown);
    let affected = host.take_affected().unwrap();
    assert!(matches!(&affected[..], [one] if one.unknown && !one.isolated));
    assert_eq!(recover_all(&mut host).len(), 1);

    let request = Request {
        basis: Basis::revision(host.revision(key).unwrap()),
        ..request
    };
    let update = host.apply_until(key, &request, &|| false).unwrap();
    assert_eq!(update.calculated.unwrap().evaluated, 19_999);
    assert_eq!(host.version(key).unwrap(), update.version);
    host.discard(key).unwrap();
    host.shutdown().unwrap();
}

#[test]
fn bytes_that_the_host_stored_itself_count_as_saved_only_without_a_file() {
    let room = Room::new();
    let mut host = room.host();
    let key = host.open_untitled(&package(&["1"]), 0).unwrap();
    let revision = insert(&mut host, key, "2");
    let calculation = host.version(key).unwrap().calculation;
    assert_eq!(
        lines(&host.encode(key, revision).unwrap()),
        ["1", "2"].map(String::from)
    );
    assert!(host.close(key).is_err());
    let saved = host.mark_saved(key, revision, calculation).unwrap();
    assert_eq!((saved.revision, saved.modified), (revision, false));
    // Without new bytes there is nothing that a second call could mean.
    assert!(host.mark_saved(key, revision, calculation).is_err());
    insert(&mut host, key, "3");
    assert!(host.file_state(key).unwrap().is_modified());
    host.discard(key).unwrap();

    let path = room.document("own.docx", &["1"]);
    let key = new(host.open_file(&path, 0).unwrap());
    let revision = insert(&mut host, key, "2");
    assert_eq!(lines(&host.encode(key, revision).unwrap()).len(), 2);
    let refused = host.mark_saved(key, revision, 0).unwrap_err();
    assert!(matches!(refused, KeepError::Save(SaveError::WrongTarget)));
    host.save(key).unwrap();
    assert_eq!(on_disk(&path), ["1", "2"]);
    host.close(key).unwrap();
    host.shutdown().unwrap();
}

fn reopened(host: &mut Instance<'_>, key: SessionKey) -> Restored {
    kill(host);
    host.take_affected().unwrap();
    assert_eq!(recover_all(host).len(), 1);
    host.recovered(key).unwrap().unwrap().from
}

#[test]
fn a_document_without_a_file_comes_back_from_its_newest_point_or_bytes() {
    let room = Room::new();
    let mut host = room.host();
    let key = host.open_untitled(&package(&["1"]), 0).unwrap();
    // Nobody changed it, so there is no point.
    assert_eq!(reopened(&mut host, key), Restored::Bytes);
    assert_eq!(content(&room, &mut host, key), ["1"]);

    insert(&mut host, key, "2");
    assert_eq!(room.points(&mut host), 1);
    assert_eq!(reopened(&mut host, key), Restored::Point);
    // The copy has no point of its own yet, and its bytes make the old one worthless.
    let revision = insert(&mut host, key, "3");
    host.encode(key, revision).unwrap();
    host.mark_saved(key, revision, 0).unwrap();
    assert!(room.custody().store.branches().unwrap().is_empty());
    assert_eq!(reopened(&mut host, key), Restored::Bytes);
    assert_eq!(content(&room, &mut host, key), ["1", "2", "3"]);
    assert!(!host.file_state(key).unwrap().is_modified());

    // A point newer than the stored bytes wins and stays.
    let revision = insert(&mut host, key, "4");
    host.encode(key, revision).unwrap();
    insert(&mut host, key, "5");
    assert_eq!(room.points(&mut host), 1);
    host.mark_saved(key, revision, 0).unwrap();
    assert_eq!(room.custody().store.branches().unwrap().len(), 1);
    assert_eq!(reopened(&mut host, key), Restored::Point);
    assert_eq!(content(&room, &mut host, key), ["1", "2", "3", "4", "5"]);

    // What is stored is not offered to the next host either.
    let revision = host.revision(key).unwrap();
    host.encode(key, revision).unwrap();
    host.mark_saved(key, revision, 0).unwrap();
    insert(&mut host, key, "6");
    drop(host);
    let mut host = room.host();
    assert!(host.recover_lost(0).unwrap().is_empty());
    host.shutdown().unwrap();
}
