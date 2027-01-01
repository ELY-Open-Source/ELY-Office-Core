use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::sys;
use crate::tasks::{disk, on_disk};
use crate::{FileError, FileIdentity, FileTarget, Fingerprint};

impl Fingerprint {
    pub fn of(content: &[u8]) -> Self {
        Self {
            length: content.len() as u64,
            digest: Sha256::digest(content).into(),
        }
    }

    /// Hash the whole file and leave its cursor where it was.
    pub fn read(mut file: &File) -> io::Result<Self> {
        disk(|| {
            let position = file.stream_position()?;
            let found = file.rewind().and_then(|()| hash(file));
            file.seek(SeekFrom::Start(position))?;
            found
        })
    }
}

fn hash(mut file: &File) -> io::Result<Fingerprint> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    let mut length = 0;
    loop {
        let count = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        hash.update(&buffer[..count]);
        length += count as u64;
    }
    Ok(Fingerprint {
        length,
        digest: hash.finalize().into(),
    })
}

impl FileTarget {
    pub(crate) fn identify(file: &File) -> io::Result<FileIdentity> {
        Ok(sys::facts(file)?.id)
    }

    pub(crate) fn opened(file: &File, fingerprint: Fingerprint) -> io::Result<Self> {
        Ok(Self {
            identity: sys::facts(file)?.id,
            fingerprint,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Place {
    pub directory: PathBuf,
    pub id: FileIdentity,
    pub name: OsString,
}

impl Place {
    fn at(directory: &Path, name: &OsStr) -> io::Result<Self> {
        Ok(Self {
            id: sys::facts(&sys::open_directory(directory)?)?.id,
            directory: directory.to_owned(),
            name: name.to_owned(),
        })
    }

    pub fn path(&self) -> PathBuf {
        self.directory.join(&self.name)
    }
}

/// The content and identity currently found at a path, or `None` when nothing is there.
pub(super) fn observe(path: &Path) -> io::Result<Option<(FileIdentity, Fingerprint)>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(Some((sys::facts(&file)?.id, Fingerprint::read(&file)?)))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TargetError {
    InvalidName,
    NotAFile,
    Exists,
    CloudPlaceholder,
    Io(io::ErrorKind),
}

impl From<io::Error> for TargetError {
    fn from(error: io::Error) -> Self {
        eprintln!("stage=target_pin code={error:?}");
        Self::Io(error.kind())
    }
}

fn pinning(pin: impl FnOnce() -> Result<Target, TargetError>) -> Result<Target, TargetError> {
    on_disk(pin).unwrap_or(Err(TargetError::Io(io::ErrorKind::WouldBlock)))
}

pub(super) struct Pinned {
    pub file: File,
    pub id: FileIdentity,
    pub fingerprint: Fingerprint,
    pub links: u64,
}

/// A path the host has authorised, pinned to what was there at that moment.
pub struct Target {
    pub(super) place: Place,
    pub(super) pinned: Option<Pinned>,
    pub(super) detach_links: bool,
}

impl Target {
    /// Pin a file that may be replaced only while it keeps this identity and content.
    pub fn existing(path: &Path) -> Result<Self, TargetError> {
        pinning(|| Self::pin(path))
    }

    fn pin(path: &Path) -> Result<Self, TargetError> {
        let path = fs::canonicalize(path)?;
        if !fs::metadata(&path)?.is_file() {
            return Err(TargetError::NotAFile);
        }
        let file = File::open(&path)?;
        let facts = sys::facts(&file)?;
        if facts.cloud {
            return Err(TargetError::CloudPlaceholder);
        }
        let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(TargetError::InvalidName);
        };
        Ok(Self {
            place: Place::at(directory, name)?,
            pinned: Some(Pinned {
                fingerprint: Fingerprint::read(&file)?,
                file,
                id: facts.id,
                links: facts.links,
            }),
            detach_links: false,
        })
    }

    /// Pin a path that must still be free when the file is published.
    pub fn new_file(path: &Path) -> Result<Self, TargetError> {
        pinning(|| Self::reserve(path))
    }

    fn reserve(path: &Path) -> Result<Self, TargetError> {
        let path = std::path::absolute(path)?;
        let (Some(directory), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(TargetError::InvalidName);
        };
        if !sys::valid_name(name) {
            return Err(TargetError::InvalidName);
        }
        let place = Place::at(&fs::canonicalize(directory)?, name)?;
        match fs::symlink_metadata(place.path()) {
            Ok(_) => return Err(TargetError::Exists),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Ok(Self {
            place,
            pinned: None,
            detach_links: false,
        })
    }

    pub fn path(&self) -> PathBuf {
        self.place.path()
    }

    /// The file this target may replace, or `None` when the path must stay free.
    pub fn pinned(&self) -> Option<FileTarget> {
        self.pinned.as_ref().map(|pinned| FileTarget {
            identity: pinned.id,
            fingerprint: pinned.fingerprint,
        })
    }

    pub fn links(&self) -> u64 {
        self.pinned.as_ref().map_or(0, |pinned| pinned.links)
    }

    /// Accept that the other hard links keep the old content.
    pub fn detach_hard_links(mut self) -> Self {
        self.detach_links = true;
        self
    }
}

/// The file a document was last committed to.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Bound {
    pub(super) place: Place,
    pub(super) target: FileTarget,
}

impl Bound {
    pub fn path(&self) -> PathBuf {
        self.place.path()
    }

    pub fn target(&self) -> FileTarget {
        self.target
    }

    pub(crate) fn check(&self) -> Result<(), FileError> {
        let expected = (self.target.identity, self.target.fingerprint);
        if on_disk(|| observe(&self.path()))?? != Some(expected) {
            return Err(FileError::SourceChanged);
        }
        Ok(())
    }
}
