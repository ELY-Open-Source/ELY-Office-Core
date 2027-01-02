use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{
    CellAddress, CellRange, DiagnosticKind, FormulaKind, Location, ObjectId, RuleKind,
    SheetVisibility, Snapshot,
};

use crate::conversion::{
    ConversionDifference, ConversionSubject, cells, hidden_notes, inspect, settings, sheets,
};
use crate::{DocumentApp, Error, FileFormat, Input, Package, Result, encryption, odf, sheet};

mod build;
mod graphics;
mod scope;
use graphics::Graphic;
use scope::{Scope, clip, columns, common, overlap, rows, single};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct SheetRangeOptions {
    pub hidden: bool,
    pub comments: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SheetDependencyKind {
    /// A formula, rule or table reads this range.
    Input(CellRange),
    /// A formula uses a name that holds more than a fixed range.
    DefinedName(String),
    ExternalWorkbook(String),
    /// The formula can reach cells that only a calculation can determine.
    Unresolved,
    FormulaRegion,
    StructuredArea,
    MergedCells,
    /// The report keeps a copy of all records in this range.
    PivotCache(CellRange),
    Rule(RuleKind),
    Sparkline(CellRange),
    Chart {
        part: String,
        source: Option<CellRange>,
    },
    Drawing(String),
    /// The number format shows other text than the stored value.
    MaskedValue,
    ThreadedComment,
    OriginalMarkup(DiagnosticKind),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SheetDependency {
    pub location: CellRange,
    pub kind: SheetDependencyKind,
}

/// Content next to or inside the selected cells that the copy leaves out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SheetOmission {
    Sheet(ObjectId),
    HiddenRows {
        sheet: ObjectId,
        rows: Range<u32>,
    },
    HiddenColumns {
        sheet: ObjectId,
        columns: Range<u32>,
    },
    Comment(CellAddress),
    Filter(CellRange),
    PrintTitles(ObjectId),
    PrintLayout(ObjectId),
    Drawing {
        sheet: ObjectId,
        part: String,
    },
}

pub struct SheetRange<'a> {
    package: &'a Package,
    snapshot: Snapshot,
    target: FileFormat,
    ranges: Vec<CellRange>,
    options: SheetRangeOptions,
    widened: bool,
    stale: BTreeSet<CellAddress>,
    graphics: Vec<Graphic>,
    dependencies: Vec<SheetDependency>,
    accepted: Vec<SheetDependency>,
    omitted: Vec<SheetOmission>,
    differences: Vec<ConversionDifference>,
}

impl Package {
    /// Cell positions stay the same in the copy.
    pub fn plan_sheet_range(
        &self,
        snapshot: &Snapshot,
        ranges: &[CellRange],
        target: FileFormat,
        options: SheetRangeOptions,
    ) -> Result<SheetRange<'_>> {
        if self.input.app() != DocumentApp::Table || target.app() != DocumentApp::Table {
            return Err(Error::Unsupported);
        }
        self.check_output(snapshot)?;
        if self.protection.as_ref().is_some_and(|p| !p.allows(target)) {
            return Err(Error::ProtectionRequired);
        }
        let model = snapshot.model();
        let mut stale: BTreeSet<_> = snapshot
            .pending_formulas()
            .chain(model.stale_formula_cells())
            .collect();
        if self.imported.is_none() && snapshot.content_id() != self.base.content_id() {
            stale.extend(eoc_table::calculation::stale_caches(
                self.base.model(),
                snapshot,
            )?);
        }
        settings::stale_members(snapshot, &mut stale)?;
        let mut differences = Vec::new();
        inspect::check(
            self,
            &mut differences,
            matches!(target, FileFormat::Ods(_)),
            None,
        )?;
        settings::plan(model, target, &mut differences)?;
        let mut plan = SheetRange {
            package: self,
            snapshot: snapshot.clone(),
            target,
            ranges: Vec::new(),
            options,
            widened: false,
            stale,
            graphics: graphics::read(self)?,
            dependencies: Vec::new(),
            accepted: Vec::new(),
            omitted: Vec::new(),
            differences,
        };
        let mut scope = plan.scope();
        for &range in ranges {
            if !range.fits(scope::sheet(model, range.table)?) {
                return Err(Error::InvalidRange);
            }
            let visible = model
                .sheet(range.table)
                .is_some_and(|s| s.visibility == SheetVisibility::Visible);
            if visible || options.hidden {
                scope.add(range)?;
            }
        }
        let areas = std::mem::take(&mut scope.areas);
        drop(scope);
        if areas.is_empty() {
            return Err(Error::InvalidRange);
        }
        plan.ranges = areas;
        plan.analyse()?;
        plan.report("sheet_range_plan");
        Ok(plan)
    }
}

impl SheetRange<'_> {
    pub fn ranges(&self) -> &[CellRange] {
        &self.ranges
    }
    /// Links from the selection to anything else. The live copy is refused while any remain.
    pub fn dependencies(&self) -> &[SheetDependency] {
        &self.dependencies
    }
    /// Additional data written because the selection was widened.
    pub fn accepted(&self) -> &[SheetDependency] {
        &self.accepted
    }
    pub fn omitted(&self) -> &[SheetOmission] {
        &self.omitted
    }
    /// Source markup that a rebuilt workbook does not carry.
    pub fn differences(&self) -> &[ConversionDifference] {
        &self.differences
    }
    pub fn options(&self) -> SheetRangeOptions {
        self.options
    }
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn target(&self) -> FileFormat {
        self.target
    }

    fn report(&self, stage: &str) {
        eprintln!(
            "stage={stage} revision={} target={:?} ranges={} dependencies={} omitted={}",
            self.snapshot.version().revision,
            self.target,
            self.ranges.len(),
            self.dependencies.len(),
            self.omitted.len()
        );
    }

    fn scope(&self) -> Scope<'_> {
        let mut scope = Scope::new(
            &self.snapshot,
            &self.stale,
            matches!(self.target, FileFormat::Ods(_)),
            self.options.hidden,
            self.widened,
        );
        scope.areas.clone_from(&self.ranges);
        scope
    }

    fn cells(scope: &Scope<'_>, area: CellRange, out: &mut Vec<SheetDependency>) -> Result<()> {
        let model = scope.model;
        let system = model.calculation_settings().date_system;
        let table = scope::sheet(model, area.table)?;
        for ((row, column), cell) in table.cells_in(rows(area), columns(area)) {
            if scope.dropped(table, row, column) {
                continue;
            }
            let at = CellAddress {
                table: area.table,
                row,
                column,
            };
            let mut kinds = Vec::new();
            if let Some(source) = table.formula(row, column)
                && table.formula_kind(row, column) != Some(&FormulaKind::DataTable)
            {
                scope.formula(at, source, (1, 1), &mut BTreeSet::new(), &mut kinds)?;
            }
            if let Some(code) = table.number_format(row, column)
                && let Some(value) = build::stored(scope, table, at)
                && super::data::veiled(system, &value, code)
            {
                kinds.push(SheetDependencyKind::MaskedValue);
            }
            out.extend(kinds.into_iter().map(|kind| SheetDependency {
                location: single(at),
                kind,
            }));
            let merged = scope::area(
                area.table,
                row..row + cell.row_span,
                column..column + cell.column_span,
            );
            if !scope.outside(merged).is_empty() {
                out.push(SheetDependency {
                    location: merged,
                    kind: SheetDependencyKind::MergedCells,
                });
            }
        }
        Ok(())
    }

    fn analyse(&mut self) -> Result<()> {
        let mut found = Vec::new();
        let mut omitted = Vec::new();
        let scope = self.scope();
        for &area in &self.ranges {
            Self::cells(&scope, area, &mut found)?;
        }
        for &id in scope.model.order() {
            if !scope.includes(id) {
                omitted.push(SheetOmission::Sheet(id));
                continue;
            }
            self.sheet_links(&scope, id, &mut found, &mut omitted)?;
        }
        for issue in scope.model.diagnostics() {
            use DiagnosticKind::*;
            if !matches!(
                issue.kind,
                BrokenLink | ExternalReference | UnsupportedObject | UnresolvedDependency
            ) {
                if issue.kind == UnknownLayoutOption
                    && let Some(id) = issue.location.object()
                    && scope.includes(id)
                {
                    omitted.push(SheetOmission::PrintLayout(id));
                }
                continue;
            }
            for &area in &scope.areas {
                let hit = match &issue.location {
                    Location::Cells(range) => common(*range, area),
                    Location::CellText { cell, .. } => common(single(*cell), area),
                    place => (place.object() == Some(area.table)).then_some(area),
                };
                if let Some(location) = hit {
                    found.push(SheetDependency {
                        location,
                        kind: SheetDependencyKind::OriginalMarkup(issue.kind),
                    });
                }
            }
        }
        let mut dependencies = Vec::new();
        let mut accepted = Vec::new();
        for item in found {
            if scope.accepts(&item.kind)? {
                accepted.push(item);
            } else {
                dependencies.push(item);
            }
        }
        let hidden = if self.options.comments {
            hidden_notes(scope.model, self.target, |cell| scope.keeps(cell))?
        } else {
            Vec::new()
        };
        drop(scope);
        self.differences
            .retain(|change| !matches!(change.subject, ConversionSubject::Note(_)));
        self.differences.extend(hidden);
        self.dependencies = dependencies;
        self.accepted = accepted;
        self.omitted = omitted;
        Ok(())
    }

    fn sheet_links(
        &self,
        scope: &Scope<'_>,
        id: ObjectId,
        found: &mut Vec<SheetDependency>,
        omitted: &mut Vec<SheetOmission>,
    ) -> Result<()> {
        use SheetDependencyKind::*;
        let table = scope::sheet(scope.model, id)?;
        let areas: Vec<_> = scope
            .areas
            .iter()
            .copied()
            .filter(|a| a.table == id)
            .collect();
        let touches = |range| areas.iter().any(|&a| common(a, range).is_some());
        let mut add = |location, kinds: Vec<SheetDependencyKind>| {
            found.extend(
                kinds
                    .into_iter()
                    .map(|kind| SheetDependency { location, kind }),
            );
        };
        for ((row, column), cell) in table.merged_cells() {
            let range = scope::area(
                id,
                row..row + cell.row_span,
                column..column + cell.column_span,
            );
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            if touches(range) && !touches(single(at)) {
                add(range, vec![MergedCells]);
            }
        }
        let regions = table
            .formula_regions()
            .iter()
            .filter(|g| !matches!(g.kind, FormulaKind::Shared { .. }))
            .map(|g| (g.range(id), &g.kind));
        let spills = scope
            .snapshot
            .spills()
            .filter(|(_, range)| range.table == id)
            .map(|(_, range)| (range, &FormulaKind::Dynamic));
        for (range, kind) in regions.chain(spills).filter(|(range, _)| touches(*range)) {
            let mut kinds = Vec::new();
            scope.region(range, kind, &mut kinds)?;
            add(range, kinds);
        }
        for item in table.structured_tables() {
            if touches(item.range(id)) {
                add(item.range(id), scope.structured(id, item)?);
            }
        }
        for pivot in table.pivots().iter().filter(|p| touches(p.output)) {
            if !scope.whole(pivot.output)? {
                add(pivot.output, vec![FormulaRegion]);
            }
            let lost = pivot.layout.lost.is_some();
            let source = (!lost).then_some(PivotCache(pivot.layout.source));
            add(pivot.output, source.into_iter().collect());
        }
        for rule in &table.annotations().rules {
            for part in areas.iter().filter_map(|&a| common(a, rule.range)) {
                add(part, scope.rule(rule, part)?.1);
            }
        }
        for spark in &table.annotations().sparklines {
            if scope.keeps(spark.anchor)? {
                add(single(spark.anchor), vec![Sparkline(spark.source)]);
            }
        }
        for item in self.graphics.iter().filter(|g| g.sheet == id) {
            let place = item.place.unwrap_or(areas[0]);
            if !touches(place) {
                omitted.push(SheetOmission::Drawing {
                    sheet: id,
                    part: item.part.clone(),
                });
                continue;
            }
            if !item.chart {
                add(place, vec![Drawing(item.part.clone())]);
                continue;
            }
            let mut kinds = Vec::new();
            let site = CellAddress {
                table: id,
                row: place.first_row,
                column: place.first_column,
            };
            for source in &item.sources {
                scope.formula(site, source, (1, 1), &mut BTreeSet::new(), &mut kinds)?;
            }
            let mut kinds: Vec<_> = kinds
                .into_iter()
                .map(|kind| match kind {
                    Input(range) => Chart {
                        part: item.part.clone(),
                        source: Some(range),
                    },
                    kind => kind,
                })
                .collect();
            if kinds.is_empty() {
                kinds.push(Chart {
                    part: item.part.clone(),
                    source: None,
                });
            }
            add(place, kinds);
        }
        for (at, key) in scope.model.cell_comments(id) {
            if !scope.keeps(at)? {
                continue;
            }
            if !self.options.comments {
                omitted.push(SheetOmission::Comment(at));
            } else if scope.model.cell_note_visible(key)?.is_none() {
                add(single(at), vec![ThreadedComment]);
            }
        }
        for filter in table.filters() {
            let range = scope::area(id, filter.rows.clone(), filter.columns.clone());
            if touches(range) && !build::keeps_filter(scope, id, filter)? {
                omitted.push(SheetOmission::Filter(range));
            }
        }
        let print = table.print_settings();
        let (titles, _) = build::titles(scope, id, print)?;
        if titles != (print.repeat_rows.clone(), print.repeat_columns.clone()) {
            omitted.push(SheetOmission::PrintTitles(id));
        }
        if let Some(grid) = table.grid()
            && !scope.hidden
        {
            for axis in [true, false] {
                let tracks = if axis { &grid.rows } else { &grid.columns };
                for part in areas.iter().flat_map(|&a| {
                    let span = if axis { rows(a) } else { columns(a) };
                    build::hidden(tracks, span)
                }) {
                    omitted.push(if axis {
                        SheetOmission::HiddenRows {
                            sheet: id,
                            rows: part,
                        }
                    } else {
                        SheetOmission::HiddenColumns {
                            sheet: id,
                            columns: part,
                        }
                    });
                }
            }
        }
        Ok(())
    }

    /// Adds every range the selection reads and accepts the data stored inside it.
    pub fn widen(&self) -> Result<Self> {
        let mut next = SheetRange {
            package: self.package,
            snapshot: self.snapshot.clone(),
            target: self.target,
            ranges: self.ranges.clone(),
            options: self.options,
            widened: true,
            stale: self.stale.clone(),
            graphics: self.graphics.clone(),
            dependencies: self.dependencies.clone(),
            accepted: Vec::new(),
            omitted: Vec::new(),
            differences: self.differences.clone(),
        };
        loop {
            let mut queue = std::mem::take(&mut next.dependencies);
            let mut scope = next.scope();
            let mut hidden = scope.hidden;
            let mut grown = false;
            while let Some(item) = queue.pop() {
                use SheetDependencyKind::*;
                let range = match item.kind {
                    Input(range)
                    | PivotCache(range)
                    | Sparkline(range)
                    | Chart {
                        source: Some(range),
                        ..
                    } => range,
                    FormulaRegion | StructuredArea | MergedCells => item.location,
                    _ => continue,
                };
                let Some(range) = clip(scope.model, range)? else {
                    continue;
                };
                let table = scope::sheet(scope.model, range.table)?;
                if !hidden
                    && (scope
                        .model
                        .sheet(range.table)
                        .is_some_and(|s| s.visibility != SheetVisibility::Visible)
                        || table
                            .occupied(rows(range), columns(range))
                            .any(|(r, c)| scope.dropped(table, r, c)))
                {
                    hidden = true;
                    scope.hidden = true;
                    grown = true;
                }
                for piece in scope.add(range)? {
                    grown = true;
                    Self::cells(&scope, piece, &mut queue)?;
                }
            }
            let areas = std::mem::take(&mut scope.areas);
            drop(scope);
            next.ranges = areas;
            next.options.hidden = hidden;
            next.analyse()?;
            if !grown {
                break;
            }
        }
        next.report("sheet_range_widen");
        Ok(next)
    }

    /// Writes a live workbook. Refused while the selection depends on anything else.
    pub fn encode(&self) -> Result<Vec<u8>> {
        if !self.dependencies.is_empty() {
            return Err(self.failed("sheet_range_encode", Error::Unrepresentable));
        }
        self.write(false)
            .map_err(|code| self.failed("sheet_range_encode", code))
    }

    /// Writes displayed results in place of everything listed in `dependencies`.
    pub fn encode_flattened(&self) -> Result<Vec<u8>> {
        self.write(true)
            .map_err(|code| self.failed("sheet_range_flatten", code))
    }

    fn failed(&self, stage: &str, code: Error) -> Error {
        eprintln!(
            "stage={stage} revision={} target={:?} ranges={} code={code:?}",
            self.snapshot.version().revision,
            self.target,
            self.ranges.len()
        );
        code
    }

    fn write(&self, flat: bool) -> Result<Vec<u8>> {
        let (model, tabs) = build::model(&self.scope(), self.options.comments, flat)?;
        let open = matches!(self.target, FileFormat::Ods(_));
        cells::check_groups(&model, open)?;
        let parts = match self.target {
            FileFormat::Xlsx(class) => sheet::convert::build(&model, class, &tabs, false)?,
            FileFormat::Ods(version) => odf::sheet::convert::build(&model, version, &tabs)?,
            _ => return Err(Error::Unsupported),
        };
        let bytes = parts.encode()?;
        let (package, document) = Package::open(&bytes)?;
        if package.input() != Input::Document(self.target)
            || !package.parts.comment().is_empty()
            || document.is_read_only()
        {
            return Err(Error::InvalidPackage);
        }
        let saved = document.snapshot()?;
        settings::verify(&model, saved.model(), self.target)?;
        cells::verify(&model, saved.model(), &package)?;
        if sheets::read(&package, saved.model())? != tabs {
            return Err(Error::Unrepresentable);
        }
        encryption::protect(self.package.protection.as_deref(), bytes)
    }
}

fn spans(items: impl Iterator<Item = Range<u32>>, within: &Range<u32>) -> Vec<Range<u32>> {
    items.filter_map(|r| overlap(&r, within)).collect()
}
