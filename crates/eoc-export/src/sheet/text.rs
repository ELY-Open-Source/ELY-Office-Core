use super::*;
use eoc_io::delimited::{Dialect, Encoding};
use eoc_model::{GridTracks, PrintArea};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormulaOutput {
    Values,
    Formatted,
    Source,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PrefixPolicy {
    #[default]
    Reject,
    Apostrophe,
    Preserve,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Newline {
    #[default]
    CrLf,
    Lf,
    Cr,
}

impl Newline {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CrLf => "\r\n",
            Self::Lf => "\n",
            Self::Cr => "\r",
        }
    }
}

#[derive(Clone, Debug)]
pub struct TextOptions {
    pub dialect: Dialect,
    pub newline: Newline,
    pub bom: bool,
    pub formulas: FormulaOutput,
    pub prefix: PrefixPolicy,
    pub locale: Locale,
    pub area: Option<PrintArea>,
}

impl TextOptions {
    pub fn new(dialect: Dialect, formulas: FormulaOutput) -> Self {
        Self {
            dialect,
            newline: Newline::CrLf,
            bom: false,
            formulas,
            prefix: PrefixPolicy::Reject,
            locale: Locale::default(),
            area: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextReport {
    pub sheet: ObjectId,
    pub name: String,
    pub version: Version,
    pub omitted_sheets: usize,
    pub rows: u32,
    pub columns: u32,
    pub hidden_rows: u32,
    pub hidden_columns: u32,
    pub formulas: FormulaOutput,
    pub formula_cells: u64,
    pub styled_cells: u64,
    pub merged_cells: u64,
    pub prefix: PrefixPolicy,
    pub dangerous_fields: u64,
}

pub struct TextExport {
    pub report: TextReport,
    pub bytes: Vec<u8>,
}

fn dangerous(value: &str) -> bool {
    for c in value.chars() {
        if matches!(
            c,
            '=' | '+' | '-' | '@' | '＝' | '＋' | '－' | '＠' | '\t' | '\r' | '\n'
        ) {
            return true;
        }
        if !(c.is_whitespace()
            || c.is_control()
            || matches!(c, '\u{feff}' | '\u{200b}' | '\u{2060}'))
        {
            return false;
        }
    }
    false
}

const CHUNK: usize = 64 * 1024;

struct Writer<'a> {
    encoding: Encoding,
    bom: bool,
    limit: usize,
    bytes: Vec<u8>,
    pending: String,
    cancelled: &'a mut dyn FnMut() -> bool,
}

impl Writer<'_> {
    fn check(&mut self) -> Result<()> {
        super::checkpoint(self.cancelled)
    }

    // The UTF-8 scratch space is bounded independently of the encoded byte budget.
    fn flush(&mut self) -> Result<()> {
        self.check()?;
        let chunk = if self.bytes.is_empty() {
            self.encoding.encode(&self.pending, self.bom)?
        } else {
            self.encoding.encode_fragment(&self.pending)?
        };
        let remaining = self.limit - self.bytes.len();
        if chunk.len() > remaining {
            return Err(SheetError::Limit);
        }
        if chunk.len() > self.bytes.capacity() - self.bytes.len() {
            let extra = chunk.len().max(self.bytes.len()).min(remaining);
            self.bytes
                .try_reserve_exact(extra)
                .map_err(|_| SheetError::Limit)?;
        }
        self.bytes.extend_from_slice(&chunk);
        self.pending.clear();
        Ok(())
    }

    fn write(&mut self, mut text: &str) -> Result<()> {
        while !text.is_empty() {
            let n = text.floor_char_boundary(CHUNK - self.pending.len());
            self.pending.push_str(&text[..n]);
            text = &text[n..];
            if !text.is_empty() {
                self.flush()?;
            }
        }
        Ok(())
    }

    fn separators(&mut self, separator: &str, count: u32) -> Result<()> {
        let mut left = count as usize;
        while left > 0 {
            let start = self.pending.len();
            let n = left.min((CHUNK - start) / separator.len());
            if n == 0 {
                self.flush()?;
                continue;
            }
            self.pending.push_str(separator);
            let mut written = 1;
            while written < n {
                let copy = written.min(n - written);
                self.pending
                    .extend_from_within(start..start + copy * separator.len());
                written += copy;
            }
            left -= n;
        }
        Ok(())
    }

    fn field(&mut self, s: &str, dialect: Dialect, at: CellAddress, protect: bool) -> Result<()> {
        let must_quote =
            s.contains([dialect.delimiter, '\r', '\n']) || protect && dialect.delimiter == '\'';
        let quoted = must_quote
            || dialect
                .quote
                .is_some_and(|q| s.contains(q) || protect && q == '\'');
        if !quoted {
            if protect {
                self.write("'")?;
            }
            return self.write(s);
        }
        let quote = dialect.quote.ok_or(SheetError::Quoting(at))?;
        let mut code = [0; 4];
        let q: &str = quote.encode_utf8(&mut code);
        self.write(q)?;
        if protect {
            self.write(if quote == '\'' { "''" } else { "'" })?;
        }
        for piece in s.split_inclusive(quote) {
            self.write(piece)?;
            if piece.ends_with(quote) {
                self.write(q)?;
            }
        }
        self.write(q)
    }
}

fn field(
    snapshot: &Snapshot,
    table: &Table,
    at: CellAddress,
    options: &TextOptions,
    report: &mut TextReport,
) -> Result<(String, bool)> {
    let (r, c) = (at.row, at.column);
    if let Some(cell) = table.cell(r, c) {
        if cell.style.is_some()
            || table.number_format(r, c).is_some()
            || table.grid().is_some_and(|grid| grid.is_bold(r, c))
        {
            report.styled_cells += 1;
        }
        if cell.row_span > 1 || cell.column_span > 1 {
            report.merged_cells += 1;
        }
    }
    if table.cell_kind(r, c) == CellKind::Formula {
        report.formula_cells += 1;
        if options.formulas == FormulaOutput::Source
            && !snapshot.model().conceals_formula(at)
            && let CellValue::Formula(source) = table.value(r, c)
        {
            return Ok((source, true));
        }
    } else if options.formulas == FormulaOutput::Source && table.cell_kind(r, c) == CellKind::Blank
    {
        return Ok((String::new(), false));
    }
    let value = value(snapshot, table, at)?;
    let output = if options.formulas == FormulaOutput::Formatted && value != CalculatedValue::Blank
    {
        format(
            table,
            at,
            &value,
            options.locale,
            snapshot.model().calculation_settings().date_system,
        )?
        .text
    } else {
        match value {
            CalculatedValue::Blank => String::new(),
            CalculatedValue::Boolean(b) => if b { "TRUE" } else { "FALSE" }.into(),
            CalculatedValue::Number(n) => n
                .to_string()
                .replace('.', &options.locale.decimal().to_string()),
            CalculatedValue::Text(s) | CalculatedValue::Error(s) => {
                return Ok((eoc_model::halves::visible(&s).into_owned(), true));
            }
        }
    };
    let numeric = matches!(value, CalculatedValue::Number(_))
        && eoc_table::format::parse_number(&output, options.locale).is_ok();
    Ok((output, !numeric))
}

struct Visible {
    runs: Vec<(Range<u32>, u32)>,
    count: u32,
}

impl Visible {
    fn new(area: &Range<u32>, tracks: Option<&GridTracks>) -> Result<Self> {
        let mut hidden = Vec::new();
        if let Some(tracks) = tracks {
            for range in tracks.hidden().chain(tracks.filtered()).chain(
                tracks
                    .groups()
                    .filter_map(|(range, collapsed)| collapsed.then_some(range)),
            ) {
                if range.end > area.start && range.start < area.end {
                    hidden.try_reserve(1).map_err(|_| SheetError::Limit)?;
                    hidden.push(range);
                }
            }
            hidden.sort_unstable_by_key(|r| r.start);
        }
        let mut runs = Vec::new();
        runs.try_reserve(hidden.len() + 1)
            .map_err(|_| SheetError::Limit)?;
        let mut start = area.start;
        let mut count = 0;
        for range in hidden
            .into_iter()
            .chain(std::iter::once(area.end..area.end))
        {
            if range.start > start {
                runs.push((start..range.start, count));
                count += range.start - start;
            }
            start = start.max(range.end);
        }
        Ok(Self { runs, count })
    }

    fn first(&self, start: u32, count: u32) -> Option<u32> {
        let i = self.runs.partition_point(|(run, _)| run.end <= start);
        let (run, _) = self.runs.get(i)?;
        (run.start < start + count).then_some(start.max(run.start))
    }

    fn ordinal(&self, index: u32) -> Option<u32> {
        let i = self.runs.partition_point(|(run, _)| run.end <= index);
        let (run, first) = self.runs.get(i)?;
        (index >= run.start).then(|| first + (index - run.start))
    }
}

fn check_arrays(
    snapshot: &Snapshot,
    id: ObjectId,
    data: &Table,
    area: Option<&PrintArea>,
) -> Result<()> {
    match waiting_arrays(snapshot, id, data, area)?.first() {
        Some(&at) => Err(ModelError::UnconfirmedCell(at).into()),
        None => Ok(()),
    }
}

/// The first visible cell of every array in the area that has no confirmed results.
pub(super) fn waiting_arrays(
    snapshot: &Snapshot,
    id: ObjectId,
    data: &Table,
    area: Option<&PrintArea>,
) -> Result<Vec<CellAddress>> {
    let mut arrays = snapshot.unconfirmed_arrays(id)?.peekable();
    let mut cells = Vec::new();
    if arrays.peek().is_none() {
        return Ok(cells);
    }
    let all = PrintArea {
        rows: 0..data.rows(),
        columns: 0..data.columns(),
    };
    let area = area.unwrap_or(&all);
    let rows = Visible::new(&area.rows, data.grid().map(|g| &g.rows))?;
    let columns = Visible::new(&area.columns, data.grid().map(|g| &g.columns))?;
    for span in arrays {
        if let Some(row) = rows.first(span.first_row, span.row_count)
            && let Some(column) = columns.first(span.first_column, span.column_count)
        {
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            // Nonempty spill values are already checked in the output stream.
            if snapshot
                .result(at)
                .is_some_and(|v| *v != CalculatedValue::Blank)
            {
                continue;
            }
            cells.push(at);
        }
    }
    Ok(cells)
}

// Both streams are in row-major order. A styled spill member may appear in both.
fn positions<'a>(
    snapshot: &'a Snapshot,
    id: ObjectId,
    data: &'a Table,
    rows: Range<u32>,
    columns: Range<u32>,
    formulas: FormulaOutput,
) -> impl Iterator<Item = (u32, u32)> + 'a {
    let mut cells = data
        .cells_in(rows.clone(), columns.clone())
        .map(|(key, _)| key)
        .peekable();
    let mut results = (formulas != FormulaOutput::Source)
        .then(|| snapshot.results_in(id, rows, columns))
        .into_iter()
        .flatten()
        .map(|(at, _)| (at.row, at.column))
        .peekable();
    std::iter::from_fn(
        move || match (cells.peek().copied(), results.peek().copied()) {
            (Some(a), Some(b)) if a == b => {
                let _ = results.next();
                cells.next()
            }
            (Some(a), Some(b)) if a < b => cells.next(),
            (_, Some(_)) => results.next(),
            _ => cells.next(),
        },
    )
}

fn used_area(
    snapshot: &Snapshot,
    id: ObjectId,
    data: &Table,
    formulas: FormulaOutput,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<PrintArea> {
    let mut rows = 0;
    let mut columns = 0;
    let mut add = |r, c| {
        if !data
            .grid()
            .is_some_and(|g| g.rows.is_hidden(r) || g.columns.is_hidden(c))
        {
            rows = rows.max(r + 1);
            columns = columns.max(c + 1);
        }
    };
    for (i, (r, c)) in data.occupied(0..data.rows(), 0..data.columns()).enumerate() {
        if i.is_multiple_of(1024) {
            super::checkpoint(cancelled)?;
        }
        add(r, c);
    }
    if formulas != FormulaOutput::Source {
        for (i, (at, value)) in snapshot
            .results_in(id, 0..data.rows(), 0..data.columns())
            .enumerate()
        {
            if i.is_multiple_of(1024) {
                super::checkpoint(cancelled)?;
            }
            if *value != CalculatedValue::Blank {
                add(at.row, at.column);
            }
        }
    }
    Ok(PrintArea {
        rows: 0..rows,
        columns: 0..columns,
    })
}

pub fn export_text(
    snapshot: &Snapshot,
    id: ObjectId,
    options: &TextOptions,
    byte_limit: usize,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<TextExport> {
    let limit = byte_limit.min(256 * 1024 * 1024);
    super::checkpoint(cancelled)?;
    snapshot.model().check_complete()?;
    let dialect = options.dialect;
    dialect.validate()?;
    let data = table(snapshot.model(), id)?;
    let sheet = snapshot
        .model()
        .sheet(id)
        .ok_or(ModelError::MissingObject(id))?;
    if sheet.visibility != SheetVisibility::Visible {
        return Err(SheetError::HiddenSheet(id));
    }
    let area = if let Some(area) = &options.area {
        if area.rows.is_empty()
            || area.columns.is_empty()
            || area.rows.end > data.rows()
            || area.columns.end > data.columns()
        {
            return Err(SheetError::InvalidArea);
        }
        area.clone()
    } else {
        used_area(snapshot, id, data, options.formulas, cancelled)?
    };
    let rows = Visible::new(&area.rows, data.grid().map(|g| &g.rows))?;
    let columns = Visible::new(&area.columns, data.grid().map(|g| &g.columns))?;
    if (columns.count == 0 || rows.count == 0) && options.area.is_some() {
        return Err(SheetError::InvalidArea);
    }
    if options.formulas != FormulaOutput::Source {
        check_arrays(snapshot, id, data, options.area.as_ref())?;
    }
    let mut report = TextReport {
        sheet: id,
        name: sheet.name.clone(),
        version: snapshot.version(),
        omitted_sheets: snapshot
            .model()
            .order()
            .iter()
            .filter(|&&other| other != id && snapshot.model().sheet(other).is_some())
            .count(),
        rows: rows.count,
        columns: columns.count,
        hidden_rows: area.rows.len() as u32 - rows.count,
        hidden_columns: area.columns.len() as u32 - columns.count,
        formulas: options.formulas,
        formula_cells: 0,
        styled_cells: 0,
        merged_cells: 0,
        prefix: options.prefix,
        dangerous_fields: 0,
    };

    let newline = options.newline.as_str();
    let mut code = [0; 4];
    let separator: &str = dialect.delimiter.encode_utf8(&mut code);
    let encoding = dialect.encoding;
    let bom = encoding.encode("", options.bom)?.len();
    let separators = columns.count.saturating_sub(1);
    let mut minimum = encoding.encode_fragment(newline)?.len() as u64;
    if separators != 0 {
        minimum += u64::from(separators) * encoding.encode_fragment(separator)?.len() as u64;
    }
    if bom > limit || u64::from(rows.count) > (limit - bom) as u64 / minimum {
        return Err(SheetError::Limit);
    }

    let mut output = Writer {
        encoding,
        bom: options.bom,
        limit,
        bytes: Vec::new(),
        pending: String::new(),
        cancelled,
    };
    output
        .pending
        .try_reserve_exact(CHUNK)
        .map_err(|_| SheetError::Limit)?;
    for (run, _) in rows.runs {
        let mut keys = positions(
            snapshot,
            id,
            data,
            run.clone(),
            area.columns.clone(),
            options.formulas,
        )
        .peekable();
        for row in run {
            output.check()?;
            let mut previous = 0;
            while let Some((_, column)) = keys.next_if(|&(r, _)| r == row) {
                let Some(ordinal) = columns.ordinal(column) else {
                    continue;
                };
                output.separators(separator, ordinal - previous)?;
                previous = ordinal;
                let at = CellAddress {
                    table: id,
                    row,
                    column,
                };
                let (s, check) = field(snapshot, data, at, options, &mut report)?;
                if s.contains('\0') {
                    return Err(SheetError::Quoting(at));
                }
                let protect = if check && dangerous(&s) {
                    report.dangerous_fields += 1;
                    match options.prefix {
                        PrefixPolicy::Reject => {
                            eprintln!(
                                "stage=sheet_text sheet={id:?} row={row} column={column} code=Prefix"
                            );
                            return Err(SheetError::Prefix(at));
                        }
                        PrefixPolicy::Apostrophe => true,
                        PrefixPolicy::Preserve => false,
                    }
                } else {
                    false
                };
                output.field(&s, dialect, at, protect)?;
            }
            output.separators(separator, separators - previous)?;
            output.write(newline)?;
        }
    }
    output.flush()?;
    output.check()?;
    let bytes = output.bytes;
    eprintln!(
        "stage=sheet_text version={:?} sheet={id:?} rows={} columns={} prefixes={} bytes={}",
        report.version,
        report.rows,
        report.columns,
        report.dangerous_fields,
        bytes.len()
    );
    Ok(TextExport { report, bytes })
}
