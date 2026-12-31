use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use eoc::recovery::{
    BranchId, BranchState, Error, Evidence, Limits, Origin, Reason, SaveIntent, Store, Uncovered,
    Verdict,
};
use eoc::storage::OperationId;
use eoc::{Fingerprint, SaveTarget, Session};

use super::common::*;

const ROOT: &str = "EOC_RECOVERY_TEST_ROOT";
const COUNT: usize = 100;
const DAMAGED: usize = 41;

/// Which of the mixed states document `n` is in when the process is lost.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    Unsaved,
    Saved,
    CommitUnknown,
    Replaced,
}

fn case(n: usize) -> Case {
    match n % 4 {
        0 => Case::Saved,
        1 => Case::Unsaved,
        2 => Case::CommitUnknown,
        _ => Case::Replaced,
    }
}

/// The process that will be lost. It holds every document in one session until it is killed.
#[test]
#[ignore = "started by the parent test"]
fn lost_process() {
    let Some(root) = std::env::var_os(ROOT) else {
        return;
    };
    let root = std::path::PathBuf::from(root);
    let store = Store::open(&root.join("points")).unwrap();
    let mut session = Session::default();
    let mut logs = Vec::new();
    for n in 0..COUNT {
        let id = session.create(formats()[n % formats().len()]).unwrap();
        let path = root.join(format!("{n}.file"));
        fs::write(&path, format!("before {n}")).unwrap();
        let origin = Origin {
            fingerprint: Fingerprint::at(&path).unwrap().unwrap(),
            path: path.clone(),
        };
        let log = session
            .start_recovery(id, &store, Some(origin), None, Limits::default())
            .unwrap();
        set_text(&session, id, &format!("{n} first")).unwrap();
        point(&session, &log).unwrap();
        let latest = set_text(&session, id, &format!("{n} second")).unwrap();
        point(&session, &log).unwrap();
        if matches!(case(n), Case::Saved | Case::CommitUnknown) {
            let bytes = session.encode(&latest, SaveTarget::NewFile).unwrap();
            log.begin_save(SaveIntent {
                operation: OperationId::from_bytes((n as u128).to_be_bytes()),
                revision: latest.version().revision,
                calculation: latest.version().calculation,
                before: Fingerprint::at(&path).unwrap(),
                after: Fingerprint::of(&bytes),
                path: path.clone(),
            })
            .unwrap();
            // The process is lost before it can note the result.
            if case(n) == Case::Saved {
                fs::write(&path, bytes).unwrap();
            } else {
                fs::write(&path, "neither version").unwrap();
            }
        }
        set_text(&session, id, &format!("{n} never captured")).unwrap();
        println!("branch {n} {}", log.branch());
        logs.push(log);
    }
    println!("ready");
    loop {
        std::thread::park();
    }
}

#[test]
fn one_damaged_document_of_a_lost_process_does_not_stop_the_other_99() -> Result {
    let folder = Folder::new();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "process::lost_process",
            "--exact",
            "--ignored",
            "--nocapture",
        ])
        .env(ROOT, &folder.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut branches = BTreeMap::new();
    for line in BufReader::new(child.stdout.take().unwrap()).lines() {
        let line = line.unwrap();
        if line.ends_with("ready") {
            break;
        }
        // The harness prints the test name before the first line.
        if let Some((_, rest)) = line.split_once("branch ") {
            let (n, id) = rest.split_once(' ').unwrap();
            let id = u128::from_str_radix(id, 16).unwrap().to_be_bytes();
            branches.insert(n.parse::<usize>().unwrap(), BranchId::from_bytes(id));
        }
    }
    let store = folder.store();
    let open = store.branches().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(branches.len(), COUNT);
    assert_eq!(open.len(), COUNT);
    assert!(open.iter().all(|b| matches!(b.state, BranchState::Open(_))));

    for path in parts(&folder.branch(branches[&DAMAGED]), "pack") {
        truncate(&path);
    }
    // One older document also loses only its newest write.
    let shortened = DAMAGED + 4;
    truncate(
        parts(&folder.branch(branches[&shortened]), "point")
            .last()
            .unwrap(),
    );
    for (&n, _) in branches.iter().filter(|&(&n, _)| case(n) == Case::Replaced) {
        fs::write(folder.0.join(format!("{n}.file")), "replaced later").unwrap();
    }

    let listed = store.branches().unwrap();
    assert_eq!(listed.len(), COUNT);
    let mut session = Session::default();
    let mut recovered = 0;
    for (&n, &id) in &branches {
        let evidence = Evidence {
            last_revision: Some(3),
            branches: &listed,
            ..AFTER_HOST_LOSS
        };
        let path = folder.0.join(format!("{n}.file"));
        let before = fs::read(&path).unwrap();
        let recovery = store.inspect(id, &evidence)?;
        let found = recovery.finding().clone();
        if n == DAMAGED {
            assert_eq!(found.verdict, Verdict::Lost);
            assert_eq!(found.damaged.len(), 2);
            assert!(matches!(
                recovery.restore(&mut session, None),
                Err(Error::NothingToRecover)
            ));
            continue;
        }
        let held = if n == shortened { 1 } else { 2 };
        assert_eq!(found.point.unwrap().revision, held, "{n}");
        assert_eq!(
            found.uncovered,
            Some(Uncovered {
                first: held + 1,
                last: Some(3)
            })
        );
        let verdict = match case(n) {
            Case::Saved => Verdict::Saved,
            Case::Unsaved => Verdict::Recover,
            Case::CommitUnknown => Verdict::KeepBoth(vec![Reason::CommitUnknown]),
            Case::Replaced => Verdict::KeepBoth(vec![Reason::TargetReplaced]),
        };
        assert_eq!(found.verdict, verdict, "{n}");
        if verdict == Verdict::Saved {
            recovery.finish()?;
        } else {
            let restored = recovery.restore(&mut session, None)?;
            let expected = if n == shortened { "first" } else { "second" };
            assert_eq!(
                text(&session, restored.document)?,
                format!("{n} {expected}")
            );
            recovered += 1;
        }
        assert_eq!(fs::read(&path).unwrap(), before);
    }
    assert_eq!(recovered, 74);
    // Only the decided branches are gone. The damaged one waits for an explicit decision.
    assert_eq!(store.branches().unwrap().len(), 75);
    inspect(&store, branches[&DAMAGED])?.discard()?;
    assert_eq!(store.branches().unwrap().len(), 74);
    Ok(())
}
