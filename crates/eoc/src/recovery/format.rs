use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use eoc_io::recovery::KeyWrap;
use sha2::{Digest, Sha256};

use super::{Branch, BranchId, FORMAT_VERSION, Fault, Origin, PointRef};
use crate::storage::{OperationId, Write, durable};
use crate::{DocumentApp, Fingerprint};

const MAGIC: &[u8; 8] = b"EOCRECOV";
pub(super) const HEAD: usize = 11;
const DIGEST: usize = 32;

pub(super) type BlockId = [u8; 32];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Kind {
    Branch = 1,
    Point = 2,
    Pack = 3,
    Saves = 4,
    Closed = 5,
    Transfer = 6,
}

pub(super) fn head(kind: Kind) -> [u8; HEAD] {
    let mut out = [0; HEAD];
    out[..8].copy_from_slice(MAGIC);
    out[8..10].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    out[10] = kind as u8;
    out
}

pub(super) fn check_head(data: &[u8], kind: Kind) -> Result<&[u8], Fault> {
    let (found, rest) = data.split_at_checked(HEAD).ok_or(Fault::Damaged)?;
    if &found[..8] != MAGIC {
        return Err(Fault::Damaged);
    }
    let version = u16::from_le_bytes([found[8], found[9]]);
    if version > FORMAT_VERSION {
        return Err(Fault::Unsupported { version });
    }
    if version == 0 || found[10] != kind as u8 {
        return Err(Fault::Damaged);
    }
    Ok(rest)
}

pub(super) fn frame(kind: Kind, payload: &[u8]) -> Vec<u8> {
    let mut out = head(kind).to_vec();
    out.extend_from_slice(payload);
    let digest = Sha256::digest(&out);
    out.extend_from_slice(&digest);
    out
}

pub(super) fn unframe(data: &[u8], kind: Kind) -> Result<&[u8], Fault> {
    check_head(data, kind)?;
    let body = data.len().checked_sub(DIGEST).ok_or(Fault::Damaged)?;
    let (body, digest) = data.split_at(body);
    if digest != Sha256::digest(body).as_slice() {
        return Err(Fault::Damaged);
    }
    body.get(HEAD..).ok_or(Fault::Damaged)
}

pub(super) fn load(path: &Path, kind: Kind) -> Result<Vec<u8>, Fault> {
    let data = fs::read(path)?;
    unframe(&data, kind).map(<[u8]>::to_vec)
}

#[derive(Default)]
pub(super) struct Writer(pub Vec<u8>);

impl Writer {
    pub fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub fn flag(&mut self, value: bool) {
        self.0.push(u8::from(value));
    }

    pub fn raw(&mut self, value: &[u8]) {
        self.0.extend_from_slice(value);
    }

    pub fn bytes(&mut self, value: &[u8]) {
        self.u64(value.len() as u64);
        self.raw(value);
    }

    fn path(&mut self, path: &Path) {
        self.bytes(&durable::path_bytes(path));
    }

    pub fn fingerprint(&mut self, value: &Fingerprint) {
        self.u64(value.length);
        self.raw(&value.digest);
    }
}

pub(super) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Fault> {
        let (head, rest) = self.0.split_at_checked(count).ok_or(Fault::Damaged)?;
        self.0 = rest;
        Ok(head)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], Fault> {
        self.take(N)?.try_into().map_err(|_| Fault::Damaged)
    }

    pub fn u32(&mut self) -> Result<u32, Fault> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub fn u64(&mut self) -> Result<u64, Fault> {
        Ok(u64::from_le_bytes(self.array()?))
    }

    pub fn flag(&mut self) -> Result<bool, Fault> {
        match self.array()? {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err(Fault::Damaged),
        }
    }

    pub fn bytes(&mut self) -> Result<&'a [u8], Fault> {
        let count = usize::try_from(self.u64()?).map_err(|_| Fault::Damaged)?;
        self.take(count)
    }

    fn path(&mut self) -> Result<PathBuf, Fault> {
        durable::path_from(self.bytes()?).ok_or(Fault::Damaged)
    }

    pub fn fingerprint(&mut self) -> Result<Fingerprint, Fault> {
        Ok(Fingerprint {
            length: self.u64()?,
            digest: self.array()?,
        })
    }

    pub fn finish(self) -> Result<(), Fault> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Fault::Damaged)
        }
    }
}

pub(super) fn encode_branch(branch: &Branch, wrap: Option<&KeyWrap>) -> Vec<u8> {
    let mut out = Writer::default();
    out.raw(&branch.id.0);
    out.u64(branch.created_ms);
    out.0.push(match branch.app {
        DocumentApp::Doc => 0,
        DocumentApp::Table => 1,
        DocumentApp::Show => 2,
    });
    out.flag(branch.origin.is_some());
    if let Some(origin) = &branch.origin {
        out.path(&origin.path);
        out.fingerprint(&origin.fingerprint);
    }
    out.flag(branch.parent.is_some());
    if let Some(parent) = &branch.parent {
        out.raw(&parent.branch.0);
        out.u64(parent.sequence);
    }
    out.flag(wrap.is_some());
    if let Some(wrap) = wrap {
        out.u32(wrap.memory_kib);
        out.u32(wrap.passes);
        out.raw(&wrap.salt);
        out.raw(&wrap.locked);
    }
    frame(Kind::Branch, &out.0)
}

pub(super) fn load_branch(path: &Path) -> Result<(Branch, Option<KeyWrap>), Fault> {
    let data = load(path, Kind::Branch)?;
    let mut read = Reader(&data);
    let id = BranchId(read.array()?);
    let created_ms = read.u64()?;
    let app = match read.array()? {
        [0] => DocumentApp::Doc,
        [1] => DocumentApp::Table,
        [2] => DocumentApp::Show,
        _ => return Err(Fault::Damaged),
    };
    let origin = if read.flag()? {
        Some(Origin {
            path: read.path()?,
            fingerprint: read.fingerprint()?,
        })
    } else {
        None
    };
    let parent = if read.flag()? {
        Some(PointRef {
            branch: BranchId(read.array()?),
            sequence: read.u64()?,
        })
    } else {
        None
    };
    let wrap = if read.flag()? {
        Some(KeyWrap {
            memory_kib: read.u32()?,
            passes: read.u32()?,
            salt: read.array()?,
            locked: read.array()?,
        })
    } else {
        None
    };
    read.finish()?;
    let branch = Branch {
        id,
        created_ms,
        app,
        origin,
        parent,
        protected: wrap.is_some(),
    };
    Ok((branch, wrap))
}

/// One self-contained manifest. The block list is readable without the document's credential.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Manifest {
    pub sequence: u64,
    pub created_ms: u64,
    pub revision: u64,
    pub calculation: u64,
    pub saved_revision: u64,
    pub had_history: bool,
    pub converted: bool,
    pub typing: bool,
    pub blocks: Vec<BlockId>,
}

impl Manifest {
    /// The clear part, which also authenticates the sealed table that follows it.
    pub fn context(&self) -> Vec<u8> {
        let mut out = Writer::default();
        for value in [
            self.sequence,
            self.created_ms,
            self.revision,
            self.calculation,
            self.saved_revision,
        ] {
            out.u64(value);
        }
        out.flag(self.had_history);
        out.flag(self.converted);
        out.flag(self.typing);
        out.u64(self.blocks.len() as u64);
        for block in &self.blocks {
            out.raw(block);
        }
        out.0
    }

    pub fn encode(&self, sealed: &[u8]) -> Vec<u8> {
        let mut out = Writer(self.context());
        out.bytes(sealed);
        frame(Kind::Point, &out.0)
    }

    pub fn load(path: &Path) -> Result<(Self, Vec<u8>), Fault> {
        let data = load(path, Kind::Point)?;
        let mut read = Reader(&data);
        let mut manifest = Self {
            sequence: read.u64()?,
            created_ms: read.u64()?,
            revision: read.u64()?,
            calculation: read.u64()?,
            saved_revision: read.u64()?,
            had_history: read.flag()?,
            converted: read.flag()?,
            typing: read.flag()?,
            blocks: Vec::new(),
        };
        for _ in 0..read.u64()? {
            manifest.blocks.push(read.array()?);
        }
        let table = read.bytes()?.to_vec();
        read.finish()?;
        Ok((manifest, table))
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct CursorRange {
    pub object: u32,
    pub cell: Option<(u32, u32)>,
    /// Byte offsets of the fixed and the moving end, or `None` when the whole object is selected.
    pub text: Option<(u64, u64)>,
}

/// The sealed half of a manifest: which blocks form which stream, and where the cursor was.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Table {
    pub objects: u32,
    pub cursor: Vec<CursorRange>,
    /// Progress of a running show, in that crate's own format. Empty when there was none.
    pub show: Vec<u8>,
    pub streams: Vec<(String, Vec<u32>)>,
}

impl Table {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Writer::default();
        out.u32(self.objects);
        out.u64(self.cursor.len() as u64);
        for range in &self.cursor {
            out.u32(range.object);
            out.flag(range.cell.is_some());
            if let Some((row, column)) = range.cell {
                out.u32(row);
                out.u32(column);
            }
            out.flag(range.text.is_some());
            if let Some((anchor, focus)) = range.text {
                out.u64(anchor);
                out.u64(focus);
            }
        }
        out.bytes(&self.show);
        out.u64(self.streams.len() as u64);
        for (name, blocks) in &self.streams {
            out.bytes(name.as_bytes());
            out.u64(blocks.len() as u64);
            for &block in blocks {
                out.u32(block);
            }
        }
        out.0
    }

    pub fn decode(data: &[u8]) -> Result<Self, Fault> {
        let mut read = Reader(data);
        let mut out = Self {
            objects: read.u32()?,
            ..Self::default()
        };
        for _ in 0..read.u64()? {
            let object = read.u32()?;
            let cell = if read.flag()? {
                Some((read.u32()?, read.u32()?))
            } else {
                None
            };
            let text = if read.flag()? {
                Some((read.u64()?, read.u64()?))
            } else {
                None
            };
            out.cursor.push(CursorRange { object, cell, text });
        }
        out.show = read.bytes()?.to_vec();
        for _ in 0..read.u64()? {
            let name = str::from_utf8(read.bytes()?)
                .map_err(|_| Fault::Damaged)?
                .to_owned();
            let mut blocks = Vec::new();
            for _ in 0..read.u64()? {
                blocks.push(read.u32()?);
            }
            out.streams.push((name, blocks));
        }
        read.finish()?;
        Ok(out)
    }
}

/// A save this branch started, written down before the target could change.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SaveIntent {
    pub operation: OperationId,
    pub revision: u64,
    pub calculation: u64,
    pub path: PathBuf,
    pub before: Option<Fingerprint>,
    pub after: Fingerprint,
}

impl SaveIntent {
    /// `None` for a copy, an export or a point, which leave the save point where it is.
    pub fn of(write: &Write) -> Option<Self> {
        if !write.purpose().owns_target() {
            return None;
        }
        let version = write.version();
        Some(Self {
            operation: write.operation(),
            revision: version.revision,
            calculation: version.calculation,
            path: write.path(),
            before: write.replaces(),
            after: write.fingerprint(),
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Saves {
    pub committed: Option<SaveIntent>,
    pub open: Vec<SaveIntent>,
}

impl Saves {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Writer::default();
        out.flag(self.committed.is_some());
        out.u64(self.open.len() as u64);
        for save in self.committed.iter().chain(&self.open) {
            out.raw(&save.operation.to_bytes());
            out.u64(save.revision);
            out.u64(save.calculation);
            out.path(&save.path);
            out.flag(save.before.is_some());
            if let Some(before) = &save.before {
                out.fingerprint(before);
            }
            out.fingerprint(&save.after);
        }
        frame(Kind::Saves, &out.0)
    }

    pub fn load(path: &Path) -> Result<Self, Fault> {
        let data = match load(path, Kind::Saves) {
            Err(Fault::Io(io::ErrorKind::NotFound)) => return Ok(Self::default()),
            other => other?,
        };
        let mut read = Reader(&data);
        let committed = read.flag()?;
        let count = read.u64()?;
        let mut next = || {
            Ok::<_, Fault>(SaveIntent {
                operation: OperationId::from_bytes(read.array()?),
                revision: read.u64()?,
                calculation: read.u64()?,
                path: read.path()?,
                before: if read.flag()? {
                    Some(read.fingerprint()?)
                } else {
                    None
                },
                after: read.fingerprint()?,
            })
        };
        let committed = committed.then(&mut next).transpose()?;
        let mut open = Vec::new();
        for _ in 0..count {
            open.push(next()?);
        }
        read.finish()?;
        Ok(Self { committed, open })
    }
}
