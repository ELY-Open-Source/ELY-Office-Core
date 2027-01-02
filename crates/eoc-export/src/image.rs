//! Page images. Every surface renders the pages already fixed by layout, at any resolution.
pub(crate) mod document;
mod encode;
pub(crate) use document::snap;

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

use eoc_model::memory::{MemoryError, Room, Scope, collect, on_behalf};
use eoc_model::{Diagnostic, ObjectId, UnreadContent, Version};
use eoc_render::{ImagePage, Medium, RenderError};
use eoc_text::Fonts;

use crate::embedding::{NamedFont, Rounds, Trace};
use crate::print::PrintError;
use crate::screen::Window;
use crate::sheet::{SheetError, SheetPages};
use crate::{
    DocumentOutput, OutputError, PageSelection, PdfError, PdfFile, PdfOptions, PrintJob, show,
};

pub(crate) const LIMIT: usize = 256 * 1024 * 1024;
pub(crate) const INCH: u64 = 914_400;

#[derive(Debug)]
pub enum PageError {
    Output(OutputError),
    Sheet(SheetError),
    Show(show::Error),
    Pdf(PdfError),
    /// These fonts forbid embedding, and no other font has all of their characters.
    NoReplacement(Vec<NamedFont>),
    Render(RenderError),
    Print(PrintError),
    /// Content on this one-based physical page that has no faithful image.
    Object {
        physical: u32,
        object: ObjectId,
        source: Option<RenderError>,
    },
    InvalidPage,
    InvalidResolution,
    InvalidQuality,
    /// The format has no alpha channel for the requested background.
    Transparency,
    Limit,
    Memory(MemoryError),
    Cancelled,
    Io(std::io::Error),
}

impl From<MemoryError> for PageError {
    fn from(error: MemoryError) -> Self {
        Self::Memory(error)
    }
}

impl From<OutputError> for PageError {
    fn from(error: OutputError) -> Self {
        Self::Output(error)
    }
}

impl From<SheetError> for PageError {
    fn from(error: SheetError) -> Self {
        match error {
            SheetError::Cancelled => Self::Cancelled,
            SheetError::Limit => Self::Limit,
            _ => Self::Sheet(error),
        }
    }
}

impl From<show::Error> for PageError {
    fn from(error: show::Error) -> Self {
        match error {
            show::Error::Cancelled => Self::Cancelled,
            show::Error::Limit => Self::Limit,
            show::Error::Memory(error) => Self::Memory(error),
            show::Error::InvalidResolution => Self::InvalidResolution,
            _ => Self::Show(error),
        }
    }
}

impl From<PdfError> for PageError {
    fn from(error: PdfError) -> Self {
        match error {
            PdfError::Cancelled => Self::Cancelled,
            PdfError::ResourceLimit => Self::Limit,
            _ => Self::Pdf(error),
        }
    }
}

impl From<RenderError> for PageError {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::ResourceLimit => Self::Limit,
            RenderError::Memory(error) => Self::Memory(error),
            _ => Self::Render(error),
        }
    }
}

pub(crate) type Result<T> = std::result::Result<T, PageError>;

pub(crate) fn checkpoint(cancelled: &mut dyn FnMut() -> bool) -> Result<()> {
    if cancelled() {
        Err(PageError::Cancelled)
    } else {
        Ok(())
    }
}

/// Thousandths of a dot per inch, so a scaled print keeps the page geometry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Resolution(u64);

impl Resolution {
    pub fn dpi(dpi: u32) -> Option<Self> {
        (dpi != 0).then_some(Self(u64::from(dpi) * 1000))
    }

    pub fn of_scale(scale: f64) -> Option<Self> {
        let value = (scale * (INCH * 1000) as f64).round();
        (1. ..=1e15).contains(&value).then_some(Self(value as u64))
    }

    /// Rounds down, so a page fitted to an area never exceeds it.
    pub fn scaled(self, scale: f64) -> Option<Self> {
        let value = (self.0 as f64 * scale).floor();
        (1. ..=1e15).contains(&value).then_some(Self(value as u64))
    }

    pub fn pixels(self, emu: u64) -> Option<u32> {
        let unit = u128::from(INCH) * 1000;
        u32::try_from((u128::from(emu) * u128::from(self.0) + unit / 2) / unit).ok()
    }

    /// Device pixels per EMU.
    pub fn scale(self) -> f64 {
        self.0 as f64 / (INCH * 1000) as f64
    }

    pub fn page(self, [width, height]: [u64; 2]) -> Result<(u32, u32)> {
        let width = self.pixels(width).ok_or(PageError::Limit)?;
        let height = self.pixels(height).ok_or(PageError::Limit)?;
        if width == 0 || height == 0 {
            return Err(PageError::InvalidResolution);
        }
        if u64::from(width) * u64::from(height) > (LIMIT / 4) as u64 {
            return Err(PageError::Limit);
        }
        Ok((width, height))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorMode {
    #[default]
    Color,
    Grayscale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageOptions {
    pub dpi: u32,
    /// Straight sRGB RGBA8 behind the page's own content.
    pub background: [u8; 4],
    pub color: ColorMode,
}

impl Default for ImageOptions {
    fn default() -> Self {
        Self {
            dpi: 150,
            background: [255; 4],
            color: ColorMode::Color,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    /// Quality from 1 to 100. Requires an opaque background.
    Jpeg(u8),
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg(_) => "jpg",
        }
    }

    pub fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg(_) => "image/jpeg",
        }
    }
}

/// Eight bits per channel in memory order. Alpha is never premultiplied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelLayout {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
}

impl PixelLayout {
    pub fn channels(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::GrayAlpha => 2,
            Self::Rgb => 3,
            Self::Rgba => 4,
        }
    }

    pub fn has_alpha(self) -> bool {
        matches!(self, Self::GrayAlpha | Self::Rgba)
    }
}

/// Every channel uses the sRGB transfer curve. Gray holds the relative luminance of the sRGB color.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageImage {
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub background: [u8; 4],
    pub layout: PixelLayout,
    /// Rows from the top without padding.
    pub pixels: Vec<u8>,
    /// The charge for the pixels. The default is for pixels that the caller owns.
    pub room: Room,
}

impl PageImage {
    pub const COLOR_SPACE: &'static str = "sRGB";

    pub fn stride(&self) -> usize {
        self.width as usize * self.layout.channels()
    }

    /// On an error the stream ends before the format's end marker.
    pub fn encode(
        &self,
        format: Format,
        out: &mut dyn Write,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<()> {
        encode::write(self, format, out, cancelled)
    }

    pub(crate) fn new(
        page: ImagePage,
        options: &ImageOptions,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self> {
        let alpha = options.background[3] != 255;
        let layout = match (options.color, alpha) {
            (ColorMode::Color, false) => PixelLayout::Rgb,
            (ColorMode::Color, true) => PixelLayout::Rgba,
            (ColorMode::Grayscale, false) => PixelLayout::Gray,
            (ColorMode::Grayscale, true) => PixelLayout::GrayAlpha,
        };
        let ImagePage {
            width,
            height,
            mut rgba,
        } = page;
        if layout != PixelLayout::Rgba {
            compact(&mut rgba, layout, cancelled)?;
        }
        Ok(Self {
            width,
            height,
            dpi: options.dpi,
            background: options.background,
            layout,
            pixels: rgba,
            room: Room::default(),
        })
    }
}

// Each packed pixel is written at or before the pixel it came from.
fn compact(
    data: &mut Vec<u8>,
    layout: PixelLayout,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let count = data.len() / 4;
    let channels = layout.channels();
    let gray = Luminance::new();
    for i in 0..count {
        if i.is_multiple_of(1_048_576) {
            checkpoint(cancelled)?;
        }
        let [r, g, b, a] = [
            data[i * 4],
            data[i * 4 + 1],
            data[i * 4 + 2],
            data[i * 4 + 3],
        ];
        let y = gray.of([r, g, b]);
        let pixel = match layout {
            PixelLayout::Gray | PixelLayout::GrayAlpha => [y, a, 0, 0],
            PixelLayout::Rgb | PixelLayout::Rgba => [r, g, b, a],
        };
        data[i * channels..(i + 1) * channels].copy_from_slice(&pixel[..channels]);
    }
    data.truncate(count * channels);
    data.shrink_to_fit();
    Ok(())
}

/// IEC 61966-2-1 relative luminance, re-encoded with the same transfer curve.
pub(crate) struct Luminance {
    linear: [f32; 256],
    encoded: Vec<u8>,
}

impl Luminance {
    const STEPS: usize = 1 << 14;

    pub fn new() -> Self {
        let linear = std::array::from_fn(|i| {
            let v = i as f32 / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        });
        let encoded = (0..=Self::STEPS)
            .map(|i| {
                let v = i as f32 / Self::STEPS as f32;
                let s = if v <= 0.003_130_8 {
                    v * 12.92
                } else {
                    1.055 * v.powf(1. / 2.4) - 0.055
                };
                (s * 255.).round() as u8
            })
            .collect();
        Self { linear, encoded }
    }

    pub fn of(&self, [r, g, b]: [u8; 3]) -> u8 {
        if r == g && g == b {
            return r;
        }
        let [r, g, b] = [r, g, b].map(|v| self.linear[usize::from(v)]);
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        self.encoded[((y * Self::STEPS as f32).round() as usize).min(Self::STEPS)]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageInfo {
    /// One-based page of the whole output, before any selection.
    pub physical: u32,
    pub width_emu: u64,
    pub height_emu: u64,
}

struct Slides<'a> {
    output: show::Output<'a>,
    physical: Vec<u32>,
}

enum Source<'a> {
    Document(PrintJob<'a>),
    Sheets(Box<SheetPages<'a>>),
    Slides(Box<Slides<'a>>),
}

/// Selected pages of one snapshot. Preview, image, print and PDF all read these same pages.
pub struct PageSet<'a> {
    id: u64,
    source: Source<'a>,
}

static NEXT: AtomicU64 = AtomicU64::new(1);

impl<'a> PageSet<'a> {
    fn new(source: Source<'a>) -> Result<Self> {
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| PageError::Limit)?;
        Ok(Self { id, source })
    }

    pub fn document(output: &'a DocumentOutput<'_>, selection: &PageSelection) -> Result<Self> {
        Self::new(Source::Document(output.select(selection)?))
    }

    pub fn sheets(pages: SheetPages<'a>) -> Result<Self> {
        Self::new(Source::Sheets(Box::new(pages)))
    }

    pub fn slides(mut output: show::Output<'a>, selection: &PageSelection) -> Result<Self> {
        let total = u32::try_from(output.pages().len()).map_err(|_| PageError::Limit)?;
        let picks = selection.indices((1..=total).collect::<Vec<_>>().into_iter())?;
        output.retain(&picks);
        let physical = picks.into_iter().map(|i| i as u32 + 1).collect();
        Self::new(Source::Slides(Box::new(Slides { output, physical })))
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    pub(crate) fn scope(&self) -> Option<Scope> {
        match &self.source {
            Source::Document(job) => job.snapshot().scope(),
            Source::Sheets(pages) => pages.scope().cloned(),
            Source::Slides(pages) => pages.output.snapshot().scope(),
        }
    }

    pub fn version(&self) -> Version {
        match &self.source {
            Source::Document(job) => job.snapshot().version(),
            Source::Sheets(pages) => pages.version(),
            Source::Slides(pages) => pages.output.snapshot().version(),
        }
    }

    /// Document text that the selection allowed to be cut off, with its page.
    pub fn clipped(&self) -> impl Iterator<Item = (u32, &eoc_doc::BodyOverflow)> {
        let document = match &self.source {
            Source::Document(job) => Some(job),
            Source::Sheets(_) | Source::Slides(_) => None,
        };
        document.into_iter().flat_map(|job| job.clipped())
    }

    /// Document content that the selection allowed to be left out.
    pub fn unread(&self) -> &[UnreadContent] {
        match &self.source {
            Source::Document(job) => job.unread(),
            Source::Sheets(_) | Source::Slides(_) => &[],
        }
    }

    /// What the selected pages show without some settings of the file. Worksheets list theirs apart.
    pub fn unfinished(&self) -> Vec<Diagnostic> {
        match &self.source {
            Source::Document(job) => job.unfinished(),
            Source::Slides(pages) => pages.output.unfinished().cloned().collect(),
            Source::Sheets(_) => Vec::new(),
        }
    }

    pub fn pages(&self) -> Vec<PageInfo> {
        match &self.source {
            Source::Document(job) => job
                .pages()
                .iter()
                .map(|page| PageInfo {
                    physical: page.physical,
                    width_emu: page.width as u64,
                    height_emu: page.height as u64,
                })
                .collect(),
            Source::Sheets(pages) => pages
                .pages()
                .iter()
                .map(|page| PageInfo {
                    physical: page.physical,
                    width_emu: page.width,
                    height_emu: page.height,
                })
                .collect(),
            Source::Slides(pages) => pages
                .output
                .pages()
                .iter()
                .zip(&pages.physical)
                .map(|(page, &physical)| PageInfo {
                    physical,
                    width_emu: page.size.width_emu,
                    height_emu: page.size.height_emu,
                })
                .collect(),
        }
    }

    pub(crate) fn rgba(
        &mut self,
        index: usize,
        resolution: Resolution,
        background: [u8; 4],
        printed: bool,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ImagePage> {
        checkpoint(cancelled)?;
        let medium = match &self.source {
            _ if printed => Medium::Paper,
            Source::Document(_) => Medium::DocumentWindow,
            Source::Sheets(_) => Medium::Window,
            Source::Slides(_) => Medium::PictureFile,
        };
        match &mut self.source {
            Source::Document(job) => {
                let page = job.pages().get(index).ok_or(PageError::InvalidPage)?;
                let size = [page.width, page.height].map(|v| u64::try_from(v).unwrap_or(0));
                let (width, height) = resolution.page(size)?;
                let window = Window {
                    origin: [0; 2],
                    width,
                    height,
                    scale: resolution.scale(),
                };
                document::render(job, page, &window, (background, medium), cancelled)
            }
            Source::Sheets(pages) => {
                pages.render(index, resolution, (background, medium), cancelled)
            }
            Source::Slides(pages) => {
                if index >= pages.physical.len() {
                    return Err(PageError::InvalidPage);
                }
                Ok(pages
                    .output
                    .render(index, resolution, (background, medium), cancelled)?)
            }
        }
    }

    /// Zero-based position among the selected pages.
    pub fn image(
        &mut self,
        index: usize,
        options: &ImageOptions,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<PageImage> {
        let resolution = Resolution::dpi(options.dpi).ok_or(PageError::InvalidResolution)?;
        let scope = self.scope();
        on_behalf(scope.as_ref(), || {
            let (page, claims) =
                collect(|| self.rgba(index, resolution, options.background, false, cancelled));
            let page = page.inspect_err(|error| {
                eprintln!(
                    "stage=page_image version={:?} page={index} dpi={} code={error:?}",
                    self.version(),
                    options.dpi
                );
            })?;
            let mut image = PageImage::new(page, options, cancelled)?;
            image.room = Room::from(claims);
            image.room.0.shrink(image.pixels.capacity() as u64);
            Ok(image)
        })
    }

    fn fonts(&self) -> &Fonts {
        match &self.source {
            Source::Document(job) => job.fonts(),
            Source::Slides(pages) => pages.output.fonts,
            Source::Sheets(pages) => pages.fonts(),
        }
    }

    /// One attempt of `embed`. A text document brings the trace of all its pages.
    pub(crate) fn embedded(
        &self,
        options: &PdfOptions,
        rounds: &mut Rounds,
        document: Option<Trace>,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Option<PdfFile>> {
        let (uses, result) = match &self.source {
            Source::Document(job) => job.encoded(options, cancelled),
            Source::Slides(pages) => {
                let (mut uses, result) = pages.output.encoded(options, cancelled);
                uses.renumber(&pages.physical);
                (uses, result)
            }
            Source::Sheets(pages) => pages.encoded(options, cancelled),
        };
        let trace = match &self.source {
            Source::Document(_) => document.unwrap_or_default(),
            Source::Slides(pages) => Trace::slides(&pages.output, |index| pages.physical[index]),
            Source::Sheets(pages) => Trace::sheets(pages),
        };
        rounds.file(self.fonts(), trace, uses, result)
    }

    /// Refuses fonts that forbid embedding. `batch::run` and `with_embeddable_fonts` replace them.
    pub fn pdf(&self, cancelled: &mut dyn FnMut() -> bool) -> Result<Vec<u8>> {
        match &self.source {
            Source::Document(job) => Ok(job.pdf(cancelled)?),
            Source::Slides(pages) => Ok(pages.output.pdf(cancelled)?),
            Source::Sheets(pages) => Ok(pages.pdf(cancelled)?),
        }
    }
}
