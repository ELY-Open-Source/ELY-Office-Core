//! Generated and damaged files of a recovery directory.
use std::fs;
use std::path::PathBuf;

use super::blocks::{Index, PackWriter, pack_path};
use super::format::{
    CursorRange, HEAD, Kind, Manifest, Saves, Table, encode_branch, frame, load_branch,
};
use super::*;
use crate::rng::{self, Rng};
use crate::storage::OperationId;

fn seeds() -> u64 {
    std::env::var("EOC_ROBUST_CASES").map_or(100, |value| value.parse().unwrap())
}

struct Folder(PathBuf);

impl Folder {
    fn new(label: &str) -> Self {
        let name = format!("eoc-recovery-{label}-{}", std::process::id());
        let path = std::env::temp_dir().join(name);
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn check(label: &str, run: impl Fn(&mut Rng, &Path)) {
    let folder = Folder::new(label);
    for seed in 0..seeds() {
        eprintln!("{label} seed {seed}");
        run(&mut Rng::new(rng::mix(seed, label)), &folder.0);
    }
}

fn array<const N: usize>(rng: &mut Rng) -> [u8; N] {
    std::array::from_fn(|_| rng.next() as u8)
}

fn fingerprint(rng: &mut Rng) -> Fingerprint {
    Fingerprint {
        length: rng.next(),
        digest: array(rng),
    }
}

fn damage(rng: &mut Rng, bytes: &mut Vec<u8>) {
    for _ in 0..1 + rng.below(3) {
        let at = rng.below(bytes.len() + 1);
        match rng.below(4) {
            0 => bytes.truncate(at),
            1 => bytes.insert(at, rng.next() as u8),
            // A count or a length that no file can hold.
            2 => {
                let end = (at + 8).min(bytes.len());
                bytes[at..end].fill(0xff);
            }
            _ => {
                if let Some(byte) = bytes.get_mut(at) {
                    *byte ^= 1 << rng.below(8);
                }
            }
        }
    }
}

/// Without a new digest any change is refused. With one the checks behind the digest have to hold.
fn damaged<T>(
    rng: &mut Rng,
    path: &Path,
    (kind, bytes): (Kind, &[u8]),
    load: impl Fn(&Path) -> Result<T, Fault>,
    encode: impl Fn(&T) -> Vec<u8>,
) {
    let mut torn = bytes.to_vec();
    damage(rng, &mut torn);
    fs::write(path, &torn).unwrap();
    assert_eq!(load(path).is_ok(), torn == bytes);
    let mut payload = bytes[HEAD..bytes.len() - 32].to_vec();
    damage(rng, &mut payload);
    let forged = frame(kind, &payload);
    fs::write(path, &forged).unwrap();
    if let Ok(value) = load(path) {
        assert_eq!(encode(&value), forged, "a file has two spellings");
    }
}

#[test]
fn a_branch_file_is_read_as_written_or_refused() {
    check("branch", |rng, folder| {
        let origin = rng.one_in(2).then(|| Origin {
            path: PathBuf::from(rng.text()),
            fingerprint: fingerprint(rng),
        });
        let parent = rng.one_in(2).then(|| PointRef {
            branch: BranchId(array(rng)),
            sequence: rng.next(),
        });
        let wrap = rng.one_in(2).then(|| eoc_io::recovery::KeyWrap {
            memory_kib: rng.next() as u32,
            passes: rng.next() as u32,
            salt: array(rng),
            locked: array(rng),
        });
        let branch = Branch {
            id: BranchId(array(rng)),
            created_ms: rng.next(),
            app: [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show][rng.below(3)],
            origin,
            parent,
            protected: wrap.is_some(),
        };
        let path = folder.join("branch");
        let bytes = encode_branch(&branch, wrap.as_ref());
        fs::write(&path, &bytes).unwrap();
        assert_eq!(load_branch(&path), Ok((branch, wrap)));
        let encode = |(branch, wrap): &(Branch, Option<_>)| encode_branch(branch, wrap.as_ref());
        damaged(rng, &path, (Kind::Branch, &bytes), load_branch, encode);
    });
}

#[test]
fn a_manifest_and_its_table_are_read_as_written_or_refused() {
    check("point", |rng, folder| {
        let table = Table {
            objects: rng.next() as u32,
            cursor: (0..rng.below(4))
                .map(|_| CursorRange {
                    object: rng.next() as u32,
                    cell: rng.one_in(2).then(|| (rng.next() as u32, 3)),
                    text: rng.one_in(2).then(|| (rng.next(), 5)),
                })
                .collect(),
            show: {
                let size = rng.below(40);
                rng.bytes(size)
            },
            streams: (0..rng.below(4))
                .map(|_| (rng.text(), (0..rng.below(4) as u32).collect()))
                .collect(),
        };
        let mut sealed = table.encode();
        assert_eq!(Table::decode(&sealed).as_ref(), Ok(&table));
        let manifest = Manifest {
            sequence: rng.next(),
            created_ms: rng.next(),
            revision: rng.next(),
            calculation: rng.next(),
            saved_revision: rng.next(),
            had_history: rng.one_in(2),
            converted: rng.one_in(2),
            typing: rng.one_in(2),
            blocks: (0..rng.below(5)).map(|_| array(rng)).collect(),
        };
        let path = folder.join("point");
        let bytes = manifest.encode(&sealed);
        fs::write(&path, &bytes).unwrap();
        assert_eq!(Manifest::load(&path), Ok((manifest, sealed.clone())));
        let encode = |(manifest, table): &(Manifest, Vec<u8>)| manifest.encode(table);
        damaged(rng, &path, (Kind::Point, &bytes), Manifest::load, encode);
        damage(rng, &mut sealed);
        if let Ok(table) = Table::decode(&sealed) {
            assert_eq!(table.encode(), sealed, "a table has two spellings");
        }
    });
}

#[test]
fn a_list_of_saves_is_read_as_written_or_refused() {
    check("saves", |rng, folder| {
        let save = |rng: &mut Rng| SaveIntent {
            operation: OperationId::from_bytes(array(rng)),
            revision: rng.next(),
            calculation: rng.next(),
            path: PathBuf::from(rng.text()),
            before: rng.one_in(2).then(|| fingerprint(rng)),
            after: fingerprint(rng),
        };
        let saves = Saves {
            committed: rng.one_in(2).then(|| save(rng)),
            open: (0..rng.below(4)).map(|_| save(rng)).collect(),
        };
        let path = folder.join("saves");
        let bytes = saves.encode();
        fs::write(&path, &bytes).unwrap();
        assert_eq!(Saves::load(&path).as_ref(), Ok(&saves));
        damaged(
            rng,
            &path,
            (Kind::Saves, &bytes),
            Saves::load,
            Saves::encode,
        );
    });
}

#[test]
fn a_damaged_pack_never_returns_other_bytes_than_were_stored() {
    check("pack", |rng, folder| {
        let blocks: Vec<([u8; 32], Vec<u8>)> = (0..1 + rng.below(4))
            .map(|_| {
                let size = rng.below(300);
                (array(rng), rng.bytes(size))
            })
            .collect();
        let mut index = Index::default();
        let mut pack = PackWriter::create(folder, 1).unwrap();
        for (id, data) in &blocks {
            pack.append(*id, data).unwrap();
        }
        pack.publish(&mut index).unwrap();
        for (id, data) in &blocks {
            assert_eq!(index.load(folder, id).as_ref(), Ok(data));
        }
        let path = pack_path(folder, 1);
        let mut bytes = fs::read(&path).unwrap();
        damage(rng, &mut bytes);
        fs::write(&path, &bytes).unwrap();
        for index in [index, Index::scan(folder).unwrap()] {
            for (id, data) in &blocks {
                if let Ok(found) = index.load(folder, id) {
                    assert_eq!(found, *data);
                }
            }
        }
        fs::remove_file(path).unwrap();
    });
}
