use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Duration;

use super::record::{self, Entry, Intent, Loaded, Record, load_all, load_one};
use super::sys::{self, Swap};
use super::target::{Bound, Place, Target, observe};
use super::{CommitError, Conflict, ConflictReason, OperationId, Purpose, Receipt, Step, Write};
use crate::model::{DocumentId, ModelError, Version, tasks};
use crate::tasks::{disk, on_disk};
use crate::{FileIdentity, FileTarget, Fingerprint};

const CHUNK: usize = 1024 * 1024;

#[cfg(not(test))]
pub(super) fn reach(_: Step) -> io::Result<()> {
    Ok(())
}
#[cfg(test)]
pub(super) use super::tests::reach;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resolution {
    Committed,
    NotCommitted,
    Unknown,
}

/// What a commit record and the files on disk say about one operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Settled {
    pub operation: OperationId,
    pub purpose: Purpose,
    pub revision: u64,
    pub calculation: u64,
    pub path: PathBuf,
    pub before: Option<Fingerprint>,
    /// Unknown when a streamed file was never finished.
    pub after: Option<Fingerprint>,
    pub resolution: Resolution,
    /// A file that must not be deleted because it may be the only copy of one version.
    pub kept: Option<PathBuf>,
    pub(super) bound: Option<Bound>,
}

impl Settled {
    /// The file that was written, when the commit is proven.
    pub fn target(&self) -> Option<&Bound> {
        self.bound.as_ref()
    }
}

/// A batch item whose process stopped while its files were being published.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct InterruptedItem {
    pub published: Vec<PathBuf>,
    pub missing: Vec<PathBuf>,
    /// Neither the file nor its absence can be proven. Nothing here may be overwritten.
    pub unknown: Vec<PathBuf>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Lookup {
    Settled(Box<Settled>),
    InProgress,
    Damaged(PathBuf),
}

type Key = (FileIdentity, String);

#[derive(Default)]
struct Turns {
    busy: Vec<(DocumentId, Key)>,
    latest: HashMap<FileIdentity, (Version, Fingerprint)>,
}

/// Commits files and keeps a durable record of every commit until the host acknowledges it.
pub struct Storage {
    pub(super) records: PathBuf,
    turns: Mutex<Turns>,
    released: Condvar,
}

struct Turn<'a> {
    storage: &'a Storage,
    entry: (DocumentId, Key),
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut turns = match self.storage.turns.lock() {
            Ok(turns) => turns,
            Err(poisoned) => poisoned.into_inner(),
        };
        turns.busy.retain(|entry| *entry != self.entry);
        self.storage.released.notify_all();
    }
}

enum Fault {
    Conflict(ConflictReason),
    Error(CommitError),
}

impl From<ConflictReason> for Fault {
    fn from(reason: ConflictReason) -> Self {
        Self::Conflict(reason)
    }
}

impl From<ModelError> for Fault {
    fn from(error: ModelError) -> Self {
        Self::Error(error.into())
    }
}

fn at<T>(step: Step, result: io::Result<T>) -> Result<T, Fault> {
    result.map_err(|error| {
        eprintln!("stage=save step={step:?} code={error:?}");
        Fault::Error(CommitError::Io {
            step,
            kind: error.kind(),
        })
    })
}

fn check_cancel(cancel: &AtomicBool) -> Result<(), Fault> {
    if cancel.load(Ordering::Acquire) {
        return Err(Fault::Error(CommitError::Cancelled));
    }
    Ok(())
}

// Folding case can only make two different names wait for each other.
fn key(place: &Place) -> Key {
    (place.id, place.name.to_string_lossy().to_lowercase())
}

/// Remove the temporary file, or prove that it is not there. A disk that is away proves nothing.
pub(super) fn clear_stage(intent: &Intent) -> io::Result<()> {
    let Err(error) = fs::remove_file(intent.temporary_path()) else {
        return Ok(());
    };
    if error.kind() == io::ErrorKind::NotFound {
        let directory = sys::open_directory(&intent.place.directory)?;
        if sys::facts(&directory)?.id == intent.place.id {
            return Ok(());
        }
    }
    Err(error)
}

// The record stays when the temporary file does, so a later look can finish the cleanup.
fn discard(record: Record, intent: &Intent) {
    if let Err(error) = clear_stage(intent).and_then(|()| record.remove()) {
        eprintln!(
            "stage=save_discard operation={} code={error:?}",
            intent.operation
        );
    }
}

pub(super) enum Verdict {
    Committed {
        identity: FileIdentity,
        names_synced: bool,
    },
    NotCommitted,
    Unknown {
        kept: Option<PathBuf>,
    },
}

pub(super) fn settle(intent: &Intent, armed: Option<FileTarget>) -> Verdict {
    let Some(FileTarget {
        identity: staged,
        fingerprint: after,
    }) = armed
    else {
        return Verdict::NotCommitted;
    };
    let temporary = intent.temporary_path();
    let seen = observe(&intent.place.path()).and_then(|t| Ok((t, observe(&temporary)?)));
    let (target, stage) = match seen {
        Ok(seen) => seen,
        Err(error) => {
            eprintln!(
                "stage=save_settle operation={} code={error:?}",
                intent.operation
            );
            let kept = temporary.exists().then_some(temporary);
            return Verdict::Unknown { kept };
        }
    };
    let ours = Some((staged, after));
    if let Some((identity, found)) = target
        && found == after
        && (identity == staged || stage.is_none())
    {
        // Anything else under the temporary name is a version we displaced without expecting it.
        if stage.is_some() && stage != ours && stage != intent.before {
            return Verdict::Unknown {
                kept: Some(temporary),
            };
        }
        let synced = clear_stage(intent)
            .and_then(|()| sys::sync_found(&intent.place.path(), &intent.place.directory));
        return match synced {
            Ok(names_synced) => Verdict::Committed {
                identity,
                names_synced,
            },
            Err(error) => {
                eprintln!(
                    "stage=save_settle operation={} code={error:?}",
                    intent.operation
                );
                Verdict::Unknown { kept: None }
            }
        };
    }
    if stage == ours || (intent.before.is_some() && target == intent.before) {
        return Verdict::NotCommitted;
    }
    Verdict::Unknown {
        kept: stage.is_some().then_some(temporary),
    }
}

fn settle_loaded(loaded: Loaded) -> Settled {
    let Loaded {
        mut record,
        intent,
        armed,
        done,
    } = loaded;
    let (resolution, kept, identity) = if done {
        (Resolution::Committed, None, armed.map(|a| a.identity))
    } else {
        match settle(&intent, armed) {
            Verdict::Committed { identity, .. } => {
                note_finished(&mut record, intent.operation);
                (Resolution::Committed, None, Some(identity))
            }
            Verdict::NotCommitted => {
                discard(record, &intent);
                (Resolution::NotCommitted, None, None)
            }
            Verdict::Unknown { kept } => (Resolution::Unknown, kept, None),
        }
    };
    let after = armed.map(|a| a.fingerprint).or(intent.after);
    Settled {
        operation: intent.operation,
        purpose: intent.purpose,
        revision: intent.revision,
        calculation: intent.calculation,
        path: intent.place.path(),
        before: intent.before.map(|(_, fingerprint)| fingerprint),
        after,
        resolution,
        kept,
        bound: identity.zip(after).map(|(identity, fingerprint)| Bound {
            place: intent.place,
            target: FileTarget {
                identity,
                fingerprint,
            },
        }),
    }
}

// The target already proves the commit, so losing this note cannot change the answer.
fn note_finished(record: &mut Record, operation: OperationId) {
    if let Err(error) = reach(Step::Finish).and_then(|()| record.finish()) {
        eprintln!("stage=save_finish operation={operation} code={error:?}");
    }
}

fn lookup(entry: Entry) -> Lookup {
    match entry {
        Entry::Loaded(loaded) => Lookup::Settled(Box::new(settle_loaded(*loaded))),
        Entry::InUse => Lookup::InProgress,
        Entry::Damaged(path) => Lookup::Damaged(path),
    }
}

fn authorize(target: &Target) -> Result<(), Fault> {
    at(Step::Authorize, reach(Step::Authorize))?;
    let Some(pinned) = &target.pinned else {
        return Ok(());
    };
    let facts = at(Step::Authorize, sys::facts(&pinned.file))?;
    if facts.remote {
        return Err(ConflictReason::ConditionUnavailable.into());
    }
    if facts.links > 1 && !target.detach_links {
        return Err(ConflictReason::HardLinked.into());
    }
    // A rename needs only the directory, so ask whether this user may write the file itself.
    match OpenOptions::new().write(true).open(target.path()) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            at(Step::Authorize, Err(error))
        }
        _ => Ok(()),
    }
}

fn stage(
    write: &Write,
    intent: &Intent,
    cancel: &AtomicBool,
) -> Result<(File, FileIdentity), Fault> {
    let path = intent.temporary_path();
    let like = write.target.pinned.as_ref().map(|pinned| &pinned.file);
    check_cancel(cancel)?;
    let mut file = at(
        Step::Create,
        reach(Step::Create).and_then(|()| sys::create_stage(&path, like)),
    )?;
    // Access rules go on first, so the content is never readable by more people than before.
    if let Some(source) = like {
        at(
            Step::Adopt,
            reach(Step::Adopt)
                .and_then(|()| sys::adopt(source, &write.target.path(), &file, &path)),
        )?;
    }
    for chunk in write.bytes.chunks(CHUNK) {
        check_cancel(cancel)?;
        at(
            Step::Write,
            file.write_all(chunk).and_then(|()| reach(Step::Write)),
        )?;
    }
    at(
        Step::Flush,
        reach(Step::Flush).and_then(|()| sys::flush(&file)),
    )?;
    let found = at(
        Step::Verify,
        reach(Step::Verify).and_then(|()| Fingerprint::read(&file)),
    )?;
    if found != write.after {
        return at(Step::Verify, Err(io::ErrorKind::InvalidData.into()));
    }
    let id = at(Step::Verify, sys::facts(&file))?.id;
    check_cancel(cancel)?;
    Ok((file, id))
}

fn swap(write: &Write, intent: &Intent, stage: &File) -> Result<(Option<PathBuf>, bool), Swap> {
    let Target {
        place,
        pinned,
        detach_links,
    } = &write.target;
    reach(Step::Hold)?;
    let leftover = if let Some(pinned) = pinned {
        let held = sys::hold(&place.path())?;
        let facts = sys::facts(held.file())?;
        if facts.id != pinned.id {
            return Err(Swap::Conflict(ConflictReason::Replaced));
        }
        if Fingerprint::read(held.file())? != pinned.fingerprint {
            return Err(Swap::Conflict(ConflictReason::Changed));
        }
        if facts.links > 1 && !detach_links {
            return Err(Swap::Conflict(ConflictReason::HardLinked));
        }
        reach(Step::Replace)?;
        sys::replace(&held, &pinned.fingerprint, stage, place, &intent.temporary)?
    } else {
        reach(Step::Replace)?;
        sys::publish(stage, place, &intent.temporary)?;
        None
    };
    reach(Step::Published)?;
    Ok((leftover, sys::sync_published(stage, &place.directory)?))
}

/// Give the staged file its name and find out what happened when that fails.
fn land(
    write: &Write,
    intent: &Intent,
    file: File,
    armed: FileTarget,
) -> Result<(FileIdentity, Option<PathBuf>, bool), Fault> {
    let outcome = swap(write, intent, &file);
    // Settling opens both names again, which our own handle would refuse on Windows.
    drop(file);
    let error = match outcome {
        Ok((leftover, names_synced)) => return Ok((armed.identity, leftover, names_synced)),
        Err(Swap::Conflict(reason)) => return Err(reason.into()),
        Err(Swap::Failed(error)) => error,
    };
    eprintln!(
        "stage=save_swap operation={} code={error:?}",
        write.operation
    );
    match settle(intent, Some(armed)) {
        Verdict::Committed {
            identity,
            names_synced,
        } => Ok((identity, None, names_synced)),
        Verdict::NotCommitted => at(Step::Replace, Err(error)),
        Verdict::Unknown { kept } => Err(Fault::Error(CommitError::CommitUnknown {
            operation: write.operation,
            kept,
        })),
    }
}

impl Storage {
    /// `records` must be a private local directory that survives restarts.
    pub fn open(records: &Path) -> io::Result<Self> {
        let records = disk(|| {
            fs::create_dir_all(records)?;
            fs::canonicalize(records)
        })?;
        Ok(Self {
            records,
            turns: Mutex::default(),
            released: Condvar::new(),
        })
    }

    fn turns(&self) -> Result<MutexGuard<'_, Turns>, CommitError> {
        self.turns.lock().map_err(|_| CommitError::InternalError)
    }

    fn turn(&self, write: &Write, cancel: &AtomicBool) -> Result<Turn<'_>, CommitError> {
        let entry = (write.version().document, key(&write.target.place));
        let mut turns = self.turns()?;
        while turns
            .busy
            .iter()
            .any(|(document, place)| *document == entry.0 || *place == entry.1)
        {
            if cancel.load(Ordering::Acquire) {
                return Err(CommitError::Cancelled);
            }
            turns = self
                .released
                .wait_timeout(turns, Duration::from_millis(50))
                .map_err(|_| CommitError::InternalError)?
                .0;
        }
        turns.busy.push(entry.clone());
        drop(turns);
        Ok(Turn {
            storage: self,
            entry,
        })
    }

    fn check_order(&self, write: &Write) -> Result<(), CommitError> {
        let version = write.version();
        if let Some(pinned) = &write.target.pinned
            && let Some(&(committed, fingerprint)) = self.turns()?.latest.get(&pinned.id)
            && fingerprint == pinned.fingerprint
            && committed.document == version.document
            && (committed.revision, committed.calculation) > (version.revision, version.calculation)
        {
            return Err(CommitError::Superseded { committed });
        }
        Ok(())
    }

    fn settle_previous(&self, place: &Place) -> Result<(), CommitError> {
        let wanted = key(place);
        let entries = load_all(&self.records).map_err(|error| CommitError::Io {
            step: Step::Record,
            kind: error.kind(),
        })?;
        for entry in entries {
            if let Entry::Loaded(loaded) = entry
                && !loaded.done
                && key(&loaded.intent.place) == wanted
            {
                let settled = settle_loaded(*loaded);
                if settled.resolution == Resolution::Unknown {
                    return Err(CommitError::Unsettled {
                        operation: settled.operation,
                        kept: settled.kept,
                    });
                }
            }
        }
        Ok(())
    }

    /// Cancelling works until the finished temporary file is about to take the target's name.
    /// A task cancelled during that step still reports how it ended.
    pub fn commit(&self, write: Write, cancel: &AtomicBool) -> Result<Receipt, CommitError> {
        on_disk(|| self.commit_on_slot(write, cancel))?
    }

    fn commit_on_slot(&self, write: Write, cancel: &AtomicBool) -> Result<Receipt, CommitError> {
        let _turn = self.turn(&write, cancel)?;
        self.check_order(&write)?;
        self.settle_previous(&write.target.place)?;
        let (id, leftover, names_synced) = match self.run(&write, cancel) {
            Ok(done) => done,
            Err(Fault::Error(error)) => return Err(error),
            Err(Fault::Conflict(reason)) => {
                eprintln!(
                    "stage=save_conflict operation={} reason={reason:?}",
                    write.operation
                );
                return Err(CommitError::Conflict(Conflict {
                    reason,
                    write: Box::new(write),
                }));
            }
        };
        let version = write.version();
        let mut turns = match self.turns.lock() {
            Ok(turns) => turns,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(pinned) = &write.target.pinned {
            turns.latest.remove(&pinned.id);
        }
        turns.latest.insert(id, (version, write.after));
        drop(turns);
        eprintln!(
            "stage=save_commit operation={} purpose={:?} revision={} bytes={}",
            write.operation, write.purpose, version.revision, write.after.length
        );
        Ok(Receipt {
            operation: write.operation,
            purpose: write.purpose,
            bound: Bound {
                place: write.target.place,
                target: FileTarget {
                    identity: id,
                    fingerprint: write.after,
                },
            },
            version,
            names_synced,
            leftover,
        })
    }

    fn run(
        &self,
        write: &Write,
        cancel: &AtomicBool,
    ) -> Result<(FileIdentity, Option<PathBuf>, bool), Fault> {
        check_cancel(cancel)?;
        authorize(&write.target)?;
        let version = write.version();
        let intent = Intent {
            operation: write.operation,
            purpose: write.purpose,
            revision: version.revision,
            calculation: version.calculation,
            place: write.target.place.clone(),
            temporary: format!("~eoc-{}.tmp", write.operation).into(),
            before: write.target.pinned.as_ref().map(|p| (p.id, p.fingerprint)),
            after: Some(write.after),
            guard: None,
        };
        let mut record = at(
            Step::Record,
            reach(Step::Record).and_then(|()| Record::create(&self.records, &intent)),
        )?;
        let staged = stage(write, &intent, cancel).and_then(|(file, id)| {
            let armed = FileTarget {
                identity: id,
                fingerprint: write.after,
            };
            at(Step::Arm, reach(Step::Arm).and_then(|()| record.arm(armed)))?;
            Ok((file, armed))
        });
        let (file, armed) = match staged {
            Ok(staged) => staged,
            Err(fault) => {
                discard(record, &intent);
                return Err(fault);
            }
        };
        let landed = tasks::commit(|| {
            check_cancel(cancel)?;
            land(write, &intent, file, armed)
        });
        match &landed {
            Ok(_) => note_finished(&mut record, write.operation),
            Err(Fault::Error(CommitError::CommitUnknown { .. })) => {}
            Err(_) => discard(record, &intent),
        }
        landed
    }

    /// Settle one operation. `None` means nothing was committed or it was already acknowledged.
    pub fn query(&self, operation: OperationId) -> io::Result<Option<Lookup>> {
        disk(|| Ok(load_one(&self.records, operation)?.map(lookup)))
    }

    /// Settle everything an earlier process left behind. Call this before recovering documents.
    pub fn resolve(&self) -> io::Result<Vec<Lookup>> {
        disk(|| Ok(load_all(&self.records)?.into_iter().map(lookup).collect()))
    }

    /// Which files each interrupted batch item left in place. Ask before acknowledging single files.
    pub fn interrupted_items(&self) -> io::Result<Vec<(OperationId, InterruptedItem)>> {
        disk(|| self.interrupted())
    }

    fn interrupted(&self) -> io::Result<Vec<(OperationId, InterruptedItem)>> {
        let mut items = Vec::new();
        for (group, plan) in record::plans(&self.records)? {
            let mut item = InterruptedItem::default();
            for (operation, path) in plan.files {
                let list = match self.query(operation)? {
                    Some(Lookup::Settled(settled)) => match settled.resolution {
                        Resolution::Committed => &mut item.published,
                        Resolution::NotCommitted => &mut item.missing,
                        Resolution::Unknown => &mut item.unknown,
                    },
                    Some(Lookup::InProgress | Lookup::Damaged(_)) => &mut item.unknown,
                    None if plan.published => &mut item.published,
                    None => &mut item.missing,
                };
                list.push(path);
            }
            items.push((group, item));
        }
        Ok(items)
    }

    /// Drop everything noted about an interrupted item once its files are known to the host.
    pub fn acknowledge_item(&self, group: OperationId) -> io::Result<()> {
        disk(|| record::close_group(&self.records, group, true).map(drop))
    }

    /// Drop the record once its result is known to the host. No document file is touched.
    pub fn acknowledge(&self, operation: OperationId) -> io::Result<()> {
        disk(|| match load_one(&self.records, operation)? {
            Some(Entry::Loaded(loaded)) => {
                let group = loaded.intent.guard;
                loaded.record.remove()?;
                if let Some(group) = group {
                    record::close_group(&self.records, group, false)?;
                }
                Ok(())
            }
            Some(Entry::Damaged(path)) => fs::remove_file(path),
            Some(Entry::InUse) => Err(io::ErrorKind::ResourceBusy.into()),
            None => Ok(()),
        })
    }
}
