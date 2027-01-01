use std::io::{self, BufWriter, Write};
use std::path::PathBuf;

use sha2::{Digest, Sha256};

use super::commit::{Verdict, reach, removed, settle};
use super::record::{Guard, Intent, Record, arm, forget};
use super::sys::{self, Swap};
use super::target::{Place, observe};
use super::{ConflictReason, OperationId, Purpose, Step, Storage, Target, TargetError};
use crate::export::batch::{self, Sink};
use crate::model::{ModelError, Version, tasks};
use crate::storage::durable::SlotFile;
use crate::tasks::{disk, on_disk};
use crate::{FileTarget, Fingerprint};

#[derive(Debug)]
pub enum BatchError {
    Target(TargetError),
    RandomUnavailable,
    /// The task was cancelled or may not run on this thread. The item was not published.
    Refused(ModelError),
    Io {
        step: Step,
        kind: io::ErrorKind,
    },
    Conflict {
        path: PathBuf,
        reason: ConflictReason,
    },
    /// Some files of the item may be in place. Settle each operation with `Storage::query`.
    CommitUnknown {
        operations: Vec<OperationId>,
        cause: Box<BatchError>,
    },
}

impl From<ModelError> for BatchError {
    fn from(error: ModelError) -> Self {
        Self::Refused(error)
    }
}

/// Bytes gathered before one wait for the disk.
const BUFFER: usize = 256 * 1024;

fn at<T>(step: Step, result: io::Result<T>) -> Result<T, BatchError> {
    result.map_err(|error| {
        eprintln!("stage=batch_file step={step:?} code={error:?}");
        BatchError::Io {
            step,
            kind: error.kind(),
        }
    })
}

struct Staged {
    intent: Intent,
    armed: Option<FileTarget>,
}

struct Group {
    item: usize,
    guard: Guard,
    files: Vec<Staged>,
}

/// Writes batch output to new files. `name` picks the target and version of each file.
pub struct BatchSink<'a, N> {
    storage: &'a Storage,
    name: N,
    group: Option<Group>,
}

pub struct BatchStream {
    index: usize,
    out: BufWriter<SlotFile>,
    hash: Sha256,
    length: u64,
}

impl Write for BatchStream {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        reach(Step::Write)?;
        let count = self.out.write(data)?;
        self.hash.update(&data[..count]);
        self.length += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

impl<'a, N> BatchSink<'a, N>
where
    N: FnMut(batch::File) -> Result<(Target, Version), TargetError>,
{
    pub fn new(storage: &'a Storage, name: N) -> Self {
        Self {
            storage,
            name,
            group: None,
        }
    }
}

fn publish(staged: &Staged) -> Result<(), Swap> {
    let Staged { intent, armed } = staged;
    let armed = armed.ok_or(io::Error::from(io::ErrorKind::InvalidInput))?;
    let file = sys::reopen_stage(&intent.temporary_path())?;
    if sys::facts(&file)?.id != armed.identity {
        return Err(io::Error::from(io::ErrorKind::InvalidData).into());
    }
    reach(Step::Replace)?;
    sys::publish(&file, &intent.place, &intent.temporary)?;
    reach(Step::Published)?;
    sys::sync_published(&file, &intent.place.directory)?;
    Ok(())
}

// Moving the file aside first means that only a file proven to be ours is ever deleted.
fn retract(intent: &Intent, ours: FileTarget) -> Result<(), Swap> {
    let expected = (ours.identity, ours.fingerprint);
    let file = sys::reopen_stage(&intent.place.path())?;
    if (sys::facts(&file)?.id, Fingerprint::read(&file)?) != expected {
        return Err(Swap::Conflict(ConflictReason::Changed));
    }
    let aside = Place {
        name: intent.temporary.clone(),
        ..intent.place.clone()
    };
    sys::publish(&file, &aside, &intent.place.name)?;
    drop(file);
    let temporary = intent.temporary_path();
    if observe(&temporary)? != Some(expected) {
        let other = sys::reopen_stage(&temporary)?;
        sys::publish(&other, &intent.place, &intent.temporary)?;
        return Err(Swap::Conflict(ConflictReason::Replaced));
    }
    removed(&temporary)?;
    sys::sync_directory(&intent.place.directory)?;
    Ok(())
}

impl<N> BatchSink<'_, N> {
    fn clear(&self, intent: &Intent) -> io::Result<()> {
        removed(&intent.temporary_path())?;
        forget(&self.storage.records, intent.operation)
    }

    fn drop_group(&self, group: Group) -> io::Result<()> {
        let mut result = Ok(());
        for staged in &group.files {
            result = result.and(self.clear(&staged.intent));
        }
        result.and(group.guard.release())
    }

    fn undo(&self, group: &Group, failed: usize, unknown: bool) -> Vec<OperationId> {
        let mut left = Vec::new();
        for (index, Staged { intent, armed }) in group.files.iter().enumerate() {
            let result = match armed {
                _ if index == failed && unknown => {
                    left.push(intent.operation);
                    continue;
                }
                Some(armed) if index < failed => retract(intent, *armed),
                _ => Ok(()),
            };
            match result {
                Ok(()) => {
                    if let Err(error) = self.clear(intent) {
                        eprintln!(
                            "stage=batch_clear operation={} code={error:?}",
                            intent.operation
                        );
                    }
                }
                Err(_) => {
                    eprintln!("stage=batch_retract operation={}", intent.operation);
                    left.push(intent.operation);
                }
            }
        }
        left
    }
}

fn release(guard: Guard) {
    if let Err(error) = guard.release() {
        eprintln!("stage=batch_guard code={error:?}");
    }
}

impl<N> Drop for BatchSink<'_, N> {
    fn drop(&mut self) {
        if let Some(group) = self.group.take()
            && let Err(error) = self.drop_group(group)
        {
            eprintln!("stage=batch_drop code={error:?}");
        }
    }
}

impl<N> BatchSink<'_, N>
where
    N: FnMut(batch::File) -> Result<(Target, Version), TargetError>,
{
    fn stage(&mut self, file: batch::File) -> Result<BatchStream, BatchError> {
        let (target, version) = (self.name)(file).map_err(BatchError::Target)?;
        if target.pinned.is_some() {
            return Err(BatchError::Target(TargetError::Exists));
        }
        let operation = || OperationId::new().map_err(|_| BatchError::RandomUnavailable);
        let records = &self.storage.records;
        if self.group.is_none() {
            self.group = Some(Group {
                item: file.item,
                guard: at(Step::Record, Guard::create(records, operation()?))?,
                files: Vec::new(),
            });
        }
        let Some(group) = self.group.as_mut().filter(|group| group.item == file.item) else {
            return at(Step::Record, Err(io::ErrorKind::ResourceBusy.into()));
        };
        let operation = operation()?;
        let intent = Intent {
            operation,
            purpose: Purpose::Export,
            revision: version.revision,
            calculation: version.calculation,
            place: target.place,
            temporary: format!("~eoc-{operation}.tmp").into(),
            before: None,
            after: None,
            guard: Some(group.guard.id()),
        };
        at(
            Step::Record,
            reach(Step::Record).and_then(|()| Record::create(records, &intent)),
        )?;
        let path = intent.temporary_path();
        group.files.push(Staged {
            intent,
            armed: None,
        });
        let file = at(
            Step::Create,
            reach(Step::Create).and_then(|()| sys::create_stage(&path, None)),
        )?;
        Ok(BatchStream {
            index: group.files.len() - 1,
            out: BufWriter::with_capacity(BUFFER, SlotFile(file)),
            hash: Sha256::new(),
            length: 0,
        })
    }

    fn arm(&mut self, stream: BatchStream) -> Result<(), BatchError> {
        let BatchStream {
            index,
            out,
            hash,
            length,
        } = stream;
        let SlotFile(file) = at(Step::Write, out.into_inner().map_err(|e| e.into_error()))?;
        at(
            Step::Flush,
            reach(Step::Flush).and_then(|()| sys::flush(&file)),
        )?;
        let fingerprint = Fingerprint {
            length,
            digest: hash.finalize().into(),
        };
        let found = at(
            Step::Verify,
            reach(Step::Verify).and_then(|()| Fingerprint::read(&file)),
        )?;
        if found != fingerprint {
            return at(Step::Verify, Err(io::ErrorKind::InvalidData.into()));
        }
        let armed = FileTarget {
            identity: at(Step::Verify, sys::facts(&file))?.id,
            fingerprint,
        };
        let staged = self.group.as_mut().and_then(|g| g.files.get_mut(index));
        let Some(staged) = staged else {
            return at(Step::Arm, Err(io::ErrorKind::InvalidInput.into()));
        };
        at(
            Step::Arm,
            reach(Step::Arm)
                .and_then(|()| arm(&self.storage.records, staged.intent.operation, armed)),
        )?;
        staged.armed = Some(armed);
        Ok(())
    }

    fn publish(&self, group: Group) -> Result<(), BatchError> {
        let paths: Vec<_> = (group.files.iter())
            .map(|staged| staged.intent.place.path())
            .collect();
        let files = group.files.iter().zip(&paths);
        let planned = group
            .guard
            .plan(files.map(|(staged, path)| (staged.intent.operation, path.as_path())));
        if let Err(error) = planned {
            at(Step::Create, self.drop_group(group))?;
            return at(Step::Record, Err(error));
        }
        for (index, staged) in group.files.iter().enumerate() {
            let (cause, unknown) = match publish(staged) {
                Ok(()) => continue,
                Err(Swap::Conflict(reason)) => {
                    let path = staged.intent.place.path();
                    (BatchError::Conflict { path, reason }, false)
                }
                Err(Swap::Failed(error)) => {
                    let unknown = match settle(&staged.intent, staged.armed) {
                        Verdict::Committed { .. } => continue,
                        Verdict::NotCommitted => false,
                        Verdict::Unknown { .. } => true,
                    };
                    eprintln!("stage=batch_publish code={error:?}");
                    let kind = error.kind();
                    let step = Step::Replace;
                    (BatchError::Io { step, kind }, unknown)
                }
            };
            let operations = self.undo(&group, index, unknown);
            release(group.guard);
            if operations.is_empty() {
                return Err(cause);
            }
            return Err(BatchError::CommitUnknown {
                operations,
                cause: Box::new(cause),
            });
        }
        if let Err(error) = group.guard.published() {
            // Without this note a missing record would count as a missing file, so all of them stay.
            eprintln!("stage=batch_published code={error:?}");
            release(group.guard);
            return Ok(());
        }
        // The caller has the result now, so a record that stays behind only repeats it.
        for staged in &group.files {
            if let Err(error) = reach(Step::Finish) {
                eprintln!("stage=batch_finish code={error:?}");
            }
            if let Err(error) = forget(&self.storage.records, staged.intent.operation) {
                eprintln!("stage=batch_forget code={error:?}");
            }
        }
        release(group.guard);
        Ok(())
    }
}

impl<N> Sink for BatchSink<'_, N>
where
    N: FnMut(batch::File) -> Result<(Target, Version), TargetError>,
{
    type Stream = BatchStream;
    type Error = BatchError;

    fn open(&mut self, file: batch::File) -> Result<BatchStream, BatchError> {
        on_disk(|| self.stage(file))?
    }

    fn close(&mut self, stream: BatchStream) -> Result<(), BatchError> {
        on_disk(|| self.arm(stream))?
    }

    fn commit(&mut self, item: usize) -> Result<(), BatchError> {
        let mut waiting = self.group.take_if(|group| group.item == item);
        if waiting.is_none() {
            return Ok(());
        }
        let result = on_disk(|| {
            tasks::commit(|| waiting.take().map_or(Ok(()), |group| self.publish(group)))
        });
        // A refused commit never took the files.
        if let Some(group) = waiting {
            at(Step::Create, self.drop_group(group))?;
        }
        result?
    }

    fn discard(&mut self, item: usize) -> Result<(), BatchError> {
        match self.group.take_if(|group| group.item == item) {
            Some(group) => at(Step::Create, disk(|| self.drop_group(group))),
            None => Ok(()),
        }
    }
}
