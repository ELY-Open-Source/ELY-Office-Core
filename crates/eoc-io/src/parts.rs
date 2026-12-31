use eoc_render::simd::Kernels;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::sync::{Arc, OnceLock};

use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::{Error, MAX_EXPANDED_BYTES, Result, stream};

mod fidelity;
pub(crate) mod tail;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PartInfo<'a> {
    pub name: &'a str,
    pub size: usize,
    pub loaded: bool,
}

type Archive = ZipArchive<Cursor<Arc<[u8]>>>;

enum Entry {
    Source {
        index: usize,
        size: usize,
        content: OnceLock<Result<Vec<u8>>>,
    },
    Memory(Vec<u8>),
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
}

impl From<ZipError> for Error {
    fn from(error: ZipError) -> Self {
        match error {
            ZipError::UnsupportedArchive(_)
            | ZipError::CompressionMethodNotSupported(_)
            | ZipError::InvalidPassword => Error::Unsupported,
            ZipError::DecompressedSizeLimitExceeded { .. } => Error::Limit,
            ZipError::Io(e) => Error::Io(e.kind()),
            _ => Error::InvalidPackage,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Error::Io(error.kind())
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

fn with_source<T>(mut file: &File, read: impl FnOnce(&File, usize) -> Result<T>) -> Result<T> {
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
    report: fn(usize) -> Result<()>,
) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    data.try_reserve_exact(size).map_err(|_| Error::Limit)?;
    while data.len() < size {
        let start = data.len();
        data.resize((start + stream::BLOCK).min(size), 0);
        file.read_exact(&mut data[start..])?;
        report(data.len() - start)?;
    }
    Ok(data)
}

fn inflate(mut archive: Archive, index: usize, size: usize) -> Result<Vec<u8>> {
    let mut file = archive.by_index(index)?;
    let data = read_payload(&mut file, size, stream::decoded).map_err(|e| match e {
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
    Ok(data)
}

impl Parts {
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
            if size > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
            let bytes = read_payload(&mut file, size, |_| stream::index(0))?;
            Ok(bytes.into())
        })
    }

    pub(crate) fn check_source(&self, file: &File) -> Result<()> {
        let bytes = self
            .archive
            .as_ref()
            .ok_or(Error::NeedsNewFile)?
            .clone()
            .into_inner()
            .into_inner();
        Self::check_bytes(file, &bytes)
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
        if bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        Self::index(bytes.into())
    }

    pub(crate) fn index(bytes: Arc<[u8]>) -> Result<Self> {
        let mut zip = ZipArchive::new(Cursor::new(bytes))?;
        if zip.len() > 65_535 {
            return Err(Error::Limit);
        }
        zip.validate_header_consistency()?;
        let mut files = BTreeMap::new();
        let mut remaining = MAX_EXPANDED_BYTES;
        let mut index_bytes = zip.comment().len();
        for index in 0..zip.len() {
            let file = zip.by_index_raw(index)?;
            let name = validate_entry(&file)?;
            let size = usize::try_from(file.size()).map_err(|_| Error::Limit)?;
            remaining = remaining.checked_sub(size).ok_or(Error::Limit)?;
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
        Ok(Self {
            files,
            comment: Arc::from(zip.comment()),
            archive: Some(zip),
            moves: Default::default(),
            workbook_bytes: None,
            pasted: Arc::default(),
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
        self.files.iter().map(|(name, entry)| {
            let (size, loaded) = match entry.as_ref() {
                Entry::Source { size, content, .. } => {
                    (*size, content.get().is_some_and(Result::is_ok))
                }
                Entry::Memory(bytes) => (bytes.len(), true),
            };
            PartInfo { name, size, loaded }
        })
    }

    pub(crate) fn bytes(&self, name: &str) -> Result<&[u8]> {
        match self.files.get(name).ok_or(Error::InvalidPackage)?.as_ref() {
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
                if content.get().is_none() && stream::active() {
                    let complete = load()?;
                    let _ = content.set(Ok(complete));
                }
                content.get_or_init(load).as_deref().map_err(|&error| error)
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
        self.files
            .insert(name.to_owned(), Arc::new(Entry::Memory(bytes)));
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
        *data = Arc::new(Entry::Memory(bytes));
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
        self.entries()
            .try_fold(MAX_EXPANDED_BYTES, |budget, entry| {
                budget.checked_sub(entry.size).ok_or(Error::Limit)
            })?;
        Ok(())
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        self.check_size()?;
        self.observe()?;
        stream::encoded(0)?;
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.set_raw_comment(self.comment().into())?;
        if self.contains("mimetype") {
            let mime = self.bytes("mimetype")?;
            zip.start_file("mimetype", stored)?;
            write_payload(&mut zip, mime)?;
        }
        for name in self.names().filter(|name| *name != "mimetype") {
            let data = self.bytes(name)?;
            if name.ends_with('/') {
                zip.add_directory(name, stored)?;
                stream::encoded(0)?;
            } else {
                zip.start_file(name, deflated)?;
                write_payload(&mut zip, data)?;
            }
        }
        let bytes = zip.finish()?.into_inner();
        if bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        fidelity::verify(self, &bytes)?;
        Ok(bytes)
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
