use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::atomic::AtomicBool;

use eoc_model::{
    CalculatedValue as Value, CellRange, PivotAxis, PivotCache, PivotFunction, PivotItem,
    PivotLayout, PivotStack, TableError,
};

use super::aggregate::Aggregate;
use super::axis::Axis;
use super::calculated::Calculated;
use super::form::{self, Frame};
use super::limit;
use super::show::Shown;
use super::stacked;
use super::{Error, Result, cancelled, charge};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ItemKind {
    Detail,
    /// A row of a report layout that opens a group. It holds the subtotal if that stands on top.
    Heading,
    Subtotal,
    /// The chosen subtotal of an item of the innermost field, over all items outside it.
    Across,
    GrandTotal,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AxisItem {
    pub kind: ItemKind,
    pub path: Vec<PivotItem>,
    /// The value that a total holds, when the values stand on this axis.
    pub value: Option<u32>,
    /// The chosen function of a subtotal. None for those of the values.
    pub function: Option<PivotFunction>,
}

/// The function of a total where two lines meet. None leaves the cell empty.
fn combined(
    rows: &[Option<PivotFunction>],
    columns: &[Option<PivotFunction>],
    (row, column): (usize, usize),
) -> Option<Option<PivotFunction>> {
    match (rows[row], columns[column]) {
        (Some(a), Some(b)) => (a == b).then_some(Some(a)),
        (a, b) => Some(a.or(b)),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub range: CellRange,
    pub rows: Vec<AxisItem>,
    pub columns: Vec<AxisItem>,
    pub first_data_row: u32,
    pub first_data_column: u32,
    /// The columns of the table. The range is wider when the filters are.
    pub body_columns: u32,
    /// Rows of filters with the empty one below them.
    top: u32,
    pub records: usize,
    measures: usize,
    cells: Vec<Value>,
    /// Number formats of labels by row and column.
    pub(super) labels: HashMap<(u32, u32), String>,
    /// Steps by which the labels of a shared column are set in, by row and column.
    pub(super) indents: HashMap<(u32, u32), u32>,
    /// Number formats of the values.
    formats: Vec<Option<String>>,
    /// Which value each line of the axis holds on which the values stand.
    stacked: Option<(PivotAxis, Vec<Option<usize>>)>,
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

    /// Whether a cell of the range belongs to the report, and not only lies beside its table.
    pub(super) fn covers(&self, row: u32, column: u32) -> bool {
        row < self.top || column < self.body_columns
    }

    /// The number format the report gives a cell.
    pub(super) fn format(&self, row: u32, column: u32) -> Option<&str> {
        if !self.covers(row, column) {
            return None;
        }
        if row < self.first_data_row || column < self.first_data_column {
            return self.labels.get(&(row, column)).map(String::as_str);
        }
        let (row, column) = (
            (row - self.first_data_row) as usize,
            (column - self.first_data_column) as usize,
        );
        let place = match &self.stacked {
            None => column % self.formats.len().max(1),
            Some((PivotAxis::Rows, lines)) => (*lines.get(row)?)?,
            Some((_, lines)) => (*lines.get(column)?)?,
        };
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
        None => {
            let (rows, columns) = layout.plain_headings();
            ((layout.filter_rows() + rows) as usize, columns as usize)
        }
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

/// The range of a report, and the columns of its table.
fn output_range(layout: &PivotLayout, rows: usize, columns: usize) -> Result<(CellRange, u32)> {
    let (height, mut width) = dimensions(layout, rows, columns)?;
    let mut body = width;
    width = width.max(layout.page_width() as usize);
    if layout.close {
        let shown = layout.pages.iter().map(|page| page.include.as_ref());
        let shown = shown.map(|items| 1 + items.map_or(0, Vec::len)).max();
        width = body.max(shown.unwrap_or(0));
        body = width;
    }
    if width > 16_384 || width > 2_097_152 / height {
        return Err(Error::Table(TableError::ResourceLimit));
    }
    let range = CellRange {
        table: layout.anchor.table,
        first_row: layout.anchor.row,
        first_column: layout.anchor.column,
        row_count: height as u32,
        column_count: width as u32,
    };
    Ok((range, body as u32))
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
        if layout.close {
            for (j, item) in field.include.iter().flatten().enumerate() {
                report.put(i, j + 1, item.value(), budget)?;
            }
            continue;
        }
        let shown = match field.include.as_deref() {
            None => Value::Text("(All)".into()),
            Some([only]) => only.value(),
            Some(_) => Value::Text("(Multiple Items)".into()),
        };
        report.put(i, 1, shown, budget)?;
    }
    let first = report.first_data_row as usize;
    let left = report.first_data_column as usize;
    // The labels of the columns stand directly above the names of the values, or end in the only line.
    let named = layout.tight || !layout.rows.is_empty() || !layout.values.is_empty();
    let last = if named { first - 1 } else { first + 1 };
    let above = last.saturating_sub(layout.columns.len());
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
            let column = left + j * count + k;
            for i in 0..depth {
                let label = report.columns[j].path[i].value();
                report.put(above + i, column, label, budget)?;
            }
            if depth < layout.columns.len()
                && let Some(name) = &layout.grand_total_caption
            {
                report.put(above + depth, column, Value::Text(name.clone()), budget)?;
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
    let plain = side_by_side(layout, cache, stop)?;
    match layout.stack() {
        Some(stack) => stacked_report(layout, stack, plain, cache, stop),
        None => Ok(plain),
    }
}

/// The report with its values beside each other, wherever the layout places them.
pub(crate) fn side_by_side(
    layout: &PivotLayout,
    cache: &PivotCache,
    stop: &AtomicBool,
) -> Result<Report> {
    layout.validate()?;
    match layout.stack() {
        Some(_) => compute(&stacked::beside(layout), cache, stop),
        None => compute(layout, cache, stop),
    }
}

fn stacked_report(
    layout: &PivotLayout,
    stack: PivotStack,
    plain: Report,
    cache: &PivotCache,
    stop: &AtomicBool,
) -> Result<Report> {
    let captions = stacked::captions(layout)?;
    let in_rows = stack.axis == PivotAxis::Rows;
    let (lines, others) = if in_rows {
        let lines = stacked::lines(&plain.rows, &layout.rows, stack, &captions);
        (lines, &plain.columns)
    } else {
        let lines = stacked::lines(&plain.columns, &layout.columns, stack, &captions);
        (lines, &plain.rows)
    };
    let (items, shown): (Vec<_>, Vec<_>) = lines.into_iter().unzip();
    let opened = stacked::unstacked(layout);
    let opened = opened.as_ref().unwrap_or(layout);
    let (height, width) = if in_rows {
        (items.len(), others.len())
    } else {
        (others.len(), items.len())
    };
    let (range, body_columns) = output_range(opened, height, width)?;
    let length = (range.row_count * range.column_count) as usize;
    let mut budget = 256 * 1024 * 1024;
    charge(&mut budget, length * size_of::<Value>())?;
    let (first_data_row, first_data_column) = first_data(opened);
    let others = others.clone();
    let (rows, columns) = if in_rows {
        (items, others)
    } else {
        (others, items)
    };
    // An empty heading looks like its value, or like the first one outside the values.
    let place = stack.position as usize;
    let lines = if in_rows { &rows } else { &columns };
    let values = shown.iter().zip(lines).map(|(shown, line)| {
        let named = || {
            let caption = line.path.get(place)?;
            captions.iter().position(|own| own == caption)
        };
        Some(shown.map_or_else(|| named().unwrap_or(0), |(_, value)| value))
    });
    let values: Vec<_> = values.collect();
    let mut report = Report {
        range,
        rows,
        columns,
        records: plain.records,
        measures: 1,
        first_data_row: first_data_row as u32,
        first_data_column: first_data_column as u32,
        body_columns,
        top: layout.filter_rows(),
        cells: vec![Value::Blank; length],
        labels: HashMap::new(),
        indents: HashMap::new(),
        formats: layout.values.iter().map(|v| v.format.clone()).collect(),
        stacked: Some((stack.axis, values)),
    };
    if let Some(texts) = &layout.report {
        form::labels(&mut report, layout, texts, cache, &mut budget, stop)?;
    }
    for (line, shown) in shown.into_iter().enumerate() {
        cancelled(stop)?;
        let Some((source, value)) = shown else {
            continue;
        };
        for other in 0..if in_rows { width } else { height } {
            let (from, to) = if in_rows {
                ((source, other), (line, other))
            } else {
                ((other, source), (other, line))
            };
            if let Some(value) = plain.value(from.0, from.1, value) {
                let (row, column) = (first_data_row + to.0, first_data_column + to.1);
                report.put(row, column, value.clone(), &mut budget)?;
            }
        }
    }
    Ok(report)
}

fn compute(layout: &PivotLayout, cache: &PivotCache, stop: &AtomicBool) -> Result<Report> {
    cancelled(stop)?;
    if !cache.available() {
        return Err(Error::CacheUnavailable);
    }
    if cache.fields().len() != layout.width as usize {
        return Err(Error::Table(TableError::InvalidLayout));
    }
    let measures = layout.values.len();
    let made = Calculated::new(layout, cache.fields())?;
    let made = made.as_ref();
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
        let totals = finished(layout, made, [&rows, &columns], &buckets, &mut budget)?;
        hidden = limit::hidden(&opened, &rows, &columns, &totals);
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
        let totals = finished(layout, made, [&rows, &columns], &buckets, &mut budget)?;
        let down = limit::weights(layout, true, [&rows, &columns], &totals);
        let across = limit::weights(layout, false, [&columns, &rows], &totals);
        rows.weigh(down);
        columns.weigh(across);
    }
    let calculated = match made {
        Some(_) => finished(layout, made, [&rows, &columns], &buckets, &mut budget)?,
        None => HashMap::new(),
    };
    let related = if shown {
        related(layout, made, [&rows, &columns], &buckets, &mut budget, stop)?
    } else {
        HashMap::new()
    };
    let functions = [rows.functions().to_vec(), columns.functions().to_vec()];
    let inner = [rows.innermost(), columns.innermost()];
    let ((rows, row_ids), (columns, column_ids)) = if layout.report.is_some() {
        (
            rows.lines(&layout.rows, true),
            columns.lines(&layout.columns, false),
        )
    } else {
        (rows.finish(), columns.finish())
    };
    let (range, body_columns) = output_range(layout, rows.len(), columns.len())?;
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
        body_columns,
        top: layout.filter_rows(),
        cells: vec![Value::Blank; length],
        labels: HashMap::new(),
        indents: HashMap::new(),
        formats: layout.values.iter().map(|v| v.format.clone()).collect(),
        stacked: None,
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
        let Some(chosen) = combined(&functions[0], &functions[1], (row, column)) else {
            continue;
        };
        let i = report.first_data_row as usize + i;
        let j = report.first_data_column as usize + j * measures;
        for (k, (state, field)) in states.iter().zip(&layout.values).enumerate() {
            if field.show.is_none() && (field.field as usize) < cache.fields().len() {
                let detail = inner[0][row] && inner[1][column];
                let value = state.value(layout, field.function, chosen, detail);
                report.put(i, j + k, value, &mut budget)?;
            }
        }
    }
    for ((row, column), values) in calculated {
        let (Some(i), Some(j)) = (row_ids[row], column_ids[column]) else {
            continue;
        };
        let i = report.first_data_row as usize + i;
        let j = report.first_data_column as usize + j * measures;
        for (k, (value, field)) in values.into_iter().zip(&layout.values).enumerate() {
            if field.show.is_none() && field.field as usize >= cache.fields().len() {
                report.put(i, j + k, value, &mut budget)?;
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
    // Excel shows the totals of a plain report also without values.
    let values = !layout.values.is_empty() || layout.report.is_none() && !layout.tight;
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
    // A calculated field needs the sum of every source field.
    let width = cache.fields().len();
    let made = layout.values.iter().any(|v| v.field as usize >= width);
    let length = measures + if made { width } else { 0 };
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
                let functions = [rows.functions(), columns.functions()];
                let Some(chosen) = combined(functions[0], functions[1], (row, column)) else {
                    continue;
                };
                let bucket = match buckets.entry((row, column)) {
                    Entry::Occupied(slot) => slot.into_mut(),
                    Entry::Vacant(slot) => {
                        charge(budget, 112 + length * size_of::<Aggregate<'_>>())?;
                        let mut states = Vec::with_capacity(length);
                        states.resize_with(length, Aggregate::default);
                        slot.insert(states)
                    }
                };
                for (state, field) in bucket.iter_mut().zip(&layout.values) {
                    if let Some(item) = record.get(field.field as usize) {
                        state.add(chosen.unwrap_or(field.function), item);
                    }
                }
                for (state, item) in bucket.iter_mut().skip(measures).zip(record) {
                    state.add(PivotFunction::Sum, item);
                }
            }
        }
    }
    Ok((buckets, records))
}

impl Aggregate<'_> {
    /// What a cell shows. `chosen` is the function of a subtotal that has its own.
    fn value(
        &self,
        layout: &PivotLayout,
        function: PivotFunction,
        chosen: Option<PivotFunction>,
        detail: bool,
    ) -> Value {
        let count = PivotFunction::Count;
        let beside = || layout.values.iter().any(|value| value.function != count);
        if chosen.is_none() && function == count && !detail && beside() {
            self.total(function)
        } else {
            self.finish(chosen.unwrap_or(function))
        }
    }
}

/// The values of every total. Calculated ones also exist where there are no records.
fn finished(
    layout: &PivotLayout,
    made: Option<&Calculated>,
    [rows, columns]: [&Axis<'_>; 2],
    buckets: &Buckets<'_>,
    budget: &mut usize,
) -> Result<HashMap<(usize, usize), Vec<Value>>> {
    let chosen = |key| combined(rows.functions(), columns.functions(), key);
    let inner = [rows.innermost(), columns.innermost()];
    let value = |states: &[Aggregate<'_>], chosen: Option<PivotFunction>, detail: bool| {
        let own = states.iter().zip(&layout.values);
        let mut values: Vec<_> = own
            .map(|(state, v)| state.value(layout, v.function, chosen, detail))
            .collect();
        if let Some(made) = made {
            let sums = states.iter().skip(layout.values.len());
            let sums: Vec<_> = sums.map(|sum| sum.finish(PivotFunction::Sum)).collect();
            let own = made.values(&sums);
            for (value, measure) in values.iter_mut().zip(&layout.values) {
                if let Some(place) = made.place(measure.field) {
                    value.clone_from(&own[place]);
                }
            }
        }
        values
    };
    let mut result: HashMap<_, _> = buckets
        .iter()
        .filter_map(|(&key, states)| {
            let detail = inner[0][key.0] && inner[1][key.1];
            Some((key, value(states, chosen(key)?, detail)))
        })
        .collect();
    if made.is_some() {
        let cells = rows.len() * columns.len();
        charge(
            budget,
            cells * (64 + layout.values.len() * size_of::<Value>()),
        )?;
        let mut states = Vec::new();
        states.resize_with(layout.values.len(), Aggregate::default);
        let empty = value(&states, None, true);
        for key in (0..rows.len()).flat_map(|i| (0..columns.len()).map(move |j| (i, j))) {
            if chosen(key).is_some() {
                result.entry(key).or_insert_with(|| empty.clone());
            }
        }
    }
    Ok(result)
}

/// The cells of the values that are shown in relation to others, by line, column and measure.
fn related(
    layout: &PivotLayout,
    made: Option<&Calculated>,
    [rows, columns]: [&Axis<'_>; 2],
    buckets: &Buckets<'_>,
    budget: &mut usize,
    stop: &AtomicBool,
) -> Result<HashMap<(usize, usize, usize), Value>> {
    charge(
        budget,
        buckets.len() * layout.values.len() * size_of::<Value>(),
    )?;
    let values = finished(layout, made, [rows, columns], buckets, budget)?;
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
                let value = match rows.total(row) {
                    Some(own) => shown.chosen(show, k, own, &column.path),
                    None => shown.cell(show, k, &row.path, &column.path),
                };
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
    field.subtotal && field.subtotal_top && field.totals.len() < 2
}
