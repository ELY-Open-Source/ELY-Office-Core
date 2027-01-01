use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::target::Place;
use super::{Held, OperationId, Purpose, sys};
use crate::{FileIdentity, FileTarget, Fingerprint};

const MAGIC: &[u8; 8] = b"EOCSAVE1";
const EXTENSION: &str = "eoc-commit";
const GUARD: &str = "eoc-group";
const MAX_RECORD: u64 = 1024 * 1024;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Intent {
    pub operation: OperationId,
    pub purpose: Purpose,
    pub revision: u64,
    pub calculation: u64,
    pub place: Place,
    pub temporary: OsString,
    pub before: Option<(FileIdentity, Fingerprint)>,
    /// Unknown until the end when the content is streamed.
    pub after: Option<Fingerprint>,
    /// The lock that marks this record as live when it belongs to a group.
    pub guard: Option<OperationId>,
}

impl Intent {
    pub fn temporary_path(&self) -> PathBuf {
        self.place.directory.join(&self.temporary)
    }
}

/// A durable note of one commit, locked while its owner is alive.
pub(super) struct Record {
    file: Held,
    path: PathBuf,
}

pub(super) struct Loaded {
    pub record: Record,
    pub intent: Intent,
    pub armed: Option<FileTarget>,
    pub done: bool,
}

pub(super) enum Entry {
    Loaded(Box<Loaded>),
    InUse,
    Damaged(PathBuf),
}

fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    out.extend_from_slice(bytes);
}

fn put_id(out: &mut Vec<u8>, id: FileIdentity) {
    out.extend_from_slice(&id.volume.to_le_bytes());
    out.extend_from_slice(&id.file.to_le_bytes());
}

fn put_fingerprint(out: &mut Vec<u8>, value: Fingerprint) {
    out.extend_from_slice(&value.length.to_le_bytes());
    out.extend_from_slice(&value.digest);
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn number(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.array()?))
    }

    fn bytes(&mut self) -> Option<&'a [u8]> {
        let count = usize::try_from(self.number()?).ok()?;
        self.take(count)
    }

    fn id(&mut self) -> Option<FileIdentity> {
        Some(FileIdentity {
            volume: self.number()?,
            file: u128::from_le_bytes(self.array()?),
        })
    }

    fn fingerprint(&mut self) -> Option<Fingerprint> {
        Some(Fingerprint {
            length: self.number()?,
            digest: self.array()?,
        })
    }

    fn target(&mut self) -> Option<FileTarget> {
        Some(FileTarget {
            identity: self.id()?,
            fingerprint: self.fingerprint()?,
        })
    }

    fn frame(&mut self) -> Option<&'a [u8]> {
        let payload = self.bytes()?;
        let digest: [u8; 32] = self.array()?;
        (digest == <[u8; 32]>::from(Sha256::digest(payload))).then_some(payload)
    }
}

pub(super) fn encode(intent: &Intent) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&intent.operation.0);
    out.push(intent.purpose as u8);
    out.extend_from_slice(&intent.revision.to_le_bytes());
    out.extend_from_slice(&intent.calculation.to_le_bytes());
    put_id(&mut out, intent.place.id);
    put(
        &mut out,
        &sys::name_bytes(intent.place.directory.as_os_str()),
    );
    put(&mut out, &sys::name_bytes(&intent.place.name));
    put(&mut out, &sys::name_bytes(&intent.temporary));
    put(
        &mut out,
        &intent.guard.map_or(Vec::new(), |id| id.0.to_vec()),
    );
    let mut after = Vec::new();
    if let Some(fingerprint) = intent.after {
        put_fingerprint(&mut after, fingerprint);
    }
    put(&mut out, &after);
    if let Some((id, fingerprint)) = intent.before {
        put_id(&mut out, id);
        put_fingerprint(&mut out, fingerprint);
    }
    out
}

pub(super) fn decode(payload: &[u8]) -> Option<Intent> {
    let mut read = Reader(payload);
    if &read.array::<8>()? != MAGIC {
        return None;
    }
    let operation = OperationId(read.array()?);
    let purpose = Purpose::from_byte(read.array::<1>()?[0])?;
    let revision = read.number()?;
    let calculation = read.number()?;
    let id = read.id()?;
    let directory = PathBuf::from(sys::name_from(read.bytes()?)?);
    let name = sys::name_from(read.bytes()?)?;
    let temporary = sys::name_from(read.bytes()?)?;
    let guard = match read.bytes()? {
        [] => None,
        id => Some(OperationId(id.try_into().ok()?)),
    };
    let after = match read.bytes()? {
        [] => None,
        value => Some(Reader(value).fingerprint()?),
    };
    let before = if read.0.is_empty() {
        None
    } else {
        Some((read.id()?, read.fingerprint()?))
    };
    read.0.is_empty().then_some(Intent {
        operation,
        purpose,
        revision,
        calculation,
        place: Place {
            directory,
            id,
            name,
        },
        temporary,
        before,
        after,
        guard,
    })
}

fn record_path(records: &Path, operation: OperationId) -> PathBuf {
    records.join(format!("{operation}.{EXTENSION}"))
}

// Without this, a reader could take a record that is created but not yet locked for a torn one.
fn lock_records(records: &Path) -> io::Result<Held> {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(records.join("eoc-records.lock"))?;
    file.lock()?;
    Ok(Held::new(file))
}

fn append(mut file: &File, payload: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(payload.len() + 40);
    put(&mut frame, payload);
    frame.extend_from_slice(&Sha256::digest(payload));
    file.write_all(&frame)?;
    sys::flush(file)
}

impl Record {
    pub fn create(records: &Path, intent: &Intent) -> io::Result<Self> {
        let _records = lock_records(records)?;
        let path = record_path(records, intent.operation);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        let mut record = Self {
            file: Held::new(file),
            path,
        };
        let written = record
            .file
            .try_lock()
            .map_err(io::Error::from)
            .and_then(|()| record.append(&encode(intent)))
            .and_then(|()| sys::sync_directory(records));
        if let Err(error) = written {
            record.remove()?;
            return Err(error);
        }
        Ok(record)
    }

    fn append(&mut self, payload: &[u8]) -> io::Result<()> {
        append(&self.file, payload)
    }

    /// Note the identity of the finished temporary file. Only an armed commit may touch the target.
    pub fn arm(&mut self, staged: FileTarget) -> io::Result<()> {
        let mut payload = Vec::new();
        put_id(&mut payload, staged.identity);
        put_fingerprint(&mut payload, staged.fingerprint);
        self.append(&payload)
    }

    pub fn finish(&mut self) -> io::Result<()> {
        self.append(b"committed")
    }

    pub fn remove(self) -> io::Result<()> {
        let Self { file, path } = self;
        drop(file);
        fs::remove_file(path)
    }

    fn load(path: PathBuf) -> io::Result<Option<Entry>> {
        let file = match OpenOptions::new().read(true).write(true).open(&path) {
            Ok(file) => file,
            // Another process finished with this record between listing and opening it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(Some(Entry::InUse)),
            Err(TryLockError::Error(error)) => return Err(error),
        }
        let file = Held::new(file);
        let mut data = Vec::new();
        (&*file).take(MAX_RECORD).read_to_end(&mut data)?;
        let mut read = Reader(&data);
        let Some(intent) = read.frame().and_then(decode) else {
            let declared = Reader(&data).number().unwrap_or(u64::MAX);
            let torn =
                data.iter().all(|&b| b == 0) || (data.len() as u64) < declared.saturating_add(40);
            // The temporary file is created only after this frame is durable.
            if torn {
                Self { file, path }.remove()?;
                return Ok(None);
            }
            return Ok(Some(Entry::Damaged(path)));
        };
        if let Some(guard) = intent.guard
            && Guard::is_held(&path, guard)?
        {
            return Ok(Some(Entry::InUse));
        }
        let armed = read.frame().and_then(|payload| Reader(payload).target());
        let done = armed.is_some() && read.frame() == Some(b"committed");
        (&*file).seek(io::SeekFrom::End(0))?;
        Ok(Some(Entry::Loaded(Box::new(Loaded {
            record: Self { file, path },
            intent,
            armed,
            done,
        }))))
    }
}

/// One lock for many records, so a long batch does not keep a handle for each of its files.
pub(super) struct Guard {
    id: OperationId,
    file: Held,
    path: PathBuf,
}

impl Guard {
    pub fn create(records: &Path, id: OperationId) -> io::Result<Self> {
        let _records = lock_records(records)?;
        let path = guard_path(records, id);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.try_lock()?;
        let file = Held::new(file);
        Ok(Self { id, file, path })
    }

    pub fn id(&self) -> OperationId {
        self.id
    }

    /// Note every file of the group before the first one is published.
    pub fn plan<'a>(&self, files: impl Iterator<Item = (OperationId, &'a Path)>) -> io::Result<()> {
        let mut payload = Vec::new();
        for (operation, path) in files {
            payload.extend_from_slice(&operation.0);
            put(&mut payload, &sys::name_bytes(path.as_os_str()));
        }
        append(&self.file, &payload)
    }

    /// Note that every file is in place, so that a record that is gone still counts as published.
    pub fn published(&self) -> io::Result<()> {
        append(&self.file, b"published")
    }

    pub fn release(self) -> io::Result<()> {
        let Self { file, path, .. } = self;
        drop(file);
        match fs::remove_file(path) {
            // A reader that found the lock free has already cleaned up.
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn is_held(record: &Path, id: OperationId) -> io::Result<bool> {
        locked(&record.with_file_name(format!("{id}.{GUARD}")))
    }
}

/// What an interrupted group had set out to publish.
pub(super) struct Plan {
    pub files: Vec<(OperationId, PathBuf)>,
    pub published: bool,
}

/// `None` while the group is running, or when it stopped before it published anything.
fn load_plan(path: &Path) -> io::Result<Option<Plan>> {
    let file = match OpenOptions::new().read(true).write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(error)) => return Err(error),
    }
    let file = Held::new(file);
    let mut data = Vec::new();
    (&*file).read_to_end(&mut data)?;
    let mut read = Reader(&data);
    let Some(mut listed) = read.frame().map(Reader) else {
        return Ok(None);
    };
    let mut files = Vec::new();
    while !listed.0.is_empty() {
        let entry = listed.array().zip(listed.bytes());
        let (id, name) = entry.ok_or(io::ErrorKind::InvalidData)?;
        let path = sys::name_from(name).ok_or(io::ErrorKind::InvalidData)?;
        files.push((OperationId(id), PathBuf::from(path)));
    }
    Ok(Some(Plan {
        files,
        published: read.frame() == Some(b"published"),
    }))
}

fn guard_path(records: &Path, group: OperationId) -> PathBuf {
    records.join(format!("{group}.{GUARD}"))
}

/// Every group that stopped after it had started to publish.
pub(super) fn plans(records: &Path) -> io::Result<Vec<(OperationId, Plan)>> {
    let _records = lock_records(records)?;
    let mut found = Vec::new();
    for entry in fs::read_dir(records)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == GUARD)
            && let Some(id) = path.file_stem().and_then(|s| s.to_str())
            && let Ok(id) = u128::from_str_radix(id, 16)
            && let Some(plan) = load_plan(&path)?
        {
            found.push((OperationId(id.to_be_bytes()), plan));
        }
    }
    Ok(found)
}

/// Drop a group whose files are all accounted for. True when it is gone.
pub(super) fn close_group(records: &Path, group: OperationId, known: bool) -> io::Result<bool> {
    let _records = lock_records(records)?;
    let path = guard_path(records, group);
    let Some(plan) = load_plan(&path)? else {
        return Ok(false);
    };
    let open = |&(operation, _): &(OperationId, _)| record_path(records, operation).exists();
    if !known && (plan.published || plan.files.iter().any(open)) {
        return Ok(false);
    }
    for &(operation, _) in &plan.files {
        match fs::remove_file(record_path(records, operation)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    fs::remove_file(path)?;
    Ok(true)
}

fn locked(path: &Path) -> io::Result<bool> {
    let file = match OpenOptions::new().write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    match file.try_lock() {
        Ok(()) => {
            drop(Held::new(file));
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

pub(super) fn arm(records: &Path, operation: OperationId, staged: FileTarget) -> io::Result<()> {
    let _records = lock_records(records)?;
    let path = record_path(records, operation);
    let file = OpenOptions::new().append(true).open(&path)?;
    let file = Held::new(file);
    Record { file, path }.arm(staged)
}

pub(super) fn forget(records: &Path, operation: OperationId) -> io::Result<()> {
    let _records = lock_records(records)?;
    fs::remove_file(record_path(records, operation))
}

pub(super) fn load_one(records: &Path, operation: OperationId) -> io::Result<Option<Entry>> {
    let _records = lock_records(records)?;
    Record::load(record_path(records, operation))
}

pub(super) fn load_all(records: &Path) -> io::Result<Vec<Entry>> {
    let _records = lock_records(records)?;
    let (mut found, mut guards) = (Vec::<Entry>::new(), Vec::new());
    for entry in fs::read_dir(records)? {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == GUARD) {
            guards.push(path);
        } else if path.extension().is_some_and(|e| e == EXTENSION)
            && let Some(entry) = Record::load(path)?
        {
            found.push(entry);
        }
    }
    for path in guards {
        let reported = match load_plan(&path)? {
            // A group is kept until its files are acknowledged.
            Some(plan) => {
                !plan.published
                    && !found.iter().any(|entry| match entry {
                        Entry::Loaded(loaded) => {
                            plan.files.iter().any(|f| f.0 == loaded.intent.operation)
                        }
                        _ => false,
                    })
            }
            None => !locked(&path)?,
        };
        if reported {
            fs::remove_file(path)?;
        }
    }
    Ok(found)
}
