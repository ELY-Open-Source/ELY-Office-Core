//! Recovery content on its way between a host that owns the files and a process that owns the document.

use std::collections::HashMap;
use std::ops::Range;

use eoc_io::recovery::{RecoveryContent, RecoverySecret, Vault};

use super::blocks::{RAW_LIMIT, split};
use super::format::{self, BlockId, Kind, Reader, Table, Writer};
use super::log::{Capture, Content};
use super::reader::{CursorScope, Rebuilt, RecordedSelection, Recovery, rebuild};
use super::{Error, Fault};
use crate::model::memory::{Category, Charge, Scope};
use crate::model::{DocumentId, Version};
use crate::show::session::{Checkpoint, CheckpointError};
use crate::{Session, View};

/// How a stream is described: not sent at all, or as a list of its blocks.
const UNCHANGED: u32 = 0;
const LISTED: u32 = 1;
/// A block that follows. Larger numbers name a block of the same stream in the earlier point.
const NEW: u32 = 0;

pub(super) enum Block {
    Known(usize),
    /// Compressed data within `Received::data`.
    New(Range<usize>),
}

impl Block {
    /// The compressed size of a block that has to be stored.
    pub fn len(&self) -> u64 {
        match self {
            Self::Known(_) => 0,
            Self::New(range) => range.len() as u64,
        }
    }
}

/// Streams another process captured. Those it left out are the same as in the point it named.
pub(super) struct Received {
    pub base: Option<u64>,
    pub converted: bool,
    pub data: Vec<u8>,
    pub streams: Vec<(String, Option<Vec<Block>>)>,
    _room: Charge,
}

/// The blocks an encoded capture consists of, for comparing a later one with it.
#[derive(Default)]
pub struct Sent(HashMap<String, Vec<BlockId>>);

/// Which point of the host's log holds an earlier capture.
#[derive(Clone, Copy)]
pub struct Earlier<'a> {
    pub sequence: u64,
    pub capture: &'a Capture,
    pub sent: &'a Sent,
}

impl Earlier<'_> {
    pub(super) fn content(&self) -> Option<&RecoveryContent> {
        self.capture.content.own()
    }
}

/// Blocks travel compressed and in the clear. The host protects them before they reach a disk.
fn clear() -> Result<Vault, Error> {
    Ok(RecoverySecret::none().create()?.0)
}

impl Capture {
    /// Encode for the host. Whatever `earlier` already holds is only named.
    pub fn encode(&self, earlier: Option<Earlier<'_>>) -> Result<(Vec<u8>, Sent), Error> {
        let Content::Own(content) = &*self.content else {
            return Err(Error::WrongDocument);
        };
        let known = earlier.as_ref().and_then(Earlier::content);
        let streams = content.streams()?;
        let mut table = Table {
            objects: self.objects,
            cursor: self.cursor.clone(),
            show: self.show.clone(),
            streams: Vec::new(),
        };
        let clear = clear()?;
        let mut sent = Sent::default();
        let mut blocks = Vec::new();
        for stream in streams {
            let before = earlier
                .filter(|_| known.is_some())
                .and_then(|earlier| earlier.sent.0.get(&stream.name));
            if let Some(before) = before
                && known.is_some_and(|known| content.shares(known, &stream.name))
            {
                sent.0.insert(stream.name.clone(), before.clone());
                table.streams.push((stream.name, vec![UNCHANGED]));
                continue;
            }
            let places: HashMap<_, _> = (before.into_iter().flatten()).zip(NEW + 1..).collect();
            let mut marks = vec![LISTED];
            let mut ids = Vec::new();
            for raw in split(stream.bytes) {
                let id = clear.name(raw);
                match places.get(&id) {
                    Some(&place) => marks.push(place),
                    None => {
                        marks.push(NEW);
                        blocks.push(clear.seal(&[], raw)?);
                    }
                }
                ids.push(id);
            }
            sent.0.insert(stream.name.clone(), ids);
            table.streams.push((stream.name, marks));
        }
        let mut out = Writer::default();
        for value in [
            self.version.revision,
            self.version.calculation,
            self.version.external,
            self.saved_revision,
        ] {
            out.u64(value);
        }
        for flag in [
            self.had_history,
            self.typing,
            !content.conversion().is_empty(),
            known.is_some(),
            content.is_protected(),
        ] {
            out.flag(flag);
        }
        out.u64(
            earlier
                .filter(|_| known.is_some())
                .map_or(0, |e| e.sequence),
        );
        out.bytes(&table.encode());
        let size = blocks.iter().map(|block| block.len() + 8).sum();
        out.0
            .try_reserve_exact(size)
            .map_err(|_| Error::File(crate::FileError::Limit))?;
        for block in blocks {
            out.bytes(&block);
        }
        Ok((out.0, sent))
    }

    /// The flag tells whether the content came out of an encrypted file.
    pub(super) fn decode(
        data: Vec<u8>,
        document: DocumentId,
        scope: &Scope,
    ) -> Result<(Self, bool), Error> {
        let mut read = Reader(&data);
        let version = Version {
            document,
            revision: read.u64()?,
            calculation: read.u64()?,
            external: read.u64()?,
        };
        let saved_revision = read.u64()?;
        let (had_history, typing, converted) = (read.flag()?, read.flag()?, read.flag()?);
        let (compared, protected, sequence) = (read.flag()?, read.flag()?, read.u64()?);
        let table = Table::decode(read.bytes()?)?;
        let mut streams = Vec::with_capacity(table.streams.len());
        let room = scope.reserve(Category::Scratch, data.len() as u64)?;
        for (name, marks) in table.streams {
            let blocks = match marks.split_first() {
                Some((&UNCHANGED, [])) if compared => None,
                Some((&LISTED, marks)) => {
                    let mut blocks = Vec::with_capacity(marks.len());
                    for &mark in marks {
                        blocks.push(if mark == NEW {
                            let size = read.bytes()?.len();
                            let end = data.len() - read.0.len();
                            Block::New(end - size..end)
                        } else if compared {
                            Block::Known((mark - NEW - 1) as usize)
                        } else {
                            return Err(Fault::Damaged.into());
                        });
                    }
                    Some(blocks)
                }
                _ => return Err(Fault::Damaged.into()),
            };
            streams.push((name, blocks));
        }
        read.finish()?;
        let received = Received {
            base: compared.then_some(sequence),
            converted,
            data,
            streams,
            _room: room,
        };
        let capture = Self {
            branch: None,
            version,
            saved_revision,
            had_history,
            typing,
            content: std::sync::Arc::new(Content::Received(received)),
            objects: table.objects,
            cursor: table.cursor,
            show: table.show,
        };
        Ok((capture, protected))
    }
}

impl Session<'_> {
    /// Capture for a log that another process keeps. `None` when a save already holds this content.
    pub fn capture_for_host(
        &self,
        document: DocumentId,
        view: Option<&View>,
        earlier: Option<Earlier<'_>>,
    ) -> Result<Option<Capture>, Error> {
        let snapshot = self.document(document)?.snapshot()?;
        let content = earlier.as_ref().and_then(Earlier::content);
        self.capture(None, &snapshot, view, content)
    }

    /// Rebuild what `Recovery::pack` read. It has no path and counts as unsaved.
    pub fn restore_packed(
        &mut self,
        data: &[u8],
        credential: Option<&[u8]>,
    ) -> Result<Rebuilt, Error> {
        let (table, blocks) = self.on_slot(None, || {
            let mut read = Reader(format::unframe(data, Kind::Transfer)?);
            let table = Table::decode(read.bytes()?)?;
            let mut blocks = Vec::new();
            for _ in 0..read.u64()? {
                blocks.push(read.bytes()?);
            }
            read.finish()?;
            Ok::<_, Error>((table, blocks))
        })??;
        let vault = clear()?;
        rebuild(self, table, credential, |block| {
            let sealed = blocks.get(block as usize).ok_or(Fault::Damaged)?;
            Ok(vault.unseal(&[], sealed, RAW_LIMIT)?)
        })
    }
}

impl Recovery {
    /// Read the chosen point for another process, which rebuilds it with `Session::restore_packed`.
    ///
    /// The result is in the clear and must stay in memory.
    pub fn pack(&self, credential: Option<&[u8]>) -> Result<Vec<u8>, Error> {
        let vault = Vault::open(self.wrap(), credential)?;
        let clear = clear()?;
        let (manifest, table) = self.table(&vault)?;
        let mut out = Writer::default();
        out.bytes(&table.encode());
        out.u64(manifest.blocks.len() as u64);
        for id in &manifest.blocks {
            let sealed = self.sealed(id)?;
            let raw = vault.unseal(id, &sealed, RAW_LIMIT)?;
            if vault.name(&raw) != *id {
                return Err(Fault::Damaged.into());
            }
            if self.branch().protected {
                out.bytes(&clear.seal(&[], &raw)?);
            } else {
                out.bytes(&sealed);
            }
        }
        Ok(format::frame(Kind::Transfer, &out.0))
    }
}

impl Rebuilt {
    pub fn cursor(&self) -> CursorScope {
        self.cursor
    }

    /// Progress of a show that was running, for `Show::restore`.
    pub fn show(&self) -> Option<Result<Checkpoint, CheckpointError>> {
        (!self.show.is_empty()).then(|| Checkpoint::decode(&self.show))
    }

    /// The recorded selection, for a view that shows this document at the version it was rebuilt.
    pub(crate) fn selection(&self) -> &RecordedSelection {
        &self.ranges
    }
}
