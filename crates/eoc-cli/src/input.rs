use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use eoc::delimited::{Dialect, Options};
use eoc::export::sheet::BannerValues;
use eoc::model::{DocumentId, Snapshot};
use eoc::{FileFormat, ImportFormat, Input as Kind, Probe, Session, probe};
use zeroize::Zeroizing;

use crate::args::Args;
use crate::cancel::Cancel;
use crate::error::{Code, Failure, Result};
use crate::places::Places;
use crate::store::sha256;

/// The largest file the kernel accepts.
const LIMIT: u64 = 256 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(20);

fn take(source: impl Read, size: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve(size.min(LIMIT) as usize)
        .map_err(|_| Failure::new(Code::ResourceLimit, "Limit"))?;
    source.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(Failure::new(Code::ResourceLimit, "Limit"));
    }
    Ok(bytes)
}

/// Read a file completely, refusing one that changes while it is being read.
fn read_file(path: &Path) -> Result<Vec<u8>> {
    let file = File::open(path)?;
    let before = file.metadata()?;
    let bytes = take(&file, before.len())?;
    let after = file.metadata()?;
    if after.len() != bytes.len() as u64 || before.modified()? != after.modified()? {
        return Err(Failure::new(Code::Conflict, "SourceChanged"));
    }
    Ok(bytes)
}

/// `-` reads standard input. The wait stays cancellable while the other end is silent.
pub fn read(source: &OsStr, cancel: &Cancel) -> Result<Vec<u8>> {
    if source != "-" {
        return read_file(Path::new(source));
    }
    let (send, receive) = mpsc::channel();
    thread::spawn(move || send.send(take(io::stdin().lock(), 0)));
    loop {
        cancel.check()?;
        match receive.recv_timeout(POLL) {
            Ok(bytes) => return bytes,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(Failure::new(Code::InternalError, "ReaderStopped"));
            }
        }
    }
}

/// Standard input can be claimed by one reader only.
pub fn check_stdin(args: &Args) -> Result<()> {
    let files = [
        "--manifest",
        "--script",
        "--trace",
        "--desktop",
        "--password-file",
    ];
    let claims = args.inputs.iter().filter(|v| *v == "-").count()
        + files
            .iter()
            .filter(|name| args.all(name).iter().any(|v| v == "-"))
            .count()
        + usize::from(args.has("--password-stdin"));
    if claims > 1 {
        return Err(Failure::argument("StdinClaimedTwice"));
    }
    Ok(())
}

pub fn credential(args: &Args, cancel: &Cancel) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let source = match (
        args.all("--password-file").first(),
        args.has("--password-stdin"),
    ) {
        (Some(_), true) => return Err(Failure::argument("PasswordGivenTwice")),
        (Some(path), false) => path.as_os_str(),
        (None, true) => OsStr::new("-"),
        (None, false) => return Ok(None),
    };
    let mut bytes = Zeroizing::new(read(source, cancel)?);
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    Ok(Some(bytes))
}

pub struct Source {
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub extension: Option<String>,
    pub stem: String,
    /// None for standard input.
    pub path: Option<PathBuf>,
}

impl Source {
    pub fn read(source: &OsStr, args: &Args, cancel: &Cancel) -> Result<Self> {
        let path = Path::new(source);
        let hint = args.text("--input-type")?.map(str::to_owned);
        let (stem, extension) = if source == "-" {
            ("stdin".to_owned(), None)
        } else {
            let part = |part: Option<&OsStr>| part.map(|v| v.to_string_lossy().into_owned());
            (
                part(path.file_stem()).ok_or_else(|| Failure::argument("InvalidInput"))?,
                part(path.extension()),
            )
        };
        let bytes = read(source, cancel)?;
        cancel.check()?;
        // A pipe whose writer failed must not turn into a blank text document.
        if source == "-" && bytes.is_empty() && hint.is_none() {
            return Err(Failure::argument("EmptyInput"));
        }
        Ok(Self {
            sha256: sha256(&bytes),
            extension: hint.or(extension),
            stem,
            path: (source != "-").then(|| path.to_owned()),
            bytes,
        })
    }

    pub fn probe(&self) -> Result<Probe> {
        Ok(probe(&self.bytes, self.extension.as_deref())?)
    }
}

/// A document opened from a private copy of the source. The original file is never written.
pub struct Opened {
    pub session: Session<'static>,
    pub id: DocumentId,
    path: Option<PathBuf>,
}

impl Opened {
    pub fn new(source: &Source, credential: Option<&[u8]>) -> Result<Self> {
        let mut session = Session::default();
        let id = match source.probe() {
            Ok(Probe {
                input: Kind::Import(format @ (ImportFormat::Csv | ImportFormat::Tsv)),
                ..
            }) => {
                let dialect = Dialect::detect(&source.bytes, format)?;
                let preview = Options::new(dialect).preview(&source.bytes)?;
                session.import_delimited(preview)?
            }
            _ => match credential {
                Some(key) => session.open_encrypted_bytes(&source.bytes, key)?,
                None => session.open_bytes(&source.bytes)?,
            },
        };
        let path = source.path.clone();
        Ok(Self { session, id, path })
    }

    /// The file name and folder that a printed header and CELL may show.
    pub fn names(&self) -> BannerValues {
        let path = self
            .path
            .as_deref()
            .and_then(|p| std::path::absolute(p).ok());
        let text = |part: &OsStr| part.to_string_lossy().into_owned();
        BannerValues {
            now: None,
            file: path.as_deref().and_then(Path::file_name).map(text),
            folder: path.as_deref().and_then(Path::parent).map(|folder| {
                let mut folder = text(folder.as_os_str());
                if !folder.ends_with(std::path::MAIN_SEPARATOR) {
                    folder.push(std::path::MAIN_SEPARATOR);
                }
                folder
            }),
        }
    }

    pub fn snapshot(&self) -> Result<Snapshot> {
        Ok(self.session.document(self.id)?.snapshot()?)
    }
}

impl Opened {
    /// The format a saved copy takes, and its file extension.
    pub fn save_format(&self) -> Result<(FileFormat, &'static str)> {
        let input = self.session.input(self.id)?;
        let format = match input {
            Kind::Document(format) | Kind::Template(format) => format,
            _ => input.app().default_format(),
        };
        Ok((format, Kind::Document(format).extension()))
    }

    /// Add source positions to a failure, using the current revision.
    pub fn locate(&self, failure: Failure) -> Failure {
        match self.snapshot() {
            Ok(snapshot) => Places::new(&snapshot).locate(failure),
            Err(_) => failure,
        }
    }
}
