use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use crate::{
    Alignment, DrawingStyle, EditTarget, Fill, Format, Model, ModelError, Object, ObjectId,
    ParagraphFlow, Shape, SlideId, TextFormat, Theme, ThemeColor, ThemeFont, Transaction,
};

mod inheritance;
mod layout;
mod paragraphs;
pub use layout::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideDesign {
    pub themes: BTreeMap<String, Theme>,
    pub masters: BTreeMap<String, SlideMaster>,
    pub layouts: BTreeMap<String, SlideLayout>,
    pub defaults: SlideLayer,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Placeholder {
    pub kind: PlaceholderKind,
    pub index: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoxDesign {
    pub placeholder: Option<Placeholder>,
    pub properties: BoxProperties,
    /// Zero-based paragraphs delimited by LF, including empty paragraphs.
    pub paragraphs: BTreeMap<u32, BoxParagraph>,
    pub theme_runs: Vec<BoxThemeRun>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BoxThemeRun {
    pub bytes: Range<usize>,
    pub font: Option<ThemeFont>,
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
    /// Text rotation relative to the shape in 1/60000 degree.
    pub rotation: Option<i32>,
    pub fit: Option<BoxFit>,
    pub wrap: Option<bool>,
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
    pub rotation: i32,
    pub fit: BoxFit,
    pub wrap: bool,
    pub paragraphs: Vec<ResolvedParagraph>,
}

impl ResolvedBox {
    pub fn text(&self) -> &str {
        crate::diagnostics::text(&self.source).unwrap_or_default()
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
        for entry in self.objects.values() {
            if let Some(properties) = &entry.box_design {
                let page = self.page_design(entry.slide.ok_or(ModelError::InvalidLocation)?)?;
                properties.validate(design.chain(page)?.theme)?;
            }
        }
        if &design != self.slide_design() {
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
        if self.slide_theme(id)? != theme {
            for entry in self.objects.values() {
                if entry.slide == Some(id)
                    && let Some(properties) = &entry.box_design
                {
                    properties.validate(theme)?;
                }
            }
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

    fn assign_box_design(&mut self, id: ObjectId, design: BoxDesign) -> Result<(), ModelError> {
        let page = self.slide_of(id)?.ok_or(ModelError::InvalidLocation)?;
        let text = EditTarget::Object(id).text(self)?;
        if !matches!(self.object(id)?, Object::Drawing(_)) {
            return Err(ModelError::InvalidLocation);
        }
        design.check_ranges(text)?;
        design.validate(self.slide_theme(page)?)?;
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
}

impl BoxDesign {
    pub(crate) fn override_run(&mut self, range: &Range<usize>, format: &Format) {
        let clear = *format == Format::default();
        let font = clear || format.font_family.is_some();
        let color = clear || format.color_rgb.is_some();
        if (!font && !color) || self.theme_runs.is_empty() {
            return;
        }
        let mut result: Vec<BoxThemeRun> = Vec::with_capacity(self.theme_runs.len());
        let mut push = |value: BoxThemeRun| {
            if value.bytes.is_empty() || (value.font.is_none() && value.color.is_none()) {
                return;
            }
            if let Some(previous) = result.last_mut()
                && previous.bytes.end == value.bytes.start
                && previous.font == value.font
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
    paragraphs::rebase(design, edits, old);
    if design
        .as_deref()
        .is_some_and(|d| *d == BoxDesign::default())
    {
        *design = None;
    }
}
