use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::thread;

use eoc_model::{SlideId, Snapshot};

use super::Error;
use crate::timeline::{self, Frame, Timeline};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobError {
    Cancelled,
    Timeline(timeline::Error),
    Paint(Error),
    /// The preview thread could not start or did not deliver.
    Worker,
}

impl From<timeline::Error> for JobError {
    fn from(error: timeline::Error) -> Self {
        match error {
            timeline::Error::Cancelled => Self::Cancelled,
            error => Self::Timeline(error),
        }
    }
}

impl From<Error> for JobError {
    fn from(error: Error) -> Self {
        match error {
            Error::Cancelled => Self::Cancelled,
            error => Self::Paint(error),
        }
    }
}

type Result<T> = std::result::Result<T, JobError>;

/// Which state of a page a silent picture shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Every object as laid out for editing.
    Thumbnail,
    /// The page just after it is entered, before any click.
    Entry,
}

/// A picture computed on its own thread from an immutable snapshot.
///
/// It reads neither the document nor a running show, and a frame carries no media command.
/// Dropping the job cancels it without waiting.
pub struct Job<T> {
    cancel: Arc<AtomicBool>,
    result: Receiver<Result<T>>,
}

impl<T: Send + 'static> Job<T> {
    /// The painter should poll its callback and return `preview::Error::Cancelled` when it yields true.
    pub fn start(
        snapshot: &Snapshot,
        slide: SlideId,
        view: View,
        paint: impl FnOnce(&Snapshot, &Frame, &mut dyn FnMut() -> bool) -> std::result::Result<T, Error>
        + Send
        + 'static,
    ) -> Result<Self> {
        let cancel = Arc::new(AtomicBool::new(false));
        let (send, result) = sync_channel(1);
        let stop = Arc::clone(&cancel);
        let snapshot = snapshot.clone();
        thread::Builder::new()
            .name("eoc-preview".into())
            .spawn(move || {
                let mut cancelled = || stop.load(Ordering::Relaxed);
                let outcome = render(&snapshot, slide, view, paint, &mut cancelled);
                // The receiver is gone once the job has been dropped.
                let _ = send.send(outcome);
            })
            .map_err(|_| JobError::Worker)?;
        Ok(Self { cancel, result })
    }
}

fn render<T>(
    snapshot: &Snapshot,
    slide: SlideId,
    view: View,
    paint: impl FnOnce(&Snapshot, &Frame, &mut dyn FnMut() -> bool) -> std::result::Result<T, Error>,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<T> {
    super::check(cancelled)?;
    let timeline = match view {
        View::Thumbnail => Timeline::still(snapshot, slide)?,
        View::Entry => Timeline::new(snapshot, slide)?,
    };
    let frame = timeline.sample_until(0, &mut || cancelled())?;
    super::check(cancelled)?;
    let picture = paint(snapshot, &frame, cancelled)?;
    super::check(cancelled)?;
    Ok(picture)
}

impl<T> Job<T> {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// None while the picture is still being computed. The result is handed out once.
    pub fn poll(&self) -> Option<Result<T>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(JobError::Worker)),
        }
    }

    pub fn wait(self) -> Result<T> {
        self.result.recv().unwrap_or(Err(JobError::Worker))
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}
