mod pages;
mod text;
pub use pages::{
    BannerValues, MarkKind, PlacedDrawing, PlacedMark, PlacedPage, PlacedText, SheetOptions,
    SheetPages,
};
pub use text::{
    FormulaOutput, Newline, PrefixPolicy, TextExport, TextOptions, TextReport, export_text,
};

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    BannerItem, CalculatedValue, CellAddress, CellKind, CellRange, CellValue, Location, ModelError,
    ObjectId, PrintArea, RuleKind, RuleLook, SheetVisibility, Snapshot, StyleId, Table, Version,
};
use eoc_table::CellOverlay;
use eoc_table::eval::Context;
use eoc_table::format::{DateSystem, FormatError, Formatted, Locale, NumberFormat};
use eoc_table::grid::general;
use eoc_table::print::{PrintPage, PrintPlan, PrintRect, Ruler, paginate, paginate_measured};
use eoc_table::rules::{Evaluator, RuleError, SkippedRule};
use eoc_table::sparks::Sparks;
use eoc_table::workbook::{last_value, table};

use crate::{OutputError, PageSelection};

#[derive(Debug)]
pub enum SheetError {
    Model(ModelError),
    Format(CellAddress, FormatError),
    Geometry(eoc_render::RenderError),
    Rule(CellAddress, RuleError),
    File(eoc_io::Error),
    Prefix(CellAddress),
    Quoting(CellAddress),
    HiddenSheet(ObjectId),
    Text(CellAddress, eoc_render::RenderError),
    /// Content on a selected page that has no printed form.
    Unsupported(Location),
    MixedVersions,
    /// A header or footer shows a value that the caller did not provide.
    MissingValue(BannerItem),
    BannerFormat(FormatError),
    InvalidArea,
    Limit,
    Cancelled,
}

impl From<ModelError> for SheetError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

impl From<eoc_io::Error> for SheetError {
    fn from(error: eoc_io::Error) -> Self {
        Self::File(error)
    }
}

type Result<T> = std::result::Result<T, SheetError>;

pub(crate) fn value(snapshot: &Snapshot, data: &Table, at: CellAddress) -> Result<CalculatedValue> {
    if let Some(value) = snapshot.checked_result(at)? {
        return Ok(value.clone());
    }
    Ok(match data.value(at.row, at.column) {
        CellValue::Blank => CalculatedValue::Blank,
        CellValue::Formula(_) => return Err(ModelError::UnconfirmedCell(at).into()),
        CellValue::Boolean(b) => CalculatedValue::Boolean(b),
        CellValue::Error(e) => CalculatedValue::Error(e),
        CellValue::Number(n) => CalculatedValue::Number(n),
        CellValue::Text(s) => CalculatedValue::Text(s),
    })
}

/// What a page shows for the cell. A formula without a confirmed result has its last value, or
/// nothing when the second part is false.
fn shown(
    snapshot: &Snapshot,
    data: &Table,
    at: CellAddress,
) -> Result<(CalculatedValue, Option<bool>)> {
    match value(snapshot, data, at) {
        Err(SheetError::Model(ModelError::UnconfirmedCell(_))) => {
            let last = last_value(snapshot, at);
            let held = last.is_some();
            Ok((last.unwrap_or(CalculatedValue::Blank), Some(held)))
        }
        value => Ok((value?, None)),
    }
}

pub(crate) fn format(
    data: &Table,
    at: CellAddress,
    value: &CalculatedValue,
    locale: Locale,
    system: DateSystem,
) -> Result<Formatted> {
    format_as(
        data.number_format(at.row, at.column),
        at,
        value,
        locale,
        system,
    )
}

fn format_as(
    code: Option<&str>,
    at: CellAddress,
    value: &CalculatedValue,
    locale: Locale,
    system: DateSystem,
) -> Result<Formatted> {
    let outside;
    let value = match value {
        CalculatedValue::Text(text) if eoc_model::halves::has_halves(text) => {
            outside = CalculatedValue::Text(eoc_model::halves::visible(text).into_owned());
            &outside
        }
        other => other,
    };
    NumberFormat::parse(code.unwrap_or("General"))
        .and_then(|f| f.render(value, locale, system))
        .map_err(|error| SheetError::Format(at, error))
}

/// Formula cells without a confirmed result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitingCells {
    pub range: CellRange,
    /// They show the last value of the file, which can be out of date. Otherwise they are empty.
    pub last_value: bool,
}

/// Joins cells below each other, so a filled column takes one entry.
fn waiting(cells: impl Iterator<Item = (CellAddress, bool)>) -> Vec<WaitingCells> {
    let mut cells: Vec<_> = cells.collect();
    cells.sort_unstable_by_key(|(at, _)| (at.column, at.row));
    let mut found: Vec<WaitingCells> = Vec::new();
    for (at, last_value) in cells {
        if let Some(WaitingCells {
            range,
            last_value: same,
        }) = found.last_mut()
            && *same == last_value
            && (range.table, range.first_column) == (at.table, at.column)
            && range.first_row + range.row_count == at.row
        {
            range.row_count += 1;
            continue;
        }
        let range = CellRange {
            table: at.table,
            first_row: at.row,
            first_column: at.column,
            row_count: 1,
            column_count: 1,
        };
        found.push(WaitingCells { range, last_value });
    }
    found
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrintedCell {
    pub address: CellAddress,
    pub rect: PrintRect,
    pub style: Option<StyleId>,
    pub bold: bool,
    pub conditional: RuleLook,
    /// A data bar or an icon.
    pub mark: Option<CellOverlay>,
    pub value: Formatted,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrintedPage {
    pub physical: u32,
    pub page: PrintPage,
    pub cells: Vec<PrintedCell>,
    /// Cells of other pages whose text goes on here.
    pub passing: Vec<PassingCell>,
}

/// The area of the cell is the part of this page that its text covers.
#[derive(Debug, Clone, PartialEq)]
pub struct PassingCell {
    pub cell: PrintedCell,
    /// Left edge of the cell itself on this page, which lies outside the area.
    pub x: i64,
    pub width: u64,
}

pub struct SheetOutput {
    snapshot: Snapshot,
    sheet: ObjectId,
    locale: Locale,
    layout: PrintPlan,
    pages: Vec<PrintedPage>,
    skipped: Vec<SkippedRule>,
    /// Cells shown in the General format, because theirs has no rendering yet.
    unformatted: Vec<CellAddress>,
    /// Formula cells without a confirmed result, and whether they show their last value.
    waiting: BTreeMap<CellAddress, bool>,
    sparks: Sparks,
}

fn checkpoint(cancelled: &mut dyn FnMut() -> bool) -> Result<()> {
    if cancelled() {
        return Err(SheetError::Cancelled);
    }
    eoc_model::tasks::checkpoint().map_err(|error| match error {
        ModelError::Cancelled => SheetError::Cancelled,
        other => SheetError::Model(other),
    })
}

/// The cells of a region that conditional formats cover. Empty ones can get a look too.
fn ruled<'a>(data: &'a Table, region: &PrintArea) -> impl Iterator<Item = (u32, u32)> + 'a {
    let (rows, columns) = (region.rows.clone(), region.columns.clone());
    let rules = data.annotations().rules.iter();
    let rules = rules.filter(|rule| rule.kind == RuleKind::ConditionalFormat);
    rules.flat_map(move |rule| {
        let area = rule.range;
        let within = |own: &Range<u32>, first: u32, count: u32| {
            own.start.max(first)..own.end.min(first.saturating_add(count))
        };
        let across = within(&columns, area.first_column, area.column_count);
        within(&rows, area.first_row, area.row_count)
            .flat_map(move |row| across.clone().map(move |column| (row, column)))
    })
}

impl SheetOutput {
    pub fn new(
        snapshot: &Snapshot,
        sheet: ObjectId,
        locale: Locale,
        context: &Context,
        page_limit: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self> {
        checkpoint(cancelled)?;
        let layout = paginate(snapshot, sheet, page_limit).map_err(SheetError::Geometry)?;
        Self::filled(snapshot, locale, context, layout, cancelled)
    }

    /// Columns get the widths of the workbook's default font on paper, and long texts go on over the
    /// next pages.
    pub fn measured(
        snapshot: &Snapshot,
        sheet: ObjectId,
        locale: Locale,
        context: &Context,
        ruler: &mut Ruler<'_>,
        page_limit: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self> {
        checkpoint(cancelled)?;
        let layout = paginate_measured(snapshot, sheet, page_limit, locale, ruler)
            .map_err(SheetError::Geometry)?;
        Self::filled(snapshot, locale, context, layout, cancelled)
    }

    fn filled(
        snapshot: &Snapshot,
        locale: Locale,
        context: &Context,
        layout: PrintPlan,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self> {
        let sheet = layout.sheet();
        let data = table(snapshot.model(), sheet)?;
        let system = snapshot.model().calculation_settings().date_system;
        let pages = layout.pages();
        let sparks = Sparks::new(snapshot, data, |row, column| {
            let mut regions = pages.iter().flat_map(PrintPage::regions);
            regions.any(|area| area.rows.contains(&row) && area.columns.contains(&column))
        })
        .map_err(SheetError::Geometry)?;
        let mut arrays = Vec::new();
        if data.print_settings().areas.is_empty()
            && data.print_settings().print
            && snapshot
                .model()
                .sheet(sheet)
                .is_some_and(|s| s.visibility == SheetVisibility::Visible)
        {
            arrays = text::waiting_arrays(snapshot, sheet, data, None)?;
        }
        let mut evaluator = Evaluator::new(snapshot, context).with_last_values();
        let mut unformatted = Vec::new();
        let mut waiting = BTreeMap::new();
        let remaining = Cell::new(context.cell_limit);
        let mut pages = Vec::new();
        let mut print = |address: CellAddress, rect, style| -> Result<PrintedCell> {
            remaining.set(remaining.get().checked_sub(1).ok_or(SheetError::Limit)?);
            let (raw, unconfirmed) = shown(snapshot, data, address)?;
            if let Some(last) = unconfirmed {
                waiting.insert(address, last);
            }
            let (conditional, mark) = evaluator
                .cell(address)
                .map_err(|e| SheetError::Rule(address, e))?;
            let own = data.number_format(address.row, address.column);
            let code = conditional.number_format.as_deref().or(own);
            let value = match format_as(code, address, &raw, locale, system) {
                Err(SheetError::Format(at, error)) => Formatted::hashed(error).or_else(|error| {
                    eprintln!("stage=number_format at={at:?} code={error:?}");
                    unformatted.push(at);
                    general(&raw, locale, system).map_err(|e| SheetError::Format(at, e))
                }),
                value => value,
            }?;
            let mark = CellOverlay::new(snapshot.model(), address, mark)?;
            let grid = data.grid();
            Ok(PrintedCell {
                address,
                rect,
                style,
                bold: grid.is_some_and(|g| g.is_bold(address.row, address.column)),
                conditional,
                mark,
                value,
            })
        };
        for (i, page) in layout.pages().iter().enumerate() {
            checkpoint(cancelled)?;
            let mut cells = Vec::new();
            for region in page.regions() {
                if !data.print_settings().areas.is_empty() {
                    arrays.extend(text::waiting_arrays(snapshot, sheet, data, Some(&region))?);
                }
                let mut push = |row, column, height: u32, width: u32, style| -> Result<()> {
                    checkpoint(cancelled)?;
                    let Some(rect) = layout.rect(
                        i,
                        row..region.rows.end.min(row + height),
                        column..region.columns.end.min(column + width),
                    ) else {
                        return Ok(());
                    };
                    let address = CellAddress {
                        table: sheet,
                        row,
                        column,
                    };
                    cells.try_reserve(1).map_err(|_| SheetError::Limit)?;
                    cells.push(print(address, rect, style)?);
                    Ok(())
                };
                for ((r, c), cell) in data.cells_in(region.rows.clone(), region.columns.clone()) {
                    push(r, c, cell.row_span, cell.column_span, cell.style)?;
                }
                for (at, v) in
                    snapshot.results_in(sheet, region.rows.clone(), region.columns.clone())
                {
                    if *v != CalculatedValue::Blank && data.cell(at.row, at.column).is_none() {
                        push(at.row, at.column, 1, 1, None)?;
                    }
                }
                let caches = snapshot
                    .model()
                    .formula_caches_in(sheet, region.rows.clone());
                for (at, _) in caches.filter(|(at, _)| region.columns.contains(&at.column)) {
                    if snapshot.result(at).is_none() && data.cell(at.row, at.column).is_none() {
                        push(at.row, at.column, 1, 1, None)?;
                    }
                }
                let mut seen: BTreeSet<_> = cells
                    .iter()
                    .map(|cell: &PrintedCell| (cell.address.row, cell.address.column))
                    .collect();
                for (row, column) in ruled(data, &region) {
                    checkpoint(cancelled)?;
                    if !seen.insert((row, column)) || !data.is_anchor(row, column) {
                        continue;
                    }
                    let Some(rect) = layout.rect(i, row..row + 1, column..column + 1) else {
                        continue;
                    };
                    let address = CellAddress {
                        table: sheet,
                        row,
                        column,
                    };
                    let cell = print(address, rect, None)?;
                    if cell.conditional == RuleLook::default() && cell.mark.is_none() {
                        remaining.set(remaining.get() + 1);
                    } else {
                        cells.try_reserve(1).map_err(|_| SheetError::Limit)?;
                        cells.push(cell);
                    }
                }
            }
            cells.sort_unstable_by_key(|cell| (cell.address.row, cell.address.column));
            let mut passing = Vec::new();
            for text in layout.overhangs() {
                for part in layout.passing(i, text) {
                    checkpoint(cancelled)?;
                    passing.push(PassingCell {
                        cell: print(text.cell, part.area, None)?,
                        x: part.x,
                        width: part.width,
                    });
                }
            }
            pages.push(PrintedPage {
                physical: i as u32 + 1,
                page: page.clone(),
                cells,
                passing,
            });
        }
        for at in arrays {
            waiting
                .entry(at)
                .or_insert_with(|| last_value(snapshot, at).is_some());
        }
        eprintln!(
            "stage=sheet_print version={:?} sheet={sheet:?} pages={} cells={}",
            layout.version(),
            pages.len(),
            context.cell_limit - remaining.get()
        );
        Ok(Self {
            snapshot: snapshot.clone(),
            sheet,
            locale,
            layout,
            pages,
            skipped: evaluator.skipped().cloned().collect(),
            unformatted,
            waiting,
            sparks,
        })
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub fn sheet(&self) -> ObjectId {
        self.sheet
    }

    /// Conditional formats that the printed cells are shown without.
    pub fn skipped_rules(&self) -> &[SkippedRule] {
        &self.skipped
    }

    /// Cells that show the last value of the file or nothing, because their formula has no result.
    pub fn waiting(&self) -> Vec<WaitingCells> {
        waiting(self.waiting.iter().map(|(&at, &last)| (at, last)))
    }

    pub fn preview(&self) -> &[PrintedPage] {
        &self.pages
    }

    pub fn select(
        &self,
        selection: &PageSelection,
    ) -> std::result::Result<Vec<&PrintedPage>, OutputError> {
        let indices = selection.indices(self.pages.iter().map(|p| p.physical))?;
        Ok(indices.into_iter().map(|i| &self.pages[i]).collect())
    }
}
