mod dependencies;
mod index;
mod memory;
mod parallel;
pub use parallel::BlockStats;
mod round;
mod scenario;
mod schedule;
pub use dependencies::{Expansion, stale_caches};
pub use scenario::DataTable;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use eoc_model::memory::Charge;
use eoc_model::{
    CalculatedValue as Value, CellAddress as Address, CellKind, CellRange, Document, FormulaKind,
    Model, ModelError, Snapshot, Version,
};

use crate::eval::{self, Context};
use crate::format::Locale;
use crate::formula::{self, ExpressionKind, Formula, FormulaError};
use crate::workbook::table;
use index::Index;
use round::Round;

pub use eoc_model::CalculationMode as Mode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Edit,
    /// Use the workbook's own calculation mode and recalculate-before-save setting.
    Save,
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
    Thread(std::io::ErrorKind),
    ThreadPanicked,
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        match value {
            ModelError::Cancelled => Self::Cancelled,
            other => Self::Model(other),
        }
    }
}

pub struct Report {
    pub snapshot: Snapshot,
    pub evaluated: BTreeSet<Address>,
    pub failures: BTreeMap<Address, Failure>,
    pub cycles: Vec<Cycle>,
    pub rebuilt: bool,
    pub scans: crate::eval::ScanStats,
    pub blocks: BlockStats,
    pub expanded: BTreeMap<Expansion, usize>,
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
    pub parallelism: Option<std::num::NonZeroUsize>,
    pub iteration: Option<Iteration>,
    pub locale_override: Option<Locale>,
    locale: Locale,
    previous_iteration: Option<Iteration>,
    previous: Option<Snapshot>,
    expanded: BTreeMap<Expansion, usize>,
    scenario_document: Option<eoc_model::DocumentId>,
    temporary_tables: BTreeSet<Address>,
    scenarios: BTreeMap<Address, CellRange>,
    formulas: BTreeMap<Address, Result<Formula, FormulaError>>,
    fill_buffer: String,
    parsed: usize,
    reused: usize,
    // Parsed programs, each counted once.
    trees: usize,
    room: Charge,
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

pub(crate) fn preview(
    snapshot: &Snapshot,
    range: CellRange,
    context: &Context,
) -> Result<BTreeMap<Address, Value>, Error> {
    let cancel = AtomicBool::new(false);
    let mut engine = Calculator::default();
    let command = Command::Range(range);
    engine.sync(snapshot, command, &cancel, eval::locale(snapshot.model())?)?;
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
        self.previous = None;
        Ok(())
    }

    /// The document version described by the current dependency index.
    pub fn version(&self) -> Option<Version> {
        self.previous.as_ref().map(Snapshot::version)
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
        let locale = match self.locale_override {
            Some(value) => value,
            None => eval::locale(snapshot.model())?,
        };
        let calculation = doc.begin_calculation(expected)?;
        self.parsed = 0;
        self.reused = 0;
        let rebuilt = self
            .sync(&snapshot, command, cancel, locale)
            .and_then(|rebuilt| self.settle(&snapshot).map(|()| rebuilt))
            .inspect_err(|error| {
                if matches!(error, Error::Model(ModelError::Memory(_))) {
                    self.release();
                }
            })?;
        let mode = self.mode(&snapshot, command);
        let manual_save = command == Command::Save && mode == Mode::Manual;
        if rebuilt && manual_save {
            // Switching workbooks rebuilds the index but does not expire confirmed manual results.
            self.dirty
                .retain(|&at| snapshot.confirmed_result(at).is_none());
        }
        let retained_manual = rebuilt && manual_save && self.dirty.len() < self.formulas.len();
        let unchanged_cache = manual_save
            && !self.dirty.is_empty()
            && snapshot.pending_formulas().next().is_none()
            && snapshot.model().stale_formula_cells().next().is_none()
            && self.dirty.iter().all(|&at| {
                !cancel.load(Ordering::Relaxed)
                    && snapshot.calculation_state(at) == eoc_model::CalculationState::FileCache
            })
            && !doc.needs_write(&snapshot)?;
        // A fresh calculator has no record of the paths taken by the table's trial inputs.
        let confirmed_tables = rebuilt
            && command == Command::Save
            && mode == Mode::AutomaticExceptTables
            && !snapshot.model().calculation_settings().force_full_calc
            && !self.scenarios.is_empty()
            && self.volatile.is_subset(&self.tables)
            && self.locale_override.is_none()
            && self.iteration.is_none()
            && snapshot.pending_formulas().next().is_none()
            && self.formulas.keys().all(|&at| {
                !cancel.load(Ordering::Relaxed) && snapshot.confirmed_result(at).is_some()
            })
            && self
                .scenarios
                .iter()
                .all(|(&at, &area)| snapshot.spill(at) == Some(area));
        let preserve = unchanged_cache || confirmed_tables;
        if cancel.load(Ordering::Acquire) {
            return Err(Error::Cancelled);
        }
        let round = Round::new(&snapshot, &context, command, cancel);
        let result = if preserve {
            self.dirty.clear();
            round.finish(self, doc.checked_snapshot(expected)?)
        } else {
            let roots = self.plan(command, &snapshot);
            round.run(self, doc, calculation, roots).inspect_err(|e| {
                eprintln!("stage=calculate revision={} error={e:?}", expected.revision)
            })?
        };
        // A later calculation still needs the actual dependency paths for retained results.
        self.previous = (!preserve && !retained_manual).then(|| result.snapshot.clone());
        eprintln!(
            "stage=calculate revision={} round={} rebuilt={rebuilt} evaluated={} failed={} pending={} cycles={} parsed={} reused={} blocks={:?} expanded={:?}",
            expected.revision,
            result.snapshot.version().calculation,
            result.evaluated.len(),
            result.failures.len(),
            self.dirty.len(),
            result.cycles.len(),
            self.parsed,
            self.reused,
            result.blocks,
            result.expanded
        );
        self.trim(&snapshot);
        Ok(Report { rebuilt, ..result })
    }

    fn adjacent_formula(&mut self, cell: Address, source: &str) -> Option<Formula> {
        let near = [
            cell.row.checked_sub(1).map(|row| Address { row, ..cell }),
            cell.column
                .checked_sub(1)
                .map(|column| Address { column, ..cell }),
            Some(Address {
                row: cell.row + 1,
                ..cell
            }),
            Some(Address {
                column: cell.column + 1,
                ..cell
            }),
        ];
        for neighbor in near.into_iter().flatten() {
            if let Some(Ok(code)) = self.formulas.get(&neighbor)
                && !self.volatile.contains(&neighbor)
                && let Some(copy) = code.filled(
                    source,
                    i64::from(cell.row) - i64::from(neighbor.row),
                    i64::from(cell.column) - i64::from(neighbor.column),
                    &mut self.fill_buffer,
                )
            {
                return Some(copy);
            }
        }
        None
    }

    fn install(&mut self, model: &Model, cell: Address, source: &str) {
        let binding = self.bind(model, cell, source);
        self.index.set(cell, binding.areas);
    }

    fn bind<'m>(
        &mut self,
        model: &'m Model,
        cell: Address,
        source: &str,
    ) -> dependencies::Binding<'m> {
        let parsed = if let Some(code) = self.adjacent_formula(cell, source) {
            self.reused += 1;
            Ok(code)
        } else {
            self.parsed += 1;
            formula::parse(source)
        };
        if self.scenarios.contains_key(&cell) && !self.temporary_tables.contains(&cell) {
            self.tables.insert(cell);
            self.volatile.insert(cell);
        }
        let binding = if let Ok(formula) = &parsed {
            if eval::volatile(formula, cell, model) {
                self.volatile.insert(cell);
            }
            if matches!(&formula.nodes()[formula.root()].kind,ExpressionKind::Call{name,..} if name.eq_ignore_ascii_case("TABLE"))
            {
                self.tables.insert(cell);
                self.volatile.insert(cell);
            }
            dependencies::Binding::read(model, cell, formula)
        } else {
            dependencies::Binding::default()
        };
        self.trees += parsed.as_ref().map_or(0, Formula::own_bytes);
        let old = self.formulas.insert(cell, parsed);
        self.trees -= old.and_then(|f| f.ok()).map_or(0, |f| f.own_bytes());
        self.dirty.insert(cell);
        binding
    }

    fn sync(
        &mut self,
        snapshot: &Snapshot,
        command: Command,
        cancel: &AtomicBool,
        locale: Locale,
    ) -> Result<bool, Error> {
        let current = snapshot.version();
        let previous = self.previous.take();
        self.expanded.clear();
        if self
            .scenario_document
            .is_some_and(|id| id != current.document)
        {
            self.scenario_document = None;
            self.temporary_tables.clear();
            self.scenarios.clear();
        }
        let model = snapshot.model();
        let mut expansion = None;
        let mut rebuild = true;
        if let Some(prior) = previous.as_ref()
            && prior.version().document == current.document
            && command != Command::Rebuild
        {
            expansion = if self.locale != locale || self.previous_iteration != self.iteration {
                Some(Expansion::CalculationSettings)
            } else if prior.version() == current {
                return Ok(false);
            } else {
                self.refresh(prior, snapshot, cancel)?
            };
            rebuild = expansion.is_some();
        }
        if rebuild {
            self.scenarios
                .retain(|at, _| self.temporary_tables.contains(at));
            self.reset();
            self.locale = locale;
            self.previous_iteration = self.iteration;
            for &id in model
                .order()
                .iter()
                .filter(|&&id| model.sheet(id).is_some())
            {
                let sheet = table(model, id)?;
                self.restore_scenarios(id, sheet, cancel)?;
            }
            for &cell in model.calculation_chain() {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                if let Some(source) = table(model, cell.table)?.formula(cell.row, cell.column) {
                    self.install(model, cell, source);
                    self.settle_block(snapshot)?;
                }
            }
            for &id in model
                .order()
                .iter()
                .filter(|&&id| model.sheet(id).is_some())
            {
                let sheet = table(model, id)?;
                for (row, column) in sheet.indexed_cells(CellKind::Formula) {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Error::Cancelled);
                    }
                    let cell = Address {
                        table: id,
                        row,
                        column,
                    };
                    if self.formulas.contains_key(&cell) {
                        continue;
                    }
                    self.install(
                        model,
                        cell,
                        sheet
                            .formula(row, column)
                            .ok_or(ModelError::InvalidCell(cell))?,
                    );
                    self.settle_block(snapshot)?;
                }
            }
            if let Some(reason) = expansion {
                self.expanded.insert(reason, self.formulas.len());
            }
        }
        self.scenarios.retain(|cell, _| self.tables.contains(cell));
        self.temporary_tables
            .retain(|at| self.scenarios.contains_key(at));
        for (anchor, range) in snapshot.spills() {
            if self.spills.insert(anchor, range) != Some(range) {
                self.owners
                    .extend(members(range).skip(1).map(|c| (c, anchor)));
            }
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
                self.index.users_in(span, &mut todo);
            }
        }
        seen
    }

    fn mode(&self, snapshot: &Snapshot, command: Command) -> Mode {
        let settings = snapshot.model().calculation_settings();
        match command {
            Command::Edit => self.mode_override.unwrap_or(settings.mode),
            Command::Save if !settings.calc_on_save => settings.mode,
            _ => Mode::Automatic,
        }
    }

    fn plan(&mut self, command: Command, snapshot: &Snapshot) -> BTreeSet<Address> {
        let mode = self.mode(snapshot, command);
        match command {
            Command::Edit | Command::Save if mode == Mode::Manual => BTreeSet::new(),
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
            Command::Edit | Command::Save | Command::Recalculate => {
                if snapshot.model().calculation_settings().force_full_calc {
                    self.dirty.extend(self.formulas.keys().copied());
                } else if command == Command::Save && mode == Mode::AutomaticExceptTables {
                    // Volatile precedents can still invalidate a table through its actual trial paths.
                    self.invalidate(self.volatile.difference(&self.tables).copied().collect());
                } else {
                    self.invalidate(self.volatile.clone());
                }
                if mode == Mode::AutomaticExceptTables {
                    self.dirty.difference(&self.tables).copied().collect()
                } else {
                    self.dirty.clone()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
