use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, TryLockError};

use crate::doc::{Pagination, PaginationError, PaginationProgress, PrintOptions};
use crate::model::tasks::{TaskSpec, lock};
use crate::model::{
    CalculatedValue, CalculationState, Capability, CellAddress, CellRange, CellValue, Comment,
    CommentId, CommentThread, Document, Model, ModelError, Object, ObjectId, Revision, Shape,
    Snapshot, StyleId, Version,
};
use crate::table::calculation::{self, Calculator, Command, Report};
use crate::table::eval::Context;
use crate::text::Fonts;
use crate::{EditTarget, Engine, EngineError, Queue, Session, Task, TaskError};

pub(crate) const PAGE_STEP: u32 = 8;

/// Whether this table cell owns paragraphs, pictures and tables instead of plain text.
pub(crate) fn holds_blocks(model: &Model, cell: CellAddress) -> bool {
    matches!(model.object(cell.table), Ok(Object::Table(table))
        if !table.story(cell.row, cell.column).is_empty())
}

/// Everything in such a cell in reading order, with the stored cells of a plain table after it.
pub(crate) fn inside(model: &Model, cell: CellAddress) -> Result<Vec<EditTarget>, ModelError> {
    let mut found = Vec::new();
    let mut pending: Vec<ObjectId> = model.story(cell)?.iter().rev().copied().collect();
    while let Some(id) = pending.pop() {
        found.push(EditTarget::Object(id));
        let Object::Table(table) = model.object(id)? else {
            continue;
        };
        if table.has_stories() {
            let first = pending.len();
            pending.extend(table.stories().flat_map(|(_, story)| story.iter().copied()));
            pending[first..].reverse();
        } else {
            found.extend(table.cells().map(|((row, column), _)| {
                EditTarget::Cell(CellAddress {
                    table: id,
                    row,
                    column,
                })
            }));
        }
    }
    Ok(found)
}

/// An answer and the document version it was read from.
#[derive(Clone, Debug, PartialEq)]
pub struct Versioned<T> {
    pub version: Version,
    pub value: T,
}

#[derive(Debug)]
pub enum QueryError {
    Model(ModelError),
    Pagination(PaginationError),
    /// A calculation is using the dependency index. Ask again after its task ends.
    Calculating,
    /// The dependency index belongs to another version. Recalculate first.
    NotCalculated,
}

impl From<ModelError> for QueryError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

impl From<PaginationError> for QueryError {
    fn from(error: PaginationError) -> Self {
        Self::Pagination(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageContent {
    pub start: (ObjectId, usize),
    pub end: (ObjectId, usize),
}

/// Sizes are page-local EMUs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageBounds {
    pub physical: u32,
    pub displayed: String,
    pub section: Option<ObjectId>,
    pub width: i64,
    pub height: i64,
    /// First and last body text in UTF-8 bytes, named by the paragraph itself in a cell with blocks.
    /// Blank and picture-only pages have none.
    pub content: Option<PageContent>,
    pub overflowing: bool,
    pub progress: PaginationProgress,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RegionCell {
    pub address: CellAddress,
    /// A formula that its sheet keeps from the user has no text.
    pub value: CellValue,
    pub result: Option<CalculatedValue>,
    pub state: CalculationState,
    pub style: Option<StyleId>,
    pub capability: Capability,
    /// What the cell of a text document owns. Its text is in these blocks and not in `value`.
    pub blocks: Vec<ObjectId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    pub range: CellRange,
    /// Stored and calculated cells in row order. Blank cells are left out.
    pub cells: Vec<RegionCell>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependencies {
    pub cell: CellAddress,
    pub reads: Vec<CellRange>,
    pub read_by: BTreeSet<CellAddress>,
    pub pending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReviewItem {
    Revision {
        object: ObjectId,
        revision: Revision,
    },
    Comment {
        id: CommentId,
        comment: Comment,
        thread: CommentThread,
    },
}

impl Session<'_> {
    pub fn page_bounds(
        &self,
        expected: Version,
        pagination: &Pagination,
        physical: u32,
    ) -> Result<Versioned<PageBounds>, QueryError> {
        let snapshot = self.checked_snapshot(expected)?;
        let page = pagination.page(&snapshot, physical)?;
        let model = snapshot.model();
        let mut body = page.flow.iter().filter(|line| {
            let picture = matches!(model.object(line.object), Ok(Object::Drawing(d))
                if matches!(d.shape, Shape::Picture(_)));
            // The header block that a later page repeats is content of its first page only.
            let copied = model.cell_of(line.object).is_some()
                && page
                    .lines
                    .get(line.runs.clone())
                    .is_some_and(|runs| runs.iter().any(|run| run.repeated));
            line.note.is_none() && !picture && !copied
        });
        let content = body.next().map(|first| {
            let last = body.next_back().unwrap_or(first);
            PageContent {
                start: (first.object, first.bytes.start),
                end: (last.object, last.bytes.end),
            }
        });
        Ok(Versioned {
            version: snapshot.version(),
            value: PageBounds {
                physical,
                displayed: page.displayed.clone(),
                section: page.section,
                width: page.width,
                height: page.height,
                content,
                overflowing: !page.overflow.is_empty(),
                progress: pagination.progress(),
            },
        })
    }

    /// Revisions in reading order with those in table cells, followed by every comment thread.
    pub fn review_items(
        &self,
        expected: Version,
    ) -> Result<Versioned<Vec<ReviewItem>>, QueryError> {
        let snapshot = self.checked_snapshot(expected)?;
        let model = snapshot.model();
        let mut items = Vec::new();
        for object in model.walk_text() {
            items.extend(
                model
                    .revisions(object)?
                    .iter()
                    .map(|revision| ReviewItem::Revision {
                        object,
                        revision: revision.clone(),
                    }),
            );
        }
        for (id, comment) in model.comments() {
            items.push(ReviewItem::Comment {
                id,
                comment: comment.clone(),
                thread: model.comment_thread(id)?.clone(),
            });
        }
        Ok(Versioned {
            version: snapshot.version(),
            value: items,
        })
    }

    pub fn region(
        &self,
        expected: Version,
        range: CellRange,
    ) -> Result<Versioned<Region>, QueryError> {
        let document = self.document(expected.document)?;
        let snapshot = document.checked_snapshot(expected)?;
        let model = snapshot.model();
        let Object::Table(table) = model.object(range.table)? else {
            return Err(ModelError::InvalidLocation.into());
        };
        if !range.fits(table) {
            return Err(ModelError::InvalidLocation.into());
        }
        let rows = range.first_row..range.first_row + range.row_count;
        let columns = range.first_column..range.first_column + range.column_count;
        let stored = table
            .cells_in(rows.clone(), columns.clone())
            .map(|((row, column), _)| CellAddress {
                table: range.table,
                row,
                column,
            });
        let calculated = snapshot
            .results_in(range.table, rows.clone(), columns.clone())
            .map(|(address, _)| address);
        let owning = table
            .stories()
            .filter(|((row, column), _)| rows.contains(row) && columns.contains(column))
            .map(|((row, column), _)| CellAddress {
                table: range.table,
                row,
                column,
            });
        let found: BTreeSet<_> = stored.chain(owning).chain(calculated).collect();
        let mut cells = Vec::with_capacity(found.len());
        for address in found {
            let CellAddress { row, column, .. } = address;
            cells.push(RegionCell {
                address,
                value: match table.value(row, column) {
                    CellValue::Formula(_) if model.conceals_formula(address) => {
                        CellValue::Formula(String::new())
                    }
                    value => value,
                },
                result: snapshot.shown_result(address).cloned(),
                state: document.calculation_state(expected, address)?,
                style: table.cell(row, column).and_then(|cell| cell.style),
                capability: model.cell_capability(address)?,
                blocks: table.story(row, column).to_vec(),
            });
        }
        Ok(Versioned {
            version: snapshot.version(),
            value: Region { range, cells },
        })
    }

    /// Read the index of a finished calculation. A running one is reported, never waited for.
    pub fn dependencies(
        &self,
        expected: Version,
        calculator: &Mutex<Calculator>,
        cell: CellAddress,
    ) -> Result<Versioned<Dependencies>, QueryError> {
        let snapshot = self.checked_snapshot(expected)?;
        snapshot.model().cell_capability(cell)?;
        let calculator = match calculator.try_lock() {
            Ok(calculator) => calculator,
            Err(TryLockError::WouldBlock) => return Err(QueryError::Calculating),
            Err(TryLockError::Poisoned(_)) => return Err(ModelError::InternalError.into()),
        };
        if calculator.version() != Some(expected) {
            return Err(QueryError::NotCalculated);
        }
        Ok(Versioned {
            version: snapshot.version(),
            value: Dependencies {
                cell,
                reads: calculator.dependencies(cell),
                read_by: calculator.dependents(cell),
                pending: calculator.pending().contains(&cell),
            },
        })
    }
}

/// Confirmed pages with the fonts that shaped them.
pub struct LaidOut {
    pub version: Version,
    pub pagination: Pagination,
    pub fonts: Fonts,
}

impl Engine {
    /// Confirm pages up to `through`, or the whole document. Pass an earlier layout to reuse it.
    pub fn paginate(
        &self,
        queue: Queue,
        snapshot: Snapshot,
        (mut pagination, mut fonts): (Pagination, Fonts),
        options: PrintOptions,
        through: Option<u32>,
    ) -> Result<Task<LaidOut, PaginationError>, EngineError> {
        self.start(
            TaskSpec::new(queue).document(snapshot.version().document),
            move |context| {
                let last = through.unwrap_or(u32::MAX);
                let mut next = PAGE_STEP.min(last);
                loop {
                    context.check()?;
                    let progress = pagination
                        .through(&snapshot, &mut fonts, &options, next)
                        .map_err(TaskError::Failed)?;
                    context.progress(
                        u64::from(progress.confirmed),
                        progress.total.or(through).map(u64::from),
                    );
                    if progress.total.is_some() || next == last {
                        break;
                    }
                    next = next.saturating_add(PAGE_STEP).min(last);
                }
                Ok(LaidOut {
                    version: snapshot.version(),
                    pagination,
                    fonts,
                })
            },
        )
    }

    /// Calculate and publish against `expected`. An edit made meanwhile makes the task fail.
    pub fn recalculate(
        &self,
        queue: Queue,
        document: Arc<Document>,
        calculator: Arc<Mutex<Calculator>>,
        expected: Version,
        (command, options): (Command, Context),
    ) -> Result<Task<Report, calculation::Error>, EngineError> {
        self.start(
            TaskSpec::new(queue).document(expected.document).detached(),
            move |context| {
                // A calculation keeps this lock while it lets other tasks use its slot.
                let mut calculator = lock(&calculator)
                    .map_err(calculation::Error::from)?
                    .map_err(|_| calculation::Error::ThreadPanicked)?;
                context.check()?;
                let result = calculator.calculate_until(
                    &document,
                    expected,
                    command,
                    options,
                    context.cancel_flag(),
                );
                result.map_err(|error| match error {
                    calculation::Error::Cancelled => TaskError::Cancelled,
                    error => TaskError::Failed(error),
                })
            },
        )
    }
}
