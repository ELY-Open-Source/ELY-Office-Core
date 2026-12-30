//! Print geometry is shared by preview and export, in EMUs from the oriented page's top left.
mod bands;

use std::ops::Range;

use eoc_model::{
    CalculatedValue, CellKind, EditTarget, ModelError, Object, ObjectId, PrintArea,
    SheetPrintSettings, SheetVisibility, Snapshot, Table, Transaction, Version, WorksheetGrid,
};
use eoc_render::{MAX_EMU, RenderError};

use crate::grid::{Axis, DEFAULT_COLUMN_WIDTH, DEFAULT_ROW_HEIGHT};
use crate::workbook::table;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrintRect {
    pub x: u64,
    pub y: u64,
    pub width: u64,
    pub height: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrintPage {
    /// Index of the original print area, or zero for automatic bounds.
    pub area: usize,
    pub width: u64,
    pub height: u64,
    pub percent: u16,
    pub rows: Range<u32>,
    pub columns: Range<u32>,
    pub repeat_rows: Option<Range<u32>>,
    pub repeat_columns: Option<Range<u32>>,
}

impl PrintPage {
    /// Disjoint source rectangles, including the title corner once. Hidden tracks have no rect.
    pub fn regions(&self) -> impl Iterator<Item = PrintArea> + '_ {
        self.repeat_rows
            .iter()
            .chain([&self.rows])
            .flat_map(move |rows| {
                self.repeat_columns
                    .iter()
                    .chain([&self.columns])
                    .map(move |columns| PrintArea {
                        rows: rows.clone(),
                        columns: columns.clone(),
                    })
            })
    }
}

#[derive(Clone, Debug)]
pub struct PrintPlan {
    version: Version,
    sheet: ObjectId,
    rtl: bool,
    margins: [u64; 4],
    rows: Axis,
    columns: Axis,
    pages: Vec<PrintPage>,
}

impl PrintPlan {
    pub fn version(&self) -> Version {
        self.version
    }

    pub fn sheet(&self) -> ObjectId {
        self.sheet
    }

    pub fn rtl(&self) -> bool {
        self.rtl
    }

    pub fn pages(&self) -> &[PrintPage] {
        &self.pages
    }

    /// Zero-based page. The whole range must be inside one printed region with a visible anchor.
    pub fn rect(&self, page: usize, rows: Range<u32>, columns: Range<u32>) -> Option<PrintRect> {
        let page = self.pages.get(page)?;
        let x = span(
            &self.columns,
            &page.columns,
            page.repeat_columns.as_ref(),
            columns,
            page.percent,
        )?;
        let y = span(
            &self.rows,
            &page.rows,
            page.repeat_rows.as_ref(),
            rows,
            page.percent,
        )?;
        let [top, right, _, left] = self.margins;
        Some(PrintRect {
            x: if self.rtl {
                page.width - right - x.end
            } else {
                left + x.start
            },
            y: top + y.start,
            width: x.end - x.start,
            height: y.end - y.start,
        })
    }
}

fn span(
    axis: &Axis,
    body: &Range<u32>,
    title: Option<&Range<u32>>,
    selected: Range<u32>,
    percent: u16,
) -> Option<Range<u64>> {
    if selected.is_empty() || axis.edge(selected.start) == axis.edge(selected.start + 1) {
        return None;
    }
    let inside = |r: &Range<u32>| r.start <= selected.start && selected.end <= r.end;
    let (start, offset) = if inside(body) {
        (
            body.start,
            title.map_or(0, |t| axis.edge(t.end) - axis.edge(t.start)),
        )
    } else if let Some(t) = title
        && inside(t)
    {
        (t.start, 0)
    } else {
        return None;
    };
    // Scale shared edges just once, so adjacent cells never accumulate rounding errors.
    let edge =
        |index| (u64::from(percent) * (offset + axis.edge(index) - axis.edge(start)) + 50) / 100;
    let extent = edge(selected.start)..edge(selected.end);
    (!extent.is_empty()).then_some(extent)
}

pub fn set_settings(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    settings: SheetPrintSettings,
) -> Result<(), ModelError> {
    tx.model().check_complete()?;
    tx.model().check_edit_target(EditTarget::Object(sheet))?;
    let mut next = table(tx.model(), sheet)?.clone();
    next.set_print_settings(settings)
        .map_err(|_| ModelError::InvalidLocation)?;
    tx.replace(sheet, Object::Table(next))
}

fn used_area(snapshot: &Snapshot, plan: &PrintPlan, data: &Table) -> Option<PrintArea> {
    let mut bounds = None;
    let mut add = |r, c, height, width| {
        if plan.rows.edge(r) == plan.rows.edge(r + 1)
            || plan.columns.edge(c) == plan.columns.edge(c + 1)
        {
            return;
        }
        let area = bounds.get_or_insert(PrintArea {
            rows: r..r,
            columns: c..c,
        });
        area.rows.start = area.rows.start.min(r);
        area.rows.end = area.rows.end.max(r + height);
        area.columns.start = area.columns.start.min(c);
        area.columns.end = area.columns.end.max(c + width);
    };
    for ((r, c), cell) in data.cells() {
        if data.cell_kind(r, c) != CellKind::Blank || cell.style.is_some() {
            add(r, c, cell.row_span, cell.column_span);
        }
    }
    for (at, value) in snapshot.results_in(plan.sheet, 0..data.rows(), 0..data.columns()) {
        if *value != CalculatedValue::Blank && snapshot.confirmed_result(at).is_some() {
            add(at.row, at.column, 1, 1);
        }
    }
    for spark in &data.annotations().sparklines {
        add(spark.anchor.row, spark.anchor.column, 1, 1);
    }
    bounds
}

pub fn paginate(
    snapshot: &Snapshot,
    sheet: ObjectId,
    page_limit: usize,
) -> Result<PrintPlan, RenderError> {
    let model = snapshot.model();
    model.check_complete()?;
    let data = table(model, sheet)?;
    if model.diagnostics().any(|issue| {
        issue.kind == eoc_model::DiagnosticKind::UnknownLayoutOption
            && issue.location == eoc_model::Location::Object(sheet)
    }) {
        eprintln!("stage=sheet_paginate sheet={sheet:?} code=UnknownLayoutOption");
        return Err(RenderError::UnsupportedObject(sheet));
    }
    let settings = data.print_settings();
    let default = WorksheetGrid::default();
    let grid = data.grid().unwrap_or(&default);
    let mut plan = PrintPlan {
        version: snapshot.version(),
        sheet,
        rtl: grid.rtl,
        margins: settings.margins,
        rows: Axis::default(),
        columns: Axis::default(),
        pages: Vec::new(),
    };
    if !settings.print
        || model
            .sheet(sheet)
            .is_some_and(|s| s.visibility != SheetVisibility::Visible)
    {
        return Ok(plan);
    }
    if settings.paper.width.max(settings.paper.height) > MAX_EMU {
        return Err(RenderError::InvalidGeometry);
    }
    plan.rows = Axis::new(data.rows(), &grid.rows, DEFAULT_ROW_HEIGHT)?;
    plan.columns = Axis::new(data.columns(), &grid.columns, DEFAULT_COLUMN_WIDTH)?;
    let used;
    let areas = if settings.areas.is_empty() {
        used = used_area(snapshot, &plan, data);
        used.as_slice()
    } else {
        settings.areas.as_slice()
    };
    plan.pages = bands::pages(&plan.rows, &plan.columns, settings, areas, page_limit)?;
    Ok(plan)
}
