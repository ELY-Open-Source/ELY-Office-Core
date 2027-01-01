//! Pages as an editing view shows them, drawn by the painters that also export them.

use eoc_doc::OutputPage;
use eoc_model::{SlideId, Snapshot};
use eoc_render::ImagePage;
use eoc_text::{FontIssue, Fonts};

use crate::PrintJob;
use crate::image::{PageError, Resolution, document};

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
    document::render(&job, page, window, background, cancelled)
}

/// Draws a whole slide with opaque pixels. Its size is the slide's at this scale, in whole pixels.
pub fn slide(
    snapshot: &Snapshot,
    slide: SlideId,
    fonts: &mut Fonts,
    scale: f64,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<(ImagePage, Vec<FontIssue>), PageError> {
    let resolution = Resolution::of_scale(scale).ok_or(PageError::InvalidResolution)?;
    Ok(crate::show::view(
        snapshot, slide, fonts, resolution, cancelled,
    )?)
}
