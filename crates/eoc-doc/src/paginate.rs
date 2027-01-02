mod affected;
mod anchors;
mod body;
mod columns;
mod decoration;
mod edging;
mod finish;
mod flow;
mod frames;
mod hyphens;
mod incremental;
pub use incremental::{Pagination, PaginationProgress};
mod notes;
mod position;
pub use position::TextPosition;
mod output;
mod paper;
mod review;
mod running;
mod runs;
mod shapes;
pub(crate) use runs::Content;
mod spacing;
mod tables;
mod typography;
mod unread;

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    EMU_PER_TWIP, Model, ModelError, Object, ObjectId, Section, Shared, Snapshot, TableError,
};
use eoc_text::{Fonts, LayoutError, LineBox, TextStyle};

use crate::{FieldError, PageLayout, PlacedPicture, ReviewView, WrapRect, page_layout};

#[derive(Clone, Debug, PartialEq)]
pub struct PrintOptions {
    pub review: ReviewView,
    pub comments: bool,
    pub show_hidden: bool,
    /// Include revision markup in this output without changing the current view.
    pub print_revisions: bool,
    pub update_fields: bool,
    pub show_full_content: bool,
    pub default_style: TextStyle,
    pub date: String,
    pub printer: Option<Arc<eoc_text::PrinterMetrics>>,
    /// Sorted UTF-8 stops in the stored paragraph, before review projection and list numbering.
    pub hyphens: BTreeMap<ObjectId, Vec<usize>>,
}

impl Default for PrintOptions {
    fn default() -> Self {
        Self {
            review: ReviewView::Final,
            comments: false,
            show_hidden: false,
            print_revisions: false,
            update_fields: false,
            show_full_content: false,
            default_style: TextStyle::default(),
            date: String::new(),
            printer: None,
            hyphens: BTreeMap::new(),
        }
    }
}

impl PrintOptions {
    pub fn review_view(&self) -> ReviewView {
        if self.print_revisions {
            ReviewView::Markup
        } else {
            self.review
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrintedLine {
    pub object: ObjectId,
    /// Marked revision or the origin of deleted text in the original view.
    pub revision: Option<eoc_model::RevisionId>,
    pub cell: Option<eoc_model::CellAddress>,
    /// Nested table index, row and column at each level below the outer cell.
    pub path: Vec<(usize, u32, u32)>,
    pub repeated: bool,
    /// Full display text. Line and cluster byte ranges index this string.
    pub text: Arc<str>,
    pub line: LineBox,
    /// Diagnostics clipped to this fragment in display-text byte coordinates.
    pub issues: Vec<eoc_text::FontIssue>,
    /// An exact line height clips the glyphs to the line box.
    pub clip: bool,
    /// Automatic hyphenation was requested but the host supplied no data for this paragraph.
    pub hyphens_missing: bool,
    /// Original body range corresponding byte-for-byte to line.bytes, when available.
    pub source: Option<Range<usize>>,
    /// Where the line starts on its baseline, also when it is turned.
    pub x: i64,
    pub baseline: i64,
    pub turn: Turn,
    pub color: [u8; 3],
    /// Underlines and strikes, from `x` and the baseline.
    pub rules: Arc<[eoc_render::TextRule]>,
}

/// The way a line runs on the page.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Turn {
    #[default]
    None,
    /// Down the page, with the top of the letters to the right.
    Clockwise,
    /// Up the page, with the top of the letters to the left.
    Counterclockwise,
}

impl PrintedLine {
    /// The box of the line on the page.
    pub fn bounds(&self) -> WrapRect {
        let (x, y) = (self.x, self.baseline);
        let (above, below) = (self.line.ascent, self.line.thickness - self.line.ascent);
        let length = self.line.advance;
        let (left, top, right, bottom) = match self.turn {
            Turn::None => (x, y - above, x + length, y + below),
            Turn::Clockwise => (x - below, y, x + above, y + length),
            Turn::Counterclockwise => (x - above, y - length, x + below, y),
        };
        WrapRect {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Where a point of the page lies when the line is turned back level about its start.
    pub fn level(&self, x: i64, y: i64) -> (i64, i64) {
        let (right, down) = (x - self.x, y - self.baseline);
        match self.turn {
            Turn::None => (x, y),
            Turn::Clockwise => (self.x + down, self.baseline - right),
            Turn::Counterclockwise => (self.x - down, self.baseline + right),
        }
    }

    /// The point of the page that `level` takes to this one.
    pub fn on_page(&self, x: i64, y: i64) -> (i64, i64) {
        let (along, down) = (x - self.x, y - self.baseline);
        match self.turn {
            Turn::None => (x, y),
            Turn::Clockwise => (self.x - down, self.baseline + along),
            Turn::Counterclockwise => (self.x + down, self.baseline - along),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrintedRect {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
    pub color: [u8; 3],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrintedImage {
    pub object: ObjectId,
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
    pub behind: bool,
    /// A copy in a repeated table header, which is not content of its own.
    pub repeated: bool,
    pub bounds: crate::WrapRect,
}

/// The place reserved for one item of `Model::unread`. A tall block has one on each page.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrintedUnread {
    pub index: usize,
    pub bounds: crate::WrapRect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrintedEquation {
    pub object: ObjectId,
    pub x: i64,
    pub y: i64,
    pub baseline: i64,
    pub layout: Arc<eoc_render::math::MathLayout>,
    pub color: [u8; 3],
    /// A copy in a repeated table header, which is not content of its own.
    pub repeated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnfinishedCause {
    /// The object stands at its anchor in a cell, but text does not flow around it.
    NoWrapInCell,
    /// The object is wider than its cell and reaches beyond it.
    WiderThanCell,
    /// A marked box stands for an object that cannot be drawn here.
    Undrawn,
    /// Note numbers that restart on each page count on through a table.
    NoteNumbers,
}

/// Something the page shows, but not yet as the source application would.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unfinished {
    pub object: ObjectId,
    pub cell: Option<eoc_model::CellAddress>,
    pub cause: UnfinishedCause,
    /// The line that holds the object or its anchor.
    pub bounds: WrapRect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverflowCause {
    /// The whole table, or what is left of it. A marked box stands in its place.
    UndrawnTable,
    FixedRow,
    UnsplitRow,
    TextBox,
    ExactLine,
    /// Beyond the left or right edge of the page.
    BesidePage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyOverflow {
    pub object: ObjectId,
    pub cell: Option<eoc_model::CellAddress>,
    pub path: Vec<(usize, u32, u32)>,
    pub bytes: Range<usize>,
    pub cause: OverflowCause,
}

/// Whose doing it is that text cannot be seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutBy {
    /// The document states a size or a place that hides the text, and its application hides it too.
    Source,
    /// Our layout leaves out what the source application shows.
    Layout,
}

impl BodyOverflow {
    pub fn cut_by(&self) -> CutBy {
        match self.cause {
            OverflowCause::FixedRow
            | OverflowCause::UnsplitRow
            | OverflowCause::TextBox
            | OverflowCause::ExactLine
            | OverflowCause::BesidePage => CutBy::Source,
            OverflowCause::UndrawnTable => CutBy::Layout,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrintedBalloon {
    pub comment: eoc_model::CommentId,
    /// Zero-based reply number. None identifies the thread root.
    pub reply: Option<usize>,
    /// Half-open range in this page's lines, including continuations on this page only.
    pub lines: Range<usize>,
    pub bounds: WrapRect,
    pub anchor_page: u32,
    pub anchor: WrapRect,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FlowLine {
    pub object: ObjectId,
    pub section: Option<ObjectId>,
    pub column: usize,
    /// Bytes before splitting a line into painted runs or replacing inline pictures.
    pub bytes: Range<usize>,
    pub runs: Range<usize>,
    pub note: Option<usize>,
    /// The left and right end of the line, if it counts for the line numbers of its section.
    pub counted: Option<[i64; 2]>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CellFragment {
    pub address: eoc_model::CellAddress,
    pub path: Vec<(usize, u32, u32)>,
    pub section: Option<ObjectId>,
    pub column: usize,
    pub bounds: WrapRect,
    pub continued: bool,
    pub complete: bool,
    pub repeated: bool,
}

/// Page-local EMUs measured from the top left, with physical page numbers starting at one.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputPage {
    pub physical: u32,
    pub section: Option<ObjectId>,
    pub in_section: u32,
    pub displayed: String,
    pub parity_blank: bool,
    pub overflow: Shared<BodyOverflow>,
    pub width: i64,
    pub height: i64,
    pub lines: Shared<PrintedLine>,
    pub flow: Shared<FlowLine>,
    pub fragments: Shared<CellFragment>,
    pub review_area: Option<WrapRect>,
    pub balloons: Shared<PrintedBalloon>,
    pub rects: Shared<PrintedRect>,
    pub images: Shared<PrintedImage>,
    pub equations: Shared<PrintedEquation>,
    pub unfinished: Shared<Unfinished>,
    pub unread: Shared<PrintedUnread>,
    /// Objects whose baseline used a font absent from the supplied printer metrics.
    pub marker_printer_fallbacks: Shared<(ObjectId, eoc_text::FontId)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PaginationError {
    Model(ModelError),
    Layout(LayoutError),
    Field(FieldError),
    Reference(crate::ReferenceError),
    Table(TableError),
    Render {
        object: ObjectId,
        reason: eoc_render::RenderError,
    },
    InvalidHyphen {
        object: ObjectId,
        byte: usize,
    },
    MissingGlyph {
        object: ObjectId,
        physical: u32,
        font: eoc_text::FontId,
        /// Display text and its affected UTF-8 range, including any generated content.
        text: Arc<str>,
        bytes: Range<usize>,
        /// Corresponding stored paragraph bytes, absent for generated or deleted text.
        source: Option<Range<usize>>,
    },
    MissingDate(ObjectId),
    Unsupported(ObjectId),
    Overflow(ObjectId),
    UnstablePlacement {
        paragraph: ObjectId,
        byte: usize,
    },
    ChangedPage {
        physical: u32,
        object: Option<ObjectId>,
    },
    UnconfirmedPage(u32),
    IncompleteLayout,
    StaleLayout,
    InvalidGeometry,
    ResourceLimit,
}

impl From<ModelError> for PaginationError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

impl PaginationError {
    /// Names the object whose text could not be laid out.
    fn of(self, object: ObjectId) -> Self {
        match self {
            Self::Layout(error) => Self::Render {
                object,
                reason: eoc_render::RenderError::Layout(error),
            },
            other => other,
        }
    }
}

impl From<LayoutError> for PaginationError {
    fn from(error: LayoutError) -> Self {
        Self::Layout(error)
    }
}

impl From<FieldError> for PaginationError {
    fn from(error: FieldError) -> Self {
        Self::Field(error)
    }
}

impl From<TableError> for PaginationError {
    fn from(error: TableError) -> Self {
        Self::Table(error)
    }
}

type Result<T> = std::result::Result<T, PaginationError>;

// A thousand full pages of text already take about 270 MiB.
const LAYOUT_BYTES: usize = 1024 * 1024 * 1024;

fn emu(value: impl Into<i64>) -> i64 {
    value.into() * EMU_PER_TWIP
}

struct Pager<'a> {
    model: &'a Model,
    fonts: &'a mut Fonts,
    options: &'a PrintOptions,
    comments: bool,
    pages: Vec<OutputPage>,
    section: Section,
    owner: Option<ObjectId>,
    region: columns::Region,
    closed: Vec<columns::ClosedColumn>,
    fixed: Vec<columns::Fixed>,
    balance: Option<(usize, i64)>,
    first_line: (usize, usize),
    starts: BTreeMap<ObjectId, u32>,
    layout: PageLayout,
    column: usize,
    y: i64,
    pictures: Vec<PlacedPicture>,
    notes: notes::Notes,
    /// Notes of the table lines drawn since the last reservation.
    cell_notes: Vec<notes::CellNote>,
    previous: Option<spacing::Previous>,
    open_box: Option<decoration::OpenBox>,
    unread: unread::Index,
    /// Measured in Word: only where the document defaults name an East Asian font do marks close up, give way
    /// and hang, and do letters keep a gap to Latin text and fill a justified line. Styles do not count.
    asian_lines: bool,
    running: running::Running<'a>,
    /// Absent when a layout starts from nothing and is not kept.
    shapes: Option<shapes::Shapes>,
    budget: usize,
}

impl Pager<'_> {
    fn charge(&mut self, bytes: usize) -> Result<()> {
        self.budget = self
            .budget
            .checked_sub(bytes)
            .ok_or(PaginationError::ResourceLimit)?;
        Ok(())
    }

    fn page(&mut self) -> &mut OutputPage {
        let last = self.pages.len() - 1;
        &mut self.pages[last]
    }

    fn marker_fallback(
        &mut self,
        page: usize,
        object: ObjectId,
        font: Option<eoc_text::FontId>,
    ) -> Result<()> {
        if let Some(font) = font {
            let item = (object, font);
            self.charge(size_of_val(&item))?;
            self.pages[page].marker_printer_fallbacks.push(item);
        }
        Ok(())
    }

    fn horizontal(&self) -> Range<i64> {
        let column = &self.layout.columns[self.column];
        emu(column.start)..emu(column.end)
    }

    fn vertical(&self) -> Range<i64> {
        let notes = emu(self.layout.body_y.end) - self.notes.reserved();
        self.region.top..self.column_bottom().min(notes)
    }
}

pub fn paginate(
    snapshot: &Snapshot,
    fonts: &mut Fonts,
    options: &PrintOptions,
) -> std::result::Result<Vec<OutputPage>, PaginationError> {
    paginate_sections(snapshot, fonts, options).map(|(pages, _)| pages)
}

/// The original view lays out paragraphs with the format from before their open changes.
fn earlier(snapshot: &Snapshot, options: &PrintOptions) -> Result<Option<Model>> {
    Ok(match options.review_view() {
        ReviewView::Original => snapshot.model().with_earlier_paragraphs()?,
        ReviewView::Final | ReviewView::Markup => None,
    })
}

pub(crate) type SectionPages = (Vec<OutputPage>, BTreeMap<ObjectId, u32>);

pub(crate) fn paginate_sections(
    snapshot: &Snapshot,
    fonts: &mut Fonts,
    options: &PrintOptions,
) -> std::result::Result<SectionPages, PaginationError> {
    let options = &crate::metrics::effective(options, snapshot.model());
    let earlier = earlier(snapshot, options)?;
    let model = earlier.as_ref().unwrap_or(snapshot.model());
    let mut pager = Pager::new(model, fonts, options)?;
    pager.body()?;
    pager.close_region(true)?;
    pager.flush_notes(true)?;
    pager.finish(&mut finish::Finished::default())?;
    Ok((pager.pages, pager.starts))
}

impl<'a> Pager<'a> {
    fn new(model: &'a Model, fonts: &'a mut Fonts, options: &'a PrintOptions) -> Result<Self> {
        model.check_complete()?;
        if !model.slides().is_empty() {
            return Err(ModelError::InvalidLocation.into());
        }
        hyphens::validate(model, &options.hyphens)?;
        let mut section = Section::default();
        let mut owner = None;
        for &id in model.order() {
            if matches!(model.object(id)?, Object::Paragraph(_)) {
                owner = Some(id);
                if let Some(first) = model.paragraph_properties(id)?.section.as_deref() {
                    section = first.clone();
                }
                break;
            }
        }
        let comments = review::comments_visible(model, options)?;
        review::reserve(&mut section, comments, options.review_view())?;
        let asian_lines = model.has_word_settings()
            && (model.word_settings().default_asian_font.as_deref())
                .is_some_and(|family| fonts.east_asian_family(family));
        let mut pager = Pager {
            model,
            fonts,
            options,
            comments,
            pages: Vec::new(),
            layout: page_layout(&section, 1)?,
            section,
            owner,
            region: columns::Region::default(),
            closed: Vec::new(),
            fixed: Vec::new(),
            balance: None,
            first_line: (0, 0),
            starts: BTreeMap::new(),
            running: running::Running::new(model)?,
            column: 0,
            y: 0,
            pictures: Vec::new(),
            notes: notes::Notes::default(),
            cell_notes: Vec::new(),
            previous: None,
            open_box: None,
            unread: unread::index(model),
            asian_lines,
            shapes: None,
            budget: LAYOUT_BYTES,
        };
        if let Some(first) = owner {
            pager.starts.insert(first, 1);
        }
        pager.new_page()?;
        pager.region.begins = columns::Begins::Section;
        Ok(pager)
    }
}
