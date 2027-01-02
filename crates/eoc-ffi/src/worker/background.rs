//! Opening, saving and encoding on a task thread, so that the caller's own thread goes on.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use ::eoc_worker::FileOpened;
use eoc::Credential;
use eoc::model::{ModelError, tasks};

use super::{Host, WorkerCell, credential, elapsed, ended};
use crate::abi::*;
use crate::failure::{Failure, contain, guard};
use crate::raw::{Place, bytes, input, text, value};
use crate::registry;
use crate::task::{Outcome, Task};

/// A document that a task opened. Nobody knows its number until the result is taken.
pub(crate) struct Opened {
    cell: Arc<WorkerCell>,
    document: u64,
    taken: bool,
}

impl Opened {
    pub(crate) fn take(mut self) -> Result<u64, Failure> {
        let document = self.document;
        self.taken = true;
        self.cell.post(move |host| {
            host.offered.remove(&document);
        })?;
        Ok(document)
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        let document = self.document;
        if self.taken {
            return;
        }
        // Without its worker the document is gone already.
        let _ = self.cell.post(move |host| host.withdraw(document));
    }
}

impl WorkerCell {
    /// Hands work over without waiting for it.
    fn post(&self, work: impl FnOnce(&mut Host<'_>) + Send + 'static) -> Result<(), Failure> {
        let request = move |host: &mut Host<'_>| {
            if contain(|| work(host)).is_none() {
                eprintln!("stage=ffi_worker error=panic");
            }
        };
        let requests = self.requests.lock().map_err(Failure::poisoned)?;
        let requests = requests.as_ref().ok_or_else(ended)?;
        requests.send(Box::new(request)).map_err(|_| ended())
    }

    /// Runs work of the worker as a task, which can be cancelled until its turn comes.
    pub(super) fn background<R: Send + 'static>(
        self: Arc<Self>,
        kind: u32,
        work: impl FnOnce(&mut Host<'_>, &dyn Fn() -> bool) -> Result<R, Failure> + Send + 'static,
        finish: impl FnOnce(Arc<Self>, R) -> Outcome + Send + 'static,
    ) -> Result<u64, Failure> {
        let cell = Arc::clone(&self);
        let job = move |task: &Arc<Task>| {
            let stop = Arc::clone(task.cancelled());
            // Another process does the work, so this one can use the thread meanwhile.
            let done = tasks::blocking(|| {
                cell.call(move |host| {
                    let cancelled = || stop.load(Ordering::Acquire);
                    if cancelled() {
                        return Err(Failure::new(EOC_CANCELLED, "task.cancelled"));
                    }
                    work(host, &cancelled)
                })
            });
            let done = done.map_err(ModelError::from)??;
            Ok(finish(cell, done))
        };
        let (handle, task) = Task::start(&self.engine, None, kind, Box::new(job))?;
        self.track(&task)?;
        Ok(handle)
    }
}

impl Host<'_> {
    /// Opens a file and tells whether it was open before.
    pub(super) fn open_path(
        &mut self,
        path: &std::path::Path,
        secret: Option<Credential>,
    ) -> Result<(u64, bool), Failure> {
        let now = elapsed(self.started);
        let opened = match secret {
            Some(secret) => self.instance.open_protected_file(path, secret, now),
            None => self.instance.open_file(path, now),
        }?;
        let known = matches!(opened, FileOpened::Existing(_));
        Ok((self.issue(opened.key()), known))
    }

    pub(super) fn open_data(
        &mut self,
        data: &[u8],
        secret: Option<Credential>,
    ) -> Result<u64, Failure> {
        let now = elapsed(self.started);
        let key = match secret {
            Some(secret) => self.instance.open_untitled_protected(data, secret, now),
            None => self.instance.open_untitled(data, now),
        };
        Ok(self.issue(key?))
    }

    /// Notes a document that only the result of a task names. One that somebody uses already stays as it is.
    fn offer(&mut self, document: u64, known: bool) {
        match self.offered.get_mut(&document) {
            Some(results) => *results += 1,
            None if !known => drop(self.offered.insert(document, 1)),
            None => {}
        }
    }

    /// A result was given up. The last one closes its document, unless somebody has changed it.
    fn withdraw(&mut self, document: u64) {
        let Some(results) = self.offered.get_mut(&document) else {
            return;
        };
        *results -= 1;
        if *results > 0 {
            return;
        }
        self.offered.remove(&document);
        let closed = self.key(document).and_then(|key| {
            self.instance.close(key)?;
            self.documents.remove(&document);
            self.forget_window(document);
            Ok(())
        });
        if let Err(error) = closed {
            eprintln!("stage=ffi_withdraw document={document} error={error:?}");
        }
    }
}

fn opened(cell: Arc<WorkerCell>, document: u64) -> Outcome {
    Outcome::Opened(Opened {
        cell,
        document,
        taken: false,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_open_file_async(
    worker: eoc_worker,
    options: *const eoc_worker_file_options,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable options and a writable handle.
        let (options, output) = unsafe { (input(options)?, Place::new(task)?) };
        // SAFETY: eoc.h requires the path to stay readable until this call returns.
        let path = PathBuf::from(unsafe { text(options.path, options.path_length)? });
        // SAFETY: eoc.h requires the credential to stay readable until this call returns.
        let secret = credential(unsafe { bytes(options.credential, options.credential_length)? });
        let cell = registry::get::<WorkerCell>(worker)?;
        let open = move |host: &mut Host<'_>, _: &dyn Fn() -> bool| {
            let (document, known) = host.open_path(&path, secret)?;
            host.offer(document, known);
            Ok(document)
        };
        output.write(cell.background(EOC_TASK_OPEN, open, opened)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_open_bytes_async(
    worker: eoc_worker,
    data: *const u8,
    length: u64,
    secret: *const u8,
    secret_length: u64,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires two readable ranges and a writable handle.
        let (data, secret, output) = unsafe {
            (
                bytes(data, length)?,
                bytes(secret, secret_length)?,
                Place::new(task)?,
            )
        };
        let cell = registry::get::<WorkerCell>(worker)?;
        cell.engine.limits.check_input(length)?;
        let (data, secret) = (data.to_vec(), credential(secret));
        let open = move |host: &mut Host<'_>, _: &dyn Fn() -> bool| {
            let document = host.open_data(&data, secret)?;
            host.offer(document, false);
            Ok(document)
        };
        output.write(cell.background(EOC_TASK_OPEN, open, opened)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_save_async(
    worker: eoc_worker,
    document: u64,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable handle.
        let output = unsafe { Place::new(task)? };
        let cell = registry::get::<WorkerCell>(worker)?;
        let save = move |host: &mut Host<'_>, _: &dyn Fn() -> bool| {
            let key = host.key(document)?;
            host.instance.save(key)?;
            host.info(document)
        };
        output.write(cell.background(EOC_TASK_SAVE, save, |_, info| {
            Outcome::Revision(info.revision, 0)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_save_as_async(
    worker: eoc_worker,
    document: u64,
    path: *const c_char,
    length: u64,
    replace: u32,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable path and a writable handle.
        let (path, output) = unsafe { (text(path, length)?, Place::new(task)?) };
        if replace > 1 {
            return Err(Failure::argument("worker.replace"));
        }
        let path = PathBuf::from(path);
        let cell = registry::get::<WorkerCell>(worker)?;
        let save = move |host: &mut Host<'_>, _: &dyn Fn() -> bool| {
            host.save_as(document, &path, replace == 1)?;
            host.info(document)
        };
        output.write(cell.background(EOC_TASK_SAVE, save, |_, info| {
            Outcome::Revision(info.revision, 0)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_encode_async(
    worker: eoc_worker,
    document: u64,
    expected: *const eoc_revision,
    task: *mut eoc_task,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable revision and a writable handle.
        let (expected, output) = unsafe { (value(expected)?, Place::new(task)?) };
        let cell = registry::get::<WorkerCell>(worker)?;
        let encode = move |host: &mut Host<'_>, _: &dyn Fn() -> bool| {
            let key = host.key(document)?;
            Ok(host.instance.encode(key, expected.revision)?)
        };
        output.write(cell.background(EOC_TASK_SAVE, encode, |_, bytes| Outcome::Bytes(bytes))?);
        Ok(())
    })
}
