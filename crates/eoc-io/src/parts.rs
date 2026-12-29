use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::{Error, MAX_EXPANDED_BYTES, Result};

#[derive(Clone, Default)]
pub(crate) struct Parts {
    files: BTreeMap<String, Arc<Vec<u8>>>,
    comment: Box<[u8]>,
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

impl Parts {
    pub(crate) fn read(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        let mut zip = ZipArchive::new(Cursor::new(bytes))?;
        if zip.len() > 65_535 {
            return Err(Error::Limit);
        }
        zip.validate_header_consistency()?;
        let mut parts = Self {
            files: BTreeMap::new(),
            comment: zip.comment().into(),
        };
        let mut remaining = MAX_EXPANDED_BYTES;
        for index in 0..zip.len() {
            let file = zip.by_index(index)?;
            let name = str::from_utf8(file.name_raw()).map_err(|_| Error::Unsupported)?;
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
            let size = usize::try_from(file.size()).map_err(|_| Error::Limit)?;
            remaining = remaining.checked_sub(size).ok_or(Error::Limit)?;
            let key = name.to_owned();
            let mut data = Vec::new();
            data.try_reserve_exact(size + 1).map_err(|_| Error::Limit)?;
            file.take((size + 1) as u64).read_to_end(&mut data)?;
            if data.len() != size || parts.files.insert(key, Arc::new(data)).is_some() {
                return Err(Error::InvalidPackage);
            }
        }
        Ok(parts)
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    pub(crate) fn text(&self, name: &str) -> Result<&str> {
        let data = self.files.get(name).ok_or(Error::InvalidPackage)?;
        str::from_utf8(data).map_err(|_| Error::Unsupported)
    }

    pub(crate) fn add(&mut self, name: &str, text: String) -> Result<()> {
        if self.contains(name) || !valid_path(name) {
            return Err(Error::InvalidPackage);
        }
        self.files
            .insert(name.to_owned(), Arc::new(text.into_bytes()));
        Ok(())
    }

    pub(crate) fn set(&mut self, name: &str, text: String) -> Result<()> {
        let data = self.files.get_mut(name).ok_or(Error::InvalidPackage)?;
        *data = Arc::new(text.into_bytes());
        Ok(())
    }

    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zip.set_raw_comment(self.comment.clone())?;
        let mut remaining = MAX_EXPANDED_BYTES;
        if let Some(mime) = self.files.get("mimetype") {
            remaining = remaining.checked_sub(mime.len()).ok_or(Error::Limit)?;
            zip.start_file("mimetype", stored)?;
            zip.write_all(mime)?;
        }
        for (name, data) in &self.files {
            if name == "mimetype" {
                continue;
            }
            remaining = remaining.checked_sub(data.len()).ok_or(Error::Limit)?;
            if name.ends_with('/') {
                zip.add_directory(name, stored)?;
            } else {
                zip.start_file(name, deflated)?;
                zip.write_all(data)?;
            }
        }
        let bytes = zip.finish()?.into_inner();
        if bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        Ok(bytes)
    }
}
