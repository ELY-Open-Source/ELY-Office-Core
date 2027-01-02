use eoc_render::simd::Kernels;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use eoc_model::memory::{self, Category, Charge, MemoryError, Shared};
use eoc_model::quota::{self, Quota};
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::{Error, MAX_EXPANDED_BYTES, MAX_PACKAGE_BYTES, Result, stream};

mod fidelity;
pub(crate) mod tail;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PartInfo<'a> {
    pub name: &'a str,
    pub size: usize,
    pub loaded: bool,
}

/// Expanded bytes allowed for each stored byte. The largest benchmark workbooks stay below 10.
const MAX_RATIO: usize = 100;

type Archive = ZipArchive<Cursor<Arc<[u8]>>>;

enum Entry {
    Source {
        index: usize,
        size: usize,
        content: OnceLock<Result<Payload>>,
    },
    Memory(Payload),
}

enum Payload {
    Owned {
        bytes: Vec<u8>,
        _room: Charge,
    },
    /// An uncompressed entry, read in place from the archive that every copy of the package holds.
    Stored {
        archive: Arc<[u8]>,
        range: Range<usize>,
    },
}

impl Payload {
    fn new(bytes: Vec<u8>) -> Result<Self> {
        let room = memory::reserve(Category::Package, bytes.capacity() as u64)?;
        Ok(Self::Owned { bytes, _room: room })
    }
}

impl std::ops::Deref for Payload {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Owned { bytes, .. } => bytes,
            Self::Stored { archive, range } => &archive[range.clone()],
        }
    }
}

/// What is read in the place of a part that the file lacks or has in another form. An edit of the part ends this.
#[derive(Clone)]
struct StandIn {
    shown: Arc<Entry>,
    stored: Option<Arc<Entry>>,
}

#[derive(Clone, Default)]
pub(crate) struct Parts {
    files: BTreeMap<String, Arc<Entry>>,
    archive: Option<Archive>,
    moves: Arc<std::sync::Mutex<BTreeMap<String, eoc_model::RevisionId>>>,
    comment: Arc<[u8]>,
    pub(super) workbook_bytes: Option<usize>,
    /// For each paste, the source pages and their copies.
    pub(super) pasted: Arc<[BTreeMap<eoc_model::SlideId, eoc_model::SlideId>]>,
    pub(crate) gaps: Arc<[crate::opc::missing::Gap]>,
    stand_ins: BTreeMap<String, StandIn>,
    /// Parts that refer to others without a relationship part: one such id, and whether it is reported.
    unlinked: Arc<std::sync::Mutex<BTreeMap<String, (String, bool)>>>,
    // The archive bytes and their directory, shared by every copy of this package.
    _source: Arc<(Option<Shared>, Charge)>,
}

impl From<ZipError> for Error {
    fn from(error: ZipError) -> Self {
        match error {
            ZipError::UnsupportedArchive(_)
            | ZipError::CompressionMethodNotSupported(_)
            | ZipError::InvalidPassword => Error::Unsupported,
            ZipError::DecompressedSizeLimitExceeded { .. } => Error::Limit,
            ZipError::Io(e) => e.into(),
            _ => Error::InvalidPackage,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        let refused = error
            .get_ref()
            .and_then(|e| e.downcast_ref::<MemoryError>());
        refused.map_or(Error::Io(error.kind()), |&e| Error::Memory(e))
    }
}

fn valid_path(name: &str) -> bool {
    !name.contains(['\\', '\0'])
        && !name.chars().any(char::is_control)
        && name
            .strip_suffix('/')
            .unwrap_or(name)
            .split('/')
            .all(|s| !matches!(s, "" | "." | ".."))
}

pub(crate) fn validate_entry<'a, R: Read + Seek>(
    file: &'a zip::read::ZipFile<'_, R>,
) -> Result<&'a str> {
    let name = str::from_utf8(file.name_raw()).map_err(|_| Error::Unsupported)?;
    if file.encrypted()
        || !matches!(
            file.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        )
    {
        return Err(Error::Unsupported);
    }
    if file.is_symlink() || (file.is_dir() && file.size() != 0) || !valid_path(name) {
        return Err(Error::InvalidPackage);
    }
    if name == "mimetype"
        && (file.header_start() != 0
            || file.compression() != CompressionMethod::Stored
            || file.data_start() != Some(38))
    {
        return Err(Error::InvalidPackage);
    }
    Ok(name)
}

struct RestorePosition<'a> {
    file: &'a File,
    position: Option<u64>,
}

impl Drop for RestorePosition<'_> {
    fn drop(&mut self) {
        if let Some(position) = self.position {
            let _ = self.file.seek(SeekFrom::Start(position));
        }
    }
}

fn with_source<T>(file: &File, read: impl FnOnce(&File, usize) -> Result<T>) -> Result<T> {
    blocking(|| read_source(file, read))?
}

/// Run file access on an I/O slot, so waiting for the disk leaves the compute slot free.
pub(crate) fn blocking<T>(work: impl FnOnce() -> T) -> Result<T> {
    eoc_model::tasks::blocking(work).map_err(|error| eoc_model::ModelError::from(error).into())
}

fn read_source<T>(mut file: &File, read: impl FnOnce(&File, usize) -> Result<T>) -> Result<T> {
    let before = file.metadata()?;
    let size = usize::try_from(before.len()).map_err(|_| Error::Limit)?;
    let pos = file.stream_position()?;
    let mut restore = RestorePosition {
        file,
        position: Some(pos),
    };
    file.rewind()?;
    let result = read(file, size)
        .inspect_err(|code| eprintln!("stage=package_read size={size} code={code:?}"));
    file.seek(SeekFrom::Start(pos))?;
    restore.position = None;
    let after = file.metadata()?;
    if before.len() != after.len() || before.modified()? != after.modified()? {
        return Err(Error::SourceChanged);
    }
    result
}

fn read_payload(
    file: &mut impl Read,
    size: usize,
    category: Category,
    report: fn(usize) -> Result<()>,
) -> Result<(Vec<u8>, Charge)> {
    let (mut data, room) = memory::vector(category, size)?;
    while data.len() < size {
        let start = data.len();
        data.resize((start + stream::BLOCK).min(size), 0);
        file.read_exact(&mut data[start..])?;
        report(data.len() - start)?;
    }
    Ok((data, room))
}

/// Pass every byte of an entry through the ZIP reader, which checks them against its CRC.
fn pass(file: &mut impl Read, size: usize) -> Result<()> {
    let mut buffer = [0; stream::BLOCK];
    let mut left = size;
    while left > 0 {
        let block = &mut buffer[..left.min(stream::BLOCK)];
        file.read_exact(block)?;
        left -= block.len();
        stream::decoded(block.len())?;
    }
    Ok(())
}

/// A package that expands past one tree must also store a fair share of those bytes.
fn admit_expanded(total: usize, stored: usize) -> Result<()> {
    let earned = MAX_EXPANDED_BYTES.max(stored.saturating_mul(MAX_RATIO));
    if total > earned && total <= MAX_PACKAGE_BYTES {
        let refusal = quota::Exceeded {
            quota: Quota::ExpandedBytes,
            limit: earned as u64,
            requested: total as u64,
        };
        quota::refuse(refusal);
        return Err(refusal.into());
    }
    Ok(quota::admit(Quota::ExpandedBytes, total as u64)?)
}

fn inflate(mut archive: Archive, index: usize, size: usize) -> Result<Payload> {
    let source = archive.clone().into_inner().into_inner();
    let mut file = archive.by_index(index)?;
    let start = file
        .data_start()
        .and_then(|start| usize::try_from(start).ok());
    let place = start
        .filter(|_| file.compression() == CompressionMethod::Stored)
        .and_then(|start| Some(start..start.checked_add(size)?))
        .filter(|range| range.end <= source.len());
    let loaded = match place {
        Some(range) => pass(&mut file, size).map(|()| Payload::Stored {
            archive: source,
            range,
        }),
        None => read_payload(&mut file, size, Category::Package, stream::decoded)
            .map(|(bytes, room)| Payload::Owned { bytes, _room: room }),
    };
    let payload = loaded.map_err(|e| match e {
        Error::Io(std::io::ErrorKind::UnexpectedEof) => Error::InvalidPackage,
        other => other,
    })?;
    // A read past the declared length also validates the ZIP CRC on empty entries.
    if file.read(&mut [0])? != 0 {
        return Err(Error::InvalidPackage);
    }
    if size == 0 {
        stream::decoded(0)?;
    }
    Ok(payload)
}

/// The parts that the package has.
struct Entries<'a> {
    files: std::collections::btree_map::Iter<'a, String, Arc<Entry>>,
    left: usize,
    parts: &'a Parts,
}

impl<'a> Iterator for Entries<'a> {
    type Item = PartInfo<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let parts = self.parts;
        let (name, entry) = self
            .files
            .find_map(|(name, _)| Some((name, parts.stored(name)?)))?;
        self.left -= 1;
        let (size, loaded) = match entry.as_ref() {
            Entry::Source { size, content, .. } => {
                (*size, content.get().is_some_and(Result::is_ok))
            }
            Entry::Memory(bytes) => (bytes.len(), true),
        };
        Some(PartInfo { name, size, loaded })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.left, Some(self.left))
    }
}

impl ExactSizeIterator for Entries<'_> {}

impl Parts {
    /// An import has no parts of its own, but its source bytes are held for as long.
    pub(crate) fn holding(bytes: &[u8]) -> Result<Self> {
        let held = memory::hold(Category::Package, bytes)?;
        Ok(Self {
            _source: Arc::new((held, Charge::default())),
            ..Self::default()
        })
    }

    pub(crate) fn move_revision(&self, name: &str) -> Result<eoc_model::RevisionId> {
        if name.is_empty() {
            return Err(Error::InvalidXml);
        }
        let mut moves = self.moves.lock().map_err(|_| Error::SourceLockPoisoned)?;
        if let Some(&id) = moves.get(name) {
            return Ok(id);
        }
        let id = eoc_model::RevisionId::new()?;
        moves.insert(name.to_owned(), id);
        Ok(id)
    }

    pub(crate) fn read_file(file: &File) -> Result<Arc<[u8]>> {
        with_source(file, |mut file, size| {
            if size > MAX_PACKAGE_BYTES {
                return Err(Error::Limit);
            }
            // The read buffer and the shared copy exist side by side while the copy is made.
            let _copy = memory::reserve(Category::Scratch, size as u64)?;
            let (bytes, _room) =
                read_payload(&mut file, size, Category::Scratch, |_| stream::index(0))?;
            Ok(bytes.into())
        })
    }

    pub(crate) fn source_bytes(&self) -> Option<Arc<[u8]>> {
        Some(self.archive.as_ref()?.clone().into_inner().into_inner())
    }

    pub(crate) fn check_bytes(file: &File, bytes: &[u8]) -> Result<()> {
        with_source(file, |mut file, size| {
            if size != bytes.len() {
                return Err(Error::SourceChanged);
            }
            let mut buffer = [0u8; 64 * 1024];
            for chunk in bytes.chunks(buffer.len()) {
                let read = &mut buffer[..chunk.len()];
                file.read_exact(read)?;
                if read != chunk {
                    return Err(Error::SourceChanged);
                }
            }
            Ok(())
        })
    }

    pub(crate) fn read(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_PACKAGE_BYTES {
            return Err(Error::Limit);
        }
        let room = memory::reserve(Category::Scratch, bytes.len() as u64)?;
        let data = bytes.into();
        drop(room);
        Self::index(data)
    }

    pub(crate) fn index(bytes: Arc<[u8]>) -> Result<Self> {
        let stored = bytes.len();
        let held = memory::hold(Category::Package, &bytes)?;
        let mut zip = ZipArchive::new(Cursor::new(bytes))?;
        if zip.len() > 65_535 {
            return Err(Error::Limit);
        }
        zip.validate_header_consistency()?;
        let mut files = BTreeMap::new();
        let mut total = 0usize;
        let mut index_bytes = zip.comment().len();
        for index in 0..zip.len() {
            let file = zip.by_index_raw(index)?;
            let name = validate_entry(&file)?;
            let size = usize::try_from(file.size()).map_err(|_| Error::Limit)?;
            total = total.checked_add(size).ok_or(Error::Limit)?;
            admit_expanded(total, stored)?;
            let entry = Entry::Source {
                index,
                size,
                content: OnceLock::new(),
            };
            index_bytes += Self::index_slot(name);
            if files.insert(name.to_owned(), Arc::new(entry)).is_some() {
                return Err(Error::InvalidPackage);
            }
            if (index + 1).is_multiple_of(128) {
                stream::index(index_bytes)?;
            }
        }
        stream::package(index_bytes, 0)?;
        let directory = memory::reserve(Category::Index, index_bytes as u64)?;
        Ok(Self {
            _source: Arc::new((held, directory)),
            files,
            comment: Arc::from(zip.comment()),
            archive: Some(zip),
            moves: Default::default(),
            workbook_bytes: None,
            pasted: Arc::default(),
            gaps: Arc::default(),
            stand_ins: BTreeMap::new(),
            unlinked: Default::default(),
        })
    }

    fn index_slot(name: &str) -> usize {
        name.len() + size_of::<(String, Arc<Entry>)>() + size_of::<Entry>()
    }

    pub(super) fn observe(&self) -> Result<bool> {
        if !stream::active() {
            return Ok(false);
        }
        let mut index = self.comment.len();
        let mut decoded = 0;
        let mut pending = false;
        for (i, part) in self.entries().enumerate() {
            index += Self::index_slot(part.name);
            if part.loaded {
                decoded += part.size;
            } else {
                pending = true;
            }
            if (i + 1).is_multiple_of(128) {
                stream::package(index, decoded)?;
            }
        }
        stream::package(index, decoded)?;
        Ok(pending)
    }

    // Only uninitialized slots need isolation. Immutable payloads remain shared.
    pub(super) fn isolated(&self) -> Result<Self> {
        let mut staging = self.clone();
        for (i, entry) in staging.files.values_mut().enumerate() {
            if let Entry::Source {
                index,
                size,
                content,
            } = entry.as_ref()
                && content.get().is_none()
            {
                *entry = Arc::new(Entry::Source {
                    index: *index,
                    size: *size,
                    content: OnceLock::new(),
                });
            }
            if (i + 1).is_multiple_of(128) {
                stream::index(0)?;
            }
        }
        Ok(staging)
    }

    pub(super) fn publish(&mut self, staged: Self) {
        for (name, ready) in staged.files {
            if let Some(current) = self.files.get_mut(&name)
                && matches!(current.as_ref(), Entry::Source { content, .. } if content.get().is_none())
                && matches!(ready.as_ref(), Entry::Source { content, .. } if content.get().is_some_and(Result::is_ok))
            {
                *current = ready;
            }
        }
        self.workbook_bytes = staged.workbook_bytes;
    }

    /// Reads in the place of a part but is not written with the package.
    pub(crate) fn stand_in(&mut self, name: &str, bytes: Vec<u8>) -> Result<()> {
        let stored = self.files.remove(name);
        self.add_bytes(name, bytes)?;
        if let Some(shown) = self.files.get(name) {
            let shown = shown.clone();
            self.stand_ins
                .insert(name.to_owned(), StandIn { shown, stored });
        }
        Ok(())
    }

    pub(crate) fn note_unlinked(&self, from: &str, id: &str) {
        if let Ok(mut noted) = self.unlinked.lock() {
            noted
                .entry(from.to_owned())
                .or_insert_with(|| (id.to_owned(), false));
        }
    }

    pub(crate) fn lost_links(&self) -> bool {
        self.unlinked.lock().is_ok_and(|noted| !noted.is_empty())
    }

    /// The parts of that kind that are not reported yet.
    pub(crate) fn unlinked(&self) -> Vec<(String, String)> {
        self.unlinked.lock().map_or_else(
            |_| Vec::new(),
            |noted| {
                noted
                    .iter()
                    .filter(|(_, (_, told))| !told)
                    .map(|(from, (id, _))| (from.clone(), id.clone()))
                    .collect()
            },
        )
    }

    /// The names of all parts that the package names and lacks.
    pub(crate) fn missing(&self) -> Vec<String> {
        let mut names: Vec<_> = self.gaps.iter().map(|gap| gap.target.clone()).collect();
        if let Ok(noted) = self.unlinked.lock() {
            names.extend(noted.keys().map(|from| {
                // A part without its links lacks the part that holds them.
                let links = crate::opc::relationship::path(from);
                if self.contains(from) && !self.absent(from) && self.contains(crate::opc::TYPES) {
                    links
                } else {
                    from.clone()
                }
            }));
        }
        names.retain(|name| self.stored(name).is_none());
        names.sort();
        names.dedup();
        names
    }

    pub(crate) fn settle_unlinked(&self, from: &str) {
        if let Ok(mut noted) = self.unlinked.lock()
            && let Some((_, told)) = noted.get_mut(from)
        {
            *told = true;
        }
    }

    fn standing_in(&self, name: &str) -> Option<&StandIn> {
        self.stand_ins.get(name).filter(|item| {
            self.files
                .get(name)
                .is_some_and(|entry| Arc::ptr_eq(entry, &item.shown))
        })
    }

    /// True for a part that the package names and lacks.
    pub(crate) fn absent(&self, name: &str) -> bool {
        crate::opc::missing::spare_bytes(name).is_some()
            || self
                .standing_in(name)
                .is_some_and(|item| item.stored.is_none())
    }

    /// The part as it is written, without regard to a stand-in.
    fn stored(&self, name: &str) -> Option<&Arc<Entry>> {
        match self.standing_in(name) {
            Some(item) => item.stored.as_ref(),
            None => self.files.get(name),
        }
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    pub(crate) fn unchanged(&self, other: &Parts, name: &str) -> bool {
        self.files
            .get(name)
            .zip(other.files.get(name))
            .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    #[cfg(test)]
    pub(crate) fn loaded(&self, name: &str) -> bool {
        self.entries().any(|part| part.name == name && part.loaded)
    }

    pub(crate) fn entries(&self) -> impl ExactSizeIterator<Item = PartInfo<'_>> {
        let absent = self.stand_ins.keys().filter(|name| self.absent(name));
        Entries {
            left: self.files.len() - absent.count(),
            files: self.files.iter(),
            parts: self,
        }
    }

    /// Looks into a part without keeping it, so that it still counts as not loaded.
    pub(crate) fn peek<T>(&self, name: &str, look: impl FnOnce(&[u8]) -> T) -> Result<T> {
        match self.files.get(name).ok_or(Error::InvalidPackage)?.as_ref() {
            Entry::Source {
                index,
                size,
                content,
            } if content.get().is_none() => {
                let archive = self.archive.as_ref().ok_or(Error::InvalidPackage)?;
                Ok(look(&inflate(archive.clone(), *index, *size)?))
            }
            _ => self.bytes(name).map(look),
        }
    }

    /// The size of a part, without reading it.
    pub(crate) fn size(&self, name: &str) -> Result<usize> {
        match self.files.get(name).ok_or(Error::InvalidPackage)?.as_ref() {
            Entry::Memory(data) => Ok(data.len()),
            Entry::Source { size, .. } => Ok(*size),
        }
    }

    pub(crate) fn bytes(&self, name: &str) -> Result<&[u8]> {
        match crate::opc::missing::spare_bytes(name) {
            Some(bytes) => Ok(bytes),
            None => self.payload(self.files.get(name)),
        }
    }

    pub(crate) fn stored_bytes(&self, name: &str) -> Result<&[u8]> {
        self.payload(self.stored(name))
    }

    fn payload<'a>(&'a self, entry: Option<&'a Arc<Entry>>) -> Result<&'a [u8]> {
        match entry.ok_or(Error::InvalidPackage)?.as_ref() {
            Entry::Memory(data) => Ok(data),
            Entry::Source {
                index,
                size,
                content,
            } => {
                let archive = self.archive.as_ref().ok_or(Error::InvalidPackage)?;
                let load = || {
                    inflate(archive.clone(), *index, *size).inspect_err(|code| {
                        eprintln!("stage=part_read index={index} size={size} code={code:?}");
                    })
                };
                // Never publish an interrupted read or call the observer under a OnceLock initializer.
                if content.get().is_none() {
                    let loaded = load();
                    match loaded {
                        // Room can be found later, so a refused read must stay retryable.
                        Err(error @ Error::Memory(_)) => return Err(error),
                        Err(error) if stream::active() => return Err(error),
                        _ => {}
                    }
                    let _ = content.set(loaded);
                }
                content
                    .get()
                    .ok_or(Error::InvalidPackage)?
                    .as_deref()
                    .map_err(|&error| error)
            }
        }
    }

    pub(crate) fn font_bytes(&self, name: &str) -> Result<&[u8]> {
        let data = self.bytes(name)?;
        if data.len() < 12 || !matches!(&data[..4], b"\0\x01\0\0" | b"true" | b"OTTO" | b"ttcf") {
            return Err(Error::InvalidPackage);
        }
        Ok(data)
    }

    pub(crate) fn text(&self, name: &str) -> Result<&str> {
        let bytes = self.bytes(name)?;
        Kernels::active()
            .utf8(bytes)
            .map_err(|_| Error::Unsupported)
    }

    pub(crate) fn add(&mut self, name: &str, text: String) -> Result<()> {
        self.add_bytes(name, text.into_bytes())
    }

    pub(crate) fn add_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Result<()> {
        if self.contains(name) || !valid_path(name) {
            return Err(Error::InvalidPackage);
        }
        self.files.insert(
            name.to_owned(),
            Arc::new(Entry::Memory(Payload::new(bytes)?)),
        );
        Ok(())
    }

    pub(crate) fn rename(&mut self, name: &str, new: &str) -> Result<()> {
        if !valid_path(new) || self.contains(new) {
            return Err(Error::InvalidPackage);
        }
        let data = self.files.remove(name).ok_or(Error::InvalidPackage)?;
        self.files.insert(new.to_owned(), data);
        Ok(())
    }

    pub(crate) fn remove(&mut self, name: &str) -> Result<()> {
        self.files.remove(name).ok_or(Error::InvalidPackage)?;
        Ok(())
    }

    pub(crate) fn set(&mut self, name: &str, text: String) -> Result<()> {
        self.set_bytes(name, text.into_bytes())
    }

    pub(crate) fn set_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Result<()> {
        let data = self.files.get_mut(name).ok_or(Error::InvalidPackage)?;
        *data = Arc::new(Entry::Memory(Payload::new(bytes)?));
        Ok(())
    }

    pub(crate) fn comment(&self) -> &[u8] {
        &self.comment
    }

    pub(crate) fn check_show_comment(&self) -> Result<()> {
        if let Some(archive) = &self.archive {
            tail::check(archive)?;
        }
        Ok(())
    }

    pub(crate) fn set_comment(&mut self, value: Vec<u8>) -> Result<()> {
        if value.len() > usize::from(u16::MAX) {
            return Err(Error::ShowCommentLimit);
        }
        self.comment = value.into();
        Ok(())
    }

    pub(crate) fn check_size(&self) -> Result<()> {
        let total = self.entries().try_fold(0usize, |sum, entry| {
            sum.checked_add(entry.size).ok_or(Error::Limit)
        })?;
        Ok(quota::admit(Quota::ExpandedBytes, total as u64)?)
    }

    /// Media that the source left uncompressed gains nothing from compression.
    fn stays_stored(&self, name: &str) -> bool {
        let markup = name.rsplit_once('.').is_some_and(|(_, extension)| {
            ["xml", "rels", "vml"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        });
        !markup
            && matches!(
                self.files.get(name).map(Arc::as_ref),
                Some(Entry::Source { content, .. })
                    if matches!(content.get(), Some(Ok(Payload::Stored { .. })))
            )
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        self.check_size()?;
        self.observe()?;
        stream::encoded(0)?;
        let mut zip = ZipWriter::new(crate::output::Output::default());
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.set_raw_comment(self.comment().into())?;
        if self.contains("mimetype") && !self.absent("mimetype") {
            let mime = self.bytes("mimetype")?;
            zip.start_file("mimetype", stored)?;
            write_payload(&mut zip, mime)?;
        }
        let named = |name: &&str| *name != "mimetype" && !self.absent(name);
        for name in self.names().filter(named) {
            let data = self.stored_bytes(name)?;
            if name.ends_with('/') {
                zip.add_directory(name, stored)?;
                stream::encoded(0)?;
            } else {
                let kept = self.stays_stored(name);
                zip.start_file(name, if kept { stored } else { deflated })?;
                write_payload(&mut zip, data)?;
            }
        }
        let output = zip.finish()?;
        if output.bytes().len() > MAX_PACKAGE_BYTES {
            return Err(Error::Limit);
        }
        fidelity::verify(self, output.bytes())?;
        Ok(output.into_bytes())
    }
}

fn write_payload(zip: &mut impl Write, bytes: &[u8]) -> Result<()> {
    if bytes.is_empty() {
        return stream::encoded(0);
    }
    for block in bytes.chunks(stream::BLOCK) {
        zip.write_all(block)?;
        stream::encoded(block.len())?;
    }
    Ok(())
}
