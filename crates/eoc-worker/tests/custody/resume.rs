//! What comes back besides the content: protection, selection and a running show.

use std::num::NonZeroU64;

use eoc::desk::ViewReport;
use eoc::recovery::{BranchState, CursorScope, Evidence};
use eoc::{Layout, Position, SelectMode};
use eoc_worker::{ErrorCode, PlayCommand, ShowStatus};

use super::*;

pub const PASSWORD: &str = "test-only-robust";
pub const SECRET_TEXT: &str = "only for the reader";
const SEALED: [(&str, &[u8]); 2] = [
    (
        "report.docx",
        include_bytes!("../../../eoc/tests/robust/corpus/encrypted-ooxml/seed-agile.docx"),
    ),
    (
        "report.odt",
        include_bytes!("../../../eoc/tests/robust/corpus/encrypted-odf/seed-argon2.odt"),
    ),
];

pub fn password(text: &str) -> Credential {
    Credential::new(text.into())
}

fn refused<T: std::fmt::Debug>(result: Result<T, KeepError>, expected: ErrorCode) {
    let error = Error::from(result.unwrap_err());
    assert_eq!(error.code(), expected);
}

fn sealed_lines(path: &Path) -> Vec<String> {
    let data = fs::read(path).unwrap();
    let mut session = Session::default();
    assert_eq!(
        session.open_bytes(&data),
        Err(eoc::FileError::CredentialRequired)
    );
    let id = session.open_encrypted_bytes(&data, PASSWORD.as_bytes());
    let snapshot = session.document(id.unwrap()).unwrap().snapshot().unwrap();
    let model = snapshot.model();
    let objects = model.order().iter().map(|&id| model.object(id).unwrap());
    objects
        .filter_map(|object| match object {
            Object::Paragraph(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// Every file below a folder, for a search through everything a host has left on disk.
fn everything(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(everything(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn an_encrypted_document_is_recovered_with_its_credential_and_never_without() {
    for (name, original) in SEALED {
        let room = Room::new();
        let path = room.file(name);
        fs::write(&path, original).unwrap();
        let mut host = room.host();
        refused(host.open_file(&path, 0), ErrorCode::PasswordRequired);
        let wrong = host.open_protected_file(&path, password("wrong"), 0);
        refused(wrong, ErrorCode::InvalidPassword);
        let key = new(host
            .open_protected_file(&path, password(PASSWORD), 0)
            .unwrap());
        refused(host.open_file(&path, 0), ErrorCode::PasswordRequired);
        let again = host.open_protected_file(&path, password(PASSWORD), 0);
        assert_eq!(again.unwrap(), FileOpened::Existing(key));

        for text in ["first", SECRET_TEXT] {
            mark(&mut host, key, DOC, text);
            assert_eq!(room.points(&mut host), 1, "{name}");
        }
        let branches = room.custody().store.branches().unwrap();
        assert!(matches!(&branches[0].state, BranchState::Open(b) if b.protected));
        let kill = |host: &Instance<'_>| stop_own_child(host.pid().unwrap()).unwrap();
        kill(&host);
        host.take_affected().unwrap();
        assert!(recover_all(&mut host)[0].1.is_ok(), "{name}");
        assert_eq!(marked(&mut host, key, DOC), SECRET_TEXT, "{name}");
        assert_eq!(host.recovered(key).unwrap().unwrap().from, Restored::Point);
        assert_eq!(fs::read(&path).unwrap(), original, "{name}");

        // The copy keeps the protection, and so do its own points and its file.
        let copy = room.file(&format!("copy-{name}"));
        host.save_as(key, Target::new_file(&copy).unwrap()).unwrap();
        assert_eq!(sealed_lines(&copy).last().unwrap(), SECRET_TEXT);
        kill(&host);
        host.take_affected().unwrap();
        assert!(recover_all(&mut host)[0].1.is_ok(), "{name}");
        assert_eq!(host.recovered(key).unwrap().unwrap().from, Restored::File);
        mark(&mut host, key, DOC, "third");
        assert_eq!(room.points(&mut host), 1, "{name}");
        drop(host);

        let mut host = room.host();
        let mut found = host.recover_lost(0).unwrap();
        assert_eq!(found.len(), 1);
        let (branch, result) = found.pop().unwrap();
        refused(result, ErrorCode::PasswordRequired);
        let wrong = host.recover_branch(branch, Some(password("wrong")), 0);
        refused(wrong, ErrorCode::InvalidPassword);
        let key = host.recover_branch(branch, Some(password(PASSWORD)), 0);
        let key = key.unwrap().unwrap();
        assert_eq!(marked(&mut host, key, DOC), "third", "{name}");
        // Giving up a second copy would take the only point of the first one away.
        let locked = host.recover_branch(branch, None, 0);
        refused(locked, ErrorCode::PasswordRequired);
        let given = Credential::new(PASSWORD.as_bytes().to_vec());
        let again = host.recover_branch(branch, Some(given), 0);
        assert_eq!(again.unwrap(), Some(key));
        assert!(host.recover_lost(0).unwrap().is_empty());
        host.discard(key).unwrap();
        assert!(room.custody().store.branches().unwrap().is_empty());
        host.shutdown().unwrap();
    }
}

#[test]
fn a_lost_host_leaves_neither_the_credential_nor_protected_text_anywhere() {
    let room = Room::new();
    fs::write(room.file("report.docx"), SEALED[0].1).unwrap();
    lose_host(&room, "protected", Duration::ZERO);
    let log = fs::read_to_string(room.root.join("log")).unwrap();
    assert!(log.contains("stage=recovery_point"), "{log}");
    let files = everything(&room.root);
    assert!(
        files
            .iter()
            .any(|f| f.extension().is_some_and(|e| e == "pack"))
    );
    for file in &files {
        let data = fs::read(file).unwrap();
        for secret in [PASSWORD, SECRET_TEXT] {
            let found = data.windows(secret.len()).any(|w| w == secret.as_bytes());
            assert!(!found, "{} holds {secret}", file.display());
        }
    }
    // Compression would hide text from that search, so no pack may open without the key either.
    let store = room.custody().store;
    let branch = store.branches().unwrap().remove(0);
    let evidence = Evidence {
        last_revision: None,
        outcome: &|_| None,
        observe: &eoc::Fingerprint::at,
        branches: &[],
    };
    let recovery = store.inspect(branch.id, &evidence).unwrap();
    assert!(recovery.branch().protected);
    assert!(recovery.pack(None).is_err());
    assert!(recovery.pack(Some(b"wrong")).is_err());
    assert!(recovery.pack(Some(PASSWORD.as_bytes())).is_ok());
}

/// Commit records are shared by all applications, so one of them may not drop another one's proof.
#[test]
fn a_host_of_one_application_keeps_the_commit_records_of_the_others() {
    let mut room = Room::new();
    room.app = DocumentApp::Table;
    let path = room.file("book.xlsx");
    let mut session = Session::default();
    let format = FileFormat::Xlsx(Conformance::Transitional);
    let id = session.create(format).unwrap();
    let blank = session.document(id).unwrap().snapshot().unwrap();
    let original = session.encode(&blank, SaveTarget::NewFile).unwrap();
    fs::write(&path, &original).unwrap();
    let mut host = room.host();
    let key = new(host.open_file(&path, 0).unwrap());
    mark(&mut host, key, DocumentApp::Table, "saved");
    assert_eq!(room.points(&mut host), 1);
    let target = Target::existing(&path).unwrap();
    let write = host.prepare_save(key, Purpose::Save, target).unwrap();
    room.custody()
        .storage
        .commit(write.unwrap(), &NEVER)
        .unwrap();
    drop(host);
    fs::write(&path, &original).unwrap();

    room.app = DOC;
    let mut other = room.host();
    assert!(other.recover_lost(0).unwrap().is_empty());
    assert_eq!(room.records(), 1);
    other.shutdown().unwrap();
    room.app = DocumentApp::Table;
    let mut host = room.host();
    let (_, result) = host.recover_lost(0).unwrap().pop().unwrap();
    let key = result.unwrap().unwrap();
    let finding = host.recovered(key).unwrap().unwrap().finding.clone();
    // The record proves the save. Without it the result would be unknown.
    assert_eq!(
        finding.unwrap().verdict,
        Verdict::KeepBoth(vec![Reason::TargetReplaced])
    );
    assert_eq!(marked(&mut host, key, DocumentApp::Table), "saved");
    host.discard(key).unwrap();
    host.recover_lost(0).unwrap();
    assert_eq!(room.records(), 0);
    host.shutdown().unwrap();
}

const VIEW: u64 = 3;

fn in_view(host: &mut Instance<'_>, key: SessionKey, command: Command) -> ViewReport {
    let request = Request {
        basis: Basis::revision(host.revision(key).unwrap()),
        view: Some(VIEW),
        command,
    };
    host.apply(key, &request).unwrap().view.unwrap()
}

fn attach(host: &mut Instance<'_>, key: SessionKey) -> ViewReport {
    let layout = Layout {
        content_width_emu: NonZeroU64::new(9_525_000).unwrap(),
        content_height_emu: NonZeroU64::new(19_050_000).unwrap(),
    };
    in_view(host, key, Command::AttachView(layout))
}

#[test]
fn the_selection_of_the_active_view_comes_back_with_the_document() {
    for app in [DOC, DocumentApp::Table] {
        for selected in [true, false] {
            let mut room = Room::new();
            room.app = app;
            let mut session = Session::default();
            let format = match app {
                DocumentApp::Table => FileFormat::Xlsx(Conformance::Transitional),
                _ => FileFormat::Docx(Conformance::Transitional),
            };
            let id = session.create(format).unwrap();
            let blank = session.document(id).unwrap().snapshot().unwrap();
            let path = room.file("file");
            let data = session.encode(&blank, SaveTarget::NewFile).unwrap();
            fs::write(&path, data).unwrap();
            let mut host = room.host();
            let key = new(host.open_file(&path, 0).unwrap());
            mark(&mut host, key, app, "one 二 three");
            attach(&mut host, key);
            let mut before = None;
            if selected {
                let target = marked_target(&mut host, key, app);
                let at = |at, mode| Command::SelectText {
                    target,
                    at: Position::Utf8(at),
                    mode,
                };
                in_view(&mut host, key, at(4, SelectMode::Replace));
                let view = in_view(&mut host, key, at(7, SelectMode::Extend));
                before = Some(view.ranges[0]);
            }
            assert_eq!(room.points(&mut host), 1);
            stop_own_child(host.pid().unwrap()).unwrap();
            host.take_affected().unwrap();
            assert!(recover_all(&mut host)[0].1.is_ok());
            let resumed = host.recovered(key).unwrap().unwrap().resumed.unwrap();
            let view = attach(&mut host, key);
            if let Some(before) = before {
                assert_eq!(resumed.cursor, CursorScope::Restored);
                let [after] = &view.ranges[..] else {
                    panic!("{view:?}");
                };
                assert_eq!(after.target, marked_target(&mut host, key, app));
                assert_eq!((after.anchor, after.focus), (before.anchor, before.focus));
            } else {
                assert_eq!(resumed.cursor, CursorScope::NotRecorded);
                assert!(view.ranges.is_empty());
            }
            host.shutdown().unwrap();
        }
    }
}

#[test]
fn a_running_show_goes_on_in_the_recovered_presentation() {
    let start = PlayCommand::Start {
        slide: None,
        target: 1,
    };
    for edited_during_show in [false, true] {
        let mut room = Room::new();
        room.app = DocumentApp::Show;
        let path = room.file("deck.pptx");
        fs::write(&path, deck(3)).unwrap();
        let mut host = room.host();
        let key = new(host.open_file(&path, 0).unwrap());
        mark(&mut host, key, room.app, "speak up");
        host.play(key, 1, 0, start).unwrap();
        let state = host.play(key, 1, 700, PlayCommand::NextPage).unwrap();
        assert_eq!(state.slide, Some(1));
        if edited_during_show {
            mark(&mut host, key, room.app, "changed");
        }
        assert_eq!(room.points(&mut host), 1);
        stop_own_child(host.pid().unwrap()).unwrap();
        host.take_affected().unwrap();
        assert!(recover_all(&mut host)[0].1.is_ok());
        assert!(host.recovered(key).unwrap().unwrap().resumed.unwrap().show);
        if !edited_during_show {
            // Lost once more after a point of its own, before the user went on with the show.
            assert_eq!(room.points(&mut host), 1);
            stop_own_child(host.pid().unwrap()).unwrap();
            host.take_affected().unwrap();
            assert!(recover_all(&mut host)[0].1.is_ok());
            assert!(host.recovered(key).unwrap().unwrap().resumed.unwrap().show);
        }
        let resumed = host.play(key, 0, 5, PlayCommand::Restore { target: 2 });
        if edited_during_show {
            // The show ran on a version that no longer exists, so it cannot go on.
            refused(resumed, ErrorCode::Conflict);
        } else {
            let resumed = resumed.unwrap();
            assert_eq!(resumed.slide, Some(1));
            assert_eq!(resumed.status, ShowStatus::Paused);
            assert_eq!(resumed.elapsed_ms, 700);
            let playing = host.play(key, 0, 6, PlayCommand::Resume).unwrap();
            assert_eq!(playing.status, ShowStatus::Playing);
            let next = host.play(key, 0, 7, PlayCommand::NextPage).unwrap();
            assert_eq!(next.slide, Some(2));
            let twice = host.play(key, 0, 8, PlayCommand::Restore { target: 2 });
            refused(twice, ErrorCode::InvalidHandle);
        }
        host.shutdown().unwrap();
    }
}

fn deck(slides: usize) -> Vec<u8> {
    let mut session = Session::default();
    let format = FileFormat::Pptx(Conformance::Transitional);
    let id = session.create(format).unwrap();
    let document = session.document(id).unwrap();
    let base = document.snapshot().unwrap();
    let made = document.edit(base.version(), |tx| {
        for index in 1..slides {
            tx.insert_slide(index)?;
        }
        Ok(())
    });
    session.encode(&made.unwrap(), SaveTarget::NewFile).unwrap()
}
