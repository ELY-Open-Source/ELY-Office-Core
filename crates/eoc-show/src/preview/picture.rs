use eoc_model::tasks::{self, Queue, Scheduler, Task, TaskError, TaskSpec};
use eoc_model::{SlideId, Snapshot};

use super::Error;
use crate::timeline::{self, Frame, Timeline};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureError {
    Cancelled,
    Timeline(timeline::Error),
    Paint(Error),
}

impl From<timeline::Error> for PictureError {
    fn from(error: timeline::Error) -> Self {
        match error {
            timeline::Error::Cancelled => Self::Cancelled,
            error => Self::Timeline(error),
        }
    }
}

impl From<Error> for PictureError {
    fn from(error: Error) -> Self {
        match error {
            Error::Cancelled => Self::Cancelled,
            error => Self::Paint(error),
        }
    }
}

type Result<T> = std::result::Result<T, PictureError>;

/// Which state of a page a silent picture shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// Every object as laid out for editing.
    Thumbnail,
    /// The page just after it is entered, before any click.
    Entry,
}

/// Compute a picture from an immutable snapshot on the session's scheduler.
///
/// It reads neither the document nor a running show, and a frame carries no media command.
/// Dropping the task cancels it without waiting. The painter should poll its callback, which also
/// lets more urgent work run, and return `preview::Error::Cancelled` when it yields true.
pub fn start_picture<T: Send + 'static>(
    scheduler: &Scheduler,
    queue: Queue,
    snapshot: &Snapshot,
    (slide, view): (SlideId, View),
    paint: impl FnOnce(&Snapshot, &Frame, &mut dyn FnMut() -> bool) -> std::result::Result<T, Error>
    + Send
    + 'static,
) -> std::result::Result<Task<T, PictureError>, tasks::Error> {
    let snapshot = snapshot.clone();
    let spec = TaskSpec::new(queue).document(snapshot.version().document);
    scheduler.submit(spec, &[], move |context| {
        let mut cancelled = || context.check::<()>().is_err();
        render(&snapshot, slide, view, paint, &mut cancelled).map_err(|error| match error {
            PictureError::Cancelled => TaskError::Cancelled,
            error => TaskError::Failed(error),
        })
    })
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
