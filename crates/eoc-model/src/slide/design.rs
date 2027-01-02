use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use crate::{
    Alignment, DrawingStyle, EditTarget, Fill, Format, Model, ModelError, Object, ObjectId,
    ParagraphFlow, Shape, SlideId, SlideRect, TextFormat, Theme, ThemeColor, ThemeFont,
    Transaction,
};

mod breaks;
mod cells;
pub use cells::CellText;
mod fit;
mod inheritance;
mod layout;
mod page;
mod paragraphs;
pub use layout::*;
pub(in crate::slide) use paragraphs::keep_shown;

/// Slide text without any size, ECMA-376 Part 1 §21.1.2.3.9, in hundredths of a point.
pub const SLIDE_TEXT_SIZE: u32 = 1_800;

pub(crate) use fit::{FittedText, FoundFits};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideDesign {
    pub themes: BTreeMap<String, Theme>,
    pub masters: BTreeMap<String, SlideMaster>,
    pub layouts: BTreeMap<String, SlideLayout>,
    pub defaults: SlideLayer,
    /// PresentationML: a slide shows a date, footer or number only in a placeholder of its own.
    /// In OpenDocument the master page supplies them.
    pub own_fields: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideMaster {
    pub theme: Option<String>,
    pub layer: SlideLayer,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideLayout {
    pub master: String,
    pub layer: SlideLayer,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageDesign {
    pub layout: Option<String>,
    pub layer: SlideLayer,
    /// A page imported from a presentation with different defaults retains its source layer.
    pub defaults: Option<SlideLayer>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideLayer {
    pub background: Option<SlidePaint>,
    pub text: BoxProperties,
    pub placeholders: BTreeMap<Placeholder, BoxProperties>,
    pub placeholder_frames: BTreeMap<Placeholder, SlideRect>,
    pub placeholder_text: BTreeMap<Placeholder, String>,
    pub placeholder_hidden: BTreeMap<Placeholder, bool>,
    /// Local physical palette and Latin faces. Empty entries keep the inherited definition.
    pub theme_override: Option<Theme>,
    pub theme_fonts: SlideFonts,
    pub color_map: Option<SlideColorMap>,
    pub show_master_shapes: Option<bool>,
    pub show_master_placeholder_animations: Option<bool>,
    pub show_date: Option<bool>,
    pub show_footer: Option<bool>,
    pub show_slide_number: Option<bool>,
    pub show_header: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideFonts {
    pub major: BTreeMap<String, String>,
    pub minor: BTreeMap<String, String>,
}

impl SlideFonts {
    pub fn get(&self, slot: ThemeFont, script: &str) -> Option<&str> {
        let map = match slot {
            ThemeFont::Major => &self.major,
            ThemeFont::Minor => &self.minor,
        };
        map.get(script)
            .map(String::as_str)
            .filter(|name| !name.is_empty())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoxFont {
    Theme(ThemeFont),
    Named(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlideColorMap {
    Master,
    Override(BTreeMap<ThemeColor, ThemeColor>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlideDisplay {
    pub show_master_shapes: bool,
    pub show_master_placeholder_animations: bool,
    pub show_date: bool,
    pub show_footer: bool,
    pub show_slide_number: bool,
    pub show_header: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlidePaint {
    None,
    Fill(Fill),
    Theme(ThemeColor),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlaceholderKind {
    Title,
    CenterTitle,
    Subtitle,
    Body,
    Object,
    Picture,
    Table,
    Chart,
    Diagram,
    Media,
    ClipArt,
    Header,
    Footer,
    Date,
    SlideNumber,
    SlideImage,
}

impl PlaceholderKind {
    /// Whether PresentationML has this kind only on pages for notes and handouts. PowerPoint does
    /// not open a presentation with one on a slide, a layout or a master.
    pub fn is_for_paper(self) -> bool {
        matches!(self, Self::Header | Self::SlideImage)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Placeholder {
    pub kind: PlaceholderKind,
    pub index: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoxDesign {
    pub placeholder: Option<Placeholder>,
    pub inherit_frame: bool,
    /// No slide, layout or master gives it a place, so it is not shown until it gets one.
    pub frameless: bool,
    pub edit_prompt: bool,
    pub properties: BoxProperties,
    /// Zero-based paragraphs delimited by LF, including empty paragraphs.
    pub paragraphs: BTreeMap<u32, BoxParagraph>,
    /// LF-delimited segments continuing the preceding paragraph after a manual break.
    pub soft_breaks: BTreeSet<u32>,
    pub theme_runs: Vec<BoxThemeRun>,
    /// Color that the style of the shape supplies, below everything its text states.
    pub style_color: Option<[u8; 3]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxThemeRun {
    pub bytes: Range<usize>,
    pub font: Option<ThemeFont>,
    pub east_asian: Option<BoxFont>,
    pub complex: Option<BoxFont>,
    pub color: Option<ThemeColor>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoxProperties {
    pub paragraph: BoxParagraph,
    pub levels: BTreeMap<u8, BoxParagraph>,
    pub fill: Option<SlidePaint>,
    /// Insets in EMU in top, right, bottom, left order.
    pub margins: [Option<u64>; 4],
    pub columns: Option<u16>,
    pub column_gap: Option<u64>,
    pub vertical: Option<BoxVertical>,
    pub writing: Option<BoxWriting>,
    pub rtl_columns: Option<bool>,
    /// Text rotation relative to the shape in 1/60000 degree.
    pub rotation: Option<i32>,
    pub fit: Option<BoxFit>,
    pub wrap: Option<bool>,
    pub vertical_overflow: Option<BoxOverflow>,
    pub clip_horizontal: Option<bool>,
}

/// What the source asks for when text passes the top or bottom of its box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoxOverflow {
    #[default]
    Visible,
    Clip,
    Ellipsis,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoxWriting {
    #[default]
    Horizontal,
    Vertical,
    Vertical270,
    EastAsianVertical,
    MongolianVertical,
    WordArtVertical,
    WordArtVerticalRtl,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoxVertical {
    #[default]
    Top,
    Center,
    Bottom,
    Justified,
    Distributed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BoxFit {
    #[default]
    None,
    /// Minimum font scale in thousandths of a percent.
    Shrink {
        minimum: u32,
    },
    /// Persisted auto-fit scale and proportional line reduction in thousandths of a percent.
    Scaled {
        scale: u32,
        line_reduction: u32,
    },
    ResizeShape,
}

impl BoxFit {
    pub fn validate(self) -> Result<(), ModelError> {
        match self {
            Self::Shrink { minimum } if !(1..=100_000).contains(&minimum) => {
                Err(ModelError::InvalidLocation)
            }
            Self::Scaled {
                scale,
                line_reduction,
            } if !(1_000..=100_000).contains(&scale) || line_reduction > 20_000 => {
                Err(ModelError::InvalidLocation)
            }
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoxParagraph {
    pub format: Format,
    pub theme_font: Option<ThemeFont>,
    pub east_asian: Option<BoxFont>,
    pub complex: Option<BoxFont>,
    pub theme_color: Option<ThemeColor>,
    pub alignment: Option<Alignment>,
    pub level: Option<u8>,
    pub flow: ParagraphFlow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedParagraph {
    /// UTF-8 byte range in the box text, excluding the paragraph delimiter.
    pub bytes: Range<usize>,
    pub format: Format,
    /// Effective run formats relative to this paragraph.
    pub formats: Vec<TextFormat>,
    /// The Latin family of the last run, which the mark at the end has whatever the script before it.
    pub mark_family: Option<String>,
    pub alignment: Alignment,
    pub flow: ParagraphFlow,
    pub level: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedBox {
    source: Arc<Object>,
    pub width: u64,
    pub height: u64,
    pub style: DrawingStyle,
    pub margins: [u64; 4],
    pub columns: u16,
    pub column_gap: u64,
    pub vertical: BoxVertical,
    pub writing: BoxWriting,
    pub rtl_columns: bool,
    pub rotation: i32,
    pub fit: BoxFit,
    pub(crate) report: fit::Report,
    pub wrap: bool,
    pub vertical_overflow: BoxOverflow,
    pub clip_horizontal: bool,
    pub paragraphs: Vec<ResolvedParagraph>,
}

impl ResolvedBox {
    pub fn text(&self) -> &str {
        crate::diagnostics::text(&self.source).unwrap_or_default()
    }

    /// For comparisons across files. A format may not keep the Latin family of text without Latin
    /// letters, and only the baseline of its last line depends on that.
    pub fn without_marks(mut self) -> Self {
        for paragraph in &mut self.paragraphs {
            paragraph.mark_family = None;
        }
        self
    }
}

impl Model {
    pub fn slide_design(&self) -> &SlideDesign {
        &self.deck.design
    }

    pub fn page_design(&self, id: SlideId) -> Result<&PageDesign, ModelError> {
        static DEFAULT: LazyLock<PageDesign> = LazyLock::new(PageDesign::default);
        self.slide_settings(id)?;
        Ok(self
            .deck
            .page_designs
            .get(&id)
            .map_or(&*DEFAULT, Arc::as_ref))
    }

    pub fn box_design(&self, id: ObjectId) -> Result<Option<&BoxDesign>, ModelError> {
        Ok(self.entry(id)?.box_design.as_deref())
    }

    pub fn set_slide_design(&mut self, design: SlideDesign) -> Result<(), ModelError> {
        if self.deck.is_empty() && !self.objects.is_empty() {
            return Err(ModelError::WrongDocument);
        }
        self.check_document_input()?;
        design.validate()?;
        for page in self.deck.page_designs.values() {
            design.validate_page(page)?;
        }
        let mut updates = Vec::new();
        for (&id, entry) in &self.objects {
            if let Some(properties) = &entry.box_design {
                let page = self.page_design(entry.slide.ok_or(ModelError::InvalidLocation)?)?;
                properties.validate(design.chain(page)?.theme)?;
                updates.extend(self.affected_frame(&design, page, id, properties)?);
            }
        }
        if &design != self.slide_design() {
            self.update_frames(updates)?;
            self.deck.design = Arc::new(design);
        }
        Ok(())
    }

    pub fn set_page_design(&mut self, id: SlideId, page: PageDesign) -> Result<(), ModelError> {
        self.slide_settings(id)?;
        self.check_document_input()?;
        let design = self.slide_design();
        design.validate_page(&page)?;
        let theme = design.chain(&page)?.theme;
        if self.page_design(id)?.layout != page.layout {
            let mut updates = Vec::new();
            for (&object, entry) in &self.objects {
                if entry.slide == Some(id)
                    && let Some(properties) = &entry.box_design
                {
                    properties.validate(theme)?;
                    updates.extend(self.affected_frame(design, &page, object, properties)?);
                }
            }
            self.update_frames(updates)?;
        }
        if page == PageDesign::default() {
            self.deck.page_designs.remove(&id);
        } else {
            self.deck.page_designs.insert(id, Arc::new(page));
        }
        Ok(())
    }

    pub fn set_box_design(&mut self, id: ObjectId, design: BoxDesign) -> Result<(), ModelError> {
        self.check_edit_target(EditTarget::Object(id))?;
        self.assign_box_design(id, design)
    }

    pub fn record_box_design(&mut self, id: ObjectId, design: BoxDesign) -> Result<(), ModelError> {
        if self.box_design(id)?.is_some() {
            return Err(ModelError::InvalidLocation);
        }
        self.assign_box_design(id, design)
    }

    pub fn record_style_color(&mut self, id: ObjectId, color: [u8; 3]) -> Result<(), ModelError> {
        let mut design = self.box_design(id)?.cloned().unwrap_or_default();
        design.style_color = Some(color);
        self.assign_box_design(id, design)
    }

    /// Lets the complex letters of a text box keep the fonts that `runs` name for all letters.
    pub fn keep_complex_fonts(
        &mut self,
        id: ObjectId,
        runs: &[TextFormat],
    ) -> Result<(), ModelError> {
        let old = self.box_design(id)?;
        let mut design = old.cloned().unwrap_or_default();
        keep_shown(
            &mut design,
            EditTarget::Object(id).text(self)?,
            runs,
            [false, true],
        );
        if old == Some(&design) || design == BoxDesign::default() {
            return Ok(());
        }
        self.assign_box_design(id, design)
    }

    fn assign_box_design(&mut self, id: ObjectId, design: BoxDesign) -> Result<(), ModelError> {
        let page = self.slide_of(id)?.ok_or(ModelError::InvalidLocation)?;
        let text = EditTarget::Object(id).text(self)?;
        let Object::Drawing(drawing) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        if design.inherit_frame
            && self
                .placeholder_frame(page, design.placeholder.ok_or(ModelError::InvalidLocation)?)?
                != Some(SlideRect::from(drawing))
        {
            return Err(ModelError::InvalidLocation);
        }
        if design.frameless && !design.fits_frameless(drawing) {
            return Err(ModelError::InvalidLocation);
        }
        design.check_ranges(text)?;
        design.validate(self.slide_theme(page)?)?;
        self.retarget_breaks(id, &design)?;
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .box_design = (design != BoxDesign::default()).then(|| Arc::new(design));
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn set_slide_design(&mut self, design: SlideDesign) -> Result<(), ModelError> {
        self.0.set_slide_design(design)
    }

    pub fn set_page_design(&mut self, id: SlideId, design: PageDesign) -> Result<(), ModelError> {
        self.0.set_page_design(id, design)
    }

    pub fn set_box_design(&mut self, id: ObjectId, design: BoxDesign) -> Result<(), ModelError> {
        self.0.set_box_design(id, design)
    }

    /// Names the font for the East Asian text of a part of a text box. `font_family` stands for the Latin one.
    pub fn set_east_asian_font(
        &mut self,
        id: ObjectId,
        bytes: Range<usize>,
        family: String,
    ) -> Result<(), ModelError> {
        let mut design = self.0.box_design(id)?.cloned().unwrap_or_default();
        design.name_fonts(&bytes, &[Some(BoxFont::Named(family)), None]);
        self.0.set_box_design(id, design)
    }
}

impl BoxDesign {
    pub(super) fn fits_frameless(&self, drawing: &crate::Drawing) -> bool {
        let none = SlideRect {
            left_emu: 0,
            top_emu: 0,
            width_emu: 0,
            height_emu: 0,
        };
        !self.inherit_frame && SlideRect::from(drawing) == none
    }

    /// Names the East Asian and the complex font of a part and leaves all else there as it is.
    fn name_fonts(&mut self, range: &Range<usize>, [east_asian, complex]: &[Option<BoxFont>; 2]) {
        let named = |bytes, run: Option<&BoxThemeRun>| BoxThemeRun {
            bytes,
            font: run.and_then(|run| run.font),
            east_asian: (east_asian.clone()).or_else(|| run.and_then(|run| run.east_asian.clone())),
            complex: (complex.clone()).or_else(|| run.and_then(|run| run.complex.clone())),
            color: run.and_then(|run| run.color),
        };
        let mut result = Vec::with_capacity(self.theme_runs.len() + 3);
        let mut at = range.start;
        for run in self.theme_runs.drain(..) {
            let start = run.bytes.start.max(range.start);
            let end = run.bytes.end.min(range.end);
            if start >= end {
                if run.bytes.start >= range.end && at < range.end {
                    result.push(named(at..range.end, None));
                    at = range.end;
                }
                result.push(run);
                continue;
            }
            if at < start {
                result.push(named(at..start, None));
            }
            if run.bytes.start < start {
                result.push(BoxThemeRun {
                    bytes: run.bytes.start..start,
                    ..run.clone()
                });
            }
            result.push(named(start..end, Some(&run)));
            at = end;
            if end < run.bytes.end {
                result.push(BoxThemeRun {
                    bytes: end..run.bytes.end,
                    ..run
                });
            }
        }
        if at < range.end {
            result.push(named(at..range.end, None));
        }
        result.dedup_by(|next, last| {
            let same = last.bytes.end == next.bytes.start
                && BoxThemeRun {
                    bytes: last.bytes.clone(),
                    ..next.clone()
                } == *last;
            if same {
                last.bytes.end = next.bytes.end;
            }
            same
        });
        self.theme_runs = result;
    }

    pub(crate) fn override_run(&mut self, range: &Range<usize>, format: &Format) {
        let clear = *format == Format::default();
        let font = clear || format.font_family.is_some();
        let color = clear || format.color_rgb.is_some();
        if (!font && !color) || self.theme_runs.is_empty() {
            return;
        }
        let mut result: Vec<BoxThemeRun> = Vec::with_capacity(self.theme_runs.len());
        let mut push = |value: BoxThemeRun| {
            if value.bytes.is_empty() || !value.has_style() {
                return;
            }
            if let Some(previous) = result.last_mut()
                && previous.bytes.end == value.bytes.start
                && previous.font == value.font
                && previous.east_asian == value.east_asian
                && previous.complex == value.complex
                && previous.color == value.color
            {
                previous.bytes.end = value.bytes.end;
            } else {
                result.push(value);
            }
        };
        for run in self.theme_runs.drain(..) {
            let start = run.bytes.start.max(range.start);
            let end = run.bytes.end.min(range.end);
            if start >= end {
                push(run);
                continue;
            }
            push(BoxThemeRun {
                bytes: run.bytes.start..start,
                ..run.clone()
            });
            push(BoxThemeRun {
                bytes: start..end,
                font: run.font.filter(|_| !font),
                east_asian: run.east_asian.clone().filter(|_| !font),
                complex: run.complex.clone().filter(|_| !font),
                color: run.color.filter(|_| !color),
            });
            push(BoxThemeRun {
                bytes: end..run.bytes.end,
                ..run
            });
        }
        self.theme_runs = result;
    }
}

impl BoxThemeRun {
    fn has_style(&self) -> bool {
        self.font.is_some()
            || self.east_asian.is_some()
            || self.complex.is_some()
            || self.color.is_some()
    }
}

pub(crate) fn rebase_box(
    design: &mut Option<Arc<BoxDesign>>,
    edits: &[(Range<usize>, &str)],
    old: &str,
) {
    if let Some(props) = design
        && !props.theme_runs.is_empty()
    {
        let mut edge = crate::runs::map_edges(edits, old);
        Arc::make_mut(props).theme_runs.retain_mut(|run| {
            let start = if run.bytes.start == 0 {
                0
            } else {
                edge(run.bytes.start)
            };
            run.bytes = start..edge(run.bytes.end);
            !run.bytes.is_empty()
        });
    }
    if !edits.is_empty()
        && let Some(props) = design
        && props.edit_prompt
    {
        Arc::make_mut(props).edit_prompt = false;
    }
    breaks::rebase(design, edits, old);
    if design
        .as_deref()
        .is_some_and(|d| *d == BoxDesign::default())
    {
        *design = None;
    }
}
