use std::ops::Range;

use super::{Cause, Site};
use crate::model::{
    AlignTo, CellAddress, CellRange, CellValue, Comment, CommentId, CommentReply, CommentTarget,
    Crop, CustomShow, Drawing, EMU_PER_TWIP, Format, LayerOrder, MatchSize, Model, ModelError,
    Object, ObjectId, Page, ParagraphFormat, ParagraphPlace, ParagraphProperties, Picture, Place,
    PreferredWidth, Shape, SheetVisibility, ShowAction, ShowSetup, SlideAlign, SlideAxis, SlideId,
    SlideRect, SlideResize, SlideSection, SlideSetup, SlideSize, SlideTransition, StoryId, Style,
    StyleId, Table, TableLayout, Transaction, VectorPath,
};
use crate::render::picture_data;
use crate::table::remap::{self, SortKey};
use crate::table::{edit, workbook};
use crate::text::Fonts;
use crate::{Credential, DocumentApp, EditTarget, FileError, Input, Protected, protect};

/// Cells one fill may write.
const FILL_CELLS: usize = 1_048_576;

/// Objects of one slide that change together.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selected {
    pub slide: SlideId,
    pub objects: Vec<ObjectId>,
}

/// The outline or content of a new drawing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Figure {
    Rectangle,
    Ellipse,
    Path(VectorPath),
    TextBox(String),
    /// Encoded picture bytes. They are only read where the document lives.
    Picture {
        bytes: Vec<u8>,
        crop: Crop,
        alt_text: String,
    },
}

/// One change inside a transaction. The names are those of the command line's edit manifest.
#[derive(Clone, Debug, PartialEq)]
pub enum Operation {
    ReplaceText {
        target: EditTarget,
        bytes: Range<usize>,
        text: String,
    },
    FormatText {
        object: ObjectId,
        bytes: Range<usize>,
        format: Format,
    },
    /// The paragraph takes the format of the one it is put before. Without `before` it goes to the
    /// end of the document. A block of a table cell gets it into its own cell.
    InsertParagraph {
        before: Option<ObjectId>,
        text: String,
    },
    /// The paragraph goes on with the format of this one, or with the style that follows its style.
    InsertParagraphAfter {
        after: ObjectId,
        text: String,
    },
    RemoveObject(ObjectId),
    SetCell {
        cell: CellAddress,
        value: CellValue,
    },
    /// `values` holds the range row by row.
    SetRange {
        range: CellRange,
        values: Vec<CellValue>,
    },
    SetNumberFormat {
        range: CellRange,
        code: Option<String>,
    },
    AddSheet {
        name: String,
    },
    RenameSheet {
        sheet: ObjectId,
        name: String,
    },
    MoveSheet {
        sheet: ObjectId,
        to: usize,
    },
    SetNotes {
        slide: SlideId,
        text: String,
    },
    HideSlide {
        slide: SlideId,
        hidden: bool,
    },
    MoveSlide {
        slide: SlideId,
        to: usize,
    },
    RemoveSlide(SlideId),
    Duplicate(ObjectId),
    MoveObject {
        object: ObjectId,
        to: usize,
    },
    SetParagraphFormat {
        object: ObjectId,
        format: ParagraphFormat,
    },
    SetStyle {
        object: ObjectId,
        style: Option<StyleId>,
    },
    InsertStyle(Style),
    UpdateStyle {
        id: StyleId,
        style: Style,
    },
    RemoveStyle(StyleId),
    /// Without `before` the table goes to the end of the document. A block of a table cell gets
    /// it into its own cell.
    InsertTable {
        before: Option<ObjectId>,
        rows: u32,
        columns: u32,
    },
    /// Without `slide` the drawing goes to the end of the document.
    InsertDrawing {
        slide: Option<SlideId>,
        frame: SlideRect,
        figure: Figure,
    },
    InsertComment(Comment),
    /// Starts a threaded comment on a cell, where `InsertComment` adds a note.
    InsertThread(Comment),
    ReplyToComment {
        id: CommentId,
        reply: CommentReply,
    },
    ResolveComment {
        id: CommentId,
        resolved: bool,
    },
    EditComment {
        id: CommentId,
        text: String,
    },
    EditNote {
        id: CommentId,
        text: String,
    },
    ShowNote {
        id: CommentId,
        visible: bool,
    },
    RemoveComment(CommentId),
    CopySheet {
        sheet: ObjectId,
        name: String,
    },
    SetSheetVisibility {
        sheet: ObjectId,
        visibility: SheetVisibility,
    },
    /// Lifts or sets the protection of a worksheet. One with a key needs it to be lifted, and a
    /// new one takes a key if there is one.
    ProtectSheet {
        sheet: ObjectId,
        protect: bool,
        key: Option<Credential>,
    },
    /// The same for the list of worksheets.
    ProtectStructure {
        protect: bool,
        key: Option<Credential>,
    },
    /// Lifts or sets the protection of a table in a text document, or of the innermost section that
    /// holds this block. Only parts that the file has can be protected, and only sections take a key.
    ProtectPart {
        object: ObjectId,
        protect: bool,
        key: Option<Credential>,
    },
    DefineName {
        sheet: Option<ObjectId>,
        name: String,
        source: String,
    },
    RemoveDefinedName {
        sheet: Option<ObjectId>,
        name: String,
    },
    MergeCells(CellRange),
    SplitCells(CellAddress),
    FillCells {
        source: CellRange,
        destination: CellRange,
    },
    /// Inserts or deletes whole rows or columns.
    ResizeSheet {
        sheet: ObjectId,
        axis: edit::Axis,
        at: u32,
        count: u32,
        change: edit::Resize,
    },
    SetArrayFormula {
        range: CellRange,
        formula: String,
    },
    ClearArrayFormula(CellRange),
    CopyRange {
        source: CellRange,
        to: CellAddress,
    },
    MoveRange {
        source: CellRange,
        to: CellAddress,
    },
    /// Cuts cells and inserts them before others, which move down or to the right. On the same
    /// sheet and in the same columns or rows, the cells between close up.
    InsertCut {
        source: CellRange,
        before: CellAddress,
        /// Rows moves cells down, columns to the right.
        axis: edit::Axis,
    },
    SortRows {
        range: CellRange,
        keys: Vec<SortKey>,
    },
    InsertSlide {
        at: usize,
    },
    DuplicateSlide(SlideId),
    SetSlideSize(SlideSize),
    ResizeSlides {
        size: SlideSize,
        how: SlideResize,
    },
    SetSlideLink {
        object: ObjectId,
        target: Option<SlideId>,
    },
    SetSections(Vec<SlideSection>),
    SetCustomShows(Vec<CustomShow>),
    SetSlideSetup(SlideSetup),
    SetShowSetup(ShowSetup),
    SetShowAction {
        object: ObjectId,
        action: Option<ShowAction>,
    },
    SetTransition {
        slide: SlideId,
        transition: SlideTransition,
    },
    SetAllTransitions(SlideTransition),
    SetSlideFrame {
        object: ObjectId,
        frame: SlideRect,
    },
    MoveObjects {
        selected: Selected,
        by_emu: [i64; 2],
    },
    AlignObjects {
        selected: Selected,
        align: SlideAlign,
        to: AlignTo,
    },
    DistributeObjects {
        selected: Selected,
        axis: SlideAxis,
    },
    MatchObjectSize {
        selected: Selected,
        size: MatchSize,
    },
    /// Turns by 60000ths of a degree, around the middle of the selection without `center_emu`.
    RotateObjects {
        selected: Selected,
        angle: i32,
        center_emu: Option<[i64; 2]>,
    },
    CropObjects {
        selected: Selected,
        crop: Crop,
    },
    OrderObjects {
        selected: Selected,
        order: LayerOrder,
    },
    GroupObjects(Selected),
    SplitGroups(Selected),
    ConnectObjects {
        start: ObjectId,
        end: ObjectId,
    },
}

fn first_cell(range: CellRange) -> Site {
    Site::Cell(CellAddress {
        table: range.table,
        row: range.first_row,
        column: range.first_column,
    })
}

/// Adds an object at the end of the body or before another one, in the body or in its cell.
fn insert(
    tx: &mut Transaction<'_>,
    before: Option<ObjectId>,
    object: Object,
) -> Result<ObjectId, ModelError> {
    let Some(next) = before else {
        return tx.insert(object);
    };
    match tx.model().place(next)? {
        Place::Body(at) => {
            let id = tx.insert(object)?;
            tx.move_to(id, at)?;
            Ok(id)
        }
        Place::Story { story, index } => tx.insert_in_story(story, index, object),
        Place::ChartData(_) => Err(ModelError::InvalidLocation),
    }
}

/// The width for a new table: the column of its section or the inside of its cell.
fn room(model: &Model, before: ObjectId) -> Result<Option<u32>, ModelError> {
    let inside = |page: Page| page.width.checked_sub(page.left + page.right + page.gutter);
    match model.place(before)? {
        Place::Body(index) => {
            let section = model.section_at(index);
            if let Some(column) = section.and_then(|section| section.columns.first()) {
                return Ok(Some(column.width));
            }
            Ok(inside(
                section.map_or_else(Page::default, |section| section.page),
            ))
        }
        Place::Story {
            story: StoryId::Header { section, .. },
            ..
        } => {
            let section = model.paragraph_properties(section)?.section.as_deref();
            Ok(inside(
                section.map_or_else(Page::default, |section| section.page),
            ))
        }
        Place::Story {
            story: StoryId::Box(id),
            ..
        } => {
            let Object::Drawing(drawing) = model.object(id)? else {
                return Err(ModelError::InvalidLocation);
            };
            let inside = drawing.shape.room(drawing.width_emu);
            Ok(inside.and_then(|emu| u32::try_from(emu / EMU_PER_TWIP as u64).ok()))
        }
        Place::Story {
            story: StoryId::Cell(cell),
            ..
        } => {
            let Object::Table(table) = model.object(cell.table)? else {
                return Err(ModelError::InvalidLocation);
            };
            let Some(layout) = table.document_layout() else {
                return Ok(None);
            };
            let span = table
                .cell(cell.row, cell.column)
                .map_or(1, |cell| cell.column_span);
            let columns = cell.column as usize..(cell.column + span) as usize;
            let Some(widths) = layout.widths.get(columns).filter(|w| !w.contains(&0)) else {
                return Ok(None);
            };
            let [_, right, _, left] =
                layout.word_cell_margins(model.word_settings(), cell.row, cell.column);
            Ok(widths.iter().sum::<u32>().checked_sub(left + right))
        }
        Place::ChartData(_) => Err(ModelError::InvalidLocation),
    }
}

/// Word 16 divides the room between the columns of a new table. The paragraphs in its cells take the
/// style, the list and the properties of the one before which the table goes in, and the look of its
/// first characters, but neither its indents from the left nor its borders and its fill.
fn insert_table(
    tx: &mut Transaction<'_>,
    before: Option<ObjectId>,
    mut table: Table,
) -> Result<(), ModelError> {
    let model = tx.model();
    let Some(source) = before else {
        return insert(tx, None, Object::Table(table)).map(drop);
    };
    if !matches!(model.object(source)?, Object::Paragraph(_)) {
        return insert(tx, before, Object::Table(table)).map(drop);
    }
    let (rows, columns) = (table.rows(), table.columns());
    if let Some(room) = room(model, source)?.filter(|room| *room >= columns) {
        let edge = |n: u32| (u64::from(room) * u64::from(n) / u64::from(columns)) as u32;
        let mut layout = TableLayout {
            fixed: true,
            right_to_left: model.resolved_paragraph(source)?.1.bidi == Some(true),
            widths: (0..columns).map(|n| edge(n + 1) - edge(n)).collect(),
            ..TableLayout::default()
        };
        if model.has_word_settings() {
            for (row, column) in (0..rows).flat_map(|row| (0..columns).map(move |n| (row, n))) {
                let width = layout.widths[column as usize];
                layout
                    .cells
                    .entry((row, column))
                    .or_default()
                    .preferred_width = Some(PreferredWidth::Twips(width));
            }
        }
        table
            .set_document_layout(layout)
            .map_err(|_| ModelError::InvalidLocation)?;
    }
    let (_, resolved) = model.resolved_paragraph(source)?;
    let properties = model.paragraph_properties(source)?;
    let mut flow = properties.flow.clone();
    flow.start = resolved.start.filter(|n| *n != 0).map(|_| 0);
    flow.first_line = resolved.first_line.filter(|n| *n != 0).map(|_| 0);
    flow.borders = None;
    flow.shading = None;
    flow.frame = None;
    if let Some(list) = &mut flow.numbering {
        list.restart = None;
    }
    if resolved.numbering.is_some() {
        (flow.start, flow.first_line) = (Some(0), Some(0));
    }
    let mut mark = model
        .text_formats(source)?
        .first()
        .filter(|run| run.bytes.start == 0)
        .map(|run| run.format.clone())
        .unwrap_or_default();
    let (mut style, mut format) = (model.object_style(source)?, model.paragraph_format(source)?);
    model.fit_blank(&mut style, &mut format, &mut mark)?;
    let given = ParagraphProperties {
        mark,
        flow,
        ..ParagraphProperties::default()
    };
    let id = insert(tx, before, Object::Table(table))?;
    if style.is_none()
        && format == ParagraphFormat::default()
        && given == ParagraphProperties::default()
    {
        return Ok(());
    }
    tx.adopt_cells(id)?;
    let Object::Table(table) = tx.model().object(id)? else {
        return Err(ModelError::InvalidLocation);
    };
    let blocks: Vec<_> = table
        .stories()
        .flat_map(|(_, story)| story)
        .copied()
        .collect();
    for block in blocks {
        tx.set_style(block, style)?;
        tx.set_paragraph_format(block, format)?;
        tx.set_paragraph_properties(block, given.clone())?;
    }
    Ok(())
}

fn owns_blocks(tx: &Transaction<'_>, table: ObjectId) -> Result<bool, ModelError> {
    Ok(matches!(tx.model().object(table)?, Object::Table(table) if table.has_stories()))
}

/// Joins the blocks of document cells. Cells of plain tables keep the rules of a worksheet.
fn merge_cells(tx: &mut Transaction<'_>, range: CellRange) -> Result<(), ModelError> {
    if !owns_blocks(tx, range.table)? {
        return edit::merge(tx, range);
    }
    if !matches!(tx.model().object(range.table)?, Object::Table(table) if range.fits(table)) {
        return Err(ModelError::InvalidRange(range));
    }
    let first = CellAddress {
        table: range.table,
        row: range.first_row,
        column: range.first_column,
    };
    tx.merge_cells(first, range.row_count, range.column_count)
}

fn split_cells(tx: &mut Transaction<'_>, cell: CellAddress) -> Result<(), ModelError> {
    if !owns_blocks(tx, cell.table)? {
        return edit::split(tx, cell);
    }
    tx.split_cell(cell)
}

fn insert_drawing(
    tx: &mut Transaction<'_>,
    slide: Option<SlideId>,
    frame: SlideRect,
    figure: &Figure,
) -> Result<(), Cause> {
    let shape = match figure {
        Figure::Rectangle => Shape::Rectangle,
        Figure::Ellipse => Shape::Ellipse,
        Figure::Path(path) => Shape::Path(path.clone()),
        Figure::TextBox(text) => Shape::TextBox(text.clone()),
        Figure::Picture {
            bytes,
            crop,
            alt_text,
        } => {
            let data = picture_data(bytes.as_slice().into())
                .map_err(|error| Cause::File(FileError::Image(error)))?;
            Shape::Picture(Picture {
                data,
                crop: *crop,
                alt_text: alt_text.clone(),
            })
        }
    };
    let drawing = Drawing {
        left_emu: frame.left_emu,
        top_emu: frame.top_emu,
        width_emu: frame.width_emu,
        height_emu: frame.height_emu,
        shape,
    };
    match slide {
        Some(slide) => tx.insert_on_slide(slide, drawing)?,
        None => tx.insert(Object::Drawing(drawing))?,
    };
    Ok(())
}

fn each_cell(
    range: CellRange,
    cancelled: &dyn Fn() -> bool,
    mut change: impl FnMut(CellAddress) -> Result<(), ModelError>,
) -> Result<(), ModelError> {
    let end = |first: u32, count: u32| {
        first
            .checked_add(count)
            .filter(|_| count != 0)
            .ok_or(ModelError::InvalidRange(range))
    };
    let rows = range.first_row..end(range.first_row, range.row_count)?;
    let columns = range.first_column..end(range.first_column, range.column_count)?;
    for row in rows {
        if cancelled() {
            return Err(ModelError::Cancelled);
        }
        for column in columns.clone() {
            change(CellAddress {
                table: range.table,
                row,
                column,
            })?;
        }
    }
    Ok(())
}

impl From<&CommentTarget> for Site {
    fn from(target: &CommentTarget) -> Self {
        match target {
            CommentTarget::Text { paragraph, .. } => Self::Object(*paragraph),
            CommentTarget::Cell(cell) => Self::Cell(*cell),
            CommentTarget::Slide { slide, .. } => Self::Slide(*slide),
        }
    }
}

impl Operation {
    pub(super) fn site(&self, model: &Model) -> Option<Site> {
        Some(match self {
            Self::ReplaceText { target, .. } => (*target).into(),
            Self::FormatText { object: id, .. }
            | Self::RemoveObject(id)
            | Self::RenameSheet { sheet: id, .. }
            | Self::MoveSheet { sheet: id, .. }
            | Self::Duplicate(id)
            | Self::MoveObject { object: id, .. }
            | Self::SetParagraphFormat { object: id, .. }
            | Self::SetStyle { object: id, .. }
            | Self::CopySheet { sheet: id, .. }
            | Self::SetSheetVisibility { sheet: id, .. }
            | Self::ProtectSheet { sheet: id, .. }
            | Self::ProtectPart { object: id, .. }
            | Self::ResizeSheet { sheet: id, .. }
            | Self::SetSlideLink { object: id, .. }
            | Self::SetShowAction { object: id, .. }
            | Self::SetSlideFrame { object: id, .. }
            | Self::InsertParagraphAfter { after: id, .. }
            | Self::ConnectObjects { start: id, .. } => Site::Object(*id),
            Self::InsertParagraph { before: id, .. }
            | Self::InsertTable { before: id, .. }
            | Self::DefineName { sheet: id, .. }
            | Self::RemoveDefinedName { sheet: id, .. } => Site::Object((*id)?),
            Self::InsertDrawing { slide, .. } => Site::Slide((*slide)?),
            Self::InsertComment(comment) | Self::InsertThread(comment) => (&comment.target).into(),
            Self::ReplyToComment { id, .. }
            | Self::ResolveComment { id, .. }
            | Self::EditComment { id, .. }
            | Self::EditNote { id, .. }
            | Self::ShowNote { id, .. }
            | Self::RemoveComment(id) => (&model.comment(*id).ok()?.target).into(),
            Self::MoveObjects { selected, .. }
            | Self::AlignObjects { selected, .. }
            | Self::DistributeObjects { selected, .. }
            | Self::MatchObjectSize { selected, .. }
            | Self::RotateObjects { selected, .. }
            | Self::CropObjects { selected, .. }
            | Self::OrderObjects { selected, .. }
            | Self::GroupObjects(selected)
            | Self::SplitGroups(selected) => Site::Slide(selected.slide),
            Self::SetCell { cell, .. } | Self::SplitCells(cell) => Site::Cell(*cell),
            Self::SetRange { range, .. }
            | Self::SetNumberFormat { range, .. }
            | Self::MergeCells(range)
            | Self::FillCells { source: range, .. }
            | Self::SetArrayFormula { range, .. }
            | Self::ClearArrayFormula(range)
            | Self::CopyRange { source: range, .. }
            | Self::MoveRange { source: range, .. }
            | Self::InsertCut { source: range, .. }
            | Self::SortRows { range, .. } => first_cell(*range),
            Self::AddSheet { .. }
            | Self::ProtectStructure { .. }
            | Self::InsertStyle(_)
            | Self::UpdateStyle { .. }
            | Self::RemoveStyle(_)
            | Self::InsertSlide { .. }
            | Self::SetSlideSize(_)
            | Self::ResizeSlides { .. }
            | Self::SetSections(_)
            | Self::SetCustomShows(_)
            | Self::SetSlideSetup(_)
            | Self::SetShowSetup(_)
            | Self::SetAllTransitions(_) => return None,
            Self::SetNotes { slide, .. }
            | Self::HideSlide { slide, .. }
            | Self::MoveSlide { slide, .. }
            | Self::RemoveSlide(slide)
            | Self::DuplicateSlide(slide)
            | Self::SetTransition { slide, .. } => Site::Slide(*slide),
        })
    }

    /// A comment goes where the document's own format can store it.
    fn check_app(&self, app: Option<DocumentApp>) -> Result<(), ModelError> {
        let Self::InsertComment(comment) = self else {
            return Ok(());
        };
        let fits = match &comment.target {
            CommentTarget::Text { .. } => DocumentApp::Doc,
            CommentTarget::Cell(_) => DocumentApp::Table,
            CommentTarget::Slide { .. } => DocumentApp::Show,
        };
        app.is_none_or(|app| app == fits)
            .then_some(())
            .ok_or(ModelError::InvalidLocation)
    }

    /// Rules that this step changes without a word, counted before it.
    pub(super) fn changed_rules(&self, model: &Model) -> Result<usize, ModelError> {
        match self {
            Self::MoveRange { source, to } => remap::changed_rules(model, *source, *to),
            Self::InsertCut { source, before, .. } if source.table != before.table => {
                remap::changed_rules(model, *source, *before)
            }
            _ => Ok(0),
        }
    }

    /// One step of a transaction that the caller runs.
    pub fn apply(
        &self,
        tx: &mut Transaction<'_>,
        (input, fonts): (Option<Input>, &Fonts),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), Cause> {
        self.check_app(input.map(Input::app))?;
        if let Self::InsertDrawing {
            slide,
            frame,
            figure,
        } = self
        {
            return insert_drawing(tx, *slide, *frame, figure);
        }
        let guarded = match self {
            Self::ProtectSheet {
                sheet,
                protect,
                key,
            } => Some((Protected::Sheet(*sheet), *protect, key)),
            Self::ProtectStructure { protect, key } => Some((Protected::Structure, *protect, key)),
            Self::ProtectPart {
                object,
                protect,
                key,
            } => Some((Protected::Part(*object), *protect, key)),
            _ => None,
        };
        if let Some((part, on, key)) = guarded {
            let done = protect(tx, input, part, on, key.as_ref(), cancelled);
            return done.map_err(|error| match error {
                FileError::Model(error) => Cause::Model(error),
                error => Cause::File(error),
            });
        }
        Ok(self.change(tx, fonts, cancelled)?)
    }

    fn change(
        &self,
        tx: &mut Transaction<'_>,
        fonts: &Fonts,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), ModelError> {
        let pick = |tx: &Transaction<'_>, selected: &Selected| {
            tx.model().select_objects(selected.slide, &selected.objects)
        };
        match self {
            Self::ReplaceText {
                target,
                bytes,
                text,
            } => tx.replace_utf8(*target, &[(bytes.clone(), text)]),
            Self::FormatText {
                object,
                bytes,
                format,
            } => crate::format_text(tx, fonts, *object, bytes.clone(), format),
            Self::InsertParagraph { before, text } => {
                let place = before.map_or(ParagraphPlace::End, ParagraphPlace::Before);
                tx.insert_paragraph(text.clone(), place).map(drop)
            }
            Self::InsertParagraphAfter { after, text } => {
                let place = ParagraphPlace::After(*after);
                tx.insert_paragraph(text.clone(), place).map(drop)
            }
            Self::RemoveObject(id) => tx.remove(*id).map(drop),
            Self::SetCell { cell, value } => edit::set_value(tx, *cell, value.clone()),
            Self::SetRange { range, values } => {
                let cells = u64::from(range.row_count) * u64::from(range.column_count);
                if values.len() as u64 != cells {
                    return Err(ModelError::InvalidRange(*range));
                }
                edit::set_values(tx, *range, values.iter().cloned(), cancelled)
            }
            Self::SetNumberFormat { range, code } => each_cell(*range, cancelled, |at| {
                edit::set_number_format(tx, at, code.clone())
            }),
            Self::AddSheet { name } => workbook::add_sheet(tx, name).map(drop),
            Self::RenameSheet { sheet, name } => workbook::rename_sheet(tx, *sheet, name),
            Self::MoveSheet { sheet, to } => workbook::move_sheet(tx, *sheet, *to),
            Self::SetNotes { slide, text } => tx.set_slide_notes(*slide, text.clone()),
            Self::HideSlide { slide, hidden } => tx.set_slide_hidden(*slide, *hidden),
            Self::MoveSlide { slide, to } => tx.move_slide(*slide, *to),
            Self::RemoveSlide(slide) => tx.remove_slide(*slide),
            Self::Duplicate(id) => tx.duplicate(*id).map(drop),
            Self::MoveObject { object, to } => tx.move_to(*object, *to),
            Self::SetParagraphFormat { object, format } => {
                tx.set_paragraph_format(*object, *format)
            }
            Self::SetStyle { object, style } => tx.set_style(*object, *style),
            Self::InsertStyle(style) => tx.insert_style(style.clone()).map(drop),
            Self::UpdateStyle { id, style } => tx.update_style(*id, style.clone()),
            Self::RemoveStyle(id) => tx.remove_style(*id),
            Self::InsertTable {
                before,
                rows,
                columns,
            } => {
                let table = Table::new(*rows, *columns).map_err(|_| ModelError::InvalidLocation)?;
                insert_table(tx, *before, table)
            }
            // Handled by the caller, because a picture and a key have errors of their own.
            Self::InsertDrawing { .. }
            | Self::ProtectSheet { .. }
            | Self::ProtectPart { .. }
            | Self::ProtectStructure { .. } => Err(ModelError::InternalError),
            Self::InsertComment(comment) => tx.insert_comment(comment.clone()).map(drop),
            Self::InsertThread(comment) => tx.insert_cell_thread(comment.clone()).map(drop),
            Self::ReplyToComment { id, reply } => tx.reply_to_comment(*id, reply.clone()).map(drop),
            Self::ResolveComment { id, resolved } => tx.set_comment_resolved(*id, *resolved),
            Self::EditComment { id, text } => tx.edit_comment(*id, text.clone()),
            Self::EditNote { id, text } => tx.edit_note(*id, text.clone()),
            Self::ShowNote { id, visible } => tx.set_note_visible(*id, *visible),
            Self::RemoveComment(id) => tx.remove_comment(*id).map(drop),
            Self::CopySheet { sheet, name } => workbook::copy_sheet(tx, *sheet, name).map(drop),
            Self::SetSheetVisibility { sheet, visibility } => {
                workbook::set_visibility(tx, *sheet, *visibility)
            }
            Self::DefineName {
                sheet,
                name,
                source,
            } => workbook::define_name(tx, *sheet, name, source),
            Self::RemoveDefinedName { sheet, name } => {
                tx.remove_defined_name(*sheet, name).map(drop)
            }
            Self::MergeCells(range) => merge_cells(tx, *range),
            Self::SplitCells(cell) => split_cells(tx, *cell),
            Self::FillCells {
                source,
                destination,
            } => edit::fill(tx, *source, *destination, FILL_CELLS),
            Self::ResizeSheet {
                sheet,
                axis,
                at,
                count,
                change,
            } => edit::resize(tx, *sheet, *axis, *at, *count, *change),
            Self::SetArrayFormula { range, formula } => {
                edit::set_array_formula(tx, *range, formula)
            }
            Self::ClearArrayFormula(range) => edit::clear_array_formula(tx, *range),
            Self::CopyRange { source, to } => remap::copy_range(tx, *source, *to),
            Self::MoveRange { source, to } => remap::move_range(tx, *source, *to),
            Self::InsertCut {
                source,
                before,
                axis,
            } => remap::insert_cut(tx, *source, *before, *axis),
            Self::SortRows { range, keys } => remap::sort_rows(tx, *range, keys),
            Self::InsertSlide { at } => tx.insert_slide(*at).map(drop),
            Self::DuplicateSlide(slide) => tx.duplicate_slide(*slide).map(drop),
            Self::SetSlideSize(size) => tx.set_slide_size(*size),
            Self::ResizeSlides { size, how } => tx.resize_slides(*size, *how),
            Self::SetSlideLink { object, target } => tx.set_slide_link(*object, *target),
            Self::SetSections(sections) => tx.set_slide_sections(sections.clone()),
            Self::SetCustomShows(shows) => tx.set_custom_shows(shows.clone()),
            Self::SetSlideSetup(setup) => tx.set_slide_setup(*setup),
            Self::SetShowSetup(setup) => tx.set_show_setup(setup.clone()),
            Self::SetShowAction { object, action } => tx.set_show_action(*object, action.clone()),
            Self::SetTransition { slide, transition } => {
                tx.set_slide_transition(*slide, *transition)
            }
            Self::SetAllTransitions(transition) => tx.set_all_slide_transitions(*transition),
            Self::SetSlideFrame { object, frame } => tx.set_slide_frame(*object, *frame),
            Self::MoveObjects { selected, by_emu } => {
                tx.move_objects(&pick(tx, selected)?, *by_emu)
            }
            Self::AlignObjects {
                selected,
                align,
                to,
            } => tx.align_objects(&pick(tx, selected)?, *align, *to),
            Self::DistributeObjects { selected, axis } => {
                tx.distribute_objects(&pick(tx, selected)?, *axis)
            }
            Self::MatchObjectSize { selected, size } => {
                tx.match_object_size(&pick(tx, selected)?, *size)
            }
            Self::RotateObjects {
                selected,
                angle,
                center_emu,
            } => tx.rotate_objects(&pick(tx, selected)?, *angle, *center_emu),
            Self::CropObjects { selected, crop } => tx.crop_objects(&pick(tx, selected)?, *crop),
            Self::OrderObjects { selected, order } => {
                tx.order_objects(&pick(tx, selected)?, *order)
            }
            Self::GroupObjects(selected) => tx.group_objects(&pick(tx, selected)?).map(drop),
            Self::SplitGroups(selected) => tx.split_groups(&pick(tx, selected)?).map(drop),
            Self::ConnectObjects { start, end } => tx.connect_objects(*start, *end).map(drop),
        }
    }
}
