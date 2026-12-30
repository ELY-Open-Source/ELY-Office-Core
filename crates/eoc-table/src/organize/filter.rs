mod database;
pub use database::{FILTER_DATABASE, filter_database};
pub(crate) use database::{is_database, sync_database};

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    AutoFilter, FilterColumn, FilterCondition, FilterCriterion, FilterOperator, Model,
};

use super::*;
use crate::edit::{Axis, Resize};

#[derive(Clone, Copy)]
enum Token {
    Literal(char),
    One,
    Many,
}

pub(crate) fn wildcard(input: &str, mask: &str) -> bool {
    let mut tokens = Vec::new();
    let mut pattern = mask.chars().peekable();
    while let Some(ch) = pattern.next() {
        tokens.push(match ch {
            '~' if matches!(pattern.peek(), Some('*' | '?' | '~')) => {
                Token::Literal(pattern.next().unwrap())
            }
            '?' => Token::One,
            '*' => Token::Many,
            ch => Token::Literal(ch),
        });
    }
    let chars = input.chars().collect::<Vec<_>>();
    let (mut i, mut p, mut star) = (0, 0, None);
    while i < chars.len() {
        match tokens.get(p) {
            Some(Token::Many) => {
                p += 1;
                star = Some((i, p));
                continue;
            }
            Some(Token::Literal(c)) if *c == chars[i] => {}
            Some(Token::One) => {}
            _ => {
                let Some((last, next)) = star else {
                    return false;
                };
                i = last + 1;
                p = next;
                star = Some((i, next));
                continue;
            }
        }
        i += 1;
        p += 1;
    }
    tokens[p..].iter().all(|token| matches!(token, Token::Many))
}

fn matches_value(value: &CellValue, criterion: &FilterCriterion) -> bool {
    use FilterOperator::*;
    let expected = &criterion.value;
    let compare = match value {
        CellValue::Number(n) => {
            let Ok(other) = expected.parse::<f64>() else {
                return criterion.operator == NotEqual;
            };
            if !other.is_finite() {
                return false;
            }
            n.partial_cmp(&other)
        }
        CellValue::Blank => {
            return match criterion.operator {
                Equal => expected.is_empty(),
                NotEqual => !expected.is_empty(),
                _ => false,
            };
        }
        _ => {
            let actual = display(value).to_uppercase();
            let expected = expected.to_uppercase();
            if matches!(criterion.operator, Equal | NotEqual) {
                return wildcard(&actual, &expected) == (criterion.operator == Equal);
            }
            Some(actual.cmp(&expected))
        }
    };
    let Some(order) = compare else {
        return false;
    };
    match criterion.operator {
        Equal => order == Ordering::Equal,
        NotEqual => order != Ordering::Equal,
        Less => order.is_lt(),
        LessOrEqual => order.is_le(),
        Greater => order.is_gt(),
        GreaterOrEqual => order.is_ge(),
    }
}

fn accepts(value: &CellValue, condition: &FilterCondition) -> bool {
    match condition {
        FilterCondition::Preserved => false,
        FilterCondition::Values { items, blank } => {
            if value == &CellValue::Blank {
                return *blank;
            }
            let actual = display(value).to_uppercase();
            items.iter().any(|s| match value {
                CellValue::Number(n) => s.parse::<f64>().is_ok_and(|x| x == *n),
                _ => s.to_uppercase() == actual,
            })
        }
        FilterCondition::Custom { first, second, and } => {
            let first = matches_value(value, first);
            match second {
                None => first,
                Some(next) if *and => first && matches_value(value, next),
                Some(next) => first || matches_value(value, next),
            }
        }
    }
}

fn push(rows: &mut Vec<Range<u32>>, range: Range<u32>) {
    if range.is_empty() {
        return;
    }
    if let Some(last) = rows.last_mut()
        && last.end == range.start
    {
        last.end = range.end;
    } else {
        rows.push(range)
    }
}

pub fn read_filter_visibility(sheet: &mut Table, filter: &mut AutoFilter) -> Result<()> {
    filter.validate(sheet).map_err(error)?;
    let Some(grid) = sheet.grid() else {
        return Ok(());
    };
    let data = filter.rows.start + 1..filter.rows.end;
    let mut excluded = Vec::new();
    let blanks = filter
        .criteria
        .iter()
        .all(|c| accepts(&CellValue::Blank, &c.condition));
    for hidden in grid.rows.hidden() {
        let rows = data.start.max(hidden.start)..data.end.min(hidden.end);
        if rows.is_empty() {
            continue;
        }
        let mut start = rows.start;
        let mut last = None;
        for (row, _) in sheet.occupied(rows.clone(), filter.columns.clone()) {
            if last == Some(row) {
                continue;
            }
            last = Some(row);
            if !blanks {
                push(&mut excluded, start..row);
            }
            if filter.criteria.iter().any(|c| {
                let value = sheet.value(row, filter.columns.start + c.column);
                matches!(value, CellValue::Formula(_)) || !accepts(&value, &c.condition)
            }) {
                push(&mut excluded, row..row + 1);
            }
            start = row + 1;
        }
        if !blanks {
            push(&mut excluded, start..rows.end);
        }
    }
    for range in &excluded {
        sheet
            .grid_mut()
            .rows
            .set_hidden(range.clone(), false)
            .map_err(error)?;
    }
    filter.excluded = excluded;
    Ok(())
}

fn evaluate(source: &Snapshot, id: ObjectId, filter: &mut AutoFilter) -> Result<()> {
    let sheet = table(source.model(), id)?;
    filter.validate(sheet).map_err(error)?;
    if filter
        .criteria
        .iter()
        .any(|c| matches!(c.condition, FilterCondition::Preserved))
    {
        return Err(ModelError::ReadOnly);
    }
    let rows = filter.rows.start + 1..filter.rows.end;
    let blank = filter
        .criteria
        .iter()
        .all(|rule| accepts(&CellValue::Blank, &rule.condition));
    let keys = filter
        .criteria
        .iter()
        .map(|rule| filter.columns.start + rule.column)
        .collect::<BTreeSet<_>>();
    for area in source.unconfirmed_arrays(id)? {
        let row = area.first_row.max(rows.start);
        if row < rows.end.min(area.first_row + area.row_count)
            && let Some(&column) = keys
                .range(area.first_column..area.first_column + area.column_count)
                .next()
        {
            return Err(ModelError::UnconfirmedCell(CellAddress {
                table: id,
                row,
                column,
            }));
        }
    }
    let mut active = sheet
        .occupied(rows.clone(), filter.columns.clone())
        .filter_map(|(r, c)| keys.contains(&c).then_some(r))
        .collect::<BTreeSet<_>>();
    for (_, span) in source.spills().filter(|(_, r)| r.table == id) {
        if keys
            .range(span.first_column..span.first_column + span.column_count)
            .next()
            .is_some()
        {
            active.extend(
                rows.start.max(span.first_row)..rows.end.min(span.first_row + span.row_count),
            );
        }
    }
    let mut excluded = Vec::new();
    let mut start = rows.start;
    for row in active {
        if !blank {
            push(&mut excluded, start..row);
        }
        let mut pass = true;
        for rule in &filter.criteria {
            let at = CellAddress {
                table: id,
                row,
                column: filter.columns.start + rule.column,
            };
            pass &= accepts(&value(source, sheet, at)?, &rule.condition);
        }
        if !pass {
            push(&mut excluded, row..row + 1);
        }
        start = row + 1;
    }
    if !blank {
        push(&mut excluded, start..rows.end);
    }
    filter.excluded = excluded;
    Ok(())
}

fn publish(
    doc: &Document,
    source: &Snapshot,
    id: ObjectId,
    filters: Vec<AutoFilter>,
) -> Result<Snapshot> {
    doc.edit(source.version(), |tx| {
        let mut next = table(tx.model(), id)?.clone();
        next.set_filters(filters).map_err(error)?;
        sync_database(tx, id, &next)?;
        tx.replace(id, Object::Table(next))
    })
}

pub fn apply_filter(
    doc: &Document,
    source: &Snapshot,
    range: CellRange,
    criteria: Vec<FilterColumn>,
) -> Result<Snapshot> {
    let sheet = range_table(source, range)?;
    let rows = range.first_row..range.first_row + range.row_count;
    let columns = range.first_column..range.first_column + range.column_count;
    let mut table_id = None;
    for area in sheet.structured_tables() {
        if area.filter_range(range.table) == range && area.filter && area.header {
            table_id = Some(area.id);
        } else if area.rows.start < rows.end
            && area.rows.end > rows.start
            && area.first_column < columns.end
            && area.column_range().end > columns.start
        {
            return Err(ModelError::InvalidRange(range));
        }
    }
    let mut filter = AutoFilter {
        table_id,
        rows,
        columns,
        criteria,
        excluded: Vec::new(),
    };
    evaluate(source, range.table, &mut filter)?;
    let mut filters = sheet.filters().to_vec();
    if filters.iter().any(|f| {
        f.table_id == table_id
            && f.criteria
                .iter()
                .any(|c| matches!(c.condition, FilterCondition::Preserved))
    }) {
        return Err(ModelError::ReadOnly);
    }
    filters.retain(|f| f.table_id != table_id);
    filters.push(filter);
    publish(doc, source, range.table, filters)
}

pub fn clear_filter(
    doc: &Document,
    source: &Snapshot,
    id: ObjectId,
    table_id: Option<u32>,
) -> Result<Snapshot> {
    let mut filters = table(source.model(), id)?.filters().to_vec();
    if filters.iter().any(|f| {
        f.table_id == table_id
            && f.criteria
                .iter()
                .any(|c| matches!(c.condition, FilterCondition::Preserved))
    }) {
        return Err(ModelError::ReadOnly);
    }
    filters.retain(|f| f.table_id != table_id);
    publish(doc, source, id, filters)
}

pub fn reapply_filters(doc: &Document, source: &Snapshot, id: ObjectId) -> Result<Snapshot> {
    let mut filters = table(source.model(), id)?.filters().to_vec();
    for filter in &mut filters {
        evaluate(source, id, filter)?;
    }
    publish(doc, source, id, filters)
}

pub(crate) fn resize_filters(
    model: &Model,
    plans: &mut BTreeMap<ObjectId, Table>,
    id: ObjectId,
    axis: Axis,
    at: u32,
    count: u32,
    op: Resize,
) -> Result<()> {
    let sheet = table(model, id)?;
    if sheet.filters().is_empty() {
        return Ok(());
    }
    let next = plans.get_mut(&id).ok_or(ModelError::InvalidLocation)?;
    let mut filters = Vec::new();
    let map = |n: u32| match op {
        Resize::Delete => n.saturating_sub(n.saturating_sub(at).min(count)),
        Resize::Insert if at <= n => n.saturating_add(count),
        Resize::Insert => n,
    };
    let resize = |r: &Range<u32>| map(r.start)..if at == r.end { r.end } else { map(r.end) };
    for mut filter in sheet.filters().iter().cloned() {
        let old_start = filter.columns.start;
        match axis {
            Axis::Rows => {
                if op == Resize::Delete && (at..at + count).contains(&filter.rows.start) {
                    continue;
                }
                filter.rows = resize(&filter.rows);
                filter.excluded = filter
                    .excluded
                    .iter()
                    .map(resize)
                    .filter(|r| !r.is_empty())
                    .collect();
            }
            Axis::Columns => {
                filter.columns = resize(&filter.columns);
                if filter.columns.is_empty() {
                    continue;
                }
                filter.criteria.retain_mut(|c| {
                    let column = old_start + c.column;
                    if op == Resize::Delete && (at..at + count).contains(&column) {
                        return false;
                    }
                    c.column = map(column) - filter.columns.start;
                    true
                });
                if filter.criteria.is_empty() {
                    filter.excluded.clear();
                }
            }
        }
        if let Some(table_id) = filter.table_id {
            let Some(area) = next
                .structured_tables()
                .iter()
                .find(|area| area.id == table_id && area.filter)
            else {
                continue;
            };
            filter.columns = area.column_range();
            filter.rows = area.rows.start..area.data_rows().end;
        }
        filters.push(filter);
    }
    next.set_filters(filters).map_err(error)
}
