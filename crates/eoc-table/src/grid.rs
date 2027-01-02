//! A frame borrows exactly one worksheet snapshot. Scroll offsets and sizes are in EMUs.
mod axis;
mod boxes;
mod damage;
mod metrics;
mod paint;
mod panes;
mod place;
mod rows;
mod turned;

use std::collections::BTreeSet;
use std::ops::Range;

use crate::format::{DateSystem, Locale};
pub(crate) use axis::Axis;
pub use boxes::{CheckBox, CheckBoxes, check_boxes};
use eoc_model::{
    CellAddress, CellRange, CellReading, GridPanes, Object, ObjectId, Snapshot, Table, Version,
    WorksheetGrid,
};
use eoc_render::{
    DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, MergeIndex, Point, Rect, RenderError, Viewport,
};
pub use metrics::ColumnMetrics;
pub use paint::digit_width;
pub use paint::{
    CELL_INSET, CellFrame, CellText, GridTile, PlacedText, Spot, general, shape_cell, shown_text,
};
pub(crate) use paint::{PRINTED_SHIFT, natural_width, printed_units, shown_value};
use panes::Pane;
pub use place::{
    Margins, Placement, TextFrame, centered_columns, is_empty, line_rules, place, stands_right,
};
pub use rows::{LinePlace, RowMetrics, banner_lines};
pub(crate) use rows::{RowLines, heading_line, typed_lines};
pub use turned::Turns;

type Result<T> = std::result::Result<T, RenderError>;

pub const MAX_PREFETCH: u32 = 32;
pub const DEFAULT_ROW_HEIGHT: u64 = 20 * EMU_PER_LOGICAL_PX as u64;
pub const DEFAULT_COLUMN_WIDTH: u64 = 64 * EMU_PER_LOGICAL_PX as u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: (u32, u32),
    pub focus: (u32, u32),
    rows: Range<u32>,
    columns: Range<u32>,
}

impl Selection {
    /// Expand to whole intersecting merges, even when that reveals another merge.
    pub fn new(table: &Table, anchor: (u32, u32), focus: (u32, u32)) -> Result<Self> {
        if anchor.0.max(focus.0) >= table.rows() || anchor.1.max(focus.1) >= table.columns() {
            return Err(RenderError::InvalidSelection);
        }
        let mut rows = anchor.0.min(focus.0)..anchor.0.max(focus.0) + 1;
        let mut columns = anchor.1.min(focus.1)..anchor.1.max(focus.1) + 1;
        loop {
            let previous = (rows.clone(), columns.clone());
            for ((r, c), cell) in table.merged_cells() {
                if r >= rows.end {
                    break;
                }
                let bottom = r + cell.row_span;
                let right = c + cell.column_span;
                if bottom <= rows.start || c >= columns.end || right <= columns.start {
                    continue;
                }
                rows.start = rows.start.min(r);
                rows.end = rows.end.max(bottom);
                columns.start = columns.start.min(c);
                columns.end = columns.end.max(right);
            }
            if previous.0 == rows && previous.1 == columns {
                return Ok(Self {
                    anchor,
                    focus,
                    rows,
                    columns,
                });
            }
        }
    }

    pub fn extend(&self, table: &Table, focus: (u32, u32)) -> Result<Self> {
        Self::new(table, self.anchor, focus)
    }

    pub fn contains(&self, row: u32, column: u32) -> bool {
        self.rows.contains(&row) && self.columns.contains(&column)
    }

    pub fn range(&self, table: ObjectId) -> CellRange {
        CellRange {
            table,
            first_row: self.rows.start,
            first_column: self.columns.start,
            row_count: self.rows.end - self.rows.start,
            column_count: self.columns.end - self.columns.start,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GridView {
    width: u32,
    height: u32,
    zoom: f64,
    system_scale: f64,
    pub row_height_emu: u64,
    pub column_width_emu: u64,
    /// Turns stored widths into shown ones. The default takes them as they are.
    pub columns: ColumnMetrics,
    pub locale: Locale,
    pub date_system_override: Option<DateSystem>,
    pub calculation: crate::eval::Context,
    /// Sheet offset after frozen tracks, or the trailing/bottom split offsets.
    pub scroll: Point,
    /// The leading and top split panes scroll independently of the trailing panes.
    pub leading_scroll: Point,
    pub selection: Option<Selection>,
    /// The place of the pointer. The item of a slicer under it is shown lit.
    pub pointer: Option<DevicePoint>,
    /// Number of additional visible tracks on each side, capped by MAX_PREFETCH and cell_limit.
    pub prefetch: u32,
    /// Work budget across all panes. Only visible cells are mandatory.
    pub cell_limit: usize,
}

impl GridView {
    pub fn new(width: u32, height: u32, zoom: f64, system_scale: f64) -> Result<Self> {
        Viewport::new(width, height, zoom, system_scale)?;
        Ok(Self {
            width,
            height,
            zoom,
            system_scale,
            row_height_emu: DEFAULT_ROW_HEIGHT,
            column_width_emu: DEFAULT_COLUMN_WIDTH,
            columns: ColumnMetrics::default(),
            locale: Locale::default(),
            date_system_override: None,
            calculation: crate::eval::Context {
                now: 0.0,
                seed: 0,
                cell_limit: 262_144,
            },
            scroll: Point::default(),
            leading_scroll: Point::default(),
            selection: None,
            pointer: None,
            prefetch: 0,
            cell_limit: 262_144,
        })
    }

    fn scale(&self) -> f64 {
        self.zoom * self.system_scale / EMU_PER_LOGICAL_PX as f64
    }

    pub fn layout<'a>(&self, snapshot: &'a Snapshot, sheet: ObjectId) -> Result<GridLayout<'a>> {
        let Object::Table(table) = snapshot.model().object(sheet)? else {
            return Err(RenderError::InvalidGrid);
        };
        let default = WorksheetGrid::default();
        // Model insertion and replacement validate the snapshot's ranges once, before scrolling.
        let grid = table.grid().unwrap_or(&default);
        let metrics = self.columns.rows.as_ref();
        let lines = metrics
            .map(|metrics| {
                // Without fonts at hand only typed breaks count.
                metrics.rows(table, &mut |t, r, c| Ok(rows::typed_lines(t, r, c)))
            })
            .transpose()?;
        let rows = Axis::rows(
            table.rows(),
            &grid.rows,
            self.row_height_emu,
            lines.as_ref(),
        )?;
        let standard = if self.columns == ColumnMetrics::default() {
            self.column_width_emu
        } else {
            self.columns.standard()
        };
        let model = snapshot.model();
        let columns = Axis::columns(model, table, &grid.columns, standard, &self.columns)?;
        let panes = panes::build(self, grid, &rows, &columns)?;
        let mut viewport = Viewport::new(self.width, self.height, self.zoom, self.system_scale)?
            .with_rtl(grid.rtl)
            .with_scroll(self.scroll)?;
        if let GridPanes::Frozen {
            rows: r,
            columns: c,
        } = grid.panes()
        {
            viewport = viewport.with_frozen(Point {
                x: columns.edge(c) as f64,
                y: rows.edge(r) as f64,
            })?;
        }
        let mut layout = GridLayout {
            snapshot,
            sheet,
            table,
            locale: self.locale,
            date_system: self
                .date_system_override
                .unwrap_or(snapshot.model().calculation_settings().date_system),
            rows,
            columns,
            panes,
            viewport,
            scale: self.scale(),
            split: matches!(grid.panes(), GridPanes::Split { .. }),
            rtl: grid.rtl,
            merges: MergeIndex::new(table)?,
            visible: Vec::new(),
            prefetched: Vec::new(),
            drawings: Vec::new(),
            skipped: Vec::new(),
            sparks: crate::sparks::Sparks::default(),
            tables: snapshot.model().table_looks(table),
            lines,
            pointer: self.pointer,
        };
        let selection = self
            .selection
            .as_ref()
            .map(|selection| Selection::new(table, selection.anchor, selection.focus))
            .transpose()?;
        let calm = snapshot
            .scope()
            .is_none_or(|scope| scope.ledger().allows_prefetch());
        let prefetch = if calm { self.prefetch } else { 0 };
        layout.collect(grid, selection.as_ref(), prefetch, self.cell_limit)?;
        if table
            .annotations()
            .rules
            .iter()
            .any(|r| r.kind == eoc_model::RuleKind::ConditionalFormat)
        {
            let mut rules =
                crate::rules::Evaluator::new(snapshot, &self.calculation).with_last_values();
            for cell in &mut layout.visible {
                let (style, mark) = rules.cell(cell.address).map_err(|error| {
                    eprintln!(
                        "stage=conditional_style at={:?} code={error:?}",
                        cell.address
                    );
                    match error {
                        crate::rules::RuleError::Model(e) => RenderError::Model(e),
                        _ => RenderError::InvalidGrid,
                    }
                })?;
                if style != eoc_model::RuleLook::default() {
                    cell.conditional = Some(Box::new(style));
                }
                cell.mark = crate::surface::CellOverlay::new(snapshot.model(), cell.address, mark)?
                    .map(Box::new);
            }
            layout.skipped = rules.skipped().cloned().collect();
        }
        if !table.annotations().sparklines.is_empty() {
            layout.sparks = layout.read_sparks()?;
        }
        layout.place_drawings()?;
        Ok(layout)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GridCell {
    pub address: CellAddress,
    /// A merge crossing a divider contributes one clipped fragment per pane.
    pub pane: usize,
    pub bounds: Rect,
    pub clip: DeviceRect,
    pub selected: bool,
    pub locked: bool,
    pub wrap: bool,
    pub reading: Option<CellReading>,
    pub conditional: Option<Box<eoc_model::RuleLook>>,
    /// A data bar or an icon.
    pub mark: Option<Box<crate::surface::CellOverlay>>,
}

pub struct GridLayout<'a> {
    snapshot: &'a Snapshot,
    sheet: ObjectId,
    table: &'a Table,
    locale: Locale,
    date_system: DateSystem,
    rows: Axis,
    columns: Axis,
    panes: Vec<Pane>,
    viewport: Viewport,
    scale: f64,
    split: bool,
    rtl: bool,
    merges: MergeIndex,
    visible: Vec<GridCell>,
    prefetched: Vec<CellAddress>,
    drawings: Vec<paint::GridDrawing>,
    skipped: Vec<crate::rules::SkippedRule>,
    sparks: crate::sparks::Sparks,
    tables: eoc_model::TableLooks<'a>,
    lines: Option<RowLines>,
    pointer: Option<DevicePoint>,
}

impl GridLayout<'_> {
    pub fn version(&self) -> Version {
        self.snapshot.version()
    }

    pub fn extent(&self) -> (u64, u64) {
        (self.columns.extent, self.rows.extent)
    }

    pub fn visible(&self) -> &[GridCell] {
        &self.visible
    }

    /// Conditional formats that the visible cells are shown without.
    pub fn skipped_rules(&self) -> &[crate::rules::SkippedRule] {
        &self.skipped
    }

    /// Only stored, nonvisible anchors in the bounded look-ahead are returned.
    pub fn prefetched(&self) -> &[CellAddress] {
        &self.prefetched
    }

    fn address(&self, row: u32, column: u32) -> CellAddress {
        let (row, column) = self.merges.anchor(row, column);
        CellAddress {
            table: self.sheet,
            row,
            column,
        }
    }

    pub fn bounds(&self, row: u32, column: u32) -> Result<Option<Rect>> {
        if row >= self.table.rows() || column >= self.table.columns() {
            return Err(RenderError::InvalidGrid);
        }
        let (rows, columns) = self
            .merges
            .region(row, column)
            .unwrap_or((row..row + 1, column..column + 1));
        let top = self.rows.edge(rows.start);
        let bottom = self.rows.edge(rows.end);
        let left = self.columns.edge(columns.start);
        let right = self.columns.edge(columns.end);
        Ok((left < right && top < bottom).then_some(Rect {
            left: left as f64,
            top: top as f64,
            right: right as f64,
            bottom: bottom as f64,
        }))
    }

    pub fn hit(&self, point: DevicePoint) -> Result<Option<CellAddress>> {
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err(RenderError::InvalidGeometry);
        }
        if !(0.0..f64::from(self.viewport.width())).contains(&point.x)
            || !(0.0..f64::from(self.viewport.height())).contains(&point.y)
        {
            return Ok(None);
        }
        let at = if self.split {
            let mut result = None;
            for pane in &self.panes {
                if let Some(doc) = pane.sample(point)? {
                    result = Some(doc);
                    break;
                }
            }
            let Some(at) = result else { return Ok(None) };
            at
        } else {
            let mut at = self.viewport.unproject(point)?;
            if self.rtl && point.x == 0. {
                at.x = at.x.next_down();
            }
            at
        };
        Ok(self
            .rows
            .hit(at.y)
            .zip(self.columns.hit(at.x))
            .map(|(r, c)| self.address(r, c)))
    }

    fn count(&self, margin: u32) -> usize {
        self.panes.iter().fold(0usize, |total, pane| {
            total.saturating_add(
                pane.rows
                    .expand(margin)
                    .len()
                    .saturating_mul(pane.columns.expand(margin).len()),
            )
        })
    }

    fn collect(
        &mut self,
        grid: &WorksheetGrid,
        selection: Option<&Selection>,
        prefetch: u32,
        limit: usize,
    ) -> Result<()> {
        let count = self.count(0);
        if count > limit {
            return Err(RenderError::ResourceLimit);
        }
        let mut margin = prefetch.min(MAX_PREFETCH);
        while margin > 0 && self.count(margin) > limit {
            margin -= 1;
        }
        let mut visible = BTreeSet::new();
        let mut nearby = BTreeSet::new();
        self.visible
            .try_reserve(count.min(4096))
            .map_err(|_| RenderError::ResourceLimit)?;
        for (index, pane) in self.panes.iter().enumerate() {
            let mut seen = BTreeSet::new();
            let columns = pane.columns.expand(margin);
            if columns.is_empty() {
                continue;
            }
            for r in pane.rows.expand(margin) {
                let row = self.rows.index(r);
                for c in columns.clone() {
                    let address = self.address(row, self.columns.index(c));
                    let (ar, ac) = (address.row, address.column);
                    if !pane.rows.visible.contains(&r) || !pane.columns.visible.contains(&c) {
                        if self.table.cell(ar, ac).is_some() {
                            nearby.insert(address);
                        }
                        continue;
                    }
                    if !seen.insert(address) {
                        continue;
                    }
                    let Some(bounds) = self.bounds(ar, ac)? else {
                        continue;
                    };
                    let (min, max) = pane.project(bounds)?;
                    let Some(clip) = pane.crop(min, max) else {
                        continue;
                    };
                    visible.insert(address);
                    self.visible
                        .try_reserve(1)
                        .map_err(|_| RenderError::ResourceLimit)?;
                    self.visible.push(GridCell {
                        address,
                        pane: index,
                        bounds,
                        clip,
                        selected: selection.is_some_and(|s| s.contains(ar, ac)),
                        locked: grid.is_locked(ar, ac),
                        wrap: grid.is_wrapped(ar, ac),
                        reading: grid.reading(ar, ac),
                        conditional: None,
                        mark: None,
                    });
                }
            }
        }
        self.prefetched = nearby.difference(&visible).copied().collect();
        Ok(())
    }
}
