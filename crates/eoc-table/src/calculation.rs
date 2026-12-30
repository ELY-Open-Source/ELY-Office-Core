mod index;
mod round;
mod scenario;
mod schedule;
pub use scenario::DataTable;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use eoc_model::{
    CalculatedValue as Value, CellAddress as Address, CellKind, CellRange, Document, FormulaKind,
    Model, ModelError, Snapshot, Version,
};

use crate::eval::{self, Context};
use crate::formula::{self, ExpressionKind, Formula, FormulaError};
use crate::workbook::table;
use index::Index;
use round::Round;

pub use eoc_model::CalculationMode as Mode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Edit,
    Recalculate,
    Range(CellRange),
    Full,
    Rebuild,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Iteration {
    pub max_iterations: u32,
    pub max_change: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Disabled,
    Converged,
    Limit,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cycle {
    pub members: Vec<Address>,
    pub stop: Stop,
    pub iterations: u32,
    pub change: Option<f64>,
    pub estimates: BTreeMap<Address, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Syntax(FormulaError),
    Unsupported(String),
    Dependency(Address),
    Cycle(Stop),
    Limit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Model(ModelError),
    InvalidSettings,
    Cancelled,
    UnstableSpill,
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        Self::Model(value)
    }
}

pub struct Report {
    pub snapshot: Snapshot,
    pub evaluated: BTreeSet<Address>,
    pub failures: BTreeMap<Address, Failure>,
    pub cycles: Vec<Cycle>,
    pub rebuilt: bool,
}

fn contains(range: CellRange, at: Address) -> bool {
    range.table == at.table
        && at.row.wrapping_sub(range.first_row) < range.row_count
        && at.column.wrapping_sub(range.first_column) < range.column_count
}

pub(crate) fn overlaps(a: CellRange, b: CellRange) -> bool {
    a.table == b.table
        && a.first_row < b.first_row + b.row_count
        && b.first_row < a.first_row + a.row_count
        && a.first_column < b.first_column + b.column_count
        && b.first_column < a.first_column + a.column_count
}

fn origin(region: CellRange) -> Address {
    Address {
        table: region.table,
        row: region.first_row,
        column: region.first_column,
    }
}

fn members(region: CellRange) -> impl Iterator<Item = Address> {
    (0..region.row_count).flat_map(move |r| {
        (0..region.column_count).map(move |c| Address {
            table: region.table,
            row: region.first_row + r,
            column: region.first_column + c,
        })
    })
}

#[derive(Default)]
pub struct Calculator {
    pub mode_override: Option<Mode>,
    pub iteration: Option<Iteration>,
    version: Option<Version>,
    scenario_document: Option<eoc_model::DocumentId>,
    temporary_tables: BTreeSet<Address>,
    scenarios: BTreeMap<Address, CellRange>,
    formulas: BTreeMap<Address, Result<Formula, FormulaError>>,
    index: Index,
    dirty: BTreeSet<Address>,
    volatile: BTreeSet<Address>,
    tables: BTreeSet<Address>,
    spills: BTreeMap<Address, CellRange>,
    owners: BTreeMap<Address, Address>,
}

fn group_anchor(model: &Model, at: Address) -> Result<Option<Address>, ModelError> {
    let sheet = table(model, at.table)?;
    Ok(sheet
        .formula_region(at.row, at.column)
        .filter(|r| r.fixed() || r.kind == FormulaKind::Dynamic)
        .map(|r| origin(r.range(at.table))))
}

// A reference to an uncached result member still depends on its generating formula.
fn index_group_inputs(model: &Model, index: &mut Index, at: Address) -> Result<(), ModelError> {
    let mut anchors = BTreeSet::new();
    for &area in index.inputs(at) {
        let start = origin(area);
        if area.row_count == 1 && area.column_count == 1 {
            if let Some(owner) = group_anchor(model, start)?
                && owner != start
            {
                anchors.insert(owner);
            }
            continue;
        }
        let sheet = table(model, area.table)?;
        for region in sheet
            .formula_regions()
            .iter()
            .take_while(|r| r.rows.start < area.first_row + area.row_count)
            .filter(|r| r.fixed() || r.kind == FormulaKind::Dynamic)
        {
            let output = region.range(area.table);
            if overlaps(output, area) && !contains(area, origin(output)) {
                anchors.insert(origin(output));
            }
        }
    }
    if !anchors.is_empty() {
        let mut inputs = index.inputs(at).to_vec();
        inputs.extend(anchors.into_iter().map(scenario::single));
        index.set(at, inputs);
    }
    Ok(())
}

pub fn stale_caches(before: &Model, snapshot: &Snapshot) -> Result<BTreeSet<Address>, ModelError> {
    let model = snapshot.model();
    let mut cached = BTreeSet::new();
    let mut owners = BTreeMap::new();
    for at in model.cached_formula_cells() {
        if model.sheet(at.table).is_none() || snapshot.confirmed_result(at).is_some() {
            continue;
        }
        if table(model, at.table)?.formula(at.row, at.column).is_none() {
            let Some(owner) = group_anchor(model, at)? else {
                continue;
            };
            owners.insert(at, owner);
        }
        cached.insert(at);
    }
    if cached.is_empty() {
        return Ok(cached);
    }
    let old = before.calculation_settings();
    let settings = model.calculation_settings();
    if old.date_system != settings.date_system
        || old.full_precision != settings.full_precision
        || old.iterate != settings.iterate
        || settings.iterate
            && (old.iterate_count != settings.iterate_count
                || old.iterate_delta != settings.iterate_delta)
    {
        return Ok(cached);
    }
    let changes = eoc_model::ChangeSet::between(before, model);
    let structural = changes.workbook
        || changes.inserted.iter().any(|id| model.sheet(*id).is_some())
        || changes.removed.iter().any(|id| before.sheet(*id).is_some())
        || !changes.reordered.is_empty();
    let external = !changes.external.is_empty();
    let mut changed = Vec::new();
    let mut affected = BTreeSet::new();
    for cell in changes.cells {
        if before.sheet(cell.table).is_none() || model.sheet(cell.table).is_none() {
            continue;
        }
        let previous = table(before, cell.table)?;
        let sheet = table(model, cell.table)?;
        if !settings.full_precision
            && previous.number_format(cell.row, cell.column)
                != sheet.number_format(cell.row, cell.column)
        {
            affected.insert(cell);
        }
        if !previous.same_value(sheet, cell.row, cell.column) || affected.contains(&cell) {
            if let Some(anchor) = group_anchor(model, cell)? {
                affected.insert(anchor);
            }
            changed.push(cell);
        }
    }
    if changed.is_empty() && !structural && !external {
        return Ok(BTreeSet::new());
    }
    let mut graph = Calculator::default();
    for &id in model
        .order()
        .iter()
        .filter(|&&id| model.sheet(id).is_some())
    {
        let sheet = table(model, id)?;
        for (row, column) in sheet.indexed_cells(CellKind::Formula) {
            let cell = Address {
                table: id,
                row,
                column,
            };
            graph.install(
                model,
                cell,
                sheet
                    .formula(row, column)
                    .ok_or(ModelError::InvalidCell(cell))?,
            );
            index_group_inputs(model, &mut graph.index, cell)?;
            let unbound = match &graph.formulas[&cell] {
                Err(_) => true,
                Ok(tree) => tree.references().iter().any(|r| {
                    structural
                        || r.workbook.is_some() && external
                        || !matches!(r.target, formula::Target::Cells { .. })
                }),
            };
            if unbound || graph.volatile.contains(&cell) {
                affected.insert(cell);
            }
        }
    }
    for cell in changed {
        graph.index.users(cell, &mut affected);
    }
    let expired = graph.invalidate(affected);
    cached.retain(|cell| expired.contains(owners.get(cell).unwrap_or(cell)));
    Ok(cached)
}

pub(crate) fn preview(
    snapshot: &Snapshot,
    range: CellRange,
    context: &Context,
) -> Result<BTreeMap<Address, Value>, Error> {
    let cancel = AtomicBool::new(false);
    let mut engine = Calculator::default();
    let command = Command::Range(range);
    engine.sync(snapshot, command, &cancel)?;
    let roots = engine.plan(command, snapshot);
    let mut round = Round::new(snapshot, context, command, &cancel);
    round.evaluate_roots(&mut engine, roots)?;
    if let Some((&at, _)) = round.failures.first_key_value() {
        return Err(ModelError::UnconfirmedCell(at).into());
    }
    round.updates.retain(|&at, _| contains(range, at));
    Ok(round.updates)
}

impl Calculator {
    /// Register a temporary result rectangle for an ordinary TABLE formula. Use DataTable::insert to persist it.
    pub fn register_table(&mut self, snapshot: &Snapshot, spec: DataTable) -> Result<(), Error> {
        spec.validate(snapshot.model())?;
        let area = spec.results;
        let anchor = origin(area);
        let sheet = table(snapshot.model(), area.table)?;
        if let Some(region) = sheet
            .formula_regions()
            .iter()
            .find(|r| overlaps(area, r.range(area.table)))
        {
            return if region.kind == FormulaKind::DataTable && region.range(area.table) == area {
                Ok(())
            } else {
                Err(Error::InvalidSettings)
            };
        }
        let id = snapshot.version().document;
        if self.scenario_document != Some(id) {
            self.scenarios.clear();
            self.temporary_tables.clear();
            self.scenario_document = Some(id);
        }
        if self
            .temporary_tables
            .iter()
            .any(|at| *at != anchor && overlaps(self.scenarios[at], area))
        {
            return Err(Error::InvalidSettings);
        }
        self.temporary_tables.insert(anchor);
        self.scenarios.insert(anchor, area);
        self.version = None;
        Ok(())
    }

    pub fn dependencies(&self, cell: Address) -> &[CellRange] {
        self.index.inputs(cell)
    }

    pub fn dependents(&self, cell: Address) -> BTreeSet<Address> {
        let mut users = BTreeSet::new();
        self.index.users(cell, &mut users);
        users
    }

    pub fn pending(&self) -> &BTreeSet<Address> {
        &self.dirty
    }

    pub fn calculate(
        &mut self,
        doc: &Document,
        expected: Version,
        command: Command,
        context: Context,
    ) -> Result<Report, Error> {
        self.calculate_until(doc, expected, command, context, &AtomicBool::new(false))
    }

    pub fn calculate_until(
        &mut self,
        doc: &Document,
        expected: Version,
        command: Command,
        context: Context,
        cancel: &AtomicBool,
    ) -> Result<Report, Error> {
        if context.cell_limit == 0
            || !context.now.is_finite()
            || self.iteration.is_some_and(|i| {
                i.max_iterations == 0 || !i.max_change.is_finite() || i.max_change < 0.0
            })
        {
            return Err(Error::InvalidSettings);
        }
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        let snapshot = doc.checked_snapshot(expected)?;
        if let Command::Range(range) = command
            && !range.fits(table(snapshot.model(), range.table)?)
        {
            return Err(ModelError::InvalidLocation.into());
        }
        let calculation = doc.begin_calculation(expected)?;
        let rebuilt = self.sync(&snapshot, command, cancel)?;
        self.version = None;
        let roots = self.plan(command, &snapshot);
        let result = Round::new(&snapshot, &context, command, cancel)
            .run(self, doc, calculation, roots)
            .inspect_err(|e| {
                eprintln!("stage=calculate revision={} error={e:?}", expected.revision)
            })?;
        self.version = Some(result.snapshot.version());
        eprintln!(
            "stage=calculate revision={} round={} rebuilt={rebuilt} evaluated={} failed={} pending={} cycles={}",
            expected.revision,
            result.snapshot.version().calculation,
            result.evaluated.len(),
            result.failures.len(),
            self.dirty.len(),
            result.cycles.len()
        );
        Ok(Report { rebuilt, ..result })
    }

    fn install(&mut self, model: &Model, cell: Address, source: &str) {
        let parsed = formula::parse(source);
        if self.scenarios.contains_key(&cell) && !self.temporary_tables.contains(&cell) {
            self.tables.insert(cell);
            self.volatile.insert(cell);
        }
        if let Ok(formula) = &parsed {
            if eval::volatile(formula, cell, model) {
                self.volatile.insert(cell);
            }
            if matches!(&formula.nodes()[formula.root()].kind,ExpressionKind::Call{name,..} if name.eq_ignore_ascii_case("TABLE"))
            {
                self.tables.insert(cell);
                self.volatile.insert(cell);
            }
            let mut ranges = Vec::new();
            for reference in formula.references() {
                if reference.workbook.is_some() {
                    continue;
                }
                if reference.end_sheet.is_some() {
                    let sheets: Vec<_> = model
                        .order()
                        .iter()
                        .filter_map(|&id| model.sheet(id).map(|s| (id, s.name.as_str())))
                        .collect();
                    if let Ok(items) = reference.jump(cell.table, &sheets) {
                        ranges.extend(items);
                    }
                } else if let Some(id) = reference
                    .sheet
                    .as_deref()
                    .map_or(Some(cell.table), |name| model.sheet_by_name(name))
                    && let Some(range) = reference.range(id)
                {
                    ranges.push(range);
                }
            }
            self.index.set(cell, ranges);
        }
        self.formulas.insert(cell, parsed);
        self.dirty.insert(cell);
    }

    fn sync(
        &mut self,
        snapshot: &Snapshot,
        command: Command,
        cancel: &AtomicBool,
    ) -> Result<bool, Error> {
        let current = snapshot.version();
        let prior = self.version.take();
        if self
            .scenario_document
            .is_some_and(|id| id != current.document)
        {
            self.scenario_document = None;
            self.temporary_tables.clear();
            self.scenarios.clear();
        }
        if prior == Some(current) && command != Command::Rebuild {
            return Ok(false);
        }
        let model = snapshot.model();
        let changes = snapshot.changes();
        let rebuild = command == Command::Rebuild
            || prior != Some(snapshot.previous_version())
            || prior.is_none_or(|v| {
                v.external != current.external || v.calculation != current.calculation
            })
            || changes.workbook
            || !changes.reordered.is_empty()
            || !changes.removed.is_empty()
            || !changes.inserted.is_empty()
            || changes.updated.iter().any(|id| {
                model.sheet(*id).is_some()
                    && changes.invalidated.contains(id)
                    && !changes.cells.iter().any(|c| c.table == *id)
            });
        if rebuild {
            self.scenarios
                .retain(|at, _| self.temporary_tables.contains(at));
            *self = Self {
                mode_override: self.mode_override,
                iteration: self.iteration,
                scenario_document: self.scenario_document,
                temporary_tables: std::mem::take(&mut self.temporary_tables),
                scenarios: std::mem::take(&mut self.scenarios),
                ..Self::default()
            };
            for &id in model
                .order()
                .iter()
                .filter(|&&id| model.sheet(id).is_some())
            {
                let sheet = table(model, id)?;
                self.restore_scenarios(id, sheet, cancel)?;
                for (row, column) in sheet.indexed_cells(CellKind::Formula) {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Error::Cancelled);
                    }
                    let cell = Address {
                        table: id,
                        row,
                        column,
                    };
                    self.install(
                        model,
                        cell,
                        sheet
                            .formula(row, column)
                            .ok_or(ModelError::InvalidCell(cell))?,
                    );
                }
            }
        } else {
            let mut affected = BTreeSet::new();
            for &cell in &changes.cells {
                if model.sheet(cell.table).is_none() {
                    continue;
                }
                if let Some(&owner) = self.owners.get(&cell) {
                    affected.insert(owner);
                }
                self.index.users(cell, &mut affected);
                if self.formulas.remove(&cell).is_some() {
                    self.index.clear(cell);
                    self.volatile.remove(&cell);
                    self.tables.remove(&cell);
                    self.dirty.remove(&cell);
                }
                if let Some(source) = table(model, cell.table)?.formula(cell.row, cell.column) {
                    self.install(model, cell, source);
                    affected.insert(cell);
                }
            }
            self.invalidate(affected);
        }
        self.scenarios.retain(|cell, _| self.tables.contains(cell));
        self.temporary_tables
            .retain(|at| self.scenarios.contains_key(at));
        self.spills.clear();
        self.owners.clear();
        for (anchor, range) in snapshot.spills() {
            self.spills.insert(anchor, range);
            self.owners
                .extend(members(range).skip(1).map(|c| (c, anchor)));
        }
        Ok(rebuild)
    }

    fn invalidate(&mut self, mut todo: BTreeSet<Address>) -> BTreeSet<Address> {
        let mut seen = BTreeSet::new();
        while let Some(at) = todo.pop_first() {
            if !self.formulas.contains_key(&at) || !seen.insert(at) {
                continue;
            }
            self.dirty.insert(at);
            self.index.users(at, &mut todo);
            if let Some(&span) = self.spills.get(&at) {
                for cell in members(span).skip(1) {
                    self.index.users(cell, &mut todo);
                }
            }
        }
        seen
    }

    fn mode(&self, snapshot: &Snapshot) -> Mode {
        self.mode_override
            .unwrap_or(snapshot.model().calculation_settings().mode)
    }

    fn plan(&mut self, command: Command, snapshot: &Snapshot) -> BTreeSet<Address> {
        let mode = self.mode(snapshot);
        match command {
            Command::Edit if mode == Mode::Manual => BTreeSet::new(),
            Command::Range(range) => {
                let start = origin(range);
                let end = Address {
                    row: start.row + range.row_count - 1,
                    column: start.column + range.column_count - 1,
                    ..start
                };
                let mut explicit: BTreeSet<_> = self
                    .formulas
                    .range(start..=end)
                    .filter_map(|(&at, _)| contains(range, at).then_some(at))
                    .collect();
                explicit.extend(
                    self.owners
                        .range(start..=end)
                        .filter_map(|(&at, &owner)| contains(range, at).then_some(owner)),
                );
                explicit.extend(
                    self.scenarios
                        .iter()
                        .filter_map(|(&at, &area)| overlaps(area, range).then_some(at)),
                );
                if let Ok(sheet) = table(snapshot.model(), range.table) {
                    explicit.extend(sheet.formula_regions().iter().filter_map(|region| {
                        let area = region.range(range.table);
                        (region.kind == FormulaKind::Array && overlaps(area, range))
                            .then_some(origin(area))
                    }));
                }
                self.invalidate(explicit.clone());
                explicit
            }
            Command::Full | Command::Rebuild => {
                self.dirty.extend(self.formulas.keys().copied());
                self.dirty.clone()
            }
            Command::Edit | Command::Recalculate => {
                if snapshot.model().calculation_settings().force_full_calc {
                    self.dirty.extend(self.formulas.keys().copied());
                } else {
                    self.invalidate(self.volatile.clone());
                }
                if command == Command::Edit && mode == Mode::AutomaticExceptTables {
                    self.dirty.difference(&self.tables).copied().collect()
                } else {
                    self.dirty.clone()
                }
            }
        }
    }
}
