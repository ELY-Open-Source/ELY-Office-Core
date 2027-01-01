//! A07 with real volumes: one that is full and one that goes away and comes back.
//!
//! A user namespace may mount without root. Where that is not allowed the tests say so and stop.
//! A volume that answers with read or write errors needs a block device and is not covered here.

use super::*;

const INNER: &str = "EOC_CUSTODY_DISKS";

fn in_namespace(test: &str) {
    let unshare = || {
        let mut command = Process::new("unshare");
        command.args(["--user", "--map-root-user", "--mount", "--"]);
        command
    };
    let mut probe = unshare();
    probe.args(["mount", "-t", "tmpfs", "none", "/mnt"]);
    if !probe.output().is_ok_and(|done| done.status.success()) {
        eprintln!("stage=disks skipped=no_mount_namespace");
        return;
    }
    let done = unshare()
        .arg(std::env::current_exe().unwrap())
        .args([test, "--exact", "--ignored", "--nocapture"])
        .env(INNER, "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&done.stdout) + String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
}

fn inside() -> bool {
    std::env::var_os(INNER).is_some()
}

fn run(program: &str, arguments: &[&str], path: &Path) {
    let status = Process::new(program).args(arguments).arg(path).status();
    assert!(status.unwrap().success(), "{program} {arguments:?}");
}

/// A small volume at a path. It goes away with the namespace.
fn small(path: &Path) {
    fs::create_dir_all(path).unwrap();
    run("mount", &["-t", "tmpfs", "-o", "size=1m", "none"], path);
}

/// Use up every free byte of the volume that holds this file.
fn fill(path: &Path) {
    let mut file = fs::File::create(path).unwrap();
    let block = [7; 4096];
    let error = loop {
        if let Err(error) = std::io::Write::write_all(&mut file, &block) {
            break error;
        }
    };
    assert_eq!(error.kind(), std::io::ErrorKind::StorageFull);
}

/// A folder that is reached through a mount, like a removable disk.
struct Disk {
    real: PathBuf,
    mounted: PathBuf,
}

impl Disk {
    fn new(room: &Room) -> Self {
        let disk = Self {
            real: room.root.join("disk"),
            mounted: room.root.join("mounted"),
        };
        fs::create_dir(&disk.real).unwrap();
        fs::create_dir(&disk.mounted).unwrap();
        disk.attach();
        disk
    }

    fn attach(&self) {
        let real = self.real.to_str().unwrap();
        run("mount", &["--bind", real], &self.mounted);
    }

    /// Take the volume away although files on it are open.
    fn detach(&self) {
        run("umount", &["--lazy"], &self.mounted);
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

#[test]
fn a07_a_full_disk_keeps_the_file_and_the_edits() {
    in_namespace("disks::full_disks");
}

#[test]
#[ignore = "run in its own mount namespace by a07_a_full_disk_keeps_the_file_and_the_edits"]
fn full_disks() {
    if !inside() {
        return;
    }
    for full in ["files", "records", "points"] {
        let room = Room::new();
        small(&room.root.join(full));
        let path = room.document("report.docx", &["1"]);
        let mut host = room.host();
        let key = new(host.open_file(&path, 0).unwrap());
        insert(&mut host, key, "2");
        let filler = room.root.join(full).join("filler");
        fill(&filler);

        if full == "points" {
            assert!(room.poll(&mut host, 0).is_empty());
            let events = room.poll(&mut host, Autosave::RECOVERY_INTERVAL_MS);
            assert!(
                matches!(
                    &events[..],
                    [(_, KeptEvent::Point(Err(KeepError::Recovery(_))))]
                ),
                "{events:?}"
            );
            let status = host.autosave(key).unwrap().status();
            assert_eq!(
                status.recovery_failure,
                Some(eoc::FileError::Io(std::io::ErrorKind::StorageFull))
            );
            assert!(status.unprotected_since.is_some());
        } else {
            let refused = host.save(key);
            assert!(
                matches!(refused, Err(KeepError::Io(std::io::ErrorKind::StorageFull))),
                "{full} {refused:?}"
            );
            assert_eq!(host.settle(key).unwrap(), Settlement::NotCommitted);
        }
        assert_eq!(on_disk(&path), ["1"], "{full}");
        assert!(host.file_state(key).unwrap().is_modified(), "{full}");
        fs::remove_file(filler).unwrap();
        assert_eq!(room.records(), 0, "{full}");
        assert_eq!(Disk::names(&room.file("")), ["report.docx"], "{full}");

        // With room again everything goes on, and the edits were never at risk.
        assert_eq!(room.points(&mut host), 1, "{full}");
        stop_own_child(host.pid().unwrap()).unwrap();
        host.take_affected().unwrap();
        assert!(recover_all(&mut host)[0].1.is_ok(), "{full}");
        assert_eq!(content(&room, &mut host, key), ["1", "2"], "{full}");
        host.discard(key).unwrap();
        host.shutdown().unwrap();
        run("umount", &[], &room.root.join(full));
    }
}

#[test]
fn a07_a_disk_that_goes_away_during_a_save_is_settled_when_it_returns() {
    in_namespace("disks::lost_disks");
}

#[test]
#[ignore = "run in its own mount namespace by a07_a_disk_that_goes_away_during_a_save"]
fn lost_disks() {
    if !inside() {
        return;
    }
    let mut outcomes = [0; 3];
    // The first round takes the disk away before the commit, the last one after it.
    const LAST: u64 = 40;
    for round in 0..=LAST {
        let room = Room::new();
        let disk = Disk::new(&room);
        let path = disk.mounted.join("report.docx");
        fs::write(&path, package(&["1"])).unwrap();
        let mut host = room.host();
        let key = new(host.open_file(&path, 0).unwrap());
        insert(&mut host, key, "2");
        assert_eq!(room.points(&mut host), 1);
        let target = Target::existing(&path).unwrap();
        let write = host.prepare_save(key, Purpose::Save, target).unwrap();
        let write = write.unwrap();
        let operation = write.operation();
        let storage = room.custody().storage;
        let result = if round == 0 {
            disk.detach();
            storage.commit(write, &NEVER)
        } else if round == LAST {
            let result = storage.commit(write, &NEVER);
            disk.detach();
            result
        } else {
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    std::thread::sleep(Duration::from_micros(60 * round));
                    disk.detach();
                });
                storage.commit(write, &NEVER)
            })
        };
        let finished = host.finish_save(key, operation, &result);
        let landed = on_disk(&disk.real.join("report.docx")) == ["1", "2"];
        match &finished {
            Ok(saved) if !saved.modified => {
                assert!(landed, "{round} {result:?}");
                outcomes[0] += 1;
            }
            Ok(_) => {
                assert!(!landed, "{round} {result:?}");
                outcomes[1] += 1;
            }
            Err(KeepError::Unsettled(open)) => {
                assert_eq!(*open, operation, "{round}");
                // Nothing may be written until the disk is back and can be asked.
                assert_eq!(host.settle(key).unwrap(), Settlement::Unknown);
                outcomes[2] += 1;
            }
            Err(error) => panic!("{round} {error:?}"),
        }
        assert!(host.save(key).is_err(), "{round}");
        // The empty folder under the mount is not the disk and must not receive anything.
        assert!(Disk::names(&disk.mounted).is_empty(), "{round}");

        disk.attach();
        if finished.is_err() {
            let settled = host.settle(key).unwrap();
            let expected = if landed {
                Settlement::Committed
            } else {
                Settlement::NotCommitted
            };
            assert_eq!(settled, expected, "{round} {result:?}");
        }
        // What could not be removed while the disk was away is still on record.
        let left = Disk::names(&disk.real).len() - 1;
        assert!(left <= room.records(), "{round} {result:?}");
        assert!(room.records() <= 1, "{round} {result:?}");
        assert_eq!(on_disk(&path).len(), if landed { 2 } else { 1 }, "{round}");
        insert(&mut host, key, "3");
        host.save(key).unwrap();
        assert_eq!(on_disk(&path), ["1", "2", "3"], "{round}");
        assert_eq!(room.records(), 0, "{round} {result:?}");
        assert_eq!(Disk::names(&disk.real), ["report.docx"], "{round}");

        // The worker is lost while the disk is away. The document waits for it.
        disk.detach();
        stop_own_child(host.pid().unwrap()).unwrap();
        host.take_affected().unwrap();
        let away = recover_all(&mut host).remove(0).1;
        if away.is_err() {
            assert_eq!(host.begin_recovery().unwrap(), None);
            disk.attach();
            host.retry(key).unwrap();
            assert!(recover_all(&mut host)[0].1.is_ok(), "{round}");
        } else {
            disk.attach();
        }
        assert_eq!(on_disk(&path), ["1", "2", "3"], "{round}");
        host.discard(key).unwrap();
        host.shutdown().unwrap();
        disk.detach();
    }
    eprintln!(
        "stage=lost_disks committed={} kept={} unknown={}",
        outcomes[0], outcomes[1], outcomes[2]
    );
    assert!(outcomes[0] > 0 && outcomes[1] > 0, "{outcomes:?}");
}
