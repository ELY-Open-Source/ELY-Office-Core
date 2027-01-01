mod pages;
mod text;
pub use pages::{
    BannerValues, MarkKind, PlacedDrawing, PlacedMark, PlacedPage, PlacedText, SheetOptions,
    SheetPages,
};
pub use text::{
    FormulaOutput, Newline, PrefixPolicy, TextExport, TextOptions, TextReport, export_text,
};

use eoc_model::{
    BannerItem, CalculatedValue, CellAddress, CellKind, CellValue, ConditionalStyle, Location,
    ModelError, ObjectId, SheetVisibility, Snapshot, StyleId, Table, Version,
};
use eoc_table::eval::Context;
use eoc_table::format::{DateSystem, FormatError, Formatted, Locale, NumberFormat};
use eoc_table::print::{PrintPage, PrintPlan, PrintRect, paginate};
use eoc_table::rules::{Evaluator, RuleError, SkippedRule};
use eoc_table::workbook::table;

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

pub(crate) fn format(
    data: &Table,
    at: CellAddress,
    value: &CalculatedValue,
    locale: Locale,
    system: DateSystem,
) -> Result<Formatted> {
    let code = data.number_format(at.row, at.column).unwrap_or("General");
    NumberFormat::parse(code)
        .and_then(|f| f.render(value, locale, system))
        .map_err(|error| SheetError::Format(at, error))
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrintedCell {
    pub address: CellAddress,
    pub rect: PrintRect,
    pub style: Option<StyleId>,
    pub bold: bool,
    pub conditional: ConditionalStyle,
    pub value: Formatted,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PrintedPage {
    pub physical: u32,
    pub page: PrintPage,
    pub cells: Vec<PrintedCell>,
}

pub struct SheetOutput {
    snapshot: Snapshot,
    sheet: ObjectId,
    locale: Locale,
    layout: PrintPlan,
    pages: Vec<PrintedPage>,
    skipped: Vec<SkippedRule>,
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
        let data = table(snapshot.model(), sheet)?;
        let system = snapshot.model().calculation_settings().date_system;
        let layout = paginate(snapshot, sheet, page_limit).map_err(SheetError::Geometry)?;
        if data.print_settings().areas.is_empty()
            && data.print_settings().print
            && snapshot
                .model()
                .sheet(sheet)
                .is_some_and(|s| s.visibility == SheetVisibility::Visible)
        {
            text::check_arrays(snapshot, sheet, data, None)?;
        }
        let mut evaluator = Evaluator::new(snapshot, context);
        let mut remaining = context.cell_limit;
        let mut pages = Vec::new();
        for (i, page) in layout.pages().iter().enumerate() {
            checkpoint(cancelled)?;
            let mut cells = Vec::new();
            for region in page.regions() {
                if !data.print_settings().areas.is_empty() {
                    text::check_arrays(snapshot, sheet, data, Some(&region))?;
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
                    remaining = remaining.checked_sub(1).ok_or(SheetError::Limit)?;
                    let address = CellAddress {
                        table: sheet,
                        row,
                        column,
                    };
                    let raw = value(snapshot, data, address)?;
                    let value = format(data, address, &raw, locale, system)?;
                    let conditional = evaluator
                        .style(address)
                        .map_err(|e| SheetError::Rule(address, e))?;
                    cells.try_reserve(1).map_err(|_| SheetError::Limit)?;
                    cells.push(PrintedCell {
                        address,
                        rect,
                        style,
                        bold: data.grid().is_some_and(|g| g.is_bold(row, column)),
                        conditional,
                        value,
                    });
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
            }
            cells.sort_unstable_by_key(|cell| (cell.address.row, cell.address.column));
            pages.push(PrintedPage {
                physical: i as u32 + 1,
                page: page.clone(),
                cells,
            });
        }
        eprintln!(
            "stage=sheet_print version={:?} sheet={sheet:?} pages={} cells={}",
            layout.version(),
            pages.len(),
            context.cell_limit - remaining
        );
        Ok(Self {
            snapshot: snapshot.clone(),
            sheet,
            locale,
            layout,
            pages,
            skipped: evaluator.skipped().cloned().collect(),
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
