#![forbid(unsafe_code)]

mod body;
mod capability;
mod cells;
mod changes;
mod chart;
mod clip;
pub mod collation;
mod comments;
mod diagnostics;
mod divided;
mod document;
mod equation;
pub mod format;
mod formatting;
mod graphic;
mod guard;
pub mod halves;
mod key;
mod limits;
pub mod memory;
mod new_paragraph;
mod notes;
mod numbers;
mod object;
mod paragraph;
pub mod parallel;
mod permits;
mod picture;
mod placement;
pub mod quota;
mod reference;
mod review;
mod runs;
mod sections;
mod settings;
mod shared;
pub use shared::Shared;
#[cfg(test)]
mod sharing_tests;
mod slide;
mod story;
mod style;
mod table;
pub mod tasks;
mod unread;
mod word;
mod workbook;

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use perennial::{OrdMap, OrdSet, Vector};

pub use capability::Capability;
pub use cells::{BLOCK_ROWS, CellMap, CellSet, Cells, block_window};
pub use changes::{CellAddress, ChangeSet};
pub use chart::*;
pub use clip::{Clip, ClipContent, ClipPart};
pub use comments::{
    Comment, CommentId, CommentReply, CommentSpot, CommentTarget, CommentThread, NoteBox,
};
pub use diagnostics::{
    ComplexLook, ComplexValues, Diagnostic, DiagnosticAction, DiagnosticKind, Impact, Location,
    WordFonts, text_change,
};
pub use divided::Division;
pub use document::{
    Affinity, BatchEdit, CalculatedValue, Calculation, CalculationState, ChangeKind, ContentId,
    Document, DocumentId, EditTarget, LastResult, LinkedSheet, Loader, SaveState, SettledTable,
    Settlement, Snapshot, TextAnchor, Transaction, Typing, UnwrittenCalculation, Version, clusters,
};
pub use equation::{Equation, EquationAlignment, EquationSizes, MathOperator, MathStyle};
pub use format::DateSystem;
pub use formatting::property::FormatProperty;
pub use formatting::{Alignment, ParagraphFormat, TextFormat};
pub use graphic::{
    CenterForm, ColorStop, DrawingStyle, Effects, Fill, Glow, InnerShadow, LineJoin, PictureCover,
    PictureFill, PictureTiles, Reflection, Segment, Shadow, Stroke, VectorPath,
};
pub use guard::{GuardKind, GuardedPart};
pub use key::{KeyMethod, StoredKey};
pub use limits::{FormatLoss, FormatRule, LossPlace, NewContent};
pub use new_paragraph::ParagraphPlace;
pub use notes::*;
pub use numbers::{NumberFormat, format_number};
pub use object::{CellRange, Drawing, Object, Relation, Shape, StoryBox};
pub use paragraph::*;
pub use picture::{Crop, Picture, PictureData};
pub use placement::*;
pub use reference::*;
pub use review::*;
pub use settings::*;
pub use slide::*;
pub use story::{Place, StoryId, Walk};
pub use style::{
    Emphasis, Format, Ligatures, NamedStyle, Script, Strike, Style, StyleKind, Theme, ThemeColor,
    ThemeFont, Underline,
};
pub use table::*;
pub use unread::*;
pub use word::{CharacterSpacingControl, WordSettings};
pub use workbook::*;

pub const TWIPS_PER_INCH: i32 = 1440;
pub const TWIPS_PER_LOGICAL_PX: i32 = 15;
pub const EMU_PER_TWIP: i64 = 635;
pub const EMU_PER_PT: i64 = 20 * EMU_PER_TWIP;
pub const EMU_PER_LOGICAL_PX: i64 = TWIPS_PER_LOGICAL_PX as i64 * EMU_PER_TWIP;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ObjectId(u64);

macro_rules! numbered {
    ($($id:ty),+) => {$(
        impl $id {
            pub fn value(self) -> u64 {
                self.0
            }

            /// Names an ID that another process read from this document. Lookups refuse unknown ones.
            pub fn from_value(value: u64) -> Self {
                Self(value)
            }
        }
    )+};
}
pub(crate) use numbered;

numbered!(ObjectId, StyleId, ExternalId);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StyleId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ExternalId(u64);

pub struct ExternalKey(ExternalId);

impl ExternalKey {
    pub fn id(&self) -> ExternalId {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelError {
    IdExhausted,
    VersionExhausted,
    ResourceLimit,
    Memory(memory::MemoryError),
    Cancelled,
    Task(tasks::Error),
    InternalError,
    WrongDocument,
    ReadOnly,
    InvalidLocation,
    InvalidCalculationSettings,
    PrecisionConfirmationRequired,
    InvalidEquation,
    InvalidChart,
    /// The file format of this document cannot hold what the change states.
    FormatLoss {
        loss: FormatLoss,
        place: LossPlace,
    },
    InvalidComment,
    MissingComment(CommentId),
    CommentInUse(CommentId),
    UnconfirmedCell(CellAddress),
    Restricted {
        object: Option<ObjectId>,
        level: Capability,
        reason: DiagnosticKind,
    },
    StaleRevision {
        expected: u64,
        actual: u64,
    },
    StaleCalculation {
        expected: u64,
        actual: u64,
    },
    StaleExternal {
        expected: u64,
        actual: u64,
    },
    StaleComposition,
    NothingToUndo,
    NothingToRedo,
    InvalidCell(CellAddress),
    /// The change would lose or repeat blocks of this table cell, or not end it with a paragraph.
    CellContent(CellAddress),
    DuplicateCell(CellAddress),
    InvalidNumber(CellAddress),
    MissingObject(ObjectId),
    MissingSlide(SlideId),
    SlideInUse {
        target: SlideId,
        source: ObjectId,
    },
    LastSlide,
    InvalidSheetName,
    NameConflict,
    LastSheet,
    InvalidFormula,
    SheetInUse(ObjectId),
    /// The edit takes the last cells that a chart above this worksheet needs. Excel would empty it. The
    /// number is its place among the drawings.
    ChartInUse {
        sheet: ObjectId,
        drawing: usize,
    },
    DuplicateTimer(u64),
    InvalidTimer,
    InvalidTransition,
    InvalidShow,
    CustomShowInUse(ObjectId),
    InvalidMedia,
    InvalidAnimation,
    InvalidSlideNotes,
    MissingStyle(StyleId),
    StyleConflict(StyleId),
    StyleCycle(StyleId),
    StyleInUse(StyleId),
    SelfReference(ObjectId),
    WrongTarget(Relation),
    InvalidRange(CellRange),
    ObjectInUse {
        target: ObjectId,
        source: ObjectId,
    },
    InvalidPosition {
        index: usize,
        len: usize,
    },
}

impl From<memory::MemoryError> for ModelError {
    fn from(error: memory::MemoryError) -> Self {
        Self::Memory(error)
    }
}

// IDs must not alias across documents or after a removal.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn allocate(counter: &AtomicU64) -> Result<u64, ModelError> {
    counter
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| ModelError::IdExhausted)
}

#[derive(Clone, PartialEq, Eq)]
struct Entry {
    object: Arc<Object>,
    style: Option<StyleId>,
    source: Option<ObjectId>,
    runs: runs::Runs,
    paragraph: ParagraphFormat,
    properties: Option<Arc<ParagraphProperties>>,
    revisions: Option<Arc<[Revision]>>,
    decided: Option<Arc<[(RevisionId, ReviewDecision)]>>,
    joined: Option<Arc<[review::JoinedParagraph]>>,
    divided: Option<Arc<divided::Divided>>,
    formats: Option<Arc<[TextFormat]>>,
    slide: Option<SlideId>,
    slide_object: Option<Arc<SlideObjectSettings>>,
    box_design: Option<Arc<BoxDesign>>,
    fitted: Option<Arc<slide::FittedText>>,
    slide_link: Option<SlideId>,
    show_action: Option<Arc<ShowAction>>,
    slide_frame: Option<SlideRect>,
    slide_media: Option<Arc<SlideMedia>>,
    drawing_style: Option<Arc<DrawingStyle>>,
    picture_layout: Option<Arc<PictureLayout>>,
    picture_anchor: Option<(ObjectId, usize)>,
    picture_layer: Option<u32>,
    equation_sizes: Option<Arc<EquationSizes>>,
    equation_alignment: Option<EquationAlignment>,
}

#[derive(Default)]
pub struct Model {
    deck: slide::Deck,
    workbook: workbook::Workbook,
    comments: comments::Comments,
    objects: OrdMap<ObjectId, Entry>,
    order: Vector<ObjectId>,
    order_cache: Arc<OnceLock<Box<[ObjectId]>>>,
    /// The scales that layouts of changed slide text found, for the file.
    fits: slide::FoundFits,
    incoming: OrdSet<(ObjectId, ObjectId)>,
    /// The owner of every object that is not in the body order.
    owners: OrdMap<ObjectId, story::Owner>,
    /// Blocks of headers and footers by the opening paragraph of their section.
    running: OrdMap<(ObjectId, bool, RunningPages), Vec<ObjectId>>,
    /// The data table of each chart that owns one, to find it from the chart.
    chart_tables: OrdMap<ObjectId, ObjectId>,
    /// None where the file holds every setting of a chart.
    chart_rules: Option<ChartRules>,
    styles: OrdMap<StyleId, Style>,
    names: OrdMap<StyleId, Arc<NamedStyle>>,
    style_keys: OrdMap<String, StyleId>,
    theme: Option<Arc<Theme>>,
    default_fonts: Option<Arc<WordFonts>>,
    word_settings: Option<Arc<WordSettings>>,
    document_language: Option<Arc<str>>,
    document_format: Option<Arc<Format>>,
    character_widths: bool,
    plain_bold: bool,
    plain_of_office: bool,
    sheet_palette: Option<Arc<SheetPalette>>,
    table_styles: Option<Arc<TableStyles>>,
    /// What the file format refuses of new content.
    format_rule: Option<FormatRule>,
    slicer_gaps: OrdMap<String, Arc<[PivotItem]>>,
    slicer_looks: Option<Arc<std::collections::BTreeMap<String, SlicerLook>>>,
    timeline_looks: Option<Arc<std::collections::BTreeMap<String, TimelineLook>>>,
    external: OrdMap<ExternalId, Option<Arc<[u8]>>>,
    formula_cache: OrdMap<CellAddress, Option<CalculatedValue>>,
    stale_caches: OrdSet<CellAddress>,
    calculation_chain: Option<Arc<[CellAddress]>>,
    issues: OrdMap<Option<ObjectId>, Vector<Diagnostic>>,
    guards: OrdMap<u32, Arc<GuardedPart>>,
    fonts: OrdMap<diagnostics::FontKey, diagnostics::FontRuns>,
    unread: Option<Arc<Vec<UnreadContent>>>,
    /// Cells whose whole text has one family. The others are in `fonts`.
    cell_fonts: CellMap<Arc<str>>,
}

impl Model {
    fn same_content(&self, other: &Self) -> bool {
        self.objects == other.objects
            && self.deck.same_content(&other.deck)
            && self.workbook == other.workbook
            && self.comments == other.comments
            && self.styles == other.styles
            && self.names == other.names
            && self.theme == other.theme
            && self.default_fonts == other.default_fonts
            && self.word_settings == other.word_settings
            && self.document_language == other.document_language
            && self.document_format == other.document_format
            && self.character_widths == other.character_widths
            && self.plain_bold == other.plain_bold
            && self.plain_of_office == other.plain_of_office
            && self.sheet_palette == other.sheet_palette
            && self.table_styles == other.table_styles
            && self.slicer_gaps == other.slicer_gaps
            && self.slicer_looks == other.slicer_looks
            && self.timeline_looks == other.timeline_looks
            && self.external == other.external
            && self.running == other.running
            && self.guards == other.guards
            && (self.order.ptr_eq(&other.order) || self.order == other.order)
    }

    /// A copy to go back to when reading a part fails. It shares everything that stays the same.
    pub fn trial(&self) -> Self {
        self.fork()
    }

    pub(crate) fn fork(&self) -> Self {
        Self {
            deck: self.deck.clone(),
            workbook: self.workbook.clone(),
            comments: self.comments.clone(),
            objects: self.objects.clone(),
            order: self.order.clone(),
            order_cache: Arc::clone(&self.order_cache),
            fits: self.fits.clone(),
            incoming: self.incoming.clone(),
            owners: self.owners.clone(),
            running: self.running.clone(),
            guards: self.guards.clone(),
            chart_tables: self.chart_tables.clone(),
            chart_rules: self.chart_rules,
            styles: self.styles.clone(),
            names: self.names.clone(),
            style_keys: self.style_keys.clone(),
            theme: self.theme.clone(),
            default_fonts: self.default_fonts.clone(),
            word_settings: self.word_settings.clone(),
            document_language: self.document_language.clone(),
            document_format: self.document_format.clone(),
            character_widths: self.character_widths,
            plain_bold: self.plain_bold,
            plain_of_office: self.plain_of_office,
            format_rule: self.format_rule,
            sheet_palette: self.sheet_palette.clone(),
            table_styles: self.table_styles.clone(),
            slicer_gaps: self.slicer_gaps.clone(),
            slicer_looks: self.slicer_looks.clone(),
            timeline_looks: self.timeline_looks.clone(),
            external: self.external.clone(),
            formula_cache: self.formula_cache.clone(),
            stale_caches: self.stale_caches.clone(),
            calculation_chain: self.calculation_chain.clone(),
            issues: self.issues.clone(),
            fonts: self.fonts.clone(),
            unread: self.unread.clone(),
            cell_fonts: self.cell_fonts.clone(),
        }
    }

    pub fn calculation_chain(&self) -> &[CellAddress] {
        self.calculation_chain.as_deref().unwrap_or_default()
    }

    pub fn record_calculation_chain(&mut self, hints: Vec<CellAddress>) -> Result<(), ModelError> {
        let mut seen = BTreeSet::new();
        for &cell in &hints {
            if !seen.insert(cell)
                || self.sheet(cell.table).is_none()
                || !matches!(self.object(cell.table)?,Object::Table(table) if table.formula(cell.row,cell.column).is_some())
            {
                return Err(ModelError::InvalidCell(cell));
            }
        }
        self.calculation_chain = (!hints.is_empty()).then(|| hints.into());
        Ok(())
    }

    pub fn record_external(
        &mut self,
        initial: Option<Arc<[u8]>>,
    ) -> Result<ExternalKey, ModelError> {
        let id = ExternalId(allocate(&NEXT_ID)?);
        self.external.insert(id, initial);
        Ok(ExternalKey(id))
    }

    pub fn external(&self, id: ExternalId) -> Result<Option<&[u8]>, ModelError> {
        self.external
            .get(&id)
            .map(Option::as_deref)
            .ok_or(ModelError::WrongDocument)
    }

    pub fn order(&self) -> &[ObjectId] {
        self.order_cache
            .get_or_init(|| self.order.iter().copied().collect())
    }

    fn edit_order(&mut self) -> &mut Vector<ObjectId> {
        self.calculation_chain = None;
        if let Some(cache) = Arc::get_mut(&mut self.order_cache) {
            cache.take();
        } else {
            self.order_cache = Arc::default();
        }
        &mut self.order
    }

    pub fn move_to(&mut self, id: ObjectId, index: usize) -> Result<(), ModelError> {
        if self.owners.contains_key(&id) {
            return Err(ModelError::InvalidLocation);
        }
        let old = self
            .order
            .index_of(&id)
            .ok_or(ModelError::MissingObject(id))?;
        if index >= self.order.len() {
            return Err(ModelError::InvalidPosition {
                index,
                len: self.order.len(),
            });
        }
        if old != index {
            self.check_slide_movement(id)?;
            let mut count = 1;
            if matches!(self.object(id)?, Object::Paragraph(_)) {
                for &next in self.order.iter().skip(old + 1) {
                    if self
                        .entry(next)?
                        .picture_anchor
                        .is_none_or(|(parent, _)| parent != id)
                    {
                        break;
                    }
                    count += 1;
                }
            }
            if (old..old + count).contains(&index) {
                return Ok(());
            }
            self.workbook.sheet_removed(old);
            self.workbook.sheet_inserted(index);
            self.release_unread(id, old, false);
            self.leave_section(id, old + count)?;
            let order = self.edit_order();
            if old < index {
                for _ in 0..count {
                    let moving = order.remove(old);
                    order.insert(index, moving);
                }
            } else {
                for offset in 0..count {
                    let moving = order.remove(old + offset);
                    order.insert(index + offset, moving);
                }
            }
            // Nothing stands before it that it could belong to, so it begins the first section.
            if index == 0 {
                self.enter_section(id)?;
            }
        }
        Ok(())
    }

    fn entry(&self, id: ObjectId) -> Result<&Entry, ModelError> {
        self.objects.get(&id).ok_or(ModelError::MissingObject(id))
    }

    pub fn object_id(&self, value: u64) -> Result<ObjectId, ModelError> {
        let id = ObjectId(value);
        self.entry(id).map(|_| id)
    }

    pub fn object(&self, id: ObjectId) -> Result<&Object, ModelError> {
        Ok(&self.entry(id)?.object)
    }

    pub fn dependents(
        &self,
        id: ObjectId,
    ) -> Result<impl Iterator<Item = ObjectId> + '_, ModelError> {
        self.entry(id)?;
        Ok(self
            .incoming
            .range((id, ObjectId(0))..=(id, ObjectId(u64::MAX)))
            .map(|&(_, source)| source))
    }

    fn validate(
        &self,
        id: Option<ObjectId>,
        object: &Object,
        slide: Option<SlideId>,
    ) -> Result<(), ModelError> {
        if let Some(current) = id
            && self.slide_media(current)?.is_some()
            && !matches!(
                object,
                Object::Drawing(Drawing {
                    shape: Shape::Picture(_) | Shape::Rectangle,
                    ..
                })
            )
        {
            return Err(ModelError::InvalidMedia);
        }
        self.check_stories(id, object)?;
        self.check_chart_tables(id, object)?;
        if let Object::Chart(chart) = object {
            chart.validate()?;
        }
        if let Object::Equation(equation) = object {
            equation.validate()?;
        }
        if let Object::Drawing(drawing) = object {
            self.check_graphic(id, &drawing.shape, slide)?;
            self.check_slide_relations(id, &drawing.shape, slide)?;
        }
        if let Object::Table(table) = object {
            table.check_annotations(self, id)?;
            table.check_pivots(self, id)?;
            table.check_structured(self, id)?;
            if let Some(grid) = table.grid() {
                grid.validate(table.rows(), table.columns())
                    .map_err(|_| ModelError::InvalidLocation)?;
            }
            if let Some(id) = id
                && let Object::Table(old) = self.object(id)?
            {
                for style in old.cells.changed_styles(&table.cells) {
                    self.style(style)?;
                }
            } else {
                for style in table.cells().filter_map(|(_, cell)| cell.style) {
                    self.style(style)?;
                }
            }
        }
        for link in object.relations() {
            if Some(link.target()) == id {
                return Err(ModelError::SelfReference(link.target()));
            }
            link.check(self.object(link.target())?)?;
        }
        if let Some(id) = id {
            if let Object::Table(old) = self.object(id)?
                && !matches!(object, Object::Table(new) if new.rows() == old.rows() && new.columns() == old.columns())
            {
                self.check_sheet_sources(id, Some(object))?;
            }
            for source in self.dependents(id)? {
                if self
                    .entry(source)?
                    .picture_anchor
                    .is_some_and(|(target, _)| target == id)
                    && !matches!(object, Object::Paragraph(_))
                {
                    return Err(ModelError::ObjectInUse { target: id, source });
                }
                for link in self
                    .object(source)?
                    .relations()
                    .filter(|link| link.target() == id)
                {
                    link.check(object)?;
                }
            }
        }
        Ok(())
    }

    pub fn insert(&mut self, object: Object) -> Result<ObjectId, ModelError> {
        self.insert_at(object, self.deck.last(), self.order.len())
    }

    fn insert_at(
        &mut self,
        object: Object,
        slide: Option<SlideId>,
        position: usize,
    ) -> Result<ObjectId, ModelError> {
        let id = self.create(object, slide)?;
        self.edit_order().insert(position, id);
        self.workbook.sheet_inserted(position);
        Ok(id)
    }

    /// Stores an object that no list holds yet.
    fn create(&mut self, object: Object, slide: Option<SlideId>) -> Result<ObjectId, ModelError> {
        self.validate(None, &object, slide)?;
        let id = ObjectId(allocate(&NEXT_ID)?);
        self.store(id, object, slide);
        Ok(id)
    }

    fn store(&mut self, id: ObjectId, object: Object, slide: Option<SlideId>) {
        self.incoming
            .extend(object.relations().map(|link| (link.target(), id)));
        self.objects.insert(
            id,
            Entry {
                object: Arc::new(object),
                style: None,
                source: None,
                runs: runs::Runs::default(),
                paragraph: ParagraphFormat::default(),
                properties: None,
                revisions: None,
                decided: None,
                joined: None,
                divided: None,
                formats: None,
                slide,
                slide_object: None,
                box_design: None,
                slide_link: None,
                show_action: None,
                slide_frame: None,
                slide_media: None,
                drawing_style: None,
                picture_layout: None,
                picture_anchor: None,
                picture_layer: None,
                equation_sizes: None,
                equation_alignment: None,
                fitted: None,
            },
        );
    }

    pub fn copy_source(&self, id: ObjectId) -> Option<ObjectId> {
        self.objects.get(&id)?.source
    }

    pub fn duplicate(&mut self, id: ObjectId) -> Result<ObjectId, ModelError> {
        if self.object(id)?.has_blocks() {
            return self.duplicate_tree(id);
        }
        if self.chart_data_table(id).is_some() {
            return self.duplicate_tree(id);
        }
        self.duplicate_entry(id, true)
    }

    /// Copies one object without the blocks in it. Only a listed copy enters the body.
    fn duplicate_entry(&mut self, id: ObjectId, listed: bool) -> Result<ObjectId, ModelError> {
        let mut entry = self.entry(id)?.clone();
        self.check_copy(id)?;
        if entry.slide.is_some()
            && matches!(
                entry.object.as_ref(),
                Object::Drawing(Drawing {
                    shape: Shape::Group(_),
                    ..
                })
            )
        {
            return self.duplicate_slide_group(id);
        }
        if let Some((owner, at)) = entry.picture_anchor {
            self.check_anchor_position(owner, at)?;
        }
        review::check_structure(&entry)?;
        let worksheet = self.sheet(id).is_some();
        if let Object::Table(table) = entry.object.as_ref()
            && (!table.pivots().is_empty() || !table.structured_tables().is_empty())
        {
            return Err(ModelError::InvalidLocation);
        }
        let copy = ObjectId(allocate(&NEXT_ID)?);
        if let Object::Table(table) = entry.object.as_ref()
            && table.has_stories()
        {
            let mut next = table.clone();
            next.clear_stories();
            entry.object = Arc::new(Object::Table(next));
        }
        if let Object::Drawing(Drawing {
            shape: Shape::StoryBox(_),
            ..
        }) = entry.object.as_ref()
            && let Object::Drawing(Drawing {
                shape: Shape::StoryBox(frame),
                ..
            }) = Arc::make_mut(&mut entry.object)
        {
            frame.blocks.clear();
        }
        if let Object::Table(table) = entry.object.as_ref()
            && !(table.annotations().is_empty()
                && table.drawings().is_empty()
                && table.links().is_empty())
        {
            let mut next = table.clone();
            next.rebind_annotations(id, copy);
            next.rebind_drawings(id, copy);
            next.rebind_links(id, copy);
            entry.object = Arc::new(Object::Table(next));
        }
        entry.source = Some(entry.source.unwrap_or(id));
        // The copy stands in the section where it is put and does not begin another one.
        if let Some(properties) = &mut entry.properties
            && properties.section.is_some()
        {
            Arc::make_mut(properties).section = None;
        }
        entry.picture_layer = None;
        entry.divided = None;
        let position = if entry.slide == self.deck.last() {
            self.order.len()
        } else {
            self.order()
                .iter()
                .rposition(|key| self.objects[key].slide == entry.slide)
                .ok_or(ModelError::MissingObject(id))?
                + 1
        };
        self.comments.duplicate(id, copy, worksheet)?;
        self.incoming
            .extend(entry.object.relations().map(|link| (link.target(), copy)));
        if let Some((owner, _)) = entry.picture_anchor {
            self.incoming.insert((owner, copy));
        }
        self.objects.insert(copy, entry);
        if listed {
            self.edit_order().insert(position, copy);
            self.workbook.sheet_inserted(position);
        }
        self.copy_diagnostics(id, copy);
        self.workbook.duplicate_sheet(id, copy);
        if !self.formula_cache.is_empty() {
            let edge = |n| CellAddress {
                table: id,
                row: n,
                column: n,
            };
            for (&cell, cache) in self.formula_cache.clone().range(edge(0)..=edge(u32::MAX)) {
                let duplicate = CellAddress {
                    table: copy,
                    ..cell
                };
                self.formula_cache.insert(duplicate, cache.clone());
                if self.stale_caches.contains(&cell) {
                    self.stale_caches.insert(duplicate);
                }
            }
        }
        self.place_media_call(copy)?;
        Ok(copy)
    }

    pub fn replace(&mut self, id: ObjectId, object: Object) -> Result<(), ModelError> {
        let previous = self.entry(id)?;
        if previous.object.as_ref() == &object {
            return Ok(());
        }
        self.check_slide_replacement(id, &object)?;
        self.validate(Some(id), &object, previous.slide)?;
        let picture_wrap = if let Object::Drawing(drawing) = &object
            && matches!(drawing.shape, Shape::Picture(_) | Shape::StoryBox(_))
        {
            Some(if let Some(layout) = &previous.picture_layout {
                layout.validate(drawing)?;
                layout.wrap
            } else {
                PictureLayout::for_drawing(drawing).wrap
            })
        } else {
            None
        };
        self.comments
            .check_object(id, Some((&previous.object, &object)))?;
        let blocks = self.moved_blocks(id, &object);
        let (properties, revisions) = match (previous.object.as_ref(), &object) {
            (Object::Paragraph(old), Object::Paragraph(new)) => {
                let edits = [text_change(old, new)];
                (
                    paragraph::rebase(id, &previous.properties, old, new, &edits)?,
                    review::rebase(&previous.revisions, old, new, &edits)?,
                )
            }
            _ => {
                if let Some(props) = &previous.properties {
                    props.locked(id)?;
                }
                review::check_structure(previous)?;
                (None, None)
            }
        };
        let before: BTreeSet<_> = previous.object.relations().map(Relation::target).collect();
        let after: BTreeSet<_> = object.relations().map(Relation::target).collect();
        let anchor = previous.picture_anchor;
        // An equation keeps its place in the text while it changes.
        let in_place = matches!(
            (&*previous.object, &object),
            (Object::Equation(_), Object::Equation(_))
        );
        if let (Object::Paragraph(old), Object::Paragraph(new)) = (&*previous.object, &object) {
            let moved = self.rebased_pictures(id, old, &[text_change(old, new)])?;
            self.move_pictures(moved)?;
        }
        if let Some((owner, at)) = anchor
            && picture_wrap.is_none()
            && !in_place
        {
            self.check_anchor_position(owner, at)?;
            self.incoming.remove(&(owner, id));
        }
        if !self.formula_cache.is_empty()
            && let Object::Table(old) = self.object(id)?
        {
            let mut expired = Vec::new();
            if let Object::Table(new) = &object {
                expired = self.expired_group_caches(id, old, new);
                for (row, column) in old.cells.diff(&new.cells).map(changes::changed_key) {
                    let cell = CellAddress {
                        table: id,
                        row,
                        column,
                    };
                    if !self.formula_cache.contains_key(&cell) {
                        continue;
                    }
                    if old.formula(row, column).is_some()
                        && old.formula(row, column) == new.formula(row, column)
                        && old.cell(row, column).map(|c| &c.text)
                            == new.cell(row, column).map(|c| &c.text)
                    {
                        continue;
                    }
                    if !old.same_value(new, row, column) {
                        expired.push(cell);
                    }
                }
            } else {
                let edge = |n| CellAddress {
                    table: id,
                    row: n,
                    column: n,
                };
                expired.extend(
                    self.formula_cache
                        .range(edge(0)..=edge(u32::MAX))
                        .map(|(&cell, _)| cell),
                );
            }
            for cell in expired {
                self.forget_formula_cache(cell);
            }
        }
        self.calculation_chain = None;
        self.rebase_fonts(id, &object);
        for &target in before.difference(&after) {
            self.incoming.remove(&(target, id));
        }
        for &target in after.difference(&before) {
            self.incoming.insert((target, id));
        }
        self.retarget_text(id, &object, None)?;
        match &object {
            Object::Chart(next) => self.retarget_chart(id, next)?,
            Object::Table(next) => self.retarget_data(id, next)?,
            _ => {}
        }
        let entry = self
            .objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?;
        if !matches!(
            (&*entry.object, &object),
            (Object::Paragraph(_), Object::Paragraph(_))
        ) {
            entry.paragraph = ParagraphFormat::default();
        }
        match (diagnostics::text(&entry.object), diagnostics::text(&object)) {
            (Some(old), Some(new)) if old != new => {
                entry.runs = entry.runs.replaced(old.len());
                entry.divided = None;
                if entry.formats.is_some() {
                    let edits = [text_change(old, new)];
                    let links = entry.properties.as_ref();
                    let plain = links.map(|p| reference::plain(p, &edits));
                    formatting::rebase(&mut entry.formats, &edits, old, &plain.unwrap_or_default());
                }
                slide::rebase_box(&mut entry.box_design, &[text_change(old, new)], old);
            }
            (Some(_), Some(_)) => {}
            _ => {
                entry.runs = runs::Runs::default();
                entry.divided = None;
                entry.formats = None;
            }
        }
        if !matches!(
            object,
            Object::Drawing(Drawing {
                shape: Shape::TextBox(_),
                ..
            })
        ) {
            entry.box_design = None;
        } else if let Some(design) = &mut entry.box_design
            && (design.inherit_frame || design.frameless)
            && let (Object::Drawing(old), Object::Drawing(new)) = (&*entry.object, &object)
            && SlideRect::from(old) != SlideRect::from(new)
        {
            let design = Arc::make_mut(design);
            design.inherit_frame = false;
            design.frameless = false;
        }
        if !matches!(
            object,
            Object::Drawing(Drawing {
                shape: Shape::Group(_),
                ..
            })
        ) && let Some(settings) = &mut entry.slide_object
            && settings.child_space.is_some()
        {
            Arc::make_mut(settings).child_space = None;
        }
        if !matches!(object, Object::Drawing(_)) {
            entry.drawing_style = None;
        }
        if picture_wrap.is_none() {
            entry.picture_layout = None;
            if !in_place {
                entry.picture_anchor = None;
            }
        }
        if matches!(picture_wrap, None | Some(WrapMode::Inline)) {
            entry.picture_layer = None;
        }
        if !matches!(object, Object::Chart(_) | Object::Table(_)) {
            entry.slide_frame = None;
        }
        if !matches!(object, Object::Equation(_)) {
            entry.equation_alignment = None;
        }
        entry.equation_sizes =
            equation::kept_sizes(entry.equation_sizes.as_ref(), &entry.object, &object);
        entry.properties = properties;
        let changes = std::mem::replace(&mut entry.revisions, revisions);
        entry.object = Arc::new(object);
        for (block, cell) in blocks {
            self.owners.insert(block, story::Owner::Story(cell.into()));
        }
        if let Some(changes) = changes {
            self.leave_moved(&changes, id)?;
            self.relink_changes(id)?;
        }
        Ok(())
    }

    pub fn remove(&mut self, id: ObjectId) -> Result<Object, ModelError> {
        if let Some(object) = self.remove_reviewed(id)? {
            return Ok(object);
        }
        if self.owners.contains_key(&id)
            || self.chart_data_table(id).is_some()
            || self.object(id)?.has_blocks()
        {
            return self.remove_tree(id);
        }
        let index = self.check_remove(id)?;
        self.release_section(id, index)?;
        self.take_out(id, index)
    }

    /// Removes an object and leaves the sections alone, because the end of its text stands elsewhere.
    pub(crate) fn remove_shell(&mut self, id: ObjectId) -> Result<Object, ModelError> {
        if self.owners.contains_key(&id) {
            return self.remove_tree(id);
        }
        let index = self.check_remove(id)?;
        self.take_out(id, index)
    }

    fn check_remove(&self, id: ObjectId) -> Result<usize, ModelError> {
        self.check_slide_movement(id)?;
        if matches!(self.object(id)?, Object::Table(_)) {
            self.check_sheet_sources(id, None)?;
        }
        if let Some(source) = self.dependents(id)?.next() {
            return Err(ModelError::ObjectInUse { target: id, source });
        }
        let index = self.index(id)?;
        self.check_detach(id)?;
        Ok(index)
    }

    fn take_out(&mut self, id: ObjectId, index: usize) -> Result<Object, ModelError> {
        let object = self.detach(id)?;
        self.edit_order().remove(index);
        self.workbook.sheet_removed(index);
        self.workbook.release_drawings(id);
        self.release_unread(id, index, true);
        Ok(Arc::unwrap_or_clone(object))
    }

    fn check_detach(&self, id: ObjectId) -> Result<(), ModelError> {
        self.comments.check_object(id, None)?;
        review::check_structure(self.entry(id)?)?;
        if let Some((owner, at)) = self.entry(id)?.picture_anchor {
            self.check_anchor_removal(owner, at)?;
        }
        if let Some(props) = &self.entry(id)?.properties {
            props.locked(id)?;
        }
        Ok(())
    }

    fn detach(&mut self, id: ObjectId) -> Result<Arc<Object>, ModelError> {
        self.check_detach(id)?;
        let entry = self
            .objects
            .remove(&id)
            .ok_or(ModelError::MissingObject(id))?;
        for link in entry.object.relations() {
            self.incoming.remove(&(link.target(), id));
        }
        if let Some((owner, _)) = entry.picture_anchor {
            self.incoming.remove(&(owner, id));
        }
        if let Some(slide) = entry.slide {
            self.drop_media_calls(slide, id)?;
        }
        self.remove_fonts(id);
        self.issues.remove(&Some(id));
        self.workbook.remove_sheet(id);
        if !self.formula_cache.is_empty() {
            let start = CellAddress {
                table: id,
                row: 0,
                column: 0,
            };
            let end = CellAddress {
                table: id,
                row: u32::MAX,
                column: u32::MAX,
            };
            for (cell, _) in self.formula_cache.clone().range(start..=end) {
                self.forget_formula_cache(*cell);
            }
        }
        Ok(entry.object)
    }

    pub fn set_style(&mut self, id: ObjectId, style: Option<StyleId>) -> Result<(), ModelError> {
        if let Some(key) = style
            && let Some(meta) = self.named_style(key)?
            && (meta.kind != StyleKind::Paragraph
                || !matches!(self.object(id)?, Object::Paragraph(_)))
        {
            return Err(ModelError::InvalidLocation);
        }
        if self.object_style(id)? == style {
            return Ok(());
        }
        self.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .style = style;
        Ok(())
    }

    pub fn object_style(&self, id: ObjectId) -> Result<Option<StyleId>, ModelError> {
        Ok(self.entry(id)?.style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_exhaustion_does_not_wrap_or_reuse() {
        let counter = AtomicU64::new(u64::MAX - 1);
        assert_eq!(allocate(&counter), Ok(u64::MAX - 1));
        for _ in 0..2 {
            assert_eq!(allocate(&counter), Err(ModelError::IdExhausted));
        }
    }
}
