//! Static slide output. The caller supplies the range in display order.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::image::{Format, LIMIT, PageError, PageImage, PixelLayout, Resolution};
use crate::{PdfError, PdfFile, PdfOptions};
use eoc_model::memory::{MemoryError, Room, collect, on_behalf};
use eoc_model::{
    CommentTarget, Diagnostic, DiagnosticKind, Impact, Model, ModelError, ObjectId, SlideId,
    SlideRect, SlideSize, Snapshot,
};
use eoc_render::{ImagePage, RenderError};
use eoc_text::{FontIssue, Fonts, LayoutError, LineBox, TextStyle};

mod bitmap;
mod frame;
pub use frame::{Entrance, FrameError};
pub(crate) mod gradient;
mod layout;
pub(crate) mod scene;
pub(crate) mod structured;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    AcrossThenDown,
    DownThenAcross,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Slides,
    Notes,
    Handouts {
        per_page: u8,
        order: Order,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Master {
    pub paper: SlideSize,
    /// Top, right, bottom and left margins.
    pub margins_emu: [u64; 4],
    pub gap_emu: u64,
    pub background: Option<[u8; 3]>,
    pub header: String,
    pub footer: String,
    pub number_pages: bool,
    pub text: TextStyle,
    pub color: [u8; 3],
}

impl Default for Master {
    fn default() -> Self {
        Self {
            paper: SlideSize {
                width_emu: 7_560_000,
                height_emu: 10_692_000,
            },
            margins_emu: [360_000; 4],
            gap_emu: 180_000,
            background: None,
            header: String::new(),
            footer: String::new(),
            number_pages: false,
            text: TextStyle::default(),
            color: [0; 3],
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub mode: Mode,
    pub hidden: bool,
    pub comments: bool,
    /// Begin a new physical handout sheet before the specified slide.
    pub break_before: BTreeSet<SlideId>,
    /// Replace the entire notes or handout master, including deliberately blank fields.
    pub override_master: bool,
    pub master: Master,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Model(ModelError),
    Render(RenderError),
    Text(LayoutError),
    Pdf(PdfError),
    MissingSize,
    EmptyRange,
    InvalidRange,
    InvalidLayout,
    InvalidResolution,
    UnsupportedSlide(SlideId),
    UnsupportedObject(ObjectId),
    MissingPoster(ObjectId),
    TextOverflow(ObjectId),
    MissingGlyph,
    Limit,
    Memory(MemoryError),
    Cancelled,
}

impl From<MemoryError> for Error {
    fn from(value: MemoryError) -> Self {
        Self::Memory(value)
    }
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        Self::Model(value)
    }
}

impl From<LayoutError> for Error {
    fn from(value: LayoutError) -> Self {
        Self::Text(value)
    }
}

impl From<RenderError> for Error {
    fn from(value: RenderError) -> Self {
        match value {
            RenderError::Memory(error) => Self::Memory(error),
            _ => Self::Render(value),
        }
    }
}

impl From<PdfError> for Error {
    fn from(value: PdfError) -> Self {
        match value {
            PdfError::Cancelled => Self::Cancelled,
            PdfError::ResourceLimit => Self::Limit,
            _ => Self::Pdf(value),
        }
    }
}

type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub slide: SlideId,
    pub bounds: SlideRect,
}

pub struct Page {
    pub size: SlideSize,
    pub slides: Vec<Placement>,
    pub continuation: Option<SlideId>,
    pub(crate) background: Option<[u8; 3]>,
    pub(crate) header: Vec<Line>,
    pub(crate) annotations: BTreeMap<SlideId, Vec<Line>>,
    pub(crate) footer: Vec<Line>,
}

pub(crate) struct Line {
    pub text: Arc<str>,
    pub line: LineBox,
    pub x: i64,
    pub baseline: i64,
    pub color: [u8; 3],
}

pub struct Output<'a> {
    pub(crate) snapshot: &'a Snapshot,
    pub(crate) fonts: &'a mut Fonts,
    pub(crate) size: SlideSize,
    pub(crate) scenes: BTreeMap<SlideId, scene::Scene>,
    pub(crate) pages: Vec<Page>,
    issues: Vec<FontIssue>,
}

/// Text with settings that are not read still shows all its words, and an effect that cannot be
/// played leaves nothing out of a still page. `Output::unfinished` names both.
fn shown(issue: &Diagnostic) -> bool {
    issue.impact == Impact::LayoutMayDiffer || issue.effect.is_some()
}

/// Nothing that this output prints is missing.
fn complete(issue: &Diagnostic, options: &Options) -> bool {
    match issue.impact {
        Impact::NotOnSlide => true,
        Impact::NotesIncomplete => !options.comments && options.mode != Mode::Notes,
        _ => shown(issue),
    }
}

fn checkpoint(cancelled: &mut dyn FnMut() -> bool) -> Result<()> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    eoc_model::tasks::checkpoint().map_err(|error| match error {
        ModelError::Cancelled => Error::Cancelled,
        other => Error::Model(other),
    })
}

fn charge(left: &mut usize, bytes: usize) -> Result<()> {
    *left = left.checked_sub(bytes).ok_or(Error::Limit)?;
    Ok(())
}

fn selected(model: &Model, slides: &[SlideId], options: &Options) -> Result<Vec<SlideId>> {
    if slides.len() > model.slides().len() {
        return Err(Error::InvalidRange);
    }
    let mut seen = BTreeSet::new();
    let mut pages = Vec::new();
    for &id in slides {
        let hidden = model.slide_hidden(id)?;
        if !seen.insert(id) {
            return Err(Error::InvalidRange);
        }
        if options.hidden || !hidden {
            pages.push(id);
        }
    }
    if pages.is_empty() {
        return Err(Error::EmptyRange);
    }
    if !options.break_before.is_subset(&seen) {
        return Err(Error::InvalidRange);
    }
    Ok(pages)
}

/// One whole slide for an editing view, premultiplied. Text that leaves its box is shown.
pub(crate) fn view(
    snapshot: &Snapshot,
    slide: SlideId,
    fonts: &mut Fonts,
    resolution: Resolution,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<(ImagePage, Vec<FontIssue>)> {
    let model = snapshot.model();
    let size = model.slide_size().ok_or(Error::MissingSize)?;
    let layers = model.slide_layers(slide)?;
    let (mut issues, mut remaining) = (Vec::new(), LIMIT);
    let scene = scene::read(
        snapshot,
        slide,
        false,
        &layers,
        fonts,
        &mut issues,
        &mut remaining,
        cancelled,
    )?;
    let [width, height] =
        [size.width_emu, size.height_emu].map(|side| resolution.pixels(side).unwrap_or(u32::MAX));
    let count = u64::from(width) * u64::from(height);
    if count == 0 {
        return Err(Error::InvalidResolution);
    }
    if count > (LIMIT / 4) as u64 {
        return Err(Error::Limit);
    }
    let mut image = ImagePage {
        width,
        height,
        rgba: bitmap::plain(count as usize, [255; 4], cancelled)?,
    };
    let whole = bitmap::Scenery {
        snapshot,
        size,
        background: scene.background.as_ref(),
        fields: &scene.fields,
        roots: &scene.roots,
        items: &scene.items,
    };
    let bounds = SlideRect {
        left_emu: 0,
        top_emu: 0,
        width_emu: size.width_emu,
        height_emu: size.height_emu,
    };
    bitmap::scenery(&whole, fonts, &mut image, bounds, resolution, cancelled)?;
    Ok((image, issues))
}

impl<'a> Output<'a> {
    pub fn new(
        snapshot: &'a Snapshot,
        slides: &[SlideId],
        fonts: &'a mut Fonts,
        options: &Options,
    ) -> Result<Self> {
        Self::new_until(snapshot, slides, fonts, options, &mut || false)
    }

    pub fn new_until(
        snapshot: &'a Snapshot,
        slides: &[SlideId],
        fonts: &'a mut Fonts,
        options: &Options,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self> {
        checkpoint(cancelled)?;
        let model = snapshot.model();
        model.check_complete()?;
        let selected = selected(model, slides, options)?;
        let size = model.slide_size().ok_or(Error::MissingSize)?;
        layout::validate(size, options)?;
        let mut remaining = LIMIT;
        let layers = model.slide_layers_by_page()?;
        let mut scenes = BTreeMap::new();
        let mut issues = Vec::new();
        for &slide in &selected {
            checkpoint(cancelled)?;
            if !layout::renders_slide(model, slide, options)? {
                continue;
            }
            let objects = layers.get(&slide).ok_or(Error::UnsupportedSlide(slide))?;
            let scene = scene::read(
                snapshot,
                slide,
                true,
                objects,
                fonts,
                &mut issues,
                &mut remaining,
                cancelled,
            )?;
            scenes.insert(slide, scene);
        }
        for issue in model
            .diagnostics()
            .filter(|d| d.kind == DiagnosticKind::UnsupportedObject && !complete(d, options))
        {
            if let Some(object) = issue.location.object() {
                if model
                    .slide_of(object)?
                    .is_some_and(|id| scenes.contains_key(&id))
                    && model.slide_object_visible(object)?
                {
                    return Err(Error::UnsupportedObject(object));
                }
            } else if let Some(id) = issue.source_slide
                && scenes.contains_key(&id)
            {
                return Err(Error::UnsupportedSlide(id));
            }
        }
        let mut comments = BTreeMap::<SlideId, Vec<&str>>::new();
        if options.comments {
            let wanted: BTreeSet<_> = selected.iter().copied().collect();
            for (id, comment) in model.comments() {
                if let CommentTarget::Slide { slide, .. } = comment.target
                    && wanted.contains(&slide)
                {
                    checkpoint(cancelled)?;
                    let entries = comments.entry(slide).or_default();
                    entries.extend([comment.author.as_str(), comment.text.as_str()]);
                    for reply in &model.comment_thread(id)?.replies {
                        entries.extend([reply.author.as_str(), reply.text.as_str()]);
                    }
                }
            }
        }
        let pages = layout::Plan {
            options,
            fonts,
            size,
            issues: &mut issues,
            remaining: &mut remaining,
            cancelled,
        }
        .build(model, &selected, comments)?;
        checkpoint(cancelled)?;
        Ok(Self {
            snapshot,
            fonts,
            size,
            scenes,
            pages,
            issues,
        })
    }

    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    /// Every shaped line on one sheet with its paint origin inside its own box.
    pub(crate) fn visit_lines(&self, page: &Page, visit: &mut dyn FnMut(&LineBox, i64, i64)) {
        let mut lines = |items: &[Line]| {
            for item in items {
                visit(&item.line, item.x, item.baseline);
            }
        };
        lines(&page.header);
        for items in page.annotations.values() {
            lines(items);
        }
        lines(&page.footer);
        for scene in page.slides.iter().map(|p| &self.scenes[&p.slide]) {
            for row in scene.fields.iter().flat_map(|field| &field.lines) {
                visit(&row.data.line, row.data.x, row.data.baseline);
            }
            for item in &scene.items {
                match &item.ink {
                    scene::Ink::Text { lines } => {
                        for row in lines {
                            visit(&row.data.line, row.data.x, row.data.baseline);
                        }
                    }
                    scene::Ink::Structured(data) => data.visit_lines(visit),
                    _ => {}
                }
            }
        }
    }

    pub fn snapshot(&self) -> &Snapshot {
        self.snapshot
    }

    /// Text of slides, tables and annotations. Charts are in `chart_issues`.
    pub fn font_issues(&self) -> &[FontIssue] {
        &self.issues
    }

    /// Text boxes whose text leaves the box or the slide. It is drawn as far as the slide goes.
    pub fn overflowing_text(&self) -> impl Iterator<Item = ObjectId> + '_ {
        let scenes = self.scenes.values();
        scenes.flat_map(|scene| scene.overflows.iter().copied())
    }

    /// What the exported slides show, but not with every setting of the file: text with settings
    /// that are not read, and effects that cannot be played.
    pub fn unfinished(&self) -> impl Iterator<Item = &Diagnostic> {
        let model = self.snapshot.model();
        model.diagnostics().filter(move |issue| {
            let object = issue.location.object();
            let slide = object.map_or(issue.source_slide, |id| model.slide_of(id).ok().flatten());
            issue.kind == DiagnosticKind::UnsupportedObject
                && shown(issue)
                && slide.is_some_and(|id| self.scenes.contains_key(&id))
                && object.is_none_or(|id| model.slide_object_visible(id).unwrap_or(true))
        })
    }

    /// Chart labels that miss a font or a character. The issue counts bytes of the label.
    pub fn chart_issues(&self) -> impl Iterator<Item = (ObjectId, &str, &FontIssue)> {
        let items = self.scenes.values().flat_map(|scene| &scene.items);
        let charts = items.filter_map(|item| match &item.ink {
            scene::Ink::Structured(data) => Some((item.id, data.chart()?)),
            _ => None,
        });
        charts.flat_map(|(id, layout)| {
            let issues = layout.font_issues();
            issues.map(move |(label, issue)| (id, label.text.as_str(), issue))
        })
    }

    /// Visible objects with external actions, invalid actions or a jump outside this export.
    pub fn omitted_links(&self) -> impl Iterator<Item = ObjectId> + '_ {
        let suppressed: BTreeSet<_> = self
            .snapshot
            .model()
            .diagnostics()
            .filter(|d| {
                matches!(
                    d.kind,
                    DiagnosticKind::ExternalReference | DiagnosticKind::InvalidAction
                )
            })
            .filter_map(|d| d.location.object())
            .collect();
        self.pages
            .iter()
            .flat_map(|page| &page.slides)
            .flat_map(|p| &self.scenes[&p.slide].items)
            .filter(move |item| {
                suppressed.contains(&item.id)
                    || item.link.is_some_and(|id| !self.scenes.contains_key(&id))
            })
            .map(|item| item.id)
    }

    pub fn pdf(&self, cancelled: &mut dyn FnMut() -> bool) -> Result<Vec<u8>> {
        Ok(self.pdf_with(&PdfOptions::default(), cancelled)?.bytes)
    }

    /// The report lists what is still missing for assistive technology.
    pub fn pdf_with(
        &self,
        options: &PdfOptions,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<PdfFile> {
        Ok(crate::pdf::show::encode(self, options, cancelled)?)
    }

    /// Zero-based physical page index. Background and output use straight sRGB RGBA8.
    pub fn image(
        &mut self,
        index: usize,
        dpi: u32,
        background: [u8; 4],
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ImagePage> {
        let resolution = Resolution::dpi(dpi).ok_or(Error::InvalidResolution)?;
        self.render(index, resolution, background, cancelled)
    }

    pub(crate) fn render(
        &mut self,
        index: usize,
        resolution: Resolution,
        background: [u8; 4],
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ImagePage> {
        bitmap::render(self, index, resolution, background, cancelled)
    }

    /// Drop unselected pages together with the slides only they show.
    pub(crate) fn retain(&mut self, picks: &[usize]) {
        let mut index = 0;
        let mut kept = picks.iter().copied().peekable();
        self.pages.retain(|_| {
            index += 1;
            kept.next_if_eq(&(index - 1)).is_some()
        });
        let placed: BTreeSet<_> = self
            .pages
            .iter()
            .flat_map(|page| &page.slides)
            .map(|p| p.slide)
            .collect();
        self.scenes.retain(|id, _| placed.contains(id));
    }

    pub fn png(
        &mut self,
        index: usize,
        dpi: u32,
        background: [u8; 4],
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Vec<u8>> {
        let scope = self.snapshot.scope();
        let (page, claims) = on_behalf(scope.as_ref(), || {
            collect(|| self.image(index, dpi, background, cancelled))
        });
        let ImagePage {
            width,
            height,
            rgba,
        } = page?;
        let page = PageImage {
            width,
            height,
            dpi,
            background,
            layout: PixelLayout::Rgba,
            pixels: rgba,
            room: Room::from(claims),
        };
        let mut data = Vec::new();
        page.encode(Format::Png, &mut data, cancelled)
            .map_err(|error| match error {
                PageError::Cancelled => Error::Cancelled,
                _ => Error::Limit,
            })?;
        Ok(data)
    }
}
