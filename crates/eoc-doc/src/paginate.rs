mod body;
mod flow;
mod output;
mod paper;
mod runs;
mod tables;

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{EMU_PER_TWIP, Model, ModelError, Object, ObjectId, Section, Snapshot, TableError};
use eoc_text::{Fonts, LayoutError, LineBox, TextStyle};

use crate::{FieldError, PageLayout, PlacedPicture, ReviewView, page_layout};

#[derive(Clone, Debug)]
pub struct PrintOptions {
    pub review: ReviewView,
    pub comments: bool,
    pub default_style: TextStyle,
    pub date: String,
}

impl Default for PrintOptions {
    fn default() -> Self {
        Self {
            review: ReviewView::Final,
            comments: false,
            default_style: TextStyle::default(),
            date: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct PrintedLine {
    pub object: ObjectId,
    /// Full display text. Line and cluster byte ranges index this string.
    pub text: Arc<str>,
    pub line: LineBox,
    /// Original body range corresponding byte-for-byte to line.bytes, when available.
    pub source: Option<Range<usize>>,
    pub x: i64,
    pub baseline: i64,
    pub color: [u8; 3],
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
}

/// Page-local EMUs measured from the top left, with physical page numbers starting at one.
#[derive(Clone, Debug)]
pub struct OutputPage {
    pub physical: u32,
    pub width: i64,
    pub height: i64,
    pub lines: Vec<PrintedLine>,
    pub rects: Vec<PrintedRect>,
    pub images: Vec<PrintedImage>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PaginationError {
    Model(ModelError),
    Layout(LayoutError),
    Field(FieldError),
    Table(TableError),
    MissingGlyph {
        object: ObjectId,
        bytes: Range<usize>,
    },
    MissingDate(ObjectId),
    Unsupported(ObjectId),
    Overflow(ObjectId),
    InvalidGeometry,
    ResourceLimit,
}

impl From<ModelError> for PaginationError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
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

fn emu(value: impl Into<i64>) -> i64 {
    value.into() * EMU_PER_TWIP
}

struct Pager<'a> {
    model: &'a Model,
    fonts: &'a mut Fonts,
    options: &'a PrintOptions,
    pages: Vec<OutputPage>,
    section: Section,
    owner: Option<ObjectId>,
    owners: Vec<Option<ObjectId>>,
    starts: BTreeMap<ObjectId, u32>,
    layout: PageLayout,
    column: usize,
    y: i64,
    pictures: Vec<PlacedPicture>,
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

    fn horizontal(&self) -> Range<i64> {
        let column = &self.layout.columns[self.column];
        emu(column.start)..emu(column.end)
    }

    fn vertical(&self) -> Range<i64> {
        emu(self.layout.body_y.start)..emu(self.layout.body_y.end)
    }
}

pub fn paginate(
    snapshot: &Snapshot,
    fonts: &mut Fonts,
    options: &PrintOptions,
) -> std::result::Result<Vec<OutputPage>, PaginationError> {
    let model = snapshot.model();
    model.check_complete()?;
    if !model.slides().is_empty() {
        return Err(ModelError::InvalidLocation.into());
    }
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
    let mut pager = Pager {
        model,
        fonts,
        options,
        pages: Vec::new(),
        layout: page_layout(&section, 1)?,
        section,
        owner,
        owners: Vec::new(),
        starts: BTreeMap::new(),
        column: 0,
        y: 0,
        pictures: Vec::new(),
        budget: 256 * 1024 * 1024,
    };
    if let Some(first) = owner {
        pager.starts.insert(first, 1);
    }
    pager.new_page()?;
    pager.body()?;
    pager.running_text()?;
    Ok(pager.pages)
}
