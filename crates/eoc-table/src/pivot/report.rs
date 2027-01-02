use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::atomic::AtomicBool;

use eoc_model::{
    CalculatedValue as Value, CellRange, PivotCache, PivotItem, PivotLayout, TableError,
};

use super::aggregate::Aggregate;
use super::axis::Axis;
use super::form::{self, Frame};
use super::limit;
use super::show::Shown;
use super::{Error, Result, cancelled, charge};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ItemKind {
    Detail,
    /// A row of a report layout that opens a group. It holds the subtotal if that stands on top.
    Heading,
    Subtotal,
    GrandTotal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AxisItem {
    pub kind: ItemKind,
    pub path: Vec<PivotItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub range: CellRange,
    pub rows: Vec<AxisItem>,
    pub columns: Vec<AxisItem>,
    pub first_data_row: u32,
    pub first_data_column: u32,
    pub records: usize,
    measures: usize,
    cells: Vec<Value>,
    /// Number formats of labels by row and column.
    pub(super) labels: HashMap<(u32, u32), String>,
    /// Steps by which the labels of a shared column are set in, by row and column.
    pub(super) indents: HashMap<(u32, u32), u32>,
    /// Number formats of the values.
    formats: Vec<Option<String>>,
}

impl Report {
    /// Coordinates are relative to the complete report including page filters.
    pub fn cell(&self, row: u32, column: u32) -> Option<&Value> {
        if row >= self.range.row_count || column >= self.range.column_count {
            return None;
        }
        self.cells
            .get((row * self.range.column_count + column) as usize)
    }

    /// The number format the report gives a cell.
    pub(super) fn format(&self, row: u32, column: u32) -> Option<&str> {
        if row < self.first_data_row || column < self.first_data_column {
            return self.labels.get(&(row, column)).map(String::as_str);
        }
        let place = (column - self.first_data_column) as usize % self.formats.len().max(1);
        self.formats.get(place)?.as_deref()
    }

    /// Indexes refer to row items, column items and data fields respectively.
    pub fn value(&self, row: usize, column: usize, measure: usize) -> Option<&Value> {
        if row >= self.rows.len() || column >= self.columns.len() || measure >= self.measures {
            return None;
        }
        self.cell(
            self.first_data_row + row as u32,
            self.first_data_column + (column * self.measures + measure) as u32,
        )
    }

    pub(super) fn put(
        &mut self,
        row: usize,
        column: usize,
        value: Value,
        budget: &mut usize,
    ) -> Result<()> {
        if let Value::Text(s) | Value::Error(s) = &value {
            charge(budget, s.len())?;
        }
        self.cells[row * self.range.column_count as usize + column] = value;
        Ok(())
    }
}

fn first_data(layout: &PivotLayout) -> (usize, usize) {
    match &layout.report {
        Some(report) => {
            let frame = Frame::new(layout, report);
            let (row, column) = (frame.first_data_row(), frame.first_data_column());
            (row as usize, column as usize)
        }
        None => (
            layout.pages.len() + layout.columns.len() + 1,
            layout.rows.len(),
        ),
    }
}

fn dimensions(layout: &PivotLayout, rows: usize, columns: usize) -> Result<(usize, usize)> {
    let (top, left) = first_data(layout);
    let height = top + rows;
    let stride = layout
        .values
        .len()
        .max(usize::from(!layout.columns.is_empty()));
    let width = (left + columns * stride).max(1);
    if height > 1_048_576 || width > 16_384 || width > 2_097_152 / height {
        return Err(Error::Table(TableError::ResourceLimit));
    }
    Ok((height, width))
}

fn output_range(layout: &PivotLayout, rows: usize, columns: usize) -> Result<CellRange> {
    let (height, mut width) = dimensions(layout, rows, columns)?;
    for page in &layout.pages {
        let shown = match layout.report {
            Some(_) => 1,
            None => page.include.as_ref().map_or(0, Vec::len),
        };
        width = width.max(1 + shown);
    }
    if width > 16_384 || width > 2_097_152 / height {
        return Err(Error::Table(TableError::ResourceLimit));
    }
    Ok(CellRange {
        table: layout.anchor.table,
        first_row: layout.anchor.row,
        first_column: layout.anchor.column,
        row_count: height as u32,
        column_count: width as u32,
    })
}

fn labels(
    report: &mut Report,
    layout: &PivotLayout,
    cache: &PivotCache,
    budget: &mut usize,
    stop: &AtomicBool,
) -> Result<()> {
    for (i, field) in layout.pages.iter().enumerate() {
        report.put(
            i,
            0,
            Value::Text(cache.fields()[field.field as usize].clone()),
            budget,
        )?;
        if let Some(items) = &field.include {
            for (j, item) in items.iter().enumerate() {
                report.put(i, j + 1, item.value(), budget)?;
            }
        }
    }
    let first = report.first_data_row as usize;
    for (j, field) in layout.rows.iter().enumerate() {
        report.put(
            first - 1,
            j,
            Value::Text(cache.fields()[field.field as usize].clone()),
            budget,
        )?;
    }
    for i in 0..report.rows.len() {
        if i.is_multiple_of(1024) {
            cancelled(stop)?;
        }
        let depth = report.rows[i].path.len();
        for j in 0..depth {
            let label = report.rows[i].path[j].value();
            report.put(first + i, j, label, budget)?;
        }
        if depth < layout.rows.len()
            && let Some(name) = &layout.grand_total_caption
        {
            report.put(first + i, depth, Value::Text(name.clone()), budget)?;
        }
    }
    let count = layout
        .values
        .len()
        .max(usize::from(!layout.columns.is_empty()));
    for j in 0..report.columns.len() {
        let depth = report.columns[j].path.len();
        for k in 0..count {
            let column = layout.rows.len() + j * count + k;
            for i in 0..depth {
                let label = report.columns[j].path[i].value();
                report.put(layout.pages.len() + i, column, label, budget)?;
            }
            if depth < layout.columns.len()
                && let Some(name) = &layout.grand_total_caption
            {
                report.put(
                    layout.pages.len() + depth,
                    column,
                    Value::Text(name.clone()),
                    budget,
                )?;
            }
            if let Some(measure) = layout.values.get(k) {
                report.put(
                    first - 1,
                    column,
                    Value::Text(measure.caption.clone()),
                    budget,
                )?;
            }
        }
    }
    Ok(())
}

pub fn summarize(layout: &PivotLayout, cache: &PivotCache) -> Result<Report> {
    summarize_until(layout, cache, &AtomicBool::new(false))
}

/// Regrouping a saved cache does not read or refresh its worksheet source.
pub fn summarize_until(
    layout: &PivotLayout,
    cache: &PivotCache,
    stop: &AtomicBool,
) -> Result<Report> {
    cancelled(stop)?;
    layout.validate()?;
    if !cache.available() {
        return Err(Error::CacheUnavailable);
    }
    if cache.fields().len() != layout.source.column_count as usize {
        return Err(Error::Table(TableError::InvalidLayout));
    }
    let measures = layout.values.len();
    let shown = layout.values.iter().any(|value| value.show.is_some());
    let sorted = layout.placed().any(|field| field.by.is_some());
    let limited = layout.limits.iter().any(|l| l.rule.measure().is_some());
    let mut budget = 256 * 1024 * 1024;
    let screen = Screen {
        pages: Axis::new(&layout.pages, cache, false, false)?,
        filters: Axis::new(&layout.filters, cache, false, false)?,
        passed: limit::passed(layout, cache)?,
    };
    let mut hidden = Default::default();
    if limited {
        // The items inside closed ones count here too.
        let mut opened = layout.clone();
        for field in opened.rows.iter_mut().chain(&mut opened.columns) {
            field.closed.clear();
        }
        let [mut rows, mut columns] = axes(&opened, cache, true)?;
        let (buckets, _) = gather(
            layout,
            cache,
            [&mut rows, &mut columns],
            &screen,
            &mut budget,
            stop,
        )?;
        hidden = limit::hidden(&opened, &rows, &columns, &finished(layout, &buckets));
    }
    let [mut rows, mut columns] = axes(layout, cache, shown || sorted)?;
    let [above, beside] = hidden;
    rows.hide(above);
    columns.hide(beside);
    let (buckets, records) = gather(
        layout,
        cache,
        [&mut rows, &mut columns],
        &screen,
        &mut budget,
        stop,
    )?;
    if sorted {
        let totals = finished(layout, &buckets);
        let down = limit::weights(layout, true, [&rows, &columns], &totals);
        let across = limit::weights(layout, false, [&columns, &rows], &totals);
        rows.weigh(down);
        columns.weigh(across);
    }
    let related = if shown {
        related(layout, &rows, &columns, &buckets, &mut budget, stop)?
    } else {
        HashMap::new()
    };
    let ((rows, row_ids), (columns, column_ids)) = if layout.report.is_some() {
        (
            rows.lines(&layout.rows, true),
            columns.lines(&layout.columns, false),
        )
    } else {
        (rows.finish(), columns.finish())
    };
    let range = output_range(layout, rows.len(), columns.len())?;
    let length = (range.row_count * range.column_count) as usize;
    charge(&mut budget, length * size_of::<Value>())?;
    let (first_data_row, first_data_column) = first_data(layout);
    let mut report = Report {
        range,
        rows,
        columns,
        records,
        measures,
        first_data_row: first_data_row as u32,
        first_data_column: first_data_column as u32,
        cells: vec![Value::Blank; length],
        labels: HashMap::new(),
        indents: HashMap::new(),
        formats: layout.values.iter().map(|v| v.format.clone()).collect(),
    };
    match &layout.report {
        Some(texts) => form::labels(&mut report, layout, texts, cache, &mut budget, stop)?,
        None => labels(&mut report, layout, cache, &mut budget, stop)?,
    }
    for ((row, column), states) in buckets {
        cancelled(stop)?;
        let (Some(i), Some(j)) = (row_ids[row], column_ids[column]) else {
            continue;
        };
        let i = report.first_data_row as usize + i;
        let j = report.first_data_column as usize + j * measures;
        for (k, (state, field)) in states.iter().zip(&layout.values).enumerate() {
            if field.show.is_none() {
                report.put(i, j + k, state.finish(field.function), &mut budget)?;
            }
        }
    }
    for ((i, j, k), value) in related {
        let i = report.first_data_row as usize + i;
        let j = report.first_data_column as usize + j * measures + k;
        report.put(i, j, value, &mut budget)?;
    }
    Ok(report)
}

type Buckets<'a> = HashMap<(usize, usize), Vec<Aggregate<'a>>>;

/// What takes records out before anything is added up.
struct Screen<'a> {
    pages: Axis<'a>,
    filters: Axis<'a>,
    passed: Vec<limit::Passed<'a>>,
}

fn axes<'a>(layout: &'a PivotLayout, cache: &'a PivotCache, every: bool) -> Result<[Axis<'a>; 2]> {
    let values = !layout.values.is_empty();
    Ok([
        Axis::new(
            &layout.rows,
            cache,
            values && layout.column_grand_totals,
            every,
        )?,
        Axis::new(
            &layout.columns,
            cache,
            values && layout.row_grand_totals,
            every,
        )?,
    ])
}

/// Adds up the records by line and column, and counts them.
fn gather<'a>(
    layout: &PivotLayout,
    cache: &'a PivotCache,
    [rows, columns]: [&mut Axis<'_>; 2],
    screen: &Screen<'_>,
    budget: &mut usize,
    stop: &AtomicBool,
) -> Result<(Buckets<'a>, usize)> {
    let measures = layout.values.len();
    let mut buckets = HashMap::new();
    let mut work = 256 * 1024 * 1024;
    let mut records = 0;
    for index in 0..cache.len() {
        if index.is_multiple_of(1024) {
            cancelled(stop)?;
        }
        let record = cache.record(index).ok_or(Error::CacheUnavailable)?;
        if ![&screen.pages, &screen.filters, &*rows, &*columns]
            .iter()
            .all(|axis| axis.includes(record))
            || !layout
                .dates
                .iter()
                .all(|dates| dates.contains(&record[dates.field as usize]))
            || !screen.passed.iter().all(|test| test.holds(record))
            || rows.hides(record)?
            || columns.hides(record)?
        {
            continue;
        }
        records += 1;
        rows.classify(record, budget)?;
        columns.classify(record, budget)?;
        dimensions(layout, rows.len(), columns.len())?;
        if measures == 0 {
            continue;
        }
        charge(
            &mut work,
            rows.selected.len() * columns.selected.len() * measures,
        )?;
        for &row in &rows.selected {
            for &column in &columns.selected {
                let bucket = match buckets.entry((row, column)) {
                    Entry::Occupied(slot) => slot.into_mut(),
                    Entry::Vacant(slot) => {
                        charge(budget, 112 + measures * size_of::<Aggregate<'_>>())?;
                        let mut states = Vec::with_capacity(measures);
                        states.resize_with(measures, Aggregate::default);
                        slot.insert(states)
                    }
                };
                for (state, field) in bucket.iter_mut().zip(&layout.values) {
                    state.add(field.function, &record[field.field as usize]);
                }
            }
        }
    }
    Ok((buckets, records))
}

fn finished(layout: &PivotLayout, buckets: &Buckets<'_>) -> HashMap<(usize, usize), Vec<Value>> {
    buckets
        .iter()
        .map(|(&key, states)| {
            let states = states.iter().zip(&layout.values);
            let values = states.map(|(state, field)| state.finish(field.function));
            (key, values.collect())
        })
        .collect()
}

/// The cells of the values that are shown in relation to others, by line, column and measure.
fn related(
    layout: &PivotLayout,
    rows: &Axis<'_>,
    columns: &Axis<'_>,
    buckets: &Buckets<'_>,
    budget: &mut usize,
    stop: &AtomicBool,
) -> Result<HashMap<(usize, usize, usize), Value>> {
    charge(
        budget,
        buckets.len() * layout.values.len() * size_of::<Value>(),
    )?;
    let values = finished(layout, buckets);
    let (down, _) = rows.lines(&layout.rows, true);
    let (across, _) = columns.lines(&layout.columns, false);
    let mut shown = Shown::new(layout, rows, columns, &values);
    let mut cells = HashMap::new();
    for (k, measure) in layout.values.iter().enumerate() {
        let Some(show) = &measure.show else { continue };
        for (i, row) in down.iter().enumerate() {
            cancelled(stop)?;
            if row.kind == ItemKind::Heading && !headed(layout, row) {
                continue;
            }
            for (j, column) in across.iter().enumerate() {
                let value = shown.cell(show, k, &row.path, &column.path);
                if value != Value::Blank {
                    charge(budget, 64 + size_of::<Value>())?;
                    cells.insert((i, j, k), value);
                }
            }
        }
    }
    Ok(cells)
}

/// Whether a heading holds the subtotal of its group.
fn headed(layout: &PivotLayout, heading: &AxisItem) -> bool {
    let field = &layout.rows[heading.path.len() - 1];
    field.subtotal && field.subtotal_top
}
