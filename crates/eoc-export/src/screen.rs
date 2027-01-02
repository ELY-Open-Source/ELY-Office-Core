//! Pages as an editing view shows them, drawn by the painters that also export them.

use std::collections::BTreeSet;

use eoc_doc::OutputPage;
use eoc_model::{ObjectId, SlideId, Snapshot};
use eoc_render::{DeviceRect, DisplayList, ImagePage, Medium};
use eoc_text::{FontEnvironment, FontIssue, Fonts};

use crate::PrintJob;
use crate::image::{PageError, Resolution, document};
use crate::show::View;

/// The part of a page that a view shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    /// Device pixels from the page's top left corner to the window's. Negative ones show paper's surroundings.
    pub origin: [i64; 2],
    pub width: u32,
    pub height: u32,
    /// Device pixels per EMU.
    pub scale: f64,
}

/// Draws a confirmed page of an unfinished layout. Overflowing text is shown, not refused.
/// Content that could not be read appears as a grey frame.
pub fn page(
    snapshot: &Snapshot,
    fonts: &Fonts,
    page: &OutputPage,
    window: &Window,
    background: [u8; 4],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<ImagePage, PageError> {
    if window.width == 0 || window.height == 0 || !(window.scale > 0. && window.scale.is_finite()) {
        return Err(PageError::InvalidResolution);
    }
    let job = PrintJob {
        snapshot,
        fonts,
        pages: vec![page],
        unread: Vec::new(),
        marks: true,
    };
    let medium = Medium::DocumentWindow;
    document::render(&job, page, window, (background, medium), cancelled)
}

/// A whole slide with opaque pixels. Its size is the slide's at this scale, in whole pixels.
pub struct Stage {
    snapshot: Snapshot,
    slide: SlideId,
    scale: f64,
    fonts: FontEnvironment,
    view: View,
}

impl Stage {
    /// Draws a slide. `last` is an earlier picture with every object that can look different since
    /// then. The result equals a new picture.
    pub fn new(
        snapshot: &Snapshot,
        slide: SlideId,
        fonts: &mut Fonts,
        scale: f64,
        last: Option<(Self, BTreeSet<ObjectId>)>,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self, PageError> {
        let resolution = Resolution::of_scale(scale).ok_or(PageError::InvalidResolution)?;
        let environment = fonts.environment();
        let (old, changed) = last.unzip();
        let old = old.filter(|old| {
            (old.slide, old.scale) == (slide, scale)
                && old.snapshot.model().slide_size() == snapshot.model().slide_size()
                && old.fonts == environment
        });
        let changed = changed.unwrap_or_default();
        let last = old.map(|old| (old.view, &changed));
        let view = View::new(snapshot, slide, fonts, resolution, last, cancelled)?;
        Ok(Self {
            snapshot: snapshot.clone(),
            slide,
            scale,
            fonts: environment,
            view,
        })
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn image(&self) -> &ImagePage {
        &self.view.image
    }

    pub fn into_image(self) -> ImagePage {
        self.view.image
    }

    pub fn issues(&self) -> &[FontIssue] {
        &self.view.issues
    }

    /// The part that was drawn. The rest was taken over from the picture before.
    pub fn drawn(&self) -> Option<DeviceRect> {
        self.view.drawn
    }

    /// How many objects were taken over from the picture before.
    pub fn reused(&self) -> usize {
        self.view.lists.iter().map(DisplayList::reused).sum()
    }
}
