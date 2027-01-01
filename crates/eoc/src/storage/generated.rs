//! Generated and damaged commit records.
use std::ffi::OsString;
use std::path::PathBuf;

use super::OperationId;
use super::Purpose::{Copy, Export, RecoveryPoint, Save, TakeOver};
use super::record::{Guard, Intent, decode, encode, plans};
use super::target::Place;
use crate::rng::{self, Rng};
use crate::{FileIdentity, Fingerprint};

fn array<const N: usize>(rng: &mut Rng) -> [u8; N] {
    std::array::from_fn(|_| rng.next() as u8)
}

fn fingerprint(rng: &mut Rng) -> Fingerprint {
    Fingerprint {
        length: rng.next(),
        digest: array(rng),
    }
}

fn identity(rng: &mut Rng) -> FileIdentity {
    FileIdentity {
        volume: rng.next(),
        file: u128::from_le_bytes(array(rng)),
    }
}

#[test]
fn a_record_is_decoded_as_written_and_a_damaged_one_never_panics() {
    let count: u64 = std::env::var("EOC_ROBUST_CASES").map_or(2000, |value| value.parse().unwrap());
    for seed in 0..count {
        let rng = &mut Rng::new(rng::mix(seed, "record"));
        let intent = Intent {
            operation: OperationId(array(rng)),
            purpose: [Save, TakeOver, Copy, Export, RecoveryPoint][rng.below(5)],
            revision: rng.next(),
            calculation: rng.next(),
            place: Place {
                directory: PathBuf::from(rng.text()),
                id: identity(rng),
                name: OsString::from(rng.text()),
            },
            temporary: OsString::from(rng.text()),
            before: rng.one_in(2).then(|| (identity(rng), fingerprint(rng))),
            after: rng.one_in(2).then(|| fingerprint(rng)),
            guard: rng.one_in(2).then(|| OperationId(array(rng))),
        };
        let mut bytes = encode(&intent);
        assert_eq!(decode(&bytes).as_ref(), Some(&intent), "seed {seed}");
        for _ in 0..1 + rng.below(3) {
            let at = rng.below(bytes.len());
            match rng.below(3) {
                0 => bytes.truncate(at.max(1)),
                1 => bytes[at] = rng.next() as u8,
                _ => {
                    let end = (at + 8).min(bytes.len());
                    bytes[at..end].fill(0xff);
                }
            }
        }
        if let Some(intent) = decode(&bytes) {
            assert_eq!(decode(&encode(&intent)), Some(intent), "seed {seed}");
        }
    }
}

#[test]
fn a_group_plan_is_read_as_written_and_a_damaged_one_never_names_other_files() {
    let count: u64 = std::env::var("EOC_ROBUST_CASES").map_or(200, |value| value.parse().unwrap());
    let folder = std::env::temp_dir().join(format!("eoc-plans-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    for seed in 0..count {
        let rng = &mut Rng::new(rng::mix(seed, "plan"));
        let group = OperationId(array(rng));
        let files: Vec<_> = (0..1 + rng.below(4))
            .map(|_| (OperationId(array(rng)), PathBuf::from(rng.text())))
            .collect();
        let guard = Guard::create(&folder, group).unwrap();
        guard
            .plan(files.iter().map(|(id, path)| (*id, path.as_path())))
            .unwrap();
        let published = rng.one_in(2);
        if published {
            guard.published().unwrap();
        }
        assert!(
            plans(&folder).unwrap().is_empty(),
            "a running group is left alone"
        );
        // Dropping it frees the lock and leaves the file, as the end of the process does.
        drop(guard);
        let found = plans(&folder).unwrap();
        assert_eq!(found.len(), 1, "seed {seed}");
        assert_eq!(found[0].0, group);
        assert_eq!(
            (&found[0].1.files, found[0].1.published),
            (&files, published)
        );

        let path = folder.join(format!("{group}.eoc-group"));
        let mut bytes = std::fs::read(&path).unwrap();
        let at = rng.below(bytes.len());
        if rng.one_in(2) {
            bytes.truncate(at);
        } else {
            bytes[at] ^= 1 << rng.below(8);
        }
        std::fs::write(&path, bytes).unwrap();
        for (_, plan) in plans(&folder).unwrap() {
            assert_eq!(plan.files, files, "seed {seed}");
        }
        std::fs::remove_file(path).unwrap();
    }
    std::fs::remove_dir_all(folder).unwrap();
}
