//! Conditional formats and validations that go along with filled, pasted and moved cells. The order
//! of the rules and what joins which rule were measured in Excel (`tests/excel/rules.tsv`).
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    AnnotationOrigin, CellRange, ModelError, RuleKind, RuleSettings, SheetAnnotations, SheetRule,
    Table,
};

use crate::formula;
use crate::remap::{intersection, outside};

type Result<T> = std::result::Result<T, ModelError>;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Way {
    /// The rules of the source cells grow.
    Fill,
    /// The cells bring rules of their own.
    Paste,
    Transpose,
}

/// Cells whose rules go to others, as often as these hold them.
#[derive(Clone, Copy)]
pub(crate) struct Carry {
    pub from: CellRange,
    pub to: CellRange,
    pub way: Way,
    pub validations: bool,
    /// Rules stay under cells that bring none.
    pub skip: bool,
    /// Both belong to one workbook.
    pub local: bool,
}

/// Areas with one key are one rule, except for new validations, which have no name of their own.
pub(crate) type Key = (bool, Option<u32>, Option<AnnotationOrigin>);

pub(crate) fn key(rule: &SheetRule) -> Key {
    let validation = rule.kind == RuleKind::Validation;
    (validation, rule.settings.priority(), rule.origin)
}

/// The areas of rules that come to a sheet, in the order of their priority.
pub(crate) type Arriving = BTreeMap<Key, Vec<SheetRule>>;

/// Whether two rules say the same, whatever comes first.
fn alike(a: &SheetRule, b: &SheetRule) -> bool {
    if a.kind != b.kind {
        return false;
    }
    let (mut a, b) = (a.settings.clone(), &b.settings);
    if let (Some(_), Some(place)) = (a.priority(), b.priority()) {
        a.set_priority(place);
    }
    a == *b
}

/// Whether only its source states the rule, so that it has no copies of its own.
fn is_bound(rule: &SheetRule) -> bool {
    matches!(rule.settings, RuleSettings::Preserved { .. }) || rule.settings.is_extension()
}

/// A rule whose formulas were written for another first cell.
fn placed(rule: &SheetRule, range: CellRange) -> Result<SheetRule> {
    let rows = i64::from(range.first_row) - i64::from(rule.range.first_row);
    let columns = i64::from(range.first_column) - i64::from(rule.range.first_column);
    if (rows, columns) == (0, 0) {
        return Ok(SheetRule {
            range,
            ..rule.clone()
        });
    }
    let formulas = rule.formulas.iter();
    let formulas = formulas.map(|text| formula::shift(text, rows, columns));
    let formulas: std::result::Result<_, _> = formulas.collect();
    Ok(SheetRule {
        origin: rule.origin,
        kind: rule.kind,
        range,
        formulas: formulas.map_err(|_| ModelError::InvalidFormula)?,
        settings: rule.settings.clone(),
    })
}

/// What is left of a rule outside of an area.
pub(crate) fn cut(rule: &SheetRule, area: CellRange, out: &mut Vec<SheetRule>) -> Result<()> {
    if intersection(rule.range, area).is_none() {
        out.push(rule.clone());
        return Ok(());
    }
    let mut parts = Vec::new();
    outside(rule.range, area, &mut parts);
    for part in parts {
        out.push(placed(rule, part)?);
    }
    Ok(())
}

/// Where a part of the copied cells arrives, in as few areas as its shape allows.
fn arrivals(part: CellRange, how: Carry) -> Vec<CellRange> {
    let Carry { from, to, way, .. } = how;
    let mut rows = (part.first_row - from.first_row, part.row_count);
    let mut columns = (part.first_column - from.first_column, part.column_count);
    let mut size = (from.row_count, from.column_count);
    if way == Way::Transpose {
        std::mem::swap(&mut rows, &mut columns);
        size = (size.1, size.0);
    }
    // Excel repeats the rules of a fill from where the filled cells begin, also left and above.
    let lead = if way == Way::Fill && intersection(from, to) == Some(from) {
        (
            from.first_row - to.first_row,
            from.first_column - to.first_column,
        )
    } else {
        (0, 0)
    };
    let runs = |(first, count): (u32, u32), lead: u32, size: u32, whole: u32| {
        if count == size {
            return vec![(0, whole)];
        }
        let parts = [(0, lead), (lead, whole)].into_iter();
        let starts = parts.flat_map(|(start, end)| {
            let starts = (start + first..end).step_by(size as usize);
            starts.map(move |at| (at, count.min(end - at)))
        });
        starts.collect()
    };
    let columns = runs(columns, lead.1, size.1, to.column_count);
    let mut out = Vec::new();
    for (row, row_count) in runs(rows, lead.0, size.0, to.row_count) {
        for &(column, column_count) in &columns {
            out.push(CellRange {
                table: to.table,
                first_row: to.first_row + row,
                first_column: to.first_column + column,
                row_count,
                column_count,
            });
        }
    }
    out
}

/// Excel joins pasted cells to the rule they were copied from when they lie on it, or directly
/// above or below it in its only column.
fn joins(new: CellRange, old: CellRange) -> bool {
    let column = |area: CellRange| (area.first_column, area.column_count);
    let touches = |a: CellRange, b: CellRange| a.first_row + a.row_count == b.first_row;
    intersection(new, old).is_some()
        || new.table == old.table
            && column(new) == column(old)
            && new.column_count == 1
            && (touches(new, old) || touches(old, new))
}

fn continues(last: &SheetRule, next: &SheetRule, down: bool) -> Result<bool> {
    let (a, b) = (last.range, next.range);
    let meets = if down {
        (a.first_column, a.column_count) == (b.first_column, b.column_count)
            && a.first_row + a.row_count == b.first_row
    } else {
        (a.first_row, a.row_count) == (b.first_row, b.row_count)
            && a.first_column + a.column_count == b.first_column
    };
    Ok(meets
        && last.settings == next.settings
        && last.origin == next.origin
        && placed(last, b)?.formulas == next.formulas)
}

/// The areas of one rule in as few rectangles as two passes find.
pub(crate) fn joined(mut areas: Vec<SheetRule>) -> Result<Vec<SheetRule>> {
    for down in [true, false] {
        areas.sort_by_key(|rule| {
            let at = rule.range;
            if down {
                (at.first_column, at.column_count, at.first_row)
            } else {
                (at.first_row, at.row_count, at.first_column)
            }
        });
        let mut out: Vec<SheetRule> = Vec::with_capacity(areas.len());
        for next in areas {
            match out.last_mut() {
                Some(last) if continues(last, &next, down)? => {
                    if down {
                        last.range.row_count += next.range.row_count;
                    } else {
                        last.range.column_count += next.range.column_count;
                    }
                }
                _ => out.push(next),
            }
        }
        areas = out;
    }
    Ok(areas)
}

/// Joins the areas of some rules of a sheet.
pub(crate) fn join(rules: &mut Vec<SheetRule>, keys: &BTreeSet<Key>) -> Result<()> {
    let all = std::mem::take(rules);
    let (grown, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(|r| keys.contains(&key(r)));
    *rules = rest;
    let mut groups = Arriving::new();
    for rule in grown {
        groups.entry(key(&rule)).or_default().push(rule);
    }
    for areas in groups.into_values() {
        rules.extend(joined(areas)?);
    }
    Ok(())
}

/// Puts new rules before those of a sheet, which keep their order.
pub(crate) fn arrive(rules: &mut Vec<SheetRule>, arriving: Arriving) -> Result<()> {
    let mut fresh = Vec::new();
    let mut count = 0;
    let places = |areas: &[SheetRule]| areas.iter().map(|area| area.range).collect::<Vec<_>>();
    // A bar or icons from another sheet are written anew, with the part that completes them.
    let moved = |rule: &SheetRule| {
        let elsewhere = rule
            .origin
            .is_some_and(|origin| origin.sheet != rule.range.table);
        elsewhere && matches!(rule.settings, RuleSettings::Drawn(_)) && !is_bound(rule)
    };
    let drawn: Vec<_> = arriving
        .values()
        .filter(|areas| areas.iter().any(moved))
        .collect();
    let drawn: Vec<_> = drawn.into_iter().map(|areas| places(areas)).collect();
    for mut areas in arriving.into_values() {
        let first = areas.first().ok_or(ModelError::InternalError)?;
        if first.settings.is_extension() && drawn.contains(&places(&areas)) {
            continue;
        }
        if moved(first) {
            for area in &mut areas {
                area.origin = None;
            }
        }
        let first = areas.first().ok_or(ModelError::InternalError)?;
        // Rules of one origin are written as one, so a second one starts without.
        if let Some(known) = rules
            .iter()
            .find(|rule| rule.origin.is_some() && rule.origin == first.origin)
        {
            if is_bound(known) || known.kind == RuleKind::Validation && alike(known, first) {
                let settings = known.settings.clone();
                for area in &mut areas {
                    area.settings = settings.clone();
                }
                rules.extend(joined(areas)?);
                continue;
            }
            for area in &mut areas {
                area.origin = None;
            }
        }
        if areas[0].settings.priority().is_some() {
            count += 1;
            for area in &mut areas {
                area.settings.set_priority(count);
            }
        }
        fresh.extend(joined(areas)?);
    }
    let used: BTreeSet<u32> = rules.iter().filter_map(|r| r.settings.priority()).collect();
    let mut places = BTreeMap::new();
    let mut free = count + 1;
    for old in used {
        let new = old.max(free);
        free = new.checked_add(1).ok_or(ModelError::ResourceLimit)?;
        places.insert(old, new);
    }
    for rule in rules.iter_mut() {
        if let Some(&place) = rule.settings.priority().and_then(|old| places.get(&old)) {
            rule.settings.set_priority(place);
        }
    }
    rules.extend(fresh);
    Ok(())
}

/// The rules without data bars and icon sets, and how many of these the cells would have brought.
pub(crate) fn without_drawn(rules: &[SheetRule], cells: CellRange) -> (Vec<SheetRule>, usize) {
    let drawn = |rule: &&SheetRule| matches!(rule.settings, RuleSettings::Drawn(_));
    let brought = rules
        .iter()
        .filter(drawn)
        .filter(|rule| !is_bound(rule) && intersection(rule.range, cells).is_some());
    let count = brought.map(key).collect::<BTreeSet<_>>().len();
    let rest = rules.iter().filter(|rule| !drawn(rule)).cloned();
    (rest.collect(), count)
}

/// Lets the rules of a sheet follow cells that arrive on it. Returns how many could not come along.
pub(crate) fn follow(
    next: &mut Table,
    source: &[SheetRule],
    how: Carry,
    read: impl FnMut(&str) -> Result<Option<String>>,
) -> Result<usize> {
    let notes = next.annotations();
    if source.is_empty() && notes.rules.is_empty() {
        return Ok(0);
    }
    let (rules, left_out) = carry(source, &notes.rules, how, read)?;
    if rules != notes.rules {
        let sparklines = notes.sparklines.clone();
        let notes = SheetAnnotations { rules, sparklines };
        next.set_annotations(notes)
            .map_err(|_| ModelError::InvalidLocation)?;
    }
    Ok(left_out)
}

/// The rules of a sheet after cells arrived on it, and how many rules could not come along. `read`
/// says what a formula of another sheet or workbook means here.
pub(crate) fn carry(
    source: &[SheetRule],
    target: &[SheetRule],
    how: Carry,
    mut read: impl FnMut(&str) -> Result<Option<String>>,
) -> Result<(Vec<SheetRule>, usize)> {
    let goes = |rule: &SheetRule| how.validations || rule.kind == RuleKind::ConditionalFormat;
    // Excel leaves the conditional formats below when cells are copied over their own range.
    let over = how.way != Way::Fill && intersection(how.from, how.to).is_some();
    let stays = |rule: &SheetRule| how.skip || over && rule.kind == RuleKind::ConditionalFormat;
    let mut rules = Vec::new();
    for rule in target {
        if goes(rule) && !stays(rule) {
            cut(rule, how.to, &mut rules)?;
        } else {
            rules.push(rule.clone());
        }
    }
    let mut groups: BTreeMap<Key, Vec<(&SheetRule, CellRange)>> = BTreeMap::new();
    for rule in source.iter().filter(|rule| goes(rule)) {
        if let Some(part) = intersection(rule.range, how.from) {
            groups.entry(key(rule)).or_default().push((rule, part));
        }
    }
    let here = how.local && how.from.table == how.to.table;
    let (mut left_out, mut grown, mut arriving) = (0, BTreeSet::new(), Arriving::new());
    // A part that completes a data bar comes after it, as it goes where the bar goes.
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by_key(|(_, parts)| parts[0].0.settings.is_extension());
    let mut bars: Vec<Vec<CellRange>> = Vec::new();
    'rules: for (name, parts) in groups {
        let places: Vec<_> = parts.iter().map(|(rule, _)| rule.range).collect();
        if parts[0].0.settings.is_extension() && bars.contains(&places) {
            continue;
        }
        let mut areas = Vec::new();
        for &(rule, part) in &parts {
            if !how.local && is_bound(rule) {
                left_out += usize::from(!rule.settings.is_extension());
                continue 'rules;
            }
            let mut rule = rule.clone();
            if !how.local || !here {
                for text in &mut rule.formulas {
                    let Some(own) = read(text)? else {
                        left_out += 1;
                        continue 'rules;
                    };
                    *text = own;
                }
            }
            if how.way == Way::Transpose {
                rule = placed(&rule, part)?;
            }
            for range in arrivals(part, how) {
                if how.way == Way::Transpose {
                    let (old, new) = (rule.range, range);
                    for text in &mut rule.formulas {
                        let turned = formula::transpose(
                            text,
                            (old.first_row, old.first_column),
                            (new.first_row, new.first_column),
                        );
                        *text = turned.map_err(|_| ModelError::InvalidFormula)?;
                    }
                    rule.range = new;
                }
                areas.push(placed(&rule, range)?);
            }
        }
        if areas.is_empty() {
            continue;
        }
        if stays(parts[0].0) {
            for area in &areas {
                for rule in std::mem::take(&mut rules) {
                    if rule.kind == area.kind {
                        cut(&rule, area.range, &mut rules)?;
                    } else {
                        rules.push(rule);
                    }
                }
            }
        }
        // The copied sheet may have changed since.
        let own = |rule: &&SheetRule| {
            let (first, part) = parts[0];
            let same = rule.origin == first.origin && alike(rule, first);
            here && same && (is_bound(first) || intersection(rule.range, part).is_some())
        };
        let own = target.iter().find(own);
        let grows = own.is_some_and(|own| {
            let name = key(own);
            how.way == Way::Fill
                || name.0
                || is_bound(own)
                || target
                    .iter()
                    .filter(|rule| key(rule) == name)
                    .any(|old| areas.iter().any(|new| joins(new.range, old.range)))
        });
        match own {
            Some(own) if grows => {
                for area in &mut areas {
                    area.settings = own.settings.clone();
                }
                grown.insert(key(own));
                rules.extend(areas);
            }
            _ => {
                let drawn = matches!(areas[0].settings, RuleSettings::Drawn(_));
                if drawn && !is_bound(&areas[0]) {
                    bars.push(places);
                }
                let keeps = is_bound(&areas[0]) || name.0 && here;
                for area in &mut areas {
                    area.origin = area.origin.filter(|_| keeps);
                }
                arriving.entry(name).or_default().extend(areas);
            }
        }
    }
    join(&mut rules, &grown)?;
    arrive(&mut rules, arriving)?;
    Ok((rules, left_out))
}
