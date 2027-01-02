use super::*;
use std::ops::Range;
use std::str::Chars;

use eoc_model::tasks;
use eoc_render::simd::Kernels;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchIn {
    Values,
    Formulas,
}

#[derive(Clone, Copy, Debug)]
pub struct Find<'a> {
    pub text: &'a str,
    pub search_in: SearchIn,
    pub whole_cell: bool,
    pub case_sensitive: bool,
}

impl Find<'_> {
    fn spans(self, input: &str) -> Vec<Range<usize>> {
        if self.whole_cell {
            if input == self.text
                || !self.case_sensitive && input.to_uppercase() == self.text.to_uppercase()
            {
                return std::iter::once(0..input.len()).collect();
            }
            return Vec::new();
        }
        if self.case_sensitive {
            return input
                .match_indices(self.text)
                .map(|(a, s)| a..a + s.len())
                .collect();
        }
        let mut folded = String::new();
        let mut offsets = Vec::new();
        for (offset, ch) in input.char_indices() {
            offsets.push((folded.len(), offset));
            folded.extend(ch.to_uppercase());
        }
        offsets.push((folded.len(), input.len()));
        let needle = self.text.to_uppercase();
        let mut matches = Vec::new();
        let mut next = 0;
        for (i, &(a, origin)) in offsets.iter().enumerate() {
            if a < next || !folded[a..].starts_with(&needle) {
                continue;
            }
            let end = a + needle.len();
            if let Ok(n) = offsets[i + 1..].binary_search_by_key(&end, |p| p.0) {
                matches.push(origin..offsets[i + 1 + n].1);
                next = end;
            }
        }
        matches
    }
}

pub fn find(
    source: &Snapshot,
    range: CellRange,
    query: Find<'_>,
    limit: usize,
) -> Result<Vec<CellAddress>> {
    let sheet = range_table(source, range)?;
    if query.text.is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    let rows = range.first_row..range.first_row + range.row_count;
    let columns = range.first_column..range.first_column + range.column_count;
    let mut found = BTreeSet::new();
    let mut check = |at: CellAddress| -> Result<()> {
        tasks::checkpoint()?;
        let v = match query.search_in {
            SearchIn::Values => value(source, sheet, at)?,
            SearchIn::Formulas if source.model().conceals_formula(at) => CellValue::Blank,
            SearchIn::Formulas => sheet.value(at.row, at.column),
        };
        if !query.spans(&display(&v)).is_empty() {
            found.insert(at);
            if found.len() > limit {
                return Err(ModelError::ResourceLimit);
            }
        }
        Ok(())
    };
    for (r, c) in sheet.occupied(rows.clone(), columns.clone()) {
        check(cell(range, r, c))?;
    }
    if query.search_in == SearchIn::Values {
        for (owner, span) in source.spills().filter(|(_, r)| r.table == range.table) {
            for r in rows.start.max(span.first_row)..rows.end.min(span.first_row + span.row_count) {
                for c in columns.start.max(span.first_column)
                    ..columns.end.min(span.first_column + span.column_count)
                {
                    let at = cell(range, r, c);
                    if at != owner {
                        check(at)?;
                    }
                }
            }
        }
    }
    Ok(found.into_iter().collect())
}

pub fn replace_all(
    doc: &Document,
    source: &Snapshot,
    range: CellRange,
    query: Find<'_>,
    replacement: &str,
    limit: usize,
) -> Result<(Snapshot, usize)> {
    let found = find(source, range, query, limit)?;
    let sheet = table(source.model(), range.table)?;
    let mut next = sheet.clone();
    let mut count = 0usize;
    for at in found {
        tasks::checkpoint()?;
        check_target(source, sheet, at)?;
        let original = sheet.value(at.row, at.column);
        if matches!(original, CellValue::Formula(_)) && query.search_in == SearchIn::Values {
            return Err(ModelError::InvalidCell(at));
        }
        let input = display(&original);
        let spans = query.spans(&input);
        count = count
            .checked_add(spans.len())
            .filter(|n| *n <= limit)
            .ok_or(ModelError::ResourceLimit)?;
        let mut updated = String::new();
        updated
            .try_reserve(
                input
                    .len()
                    .saturating_add(spans.len().saturating_mul(replacement.len())),
            )
            .map_err(|_| ModelError::ResourceLimit)?;
        let mut offset = 0;
        for span in spans {
            updated.push_str(&input[offset..span.start]);
            updated.push_str(replacement);
            offset = span.end;
        }
        updated.push_str(&input[offset..]);
        let v = match original {
            CellValue::Formula(_) => {
                if !updated.starts_with('=') {
                    return Err(ModelError::InvalidFormula);
                }
                crate::formula::parse(&updated).map_err(|_| ModelError::InvalidFormula)?;
                CellValue::Formula(updated)
            }
            CellValue::Number(_) if updated.parse::<f64>().is_ok_and(f64::is_finite) => {
                CellValue::Number(updated.parse().map_err(|_| ModelError::InvalidNumber(at))?)
            }
            CellValue::Boolean(_)
                if updated.eq_ignore_ascii_case("true")
                    || updated.eq_ignore_ascii_case("false") =>
            {
                CellValue::Boolean(updated.eq_ignore_ascii_case("true"))
            }
            _ => CellValue::Text(updated),
        };
        next.set_value(at.row, at.column, v).map_err(error)?;
        crate::edit::wrap_breaks(&mut next, at)?;
        crate::structured::on_set(source.model(), at, &mut next)?;
    }
    let updated = doc.edit(source.version(), |tx| {
        tx.replace(range.table, Object::Table(next))
    })?;
    Ok((updated, count))
}

#[derive(Clone, Copy, Debug)]
pub struct SplitOptions {
    pub delimiter: char,
    pub quote: Option<char>,
    pub overwrite: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RecordEnding {
    #[default]
    Any,
    LfOrCrLf,
    Lf,
    CrLf,
    Cr,
}

fn next_if(chars: &mut Chars<'_>, expected: char) -> bool {
    let matched = chars.as_str().starts_with(expected);
    if matched {
        chars.next();
    }
    matched
}

fn first_byte(ch: char) -> u8 {
    ch.encode_utf8(&mut [0; 4]).as_bytes()[0]
}

pub fn delimited_row(
    chars: &mut Chars<'_>,
    delimiter: char,
    quote: Option<char>,
    ending: RecordEnding,
    max_columns: usize,
    mut remaining: usize,
) -> Result<Vec<String>> {
    if matches!(delimiter, '\0' | '\r' | '\n')
        || quote.is_some_and(|ch| ch == delimiter || matches!(ch, '\0' | '\r' | '\n'))
    {
        return Err(ModelError::InvalidLocation);
    }
    let kernels = Kernels::active();
    let mark = quote.map_or(0, first_byte);
    let plain = [first_byte(delimiter), mark, b'\r', b'\n', 0];
    let mut fields = Vec::new();
    loop {
        if fields.len() == max_columns {
            return Err(ModelError::ResourceLimit);
        }
        let mut text = String::new();
        if delimiter != ' ' && quote.is_some_and(|q| q != ' ') {
            while next_if(chars, ' ') {
                if text.len() == remaining {
                    return Err(ModelError::ResourceLimit);
                }
                text.push(' ');
            }
        }
        let mut quoted = quote.is_some_and(|q| next_if(chars, q));
        if quoted {
            text.clear();
        }
        let mut closed = false;
        let more = loop {
            if !closed {
                let rest = chars.as_str();
                let stops = if quoted { &[mark, 0, 0, 0, 0] } else { &plain };
                let (run, tail) = rest.split_at(kernels.find_any(rest.as_bytes(), stops));
                if run.len() > remaining.saturating_sub(text.len()) {
                    return Err(ModelError::ResourceLimit);
                }
                text.push_str(run);
                *chars = tail.chars();
            }
            match chars.next() {
                None if quoted => return Err(ModelError::InvalidLocation),
                None => break false,
                Some('\0') => return Err(ModelError::InvalidLocation),
                Some(c) if quoted && Some(c) == quote => {
                    if next_if(chars, c) {
                        text.push(c);
                    } else {
                        quoted = false;
                        closed = true;
                    }
                }
                Some(c) if quoted => text.push(c),
                Some(c) if c == delimiter => break true,
                Some(c @ ('\n' | '\r')) => {
                    let actual = match c {
                        '\r' if next_if(chars, '\n') => RecordEnding::CrLf,
                        '\r' => RecordEnding::Cr,
                        '\n' if ending == RecordEnding::Any && next_if(chars, '\r') => {
                            RecordEnding::Any
                        }
                        _ => RecordEnding::Lf,
                    };
                    if ending != RecordEnding::Any
                        && ending != actual
                        && !(ending == RecordEnding::LfOrCrLf && actual != RecordEnding::Cr)
                    {
                        return Err(ModelError::InvalidLocation);
                    }
                    break false;
                }
                Some(' ') if closed => text.push(' '),
                Some(c) if closed || Some(c) == quote => {
                    return Err(ModelError::InvalidLocation);
                }
                Some(c) => text.push(c),
            }
            if text.len() > remaining {
                return Err(ModelError::ResourceLimit);
            }
        };
        remaining -= text.len();
        fields.push(text);
        if !more {
            return Ok(fields);
        }
    }
}

pub fn split_columns(
    doc: &Document,
    source: &Snapshot,
    range: CellRange,
    target: CellAddress,
    options: SplitOptions,
    limit: usize,
) -> Result<Snapshot> {
    let from = range_table(source, range)?;
    let target_sheet = table(source.model(), target.table)?;
    if range.column_count != 1
        || target.column >= target_sheet.columns()
        || target.row > target_sheet.rows().saturating_sub(range.row_count)
        || range.row_count > target_sheet.rows()
    {
        return Err(ModelError::InvalidRange(range));
    }
    check_limit(range, limit)?;
    let mut next = target_sheet.clone();
    let mut remaining = limit;
    for i in 0..range.row_count {
        let input = cell(range, range.first_row + i, range.first_column);
        let v = value(source, from, input)?;
        let fields = if let CellValue::Text(text) = v {
            let mut chars = text.chars();
            let fields = delimited_row(
                &mut chars,
                options.delimiter,
                options.quote,
                RecordEnding::LfOrCrLf,
                remaining,
                text.len(),
            )?;
            if !chars.as_str().is_empty() {
                return Err(ModelError::InvalidCell(input));
            }
            fields.into_iter().map(CellValue::Text).collect::<Vec<_>>()
        } else {
            vec![v]
        };
        if fields.len() > (target_sheet.columns() - target.column) as usize {
            return Err(ModelError::InvalidCell(input));
        }
        remaining = remaining
            .checked_sub(fields.len())
            .ok_or(ModelError::ResourceLimit)?;
        for (j, v) in fields.into_iter().enumerate() {
            let at = CellAddress {
                row: target.row + i,
                column: target.column + j as u32,
                ..target
            };
            check_target(source, target_sheet, at)?;
            if at != input
                && !options.overwrite
                && target_sheet.value(at.row, at.column) != CellValue::Blank
            {
                return Err(ModelError::InvalidCell(at));
            }
            next.set_value(at.row, at.column, v).map_err(error)?;
            crate::structured::on_set(source.model(), at, &mut next)?;
        }
    }
    doc.edit(source.version(), |tx| {
        tx.replace(target.table, Object::Table(next))
    })
}
