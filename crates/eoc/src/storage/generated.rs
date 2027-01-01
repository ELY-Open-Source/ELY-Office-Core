//! Generated and damaged commit records.
use std::ffi::OsString;
use std::path::PathBuf;

use super::OperationId;
use super::Purpose::{Copy, Export, RecoveryPoint, Save, TakeOver};
use super::record::{Intent, decode, encode};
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
