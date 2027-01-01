//! Synchronous, cancellable workbook operations. Observers return true to cancel.

mod model;

use std::cell::Cell;
use std::fs::File;

use eoc_model::{Document, Snapshot, quota};

use crate::{Error, FileFormat, Input, LoadBatch, Package, Parts, Result};

pub(crate) const BLOCK: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StreamPhase {
    #[default]
    Index,
    Decode,
    Model,
    Encode,
    Verify,
}

/// Logical payloads, excluding allocator overhead, ZIP internals, XML trees and the compressed buffers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamPeaks {
    /// Largest package directory, counting slots, UTF-8 names, entry records and archive comment.
    pub index_bytes: usize,
    /// Largest resident uncompressed part payload of a package, including a block in progress.
    pub decoded_bytes: usize,
    /// Sparse cells, formulas, worksheet names, defined names, grid runs and formula groups.
    pub model_bytes: usize,
    /// Bytes in temporary files created by this operation. The in-memory ZIP path creates none.
    pub temporary_bytes: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamProgress {
    pub phase: StreamPhase,
    pub checkpoints: usize,
    /// Uncompressed bytes read from ZIP entries in this operation, excluding cache hits.
    pub read_bytes: usize,
    /// Uncompressed bytes passed to the ZIP writer, excluding verification reads.
    pub written_bytes: usize,
    pub peaks: StreamPeaks,
}

struct Operation {
    observe: Box<dyn FnMut(StreamProgress) -> bool>,
    progress: StreamProgress,
    resident: usize,
    cancelled: bool,
}

thread_local! {
    static CURRENT: Cell<Option<Box<Operation>>> = const { Cell::new(None) };
}

struct Restore(Option<Box<Operation>>);

impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.set(self.0.take());
    }
}

#[inline]
pub(crate) fn active() -> bool {
    let state = CURRENT.take();
    let enabled = state.is_some();
    if enabled {
        CURRENT.set(state);
    }
    enabled
}

/// Slot boundary. Decoding runs inside a shared entry cell, so it must not give up its slot.
pub(crate) fn pause() -> Result<()> {
    eoc_model::tasks::checkpoint().map_err(|error| match error {
        eoc_model::ModelError::Cancelled => Error::Cancelled,
        other => Error::Model(other),
    })
}

fn report(phase: StreamPhase, update: impl FnOnce(&mut Operation)) -> Result<()> {
    // Every step counts against the quotas, also where the slot has to be kept.
    quota::poll()?;
    observe(phase, update)?;
    if phase == StreamPhase::Decode {
        return Ok(());
    }
    pause()
}

fn observe(phase: StreamPhase, update: impl FnOnce(&mut Operation)) -> Result<()> {
    // The callback may itself open a document. It runs outside the interrupted operation.
    let Some(mut state) = CURRENT.take() else {
        return Ok(());
    };
    if !state.cancelled {
        update(&mut state);
        state.progress.phase = phase;
        state.progress.checkpoints += 1;
        state.cancelled = (state.observe)(state.progress);
    }
    let cancelled = state.cancelled;
    CURRENT.set(Some(state));
    if cancelled {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

fn run<T>(
    observe: impl FnMut(StreamProgress) -> bool + 'static,
    operation: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let state = Operation {
        observe: Box::new(observe),
        progress: StreamProgress::default(),
        resident: 0,
        cancelled: false,
    };
    let _restore = Restore(CURRENT.replace(Some(Box::new(state))));
    let result = index(0).and_then(|()| operation());
    // Existing format probes can map errors to a format-specific rejection.
    let operation = CURRENT.take().expect("workbook operation");
    let outcome = if operation.cancelled {
        Err(Error::Cancelled)
    } else {
        result
    };
    let step = operation.progress;
    let peaks = step.peaks;
    eprintln!(
        "stage=workbook_stream phase={:?} checkpoints={} read={} written={} index_peak={} decoded_peak={} model_peak={} temporary_peak={} error={:?}",
        step.phase,
        step.checkpoints,
        step.read_bytes,
        step.written_bytes,
        peaks.index_bytes,
        peaks.decoded_bytes,
        peaks.model_bytes,
        peaks.temporary_bytes,
        outcome.as_ref().err()
    );
    outcome
}

pub(crate) fn checkpoint() -> Result<()> {
    report(StreamPhase::Model, |_| {})
}

pub(crate) fn index(bytes: usize) -> Result<()> {
    report(StreamPhase::Index, |s| {
        s.progress.peaks.index_bytes = bytes.max(s.progress.peaks.index_bytes);
    })
}

pub(crate) fn package(index: usize, loaded: usize) -> Result<()> {
    report(StreamPhase::Index, |s| {
        s.resident = loaded;
        s.progress.peaks.index_bytes = s.progress.peaks.index_bytes.max(index);
        s.progress.peaks.decoded_bytes = s.progress.peaks.decoded_bytes.max(loaded);
    })
}

pub(crate) fn decoded(bytes: usize) -> Result<()> {
    report(StreamPhase::Decode, |s| {
        s.progress.read_bytes += bytes;
        s.resident += bytes;
        s.progress.peaks.decoded_bytes = s.progress.peaks.decoded_bytes.max(s.resident);
    })
}

pub(crate) fn encoded(bytes: usize) -> Result<()> {
    report(StreamPhase::Encode, |s| s.progress.written_bytes += bytes)
}

pub(crate) fn verify() -> Result<()> {
    report(StreamPhase::Verify, |_| {})
}

pub(super) fn stage(parts: &Parts, snapshot: &Snapshot) -> Result<Option<Parts>> {
    if !active() {
        return Ok(None);
    }
    let pending = parts.observe()?;
    model::measure(snapshot.model(), 0)?;
    pending.then(|| parts.isolated()).transpose()
}

impl Package {
    fn workbook_format(&self) -> Result<()> {
        match self.input {
            Input::Document(FileFormat::Xlsx(_) | FileFormat::Ods(_))
            | Input::Template(FileFormat::Xlsx(_) | FileFormat::Ods(_)) => Ok(()),
            _ => Err(Error::Unsupported),
        }
    }

    fn observe_open(
        observe: impl FnMut(StreamProgress) -> bool + 'static,
        open: impl FnOnce() -> Result<(Self, Document)>,
    ) -> Result<(Self, Document)> {
        run(observe, || {
            let (mut package, document) = open()?;
            package.workbook_format()?;
            package.parts.workbook_bytes = Some(model::measure(package.base.model(), 0)?);
            Ok((package, document))
        })
    }

    /// Return true from observe to cancel. No package or document is published on cancellation.
    pub fn open_workbook(
        bytes: &[u8],
        first: Option<usize>,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<(Self, Document)> {
        Self::observe_open(observe, || Self::open_bytes(bytes, None, first))
    }

    /// Uses the same source and cursor checks as open_source.
    pub fn open_workbook_file(
        file: &File,
        credential: Option<&[u8]>,
        first: Option<usize>,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<(Self, Document)> {
        Self::observe_open(observe, || Self::open_source(file, credential, first))
    }

    /// Unpublished cells and lazy ZIP entries belong to the batch until publish_load succeeds.
    pub fn prepare_workbook_load(
        &self,
        units: usize,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<Option<LoadBatch>> {
        self.workbook_format()?;
        run(observe, || {
            if units == 0 {
                return Err(Error::InvalidRange);
            }
            self.parts.observe()?;
            let previous = match self.parts.workbook_bytes {
                Some(n) => n,
                None => model::measure(self.base.model(), 0)?,
            };
            model::publish(previous)?;
            if self.loader.is_none() {
                return Ok(None);
            }
            let mut parts = self.parts.isolated()?;
            let Some(mut batch) = self.prepare_from(units, &parts)? else {
                return Ok(None);
            };
            parts.workbook_bytes = Some(model::measure(&batch.model, previous)?);
            batch.staged = Some(parts);
            Ok(Some(batch))
        })
    }

    /// Cancellation at any checkpoint, including verification, discards the candidate ZIP.
    pub fn encode_workbook(
        &self,
        snapshot: &Snapshot,
        observe: impl FnMut(StreamProgress) -> bool + 'static,
    ) -> Result<Vec<u8>> {
        self.workbook_format()?;
        run(observe, || {
            let bytes = self.encode(snapshot)?;
            verify()?;
            Ok(bytes)
        })
    }
}
