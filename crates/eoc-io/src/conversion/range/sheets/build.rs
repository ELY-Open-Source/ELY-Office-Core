use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    AutoFilter, CalculatedValue, Cell, CellAddress, CellRange, CellValue, Comment, CommentTarget,
    DefinedName, FormulaKind, GridPanes, GridTracks, Model, Object, ObjectId, PivotTable,
    PrintArea, SheetAnnotations, SheetPrintSettings, SheetRule, SheetVisibility, Table,
    WorksheetGrid,
    format::{Locale, NumberFormat},
};

use super::super::data::veiled;
use super::scope::{Scope, area, columns, common, overlap, rows, sheet, single};
use super::spans;
use crate::conversion::Sheet;
use crate::{Error, Result};

type Titles = (Option<Range<u32>>, Option<Range<u32>>);

/// The value a cell holds now, with a formula replaced by its confirmed or cached result.
pub(super) fn stored(scope: &Scope<'_>, table: &Table, at: CellAddress) -> Option<CalculatedValue> {
    Some(match table.value(at.row, at.column) {
        CellValue::Blank | CellValue::Formula(_) => return scope.shown(at).cloned(),
        CellValue::Number(n) => CalculatedValue::Number(n),
        CellValue::Text(s) => CalculatedValue::Text(s),
        CellValue::Boolean(b) => CalculatedValue::Boolean(b),
        CellValue::Error(s) => CalculatedValue::Error(s),
    })
    .filter(|v| !matches!(v, CalculatedValue::Boolean(_) | CalculatedValue::Error(_)))
}

pub(super) fn hidden(tracks: &GridTracks, within: Range<u32>) -> Vec<Range<u32>> {
    let mut out = spans(tracks.hidden().chain(tracks.filtered()), &within);
    for (range, collapsed) in tracks.groups() {
        if collapsed {
            out.extend(overlap(&range, &within));
        }
    }
    out.retain(|r| tracks.is_hidden(r.start));
    out.sort_unstable_by_key(|r| (r.start, r.end));
    let mut joined: Vec<Range<u32>> = Vec::new();
    for range in out {
        match joined.last_mut() {
            Some(last) if range.start <= last.end => last.end = last.end.max(range.end),
            _ => joined.push(range),
        }
    }
    joined
}

pub(super) fn titles(
    scope: &Scope<'_>,
    id: ObjectId,
    print: &SheetPrintSettings,
) -> Result<(Titles, Vec<PrintArea>)> {
    let table = sheet(scope.model, id)?;
    let kept_rows = print.repeat_rows.clone().filter(|r| {
        !table
            .occupied(r.clone(), 0..table.columns())
            .any(|(row, column)| !kept(scope, id, row, column))
    });
    let kept_columns = print.repeat_columns.clone().filter(|c| {
        !table
            .occupied(0..table.rows(), c.clone())
            .any(|(row, column)| !kept(scope, id, row, column))
    });
    let areas = print
        .areas
        .iter()
        .flat_map(|p| {
            let page = area(id, p.rows.clone(), p.columns.clone());
            scope.areas.iter().filter_map(move |&a| common(a, page))
        })
        .map(|r| PrintArea {
            rows: rows(r),
            columns: columns(r),
        })
        .collect();
    Ok(((kept_rows, kept_columns), areas))
}

fn kept(scope: &Scope<'_>, table: ObjectId, row: u32, column: u32) -> bool {
    scope
        .keeps(CellAddress { table, row, column })
        .unwrap_or(false)
}

pub(super) fn keeps_filter(scope: &Scope<'_>, id: ObjectId, filter: &AutoFilter) -> Result<bool> {
    let range = area(id, filter.rows.clone(), filter.columns.clone());
    if !scope.whole(range)? || !scope.hidden && !filter.excluded.is_empty() {
        return Ok(false);
    }
    let Some(key) = filter.table_id else {
        return Ok(true);
    };
    match sheet(scope.model, id)?
        .structured_tables()
        .iter()
        .find(|t| t.id == key)
    {
        Some(owner) => Ok(scope.structured(id, owner)?.is_empty()),
        None => Err(Error::InvalidRange),
    }
}

fn grid(
    scope: &Scope<'_>,
    areas: &[CellRange],
    source: &WorksheetGrid,
    filtered: bool,
) -> Result<WorksheetGrid> {
    let mut out = WorksheetGrid::default();
    out.rtl = source.rtl;
    match source.panes() {
        GridPanes::Normal => {}
        GridPanes::Frozen { rows, columns } => out.freeze(rows, columns)?,
        GridPanes::Split { x_emu, y_emu } => out.split(x_emu, y_emu)?,
    }
    for (from, to, axis) in [
        (&source.rows, &mut out.rows, true),
        (&source.columns, &mut out.columns, false),
    ] {
        to.set_default_size(from.default_size())?;
        for &a in areas {
            let span = if axis { rows(a) } else { columns(a) };
            for (range, size) in from.sizes() {
                if let Some(part) = overlap(&range, &span) {
                    to.set_size(part, Some(size))?;
                }
            }
            for part in spans(from.fitted(), &span) {
                to.set_fitted(part)?;
            }
            for part in spans(from.hidden(), &span) {
                to.set_hidden(part, true)?;
            }
            if !filtered {
                for part in spans(from.filtered(), &span) {
                    to.set_hidden(part, true)?;
                }
            }
            for (range, collapsed) in from.groups() {
                if span.start <= range.start && range.end <= span.end {
                    to.set_group(range, Some(collapsed))?;
                } else if collapsed && let Some(part) = overlap(&range, &span) {
                    to.set_hidden(part, true)?;
                }
            }
        }
    }
    let parts = |r: Range<u32>, c: Range<u32>| {
        let whole = area(areas[0].table, r, c);
        areas.iter().filter_map(move |&a| common(a, whole))
    };
    for (r, c) in source.unlocked() {
        for p in parts(r, c) {
            out.set_locked(rows(p), columns(p), false)?;
        }
    }
    for (r, c) in source.concealed() {
        for p in parts(r, c) {
            out.set_concealed(rows(p), columns(p), true)?;
        }
    }
    for (r, c) in source.wrapped() {
        for p in parts(r, c) {
            out.set_wrap(rows(p), columns(p), true)?;
        }
    }
    for (r, c) in source.bold_ranges() {
        for p in parts(r, c) {
            out.set_bold(rows(p), columns(p), true)?;
        }
    }
    for (r, c, direction) in source.directions() {
        for p in parts(r, c) {
            out.set_direction(rows(p), columns(p), direction)?;
        }
    }
    for (r, c, code) in source.number_format_ranges() {
        for p in parts(r, c) {
            if scope.hidden {
                out.set_number_format(rows(p), columns(p), Some(code))?;
                continue;
            }
            // A dropped track keeps no format text.
            let mut row = p.first_row;
            for gap in hidden(&source.rows, rows(p))
                .into_iter()
                .chain(std::iter::once(rows(p).end..rows(p).end))
            {
                let mut column = p.first_column;
                for skip in hidden(&source.columns, columns(p))
                    .into_iter()
                    .chain(std::iter::once(columns(p).end..columns(p).end))
                {
                    if row < gap.start && column < skip.start {
                        out.set_number_format(row..gap.start, column..skip.start, Some(code))?;
                    }
                    column = skip.end;
                }
                row = gap.end;
            }
        }
    }
    Ok(out)
}

struct Draft<'a, 's> {
    scope: &'a Scope<'s>,
    flat: bool,
    names: BTreeSet<(Option<ObjectId>, String)>,
    caches: Vec<(CellAddress, CalculatedValue)>,
    uncached: bool,
}

impl Draft<'_, '_> {
    fn dead(&self, kinds: &[super::SheetDependencyKind]) -> Result<bool> {
        let blocked = self.scope.blocked(kinds)?;
        if blocked && !self.flat {
            return Err(Error::Unrepresentable);
        }
        Ok(blocked)
    }

    fn put(&self, out: &mut Table, at: CellAddress, spans: (u32, u32)) -> Result<()> {
        let table = sheet(self.scope.model, at.table)?;
        let source = table.value(at.row, at.column);
        let computed = matches!(source, CellValue::Formula(_) | CellValue::Blank);
        let mut value = if computed {
            match self.scope.shown(at) {
                Some(CalculatedValue::Number(n)) => CellValue::Number(*n),
                Some(CalculatedValue::Text(s)) => CellValue::Text(s.clone()),
                Some(CalculatedValue::Boolean(b)) => CellValue::Boolean(*b),
                Some(CalculatedValue::Error(s)) => CellValue::Error(s.clone()),
                Some(CalculatedValue::Blank) => CellValue::Blank,
                None if matches!(source, CellValue::Formula(_)) => {
                    return Err(eoc_model::ModelError::UnconfirmedCell(at).into());
                }
                None => CellValue::Blank,
            }
        } else {
            source
        };
        let mut code = table.number_format(at.row, at.column);
        let system = self.scope.model.calculation_settings().date_system;
        if let (Some(format), Some(raw)) = (code, stored(self.scope, table, at))
            && !self.scope.widened
            && veiled(system, &raw, format)
        {
            if !self.flat {
                return Err(Error::Unrepresentable);
            }
            let text = NumberFormat::parse(format)
                .and_then(|f| f.render(&raw, Locale::default(), system))
                .map_err(|_| Error::Unrepresentable)?
                .text;
            value = if text.is_empty() {
                CellValue::Blank
            } else {
                CellValue::Text(text)
            };
            code = None;
        }
        let text = match &value {
            CellValue::Text(s) | CellValue::Error(s) => s.clone(),
            CellValue::Number(_) | CellValue::Boolean(_) if !computed => table
                .cell(at.row, at.column)
                .map(|c| c.text.clone())
                .unwrap_or_default(),
            CellValue::Number(n) => n.to_string(),
            CellValue::Boolean(b) => if *b { "TRUE" } else { "FALSE" }.into(),
            CellValue::Blank | CellValue::Formula(_) => String::new(),
        };
        self.write(out, at, spans, text, value, code)
    }

    fn write(
        &self,
        out: &mut Table,
        at: CellAddress,
        (row_span, column_span): (u32, u32),
        text: String,
        value: CellValue,
        code: Option<&str>,
    ) -> Result<()> {
        let cell = Cell {
            text,
            row_span,
            column_span,
            style: None,
        };
        if value != CellValue::Blank || cell != Cell::default() {
            out.set_typed(at.row, at.column, cell, value)?;
        }
        if out.number_format(at.row, at.column) != code {
            out.set_number_format(at.row, at.column, code.map(str::to_owned))?;
        }
        Ok(())
    }

    fn sheet(&mut self, id: ObjectId, areas: &[CellRange]) -> Result<Table> {
        let scope = self.scope;
        let source = sheet(scope.model, id)?;
        let mut out = Table::new(source.rows(), source.columns())?;
        let mut filters = Vec::new();
        for filter in source.filters() {
            if keeps_filter(scope, id, filter)? {
                filters.push(filter.clone());
            }
        }
        if let Some(from) = source.grid() {
            *out.grid_mut() = grid(scope, areas, from, !filters.is_empty())?;
        }
        let touches = |range| areas.iter().any(|&a| common(a, range).is_some());
        let mut regions = Vec::new();
        let mut fixed = Vec::new();
        for group in source.formula_regions() {
            let range = group.range(id);
            if matches!(group.kind, FormulaKind::Shared { .. }) || !touches(range) {
                continue;
            }
            let mut kinds = Vec::new();
            scope.region(range, &group.kind, &mut kinds)?;
            if group.kind != FormulaKind::DataTable {
                let (row, column) = group.anchor();
                let text = source.formula(row, column).ok_or(Error::InvalidRange)?;
                let at = CellAddress {
                    table: id,
                    row,
                    column,
                };
                scope.formula(at, text, (1, 1), &mut BTreeSet::new(), &mut kinds)?;
            }
            if self.dead(&kinds)? {
                fixed.push(range);
            } else {
                regions.push(group.clone());
            }
        }
        for (anchor, range) in scope.snapshot.spills().filter(|(_, r)| touches(*r)) {
            let text = source
                .formula(anchor.row, anchor.column)
                .ok_or(Error::InvalidRange)?;
            let mut kinds = Vec::new();
            scope.region(range, &FormulaKind::Dynamic, &mut kinds)?;
            scope.formula(anchor, text, (1, 1), &mut BTreeSet::new(), &mut kinds)?;
            if self.dead(&kinds)? {
                fixed.push(range);
            } else if !regions
                .iter()
                .any(|r| r.anchor() == (anchor.row, anchor.column))
            {
                regions.push(eoc_model::FormulaRegion {
                    rows: rows(range),
                    columns: columns(range),
                    kind: FormulaKind::Dynamic,
                });
            } else if let Some(region) = regions
                .iter_mut()
                .find(|r| r.anchor() == (anchor.row, anchor.column))
            {
                region.rows = rows(range);
                region.columns = columns(range);
            }
        }
        for &a in areas {
            for ((row, column), cell) in source.cells_in(rows(a), columns(a)) {
                if scope.dropped(source, row, column) {
                    continue;
                }
                let at = CellAddress {
                    table: id,
                    row,
                    column,
                };
                let merged = area(
                    id,
                    row..row + cell.row_span,
                    column..column + cell.column_span,
                );
                let mut span = (cell.row_span, cell.column_span);
                if !scope.outside(merged).is_empty() {
                    if !self.flat {
                        return Err(Error::Unrepresentable);
                    }
                    span = (
                        rows(merged).end.min(rows(a).end) - row,
                        columns(merged).end.min(columns(a).end) - column,
                    );
                }
                let mut value = fixed.iter().any(|&r| common(r, single(at)).is_some());
                if let Some(text) = source.formula(row, column)
                    && !value
                    && source.formula_kind(row, column) != Some(&FormulaKind::DataTable)
                {
                    let mut kinds = Vec::new();
                    let mut names = BTreeSet::new();
                    scope.formula(at, text, (1, 1), &mut names, &mut kinds)?;
                    value = self.dead(&kinds)?;
                    if !value {
                        self.names.extend(names);
                    }
                }
                match source.value(row, column) {
                    live @ CellValue::Formula(_) if !value => {
                        let code = source.number_format(row, column);
                        if let (Some(code), Some(raw)) = (code, scope.shown(at))
                            && !scope.widened
                            && veiled(scope.model.calculation_settings().date_system, raw, code)
                        {
                            self.put(&mut out, at, span)?;
                            continue;
                        }
                        self.write(&mut out, at, span, String::new(), live, code)?;
                        match scope.shown(at) {
                            Some(result) => self.caches.push((at, result.clone())),
                            None => self.uncached = true,
                        }
                    }
                    CellValue::Blank if !value => self.write(
                        &mut out,
                        at,
                        span,
                        String::new(),
                        CellValue::Blank,
                        source.number_format(row, column),
                    )?,
                    _ => self.put(&mut out, at, span)?,
                }
            }
        }
        self.followers(&mut out, source, id, areas, &regions, &fixed)?;
        out.set_formula_regions(regions)?;
        self.structured(&mut out, source, id, areas)?;
        out.set_filters(filters)?;
        let print = source.print_settings();
        let ((repeat_rows, repeat_columns), pages) = titles(scope, id, print)?;
        out.set_print_settings(SheetPrintSettings {
            areas: pages,
            repeat_rows,
            repeat_columns,
            ..print.clone()
        })?;
        Ok(out)
    }

    // Results next to an array formula have no input of their own.
    fn followers(
        &mut self,
        out: &mut Table,
        source: &Table,
        id: ObjectId,
        areas: &[CellRange],
        regions: &[eoc_model::FormulaRegion],
        fixed: &[CellRange],
    ) -> Result<()> {
        let live = regions.iter().map(|r| (r.range(id), false));
        for (range, flat) in live.chain(fixed.iter().map(|&r| (r, true))) {
            for part in areas.iter().filter_map(|&a| common(a, range)) {
                for row in rows(part) {
                    for column in columns(part) {
                        let at = CellAddress {
                            table: id,
                            row,
                            column,
                        };
                        if source.formula(row, column).is_some()
                            || self.scope.dropped(source, row, column)
                        {
                            continue;
                        }
                        let Some(value) = self.scope.shown(at) else {
                            if flat {
                                return Err(eoc_model::ModelError::UnconfirmedCell(at).into());
                            }
                            self.uncached = true;
                            continue;
                        };
                        if flat {
                            self.put(out, at, (1, 1))?;
                        } else if *value != CalculatedValue::Blank {
                            self.caches.push((at, value.clone()));
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn structured(
        &mut self,
        out: &mut Table,
        source: &Table,
        id: ObjectId,
        areas: &[CellRange],
    ) -> Result<()> {
        let mut tables = Vec::new();
        for item in source.structured_tables() {
            if areas.iter().any(|&a| common(a, item.range(id)).is_some())
                && !self.dead(&self.scope.structured(id, item)?)?
            {
                tables.push(item.clone());
            }
        }
        out.set_structured_tables(tables)?;
        Ok(())
    }

    fn annotations(
        &self,
        source: &Table,
        id: ObjectId,
        new: ObjectId,
        areas: &[CellRange],
    ) -> Result<SheetAnnotations> {
        let mut rules = Vec::new();
        for rule in &source.annotations().rules {
            for part in areas.iter().filter_map(|&a| common(a, rule.range)) {
                let (formulas, kinds) = self.scope.rule(rule, part)?;
                if self.dead(&kinds)? {
                    continue;
                }
                rules.push(SheetRule {
                    origin: None,
                    kind: rule.kind,
                    range: CellRange { table: new, ..part },
                    formulas,
                    settings: rule.settings.clone(),
                });
            }
        }
        for spark in &source.annotations().sparklines {
            if !self.flat && kept(self.scope, id, spark.anchor.row, spark.anchor.column) {
                return Err(Error::Unrepresentable);
            }
        }
        Ok(SheetAnnotations {
            rules,
            sparklines: Vec::new(),
        })
    }
}

/// Builds the copy from nothing, so only values placed here can reach the output.
pub(super) fn model(scope: &Scope<'_>, comments: bool, flat: bool) -> Result<(Model, Vec<Sheet>)> {
    let from = scope.model;
    let mut draft = Draft {
        scope,
        flat,
        names: BTreeSet::new(),
        caches: Vec::new(),
        uncached: false,
    };
    let mut out = Model::default();
    out.set_calculation_settings(from.calculation_settings())?;
    let mut ids = BTreeMap::new();
    let mut tabs = Vec::new();
    let visible = from.order().iter().any(|&id| {
        scope.includes(id)
            && from
                .sheet(id)
                .is_some_and(|s| s.visibility == SheetVisibility::Visible)
    });
    for &id in from.order().iter().filter(|&&id| scope.includes(id)) {
        let areas: Vec<_> = scope
            .areas
            .iter()
            .copied()
            .filter(|a| a.table == id)
            .collect();
        let table = draft.sheet(id, &areas)?;
        let source = sheet(from, id)?;
        let new = out.insert(Object::Table(table.clone()))?;
        let notes = draft.annotations(source, id, new, &areas)?;
        if !notes.is_empty() {
            let mut table = table;
            table.set_annotations(notes)?;
            out.replace(new, Object::Table(table))?;
        }
        let mut spec = from.sheet(id).ok_or(Error::InvalidRange)?.clone();
        if !visible {
            spec.visibility = SheetVisibility::Visible;
        } else if scope.open && spec.visibility == SheetVisibility::VeryHidden {
            spec.visibility = SheetVisibility::Hidden;
        }
        if spec.protection == eoc_model::SheetProtection::Source
            || from.protection_key(Some(id)).is_some()
        {
            return Err(Error::ReadOnly);
        }
        tabs.push(Sheet {
            name: spec.name.clone(),
            visibility: spec.visibility,
        });
        out.set_sheet(new, spec)?;
        ids.insert(id, new);
    }
    for (at, value) in std::mem::take(&mut draft.caches) {
        let at = CellAddress {
            table: ids[&at.table],
            ..at
        };
        out.record_formula_cache(single(at), Some(value))?;
    }
    if draft.uncached && !scope.open {
        let mut settings = out.calculation_settings();
        settings.full_calc_on_load = true;
        out.set_calculation_settings(settings)?;
    }
    for (old, key) in &draft.names {
        let entry = from
            .defined_name(*old, key)
            .ok_or(Error::InvalidRange)?
            .clone();
        let owner = old.map(|id| ids[&id]);
        out.set_defined_name(DefinedName {
            sheet: owner,
            ..entry
        })?;
        if from.defined_name_hidden(*old, key) {
            out.set_defined_name_hidden(owner, key, true)?;
        }
    }
    pivots(&draft, &ids, &mut out)?;
    for (&old, &new) in &ids {
        for (at, key) in from.cell_comments(old) {
            if !comments || !scope.keeps(at)? {
                continue;
            }
            let Some(shown) = from.cell_note_visible(key)? else {
                if flat {
                    continue;
                }
                return Err(Error::Unrepresentable);
            };
            let note = out.record_cell_note(
                Comment {
                    target: CommentTarget::Cell(CellAddress { table: new, ..at }),
                    ..from.comment(key)?.clone()
                },
                shown,
            )?;
            out.record_cell_note_box(note, from.cell_note_box(key)?)?;
        }
    }
    Ok((out, tabs))
}

fn pivots(
    draft: &Draft<'_, '_>,
    ids: &BTreeMap<ObjectId, ObjectId>,
    out: &mut Model,
) -> Result<()> {
    let scope = draft.scope;
    for (&old, &new) in ids {
        let mut kept = Vec::new();
        for pivot in sheet(scope.model, old)?.pivots() {
            if !scope
                .areas
                .iter()
                .any(|&a| common(a, pivot.output).is_some())
            {
                continue;
            }
            let mut kinds = Vec::new();
            if pivot.layout.lost.is_none() {
                kinds.push(super::SheetDependencyKind::PivotCache(pivot.layout.source));
            }
            if !scope.whole(pivot.output)? {
                kinds.push(super::SheetDependencyKind::FormulaRegion);
            }
            if draft.dead(&kinds)? {
                continue;
            }
            let mut layout = pivot.layout.clone();
            layout.source.table = ids[&layout.source.table];
            // The new workbook need not have that table or name.
            layout.source_name = None;
            layout.anchor.table = new;
            kept.push(PivotTable {
                layout,
                output: CellRange {
                    table: new,
                    ..pivot.output
                },
                body_columns: pivot.body_columns,
                cache: pivot.cache.clone(),
            });
        }
        if !kept.is_empty() {
            let mut table = sheet(out, new)?.clone();
            table.set_pivots(kept)?;
            out.replace(new, Object::Table(table))?;
        }
    }
    Ok(())
}
