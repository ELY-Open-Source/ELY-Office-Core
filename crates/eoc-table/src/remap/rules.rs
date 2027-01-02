//! What rows, moves and inserted cells make of conditional formats and validations. All of it was
//! measured in Excel (`tests/excel/rules.tsv` and `tests/excel/splits.tsv`).
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellRange, ConditionKind, Model, ModelError, ObjectId, RuleKind, SheetRule};

use super::references::{Reach, localised, shifted};
use super::{Axis, Change, Resize, Result, first, intersection, outside, table, translated};
use crate::formula::{self, Reference, Target};
use crate::rules::carry::{Arriving, Key, join, joined, key};

/// Beyond this many pieces a rule is no longer divided by what its cells read.
const MAX_BLOCKS: usize = 4096;

/// One rule over several areas, in the order of these areas.
type Areas<'a> = Vec<&'a SheetRule>;

/// Formats over the same cells. Excel moves them in the order of the rules together.
struct Unit<'a> {
    rules: Vec<Areas<'a>>,
}

/// Cells of a unit at their new place, with the formulas of each of its rules.
struct Part {
    range: CellRange,
    formulas: Vec<Vec<String>>,
    /// They read something else than the rule said before, seen from each cell.
    changed: bool,
    /// Only fixed references of theirs moved.
    fixed: bool,
    /// They were cut.
    cut: bool,
}

/// Whether a conditional format judges its cells by each other.
fn compares(rule: &SheetRule) -> bool {
    matches!(
        rule.condition_kind(),
        ConditionKind::ColorScale
            | ConditionKind::DataBar
            | ConditionKind::IconSet
            | ConditionKind::TopBottom
            | ConditionKind::Average
            | ConditionKind::Duplicates
    )
}

fn place(area: CellRange) -> (u32, u32, u32, u32) {
    (
        area.first_row,
        area.first_column,
        area.row_count,
        area.column_count,
    )
}

fn units(rules: &[SheetRule]) -> Vec<Unit<'_>> {
    let mut known: BTreeMap<Key, Areas<'_>> = BTreeMap::new();
    let mut units = Vec::new();
    for rule in rules {
        if rule.kind == RuleKind::Validation && rule.origin.is_none() {
            units.push(Unit {
                rules: vec![vec![rule]],
            });
        } else {
            known.entry(key(rule)).or_default().push(rule);
        }
    }
    let mut formats: BTreeMap<_, usize> = BTreeMap::new();
    for mut areas in known.into_values() {
        areas.sort_by_key(|rule| place(rule.range));
        if areas[0].kind == RuleKind::Validation {
            units.push(Unit { rules: vec![areas] });
            continue;
        }
        let places: Vec<_> = areas.iter().map(|rule| place(rule.range)).collect();
        let name = (places, compares(areas[0]), areas[0].settings.is_fixed());
        let at = *formats.entry(name).or_insert(units.len());
        match units.get_mut(at) {
            Some(unit) => unit.rules.push(areas),
            None => units.push(Unit { rules: vec![areas] }),
        }
    }
    units
}

fn left(areas: &[&SheetRule], from: CellRange) -> Vec<CellRange> {
    let mut parts = Vec::new();
    for rule in areas {
        outside(rule.range, from, &mut parts);
    }
    parts
}

fn within(area: CellRange, other: CellRange) -> bool {
    intersection(area, other) == Some(area)
}

/// The areas a rule keeps when cells move on its sheet. Excel removes a rule that judges every cell
/// alone only if they cover all of it.
fn kept(from: CellRange, to: CellRange, areas: &[&SheetRule]) -> Vec<CellRange> {
    let mut parts = left(areas, from);
    if !compares(areas[0]) && !parts.iter().all(|&area| within(area, to)) {
        for landed in areas
            .iter()
            .filter_map(|rule| intersection(rule.range, from))
        {
            for part in std::mem::take(&mut parts) {
                outside(part, translated(landed, from, to), &mut parts);
            }
        }
        return parts;
    }
    for part in std::mem::take(&mut parts) {
        outside(part, to, &mut parts);
    }
    parts
}

/// A validation that moves into an area of another one ends under it.
fn hidden(
    piece: CellRange,
    from: CellRange,
    to: CellRange,
    own: &Areas<'_>,
    units: &[Unit<'_>],
) -> bool {
    let others = units.iter().map(|unit| &unit.rules[0]);
    let others =
        others.filter(|areas| areas[0].kind == RuleKind::Validation && !std::ptr::eq(*areas, own));
    others.into_iter().any(|areas| {
        let parts = left(areas, from);
        !parts.iter().all(|&area| within(area, to)) && parts.iter().any(|&area| within(piece, area))
    })
}

fn rows(area: CellRange) -> std::ops::Range<u32> {
    area.first_row..area.first_row + area.row_count
}

fn columns(area: CellRange) -> std::ops::Range<u32> {
    area.first_column..area.first_column + area.column_count
}

/// Whether the cells of a rule read each other through this reference.
fn inward(rule: &SheetRule, reference: &Reference) -> bool {
    let reach = Reach::Spread(rule.range.row_count, rule.range.column_count);
    let read = reference.range(rule.range.table);
    let read = read.filter(|_| reference.sheet.is_none() && reference.workbook.is_none());
    read.is_some_and(|read| intersection(reach.union(read, reference), rule.range).is_some())
}

/// Whether the cells of a rule read each other by references that are fixed in one direction only.
fn leans(areas: &Areas<'_>) -> Result<bool> {
    for rule in areas {
        for text in &rule.formulas {
            let parsed = formula::parse(text).map_err(|_| ModelError::InvalidFormula)?;
            for reference in parsed.references() {
                let Target::Cells { first, last } = reference.target else {
                    continue;
                };
                let last = last.unwrap_or(first);
                let flags = [
                    first.absolute_row,
                    first.absolute_column,
                    last.absolute_row,
                    last.absolute_column,
                ];
                if flags.contains(&true) && flags.contains(&false) && inward(rule, reference) {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

/// Excel forgets the first cell of a rule in one column when two or more rows directly below it are
/// cut, two or more stay further down, and the rule reads a range like B$2:B$9 around that cell.
fn forgets(unit: &Unit<'_>, from: CellRange) -> Result<bool> {
    let [areas] = &unit.rules[..] else {
        return Ok(false);
    };
    let &[rule] = &areas[..] else {
        return Ok(false);
    };
    let mut parts = left(areas, from);
    parts.sort_by_key(|part| part.first_row);
    let &[alone, rest] = &parts[..] else {
        return Ok(false);
    };
    if rule.range.column_count != 1
        || alone.row_count != 1
        || rest.row_count < 2
        || rest.first_row < alone.first_row + 3
    {
        return Ok(false);
    }
    for text in &rule.formulas {
        let parsed = formula::parse(text).map_err(|_| ModelError::InvalidFormula)?;
        for reference in parsed.references() {
            let Target::Cells {
                first,
                last: Some(last),
            } = reference.target
            else {
                continue;
            };
            let read = reference.range(rule.range.table);
            let read = read.filter(|_| reference.sheet.is_none() && reference.workbook.is_none());
            if first.absolute_row
                && !first.absolute_column
                && !last.absolute_column
                && read.is_some_and(|read| read.column_count == 1 && within(alone, read))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Where the cells of an area start to read other things than those before them. Inserted and
/// deleted lines only divide the cells that read each other. Of all others Excel asks the first.
fn lines(
    rules: &[Areas<'_>],
    area: CellRange,
    bounds: [&[u32]; 2],
    inward_only: bool,
) -> Result<[BTreeSet<u32>; 2]> {
    let mut lines = [BTreeSet::new(), BTreeSet::new()];
    for rule in rules.iter().flatten() {
        for text in &rule.formulas {
            let parsed = formula::parse(text).map_err(|_| ModelError::InvalidFormula)?;
            for reference in parsed.references() {
                let Target::Cells { first, last } = reference.target else {
                    continue;
                };
                if inward_only && !inward(rule, reference) {
                    continue;
                }
                for end in [first, last.unwrap_or(first)] {
                    let base = [rule.range.first_row, rule.range.first_column];
                    let ends = [
                        end.row.filter(|_| !end.absolute_row),
                        end.column.filter(|_| !end.absolute_column),
                    ];
                    for axis in 0..2 {
                        let Some(read) = ends[axis] else { continue };
                        for &bound in bounds[axis] {
                            let line = i64::from(bound) - i64::from(read) + i64::from(base[axis]);
                            lines[axis].extend(u32::try_from(line).ok());
                        }
                    }
                }
            }
        }
    }
    let [by_row, by_column] = &mut lines;
    by_row.retain(|line| rows(area).contains(line) && *line > area.first_row);
    by_column.retain(|line| columns(area).contains(line) && *line > area.first_column);
    if (by_row.len() + 1).saturating_mul(by_column.len() + 1) > MAX_BLOCKS {
        by_row.clear();
        by_column.clear();
    }
    Ok(lines)
}

fn spans(whole: std::ops::Range<u32>, lines: &BTreeSet<u32>) -> Vec<std::ops::Range<u32>> {
    let starts = std::iter::once(whole.start).chain(lines.iter().copied());
    let ends = lines.iter().copied().chain([whole.end]);
    starts.zip(ends).map(|(start, end)| start..end).collect()
}

fn block(table: ObjectId, rows: std::ops::Range<u32>, columns: std::ops::Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.end - rows.start,
        column_count: columns.end - columns.start,
    }
}

fn divided(area: CellRange, lines: &[BTreeSet<u32>; 2]) -> Vec<CellRange> {
    let mut out = Vec::new();
    for rows in spans(rows(area), &lines[0]) {
        for columns in spans(columns(area), &lines[1]) {
            out.push(block(area.table, rows.clone(), columns));
        }
    }
    out
}

fn same(a: &Part, b: &Part) -> Result<bool> {
    for (first_rule, next) in a.formulas.iter().zip(&b.formulas) {
        for (text, other) in first_rule.iter().zip(next) {
            // A lost reference is not one that only leaves the sheet from there.
            if text.contains("#REF!") != other.contains("#REF!") {
                return Ok(false);
            }
            if shifted(text, first(a.range), first(b.range))? != *other {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Whether relative references of two forms of one formula differ.
fn drifts(a: &str, b: &str) -> Result<bool> {
    let ends = |text: &str| -> Result<Vec<_>> {
        let parsed = formula::parse(text).map_err(|_| ModelError::InvalidFormula)?;
        let mut ends = Vec::new();
        for reference in parsed.references() {
            let Target::Cells { first, last } = reference.target else {
                continue;
            };
            ends.extend([Some(first), last].into_iter().flatten().map(|end| {
                (
                    end.row.filter(|_| !end.absolute_row),
                    end.column.filter(|_| !end.absolute_column),
                )
            }));
        }
        Ok(ends)
    };
    Ok(ends(a)? != ends(b)?)
}

impl Change<'_> {
    /// The pieces of an area with their new places, and whether they were cut.
    fn places(self, unit: &Unit<'_>, area: CellRange) -> Result<Vec<(CellRange, CellRange, bool)>> {
        let mut out = Vec::new();
        match self {
            Self::Structure {
                sheet,
                axis,
                at,
                count,
                op,
                length,
            } => {
                let Some(whole) = self.reference(area)? else {
                    return Ok(out);
                };
                let ends = match op {
                    Resize::Insert => vec![at],
                    Resize::Delete => vec![at, at + count],
                };
                let mut lines = match axis {
                    Axis::Rows => lines(&unit.rules, area, [&ends, &[]], true)?,
                    Axis::Columns => lines(&unit.rules, area, [&[], &ends], true)?,
                };
                if sheet != area.table {
                    out.extend(
                        divided(area, &lines)
                            .into_iter()
                            .map(|part| (part, part, false)),
                    );
                    return Ok(out);
                }
                let (own, all, mut new) = match axis {
                    Axis::Rows => (&mut lines[0], rows(area), rows(whole)),
                    Axis::Columns => (&mut lines[1], columns(area), columns(whole)),
                };
                own.extend(
                    ends.into_iter()
                        .filter(|&at| all.start < at && at < all.end),
                );
                // New lines take the formats of the line before them.
                if op == Resize::Insert && all.end == at {
                    new.end = (new.end + count).min(length);
                }
                let map = |line: u32| match op {
                    Resize::Insert if line >= at => line + count,
                    Resize::Insert => line,
                    Resize::Delete => line - line.saturating_sub(at).min(count),
                };
                for old in divided(area, &lines) {
                    let span = match axis {
                        Axis::Rows => rows(old),
                        Axis::Columns => columns(old),
                    };
                    // New lines continue what stands before them.
                    let start = if span.start == all.start {
                        new.start
                    } else {
                        map(span.start)
                    };
                    let end = if span.end == all.end {
                        new.end
                    } else {
                        map(span.end)
                    };
                    if start >= end {
                        continue;
                    }
                    let next = match axis {
                        Axis::Rows => block(old.table, start..end, columns(old)),
                        Axis::Columns => block(old.table, rows(old), start..end),
                    };
                    out.push((old, next, false));
                }
            }
            Self::Swap(swap) => {
                let mut keep = Vec::new();
                outside(area, swap.range, &mut keep);
                out.extend(keep.into_iter().map(|part| (part, part, false)));
                let cut = swap.cut();
                out.extend(
                    swap.portions(area)
                        .map(|(old, new)| (old, new, within(old, cut))),
                );
            }
            Self::Transfer { from, to, .. } if from.table == to.table => {
                if let Some(part) = intersection(area, from) {
                    let edges = [
                        [
                            rows(from).start,
                            rows(from).end,
                            rows(to).start,
                            rows(to).end,
                        ],
                        [
                            columns(from).start,
                            columns(from).end,
                            columns(to).start,
                            columns(to).end,
                        ],
                    ];
                    let lines = lines(&unit.rules, part, [&edges[0], &edges[1]], false)?;
                    let pieces = divided(part, &lines).into_iter();
                    out.extend(pieces.map(|old| (old, translated(old, from, to), true)));
                }
            }
            Self::Transfer { .. } | Self::Rows { .. } => {}
        }
        Ok(out)
    }

    /// The pieces of a whole unit.
    fn pieces_of(
        self,
        unit: &Unit<'_>,
        units: &[Unit<'_>],
    ) -> Result<Vec<(usize, CellRange, CellRange, bool)>> {
        let areas = &unit.rules[0];
        let mut out = Vec::new();
        let mut stay = |parts: Vec<CellRange>| {
            for part in parts {
                let owner = areas.iter().position(|rule| within(part, rule.range));
                out.extend(owner.map(|at| (at, part, part, false)));
            }
        };
        if let Self::Transfer { from, to, .. } = self {
            let sheet = areas[0].range.table;
            let validation = areas[0].kind == RuleKind::Validation;
            // On another sheet only the validation is lost.
            let lost = sheet == from.table
                && (from.table == to.table || validation)
                && forgets(unit, from)?;
            let alone = first(areas[0].range);
            if from.table == to.table && sheet == to.table {
                let mut parts = kept(from, to, areas);
                if areas[0].kind == RuleKind::Validation {
                    for other in units.iter().map(|unit| &unit.rules[0]) {
                        if other[0].kind != RuleKind::Validation {
                            continue;
                        }
                        for old in other
                            .iter()
                            .filter_map(|rule| intersection(rule.range, from))
                        {
                            let new = translated(old, from, to);
                            if hidden(new, from, to, other, units) {
                                continue;
                            }
                            for part in std::mem::take(&mut parts) {
                                outside(part, new, &mut parts);
                            }
                        }
                    }
                }
                parts.retain(|&part| !lost || first(part) != alone);
                stay(parts);
            } else {
                let mut parts = Vec::new();
                for part in left(areas, from) {
                    outside(part, to, &mut parts);
                }
                parts.retain(|&part| !lost || first(part) != alone);
                stay(parts);
            }
        }
        for (at, rule) in areas.iter().enumerate() {
            for (old, new, cut) in self.places(unit, rule.range)? {
                if let Self::Transfer { from, to, .. } = self
                    && rule.kind == RuleKind::Validation
                    && intersection(rule.range, from).is_some_and(|part| {
                        hidden(translated(part, from, to), from, to, areas, units)
                    })
                {
                    continue;
                }
                out.push((at, old, new, cut));
            }
        }
        Ok(out)
    }

    fn part(
        self,
        model: &Model,
        unit: &Unit<'_>,
        (at, old, new, cut): (usize, CellRange, CellRange, bool),
    ) -> Result<Part> {
        let reach = match self {
            Self::Transfer { .. } if !cut => Reach::Spread(old.row_count, old.column_count),
            Self::Swap(swap) if !cut && old.table == swap.range.table => Reach::Beside,
            _ => Reach::Cell,
        };
        // Beside its own lines a rule keeps its place while only fixed references move.
        let apart = match self {
            Self::Structure {
                sheet,
                axis,
                at,
                count,
                op,
                ..
            } => {
                let crossed = |areas: &Areas<'_>| {
                    areas.iter().any(|rule| {
                        let own = match axis {
                            Axis::Rows => rows(rule.range),
                            Axis::Columns => columns(rule.range),
                        };
                        rule.range.table == sheet && own.start < at + count && at < own.end
                    })
                };
                op == Resize::Delete && crossed(&unit.rules[0])
            }
            _ => true,
        };
        let (mut changed, mut fixed) = (false, true);
        let mut formulas = Vec::new();
        for areas in &unit.rules {
            let rule = areas[at];
            let mut own = Vec::new();
            for source in &rule.formulas {
                let (start, before, after) = (first(rule.range), first(old), first(new));
                let text = shifted(source, start, before)?;
                let owner = Some(old.table);
                let text = self
                    .reached(model, &text, (owner, owner), reach)?
                    .unwrap_or(text);
                let plain = shifted(source, start, after)?;
                let broken = text.contains("#REF!") != plain.contains("#REF!");
                let drifts = broken || drifts(&text, &plain)?;
                fixed &= !drifts;
                changed |= if apart { text != plain } else { drifts };
                own.push(text);
            }
            formulas.push(own);
        }
        Ok(Part {
            range: new,
            formulas,
            changed,
            fixed,
            cut,
        })
    }

    /// Whether the whole rule goes to the end because its cells were cut and covered at once.
    fn turns(self, areas: &[&SheetRule]) -> bool {
        let Self::Transfer { from, to, .. } = self else {
            return false;
        };
        from.table == to.table
            && compares(areas[0])
            && areas
                .iter()
                .any(|rule| intersection(rule.range, from).is_some())
            && left(areas, from)
                .iter()
                .any(|&part| intersection(part, to).is_some())
    }

    /// The rules of a sheet after this change, and those that go to another sheet.
    pub(super) fn rules(
        self,
        model: &Model,
        rules: &[SheetRule],
        arriving: &mut Arriving,
    ) -> Result<Vec<SheetRule>> {
        let units = units(rules);
        let (mut out, mut tail, mut grown) = (Vec::new(), Vec::new(), BTreeSet::new());
        for unit in &units {
            let areas = &unit.rules[0];
            if let Self::Transfer { from, to, .. } = self
                && from.table != to.table
                && areas[0].range.table == from.table
            {
                for rule in unit.rules.iter().flatten() {
                    if let Some(old) = intersection(rule.range, from) {
                        let new = translated(old, from, to);
                        arriving
                            .entry(key(rule))
                            .or_default()
                            .push(self.sent(model, rule, new)?);
                    }
                }
            }
            let mut parts = Vec::new();
            for piece in self.pieces_of(unit, &units)? {
                parts.push(self.part(model, unit, piece)?);
            }
            let fixed = areas[0].settings.is_fixed();
            let turns = self.turns(areas);
            for part in &mut parts {
                part.changed = (part.changed && !fixed) || turns;
            }
            let (mut moved, stay): (Vec<_>, Vec<_>) =
                parts.into_iter().partition(|part| part.changed);
            for part in &stay {
                for (areas, formulas) in unit.rules.iter().zip(&part.formulas) {
                    out.push(SheetRule {
                        range: part.range,
                        formulas: formulas.clone(),
                        ..areas[0].clone()
                    });
                }
            }
            if stay.len() != areas.len() || stay.iter().any(|part| part.cut) {
                grown.extend(unit.rules.iter().map(|areas| key(areas[0])));
            }
            // What was cut comes first, behind it what stayed, and what lost a reference last.
            let early =
                |part: &Part| matches!(self, Self::Transfer { .. }) && !part.cut && part.fixed;
            let lost = |part: &Part| {
                let mut texts = part.formulas.iter().flatten();
                texts.any(|text| text.contains("#REF!"))
            };
            moved.sort_by_key(|part| (!early(part), !part.cut, lost(part)));
            // A rule that moved as a whole keeps its place.
            let whole = matches!(self, Self::Transfer { .. })
                && !turns
                && stay.is_empty()
                && moved.iter().all(|part| part.cut)
                && !leans(areas)?;
            let mut classes: Vec<Vec<Part>> = Vec::new();
            'parts: for part in moved {
                for class in &mut classes {
                    if same(&class[0], &part)? {
                        class.push(part);
                        continue 'parts;
                    }
                }
                classes.push(vec![part]);
            }
            for (index, class) in classes.into_iter().enumerate() {
                // The first one takes the place of a rule of which nothing else is left.
                let heir = index == 0 && stay.is_empty();
                for (number, areas) in unit.rules.iter().enumerate() {
                    let rule = areas[0];
                    let pieces = class.iter().map(|part| SheetRule {
                        origin: rule.origin.filter(|_| heir),
                        range: part.range,
                        formulas: part.formulas[number].clone(),
                        ..rule.clone()
                    });
                    if heir && whole {
                        out.extend(pieces);
                    } else {
                        let cut = class.iter().any(|part| part.cut);
                        tail.push((cut, pieces.collect::<Vec<_>>()));
                    }
                }
            }
        }
        join(&mut out, &grown)?;
        let used = out.iter().filter_map(|rule| rule.settings.priority()).max();
        let mut next = used.unwrap_or(0);
        // Inserting what was cut comes first for all rules together.
        if matches!(self, Self::Swap(_)) {
            tail.sort_by_key(|(cut, _)| !cut);
        }
        for (_, mut areas) in tail {
            if areas[0].settings.priority().is_some() {
                next = next.checked_add(1).ok_or(ModelError::ResourceLimit)?;
                for area in &mut areas {
                    area.settings.set_priority(next);
                }
            }
            out.extend(joined(areas)?);
        }
        Ok(out)
    }

    /// A rule that goes to another sheet reads the same places there, as a copy does.
    fn sent(self, model: &Model, rule: &SheetRule, new: CellRange) -> Result<SheetRule> {
        let (from, to, _) = self.areas()?;
        let old = translated(new, to, from);
        let formulas = rule.formulas.iter().map(|text| {
            let text = localised(model, text, [from.table, to.table])?;
            let there = shifted(&text, first(rule.range), first(old))?;
            shifted(&there, first(old), first(new))
        });
        Ok(SheetRule {
            range: new,
            formulas: formulas.collect::<Result<_>>()?,
            ..rule.clone()
        })
    }
}

/// How many rules a move changes without a word, as Excel does: they read other cells on their new
/// sheet, or end under another validation.
pub fn changed_rules(
    model: &Model,
    source: CellRange,
    to: eoc_model::CellAddress,
) -> Result<usize> {
    let to = CellRange {
        table: to.table,
        first_row: to.row,
        first_column: to.column,
        ..source
    };
    let rules = &table(model, source.table)?.annotations().rules;
    let units = units(rules);
    let mut count = 0;
    for (unit, areas) in units
        .iter()
        .flat_map(|unit| unit.rules.iter().map(move |areas| (unit, areas)))
    {
        let here = source.table == to.table;
        let mut lost = (here || areas[0].kind == RuleKind::Validation) && forgets(unit, source)?;
        for rule in areas {
            let Some(part) = intersection(rule.range, source) else {
                continue;
            };
            lost |= if here {
                let new = translated(part, source, to);
                rule.kind == RuleKind::Validation && hidden(new, source, to, areas, &units)
            } else {
                reads_elsewhere(model, rule, part, source, to)?
            };
        }
        count += usize::from(lost);
    }
    Ok(count)
}

fn reads_elsewhere(
    model: &Model,
    rule: &SheetRule,
    part: CellRange,
    from: CellRange,
    to: CellRange,
) -> Result<bool> {
    let stands = place(from) == place(to);
    for source in &rule.formulas {
        let text = shifted(source, first(rule.range), first(part))?;
        let parsed = formula::parse(&text).map_err(|_| ModelError::InvalidFormula)?;
        for reference in parsed.references() {
            let Target::Cells { first, last } = reference.target else {
                continue;
            };
            let sheet = reference
                .sheet
                .as_ref()
                .map(|name| model.sheet_by_name(name));
            if reference.workbook.is_some() || sheet.is_some_and(|sheet| sheet != Some(from.table))
            {
                continue;
            }
            let fixed = [Some(first), last].into_iter().flatten();
            let fixed = fixed
                .into_iter()
                .any(|end| end.absolute_row || end.absolute_column);
            let along = reference.range(from.table).is_some_and(|area| {
                let reach = Reach::Spread(part.row_count, part.column_count);
                within(reach.union(area, reference), from)
            });
            if !along || fixed && !stands {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
