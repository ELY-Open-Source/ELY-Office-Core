mod dependencies;
mod fill;
mod formulas;
mod index;
mod load;
mod memory;
mod parallel;
pub use parallel::BlockStats;
mod round;
mod scenario;
mod schedule;
pub use dependencies::{Expansion, stale_caches};
pub use scenario::DataTable;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eoc_model::memory::Charge;
use eoc_model::quota;
use eoc_model::{
    BLOCK_ROWS, CalculatedValue as Value, CellAddress as Address, CellKind, CellRange, CellSet,
    Document, FormulaKind, Model, ModelError, Snapshot, Version, tasks,
};

use crate::eval::{self, Context};
use crate::format::{CodePage, Locale};
use crate::formula::{self, ExpressionKind, Formula, FormulaError};
use crate::workbook::table;
use formulas::{Formulas, Strip};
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

impl From<tasks::Error> for Error {
    fn from(value: tasks::Error) -> Self {
        match value {
            tasks::Error::Thread(kind) => Self::Thread(kind),
            other => ModelError::from(other).into(),
        }
    }
}

impl From<tasks::SpreadError<Error>> for Error {
    fn from(value: tasks::SpreadError<Error>) -> Self {
        match value {
            tasks::SpreadError::Step(error) => error,
            tasks::SpreadError::Task(error) => error.into(),
            tasks::SpreadError::Panicked => Self::ThreadPanicked,
        }
    }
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
    /// Evaluations of single formulas, including those that stopped at an input without a result.
    pub attempts: usize,
    pub scans: crate::eval::ScanStats,
    pub blocks: BlockStats,
    pub expanded: BTreeMap<Expansion, usize>,
}

/// Cells per parallel block and per scheduler checkpoint.
const WIDTH: usize = 64;
/// Cells between two measurements of the task's time and memory.
const POLL: usize = 4096;

fn pause(cancel: &AtomicBool, step: usize) -> Result<(), Error> {
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Cancelled);
    }
    if step.is_multiple_of(WIDTH) {
        tasks::checkpoint()?;
    }
    if step.is_multiple_of(POLL) && quota::poll().is_err() {
        return Err(Error::Cancelled);
    }
    Ok(())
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
    /// Thread limit of one calculation, within the limit of the scheduler it runs on.
    pub parallelism: Option<std::num::NonZeroUsize>,
    /// Formulas one thread takes at a time, in whole strips for filled columns. None chooses it.
    pub block_size: Option<std::num::NonZeroUsize>,
    pub iteration: Option<Iteration>,
    pub locale_override: Option<Locale>,
    /// The code page of the host. None takes the one Windows uses for the language.
    pub code_page_override: Option<CodePage>,
    /// The file that the host opened. Without it, CELL cannot name the workbook.
    pub file: Option<Arc<eval::BookFile>>,
    /// Shows how many of the planned formulas have a result.
    pub watch: Option<Arc<tasks::Watch>>,
    region: eval::Region,
    previous_iteration: Option<Iteration>,
    previous: Option<Snapshot>,
    expanded: BTreeMap<Expansion, usize>,
    scenario_document: Option<eoc_model::DocumentId>,
    temporary_tables: BTreeSet<Address>,
    scenarios: BTreeMap<Address, CellRange>,
    formulas: Formulas,
    fill_buffer: String,
    parsed: usize,
    reused: usize,
    // Parsed programs, each counted once.
    trees: usize,
    room: Charge,
    index: Index,
    dirty: CellSet,
    volatile: CellSet,
    tables: CellSet,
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
    tasks::compute(None, || preview_on_slot(snapshot, range, context))?
}

fn preview_on_slot(
    snapshot: &Snapshot,
    range: CellRange,
    context: &Context,
) -> Result<BTreeMap<Address, Value>, Error> {
    let cancel = AtomicBool::new(false);
    let mut engine = Calculator::default();
    let command = Command::Range(range);
    engine.sync(
        snapshot,
        command,
        &cancel,
        eval::locale(snapshot.model())?.into(),
    )?;
    let roots = engine.plan(command, snapshot);
    let mut round = Round::new(snapshot, context, command, &cancel);
    round.evaluate_roots(&mut engine, roots)?;
    if let Some((&at, _)) = round.failures.first_key_value() {
        return Err(ModelError::UnconfirmedCell(at).into());
    }
    let values = round.updates.range(range);
    Ok(values.map(|(at, value)| (at, value.clone())).collect())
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

    pub fn dependencies(&self, cell: Address) -> Vec<CellRange> {
        self.inputs(cell).into_owned()
    }

    fn inputs(&self, cell: Address) -> Cow<'_, [CellRange]> {
        match self.formulas.areas(cell) {
            Some(areas) => Cow::Owned(areas),
            None => Cow::Borrowed(self.index.inputs(cell)),
        }
    }

    pub fn dependents(&self, cell: Address) -> BTreeSet<Address> {
        self.users([cell]).iter().collect()
    }

    /// Keeps what an evaluation read. A formula that reads anything else leaves its run.
    fn record_inputs(&mut self, at: Address, areas: Vec<CellRange>) {
        if self.formulas.record_areas(at, &areas) {
            return;
        }
        if self.formulas.single(at).is_none()
            && let Some(parsed) = self.formulas.remove(at)
        {
            self.formulas.insert(at, parsed);
        }
        self.index.set(at, areas);
    }

    fn users(&self, cells: impl IntoIterator<Item = Address>) -> CellSet {
        let mut users = CellSet::new();
        for cell in cells {
            self.index.users(cell, &mut users);
            self.formulas.dependents(Strip::of(cell), |s| {
                users.insert_rows(s.table, s.first_row, s.column, s.rows);
            });
        }
        users
    }

    fn users_in(&self, area: CellRange) -> CellSet {
        let mut users = CellSet::new();
        self.index.users_in(area, &mut users);
        for column in area.columns() {
            for first_row in (area.first_row / BLOCK_ROWS * BLOCK_ROWS..area.rows().end)
                .step_by(BLOCK_ROWS as usize)
            {
                let strip = Strip {
                    table: area.table,
                    column,
                    first_row,
                    rows: formulas::window(first_row, &area.rows()),
                };
                self.formulas.dependents(strip, |s| {
                    users.insert_rows(s.table, s.first_row, s.column, s.rows);
                });
            }
        }
        users
    }

    pub fn pending(&self) -> &CellSet {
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
        tasks::compute(self.parallelism, || {
            self.calculate_on_slot(doc, expected, command, context, cancel)
        })?
    }

    fn calculate_on_slot(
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
        let mut region = eval::Region::from(locale);
        if let Some(page) = self.code_page_override {
            region.page = page;
        }
        region.file.clone_from(&self.file);
        let calculation = doc.begin_calculation(expected)?;
        self.parsed = 0;
        self.reused = 0;
        let rebuilt = self
            .sync(&snapshot, command, cancel, region)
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
            self.dirty.subtract(snapshot.confirmed());
        }
        let retained_manual = rebuilt && manual_save && self.dirty.len() < self.formulas.len();
        let unchanged_cache = manual_save
            && !self.dirty.is_empty()
            && snapshot.pending().is_empty()
            && snapshot.model().stale_formula_cells().next().is_none()
            && self.dirty.iter().all(|at| {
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
            && self.volatile.common(&self.tables).len() == self.volatile.len()
            && self.locale_override.is_none()
            && self.code_page_override.is_none()
            && self.iteration.is_none()
            && snapshot.pending().is_empty()
            && self.formulas.cells().common(snapshot.confirmed()).len() == self.formulas.len()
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
            self.dirty = CellSet::new();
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
            if let Some(Ok(code)) = self.formulas.get(neighbor)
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

    fn install_parsed(
        &mut self,
        model: &Model,
        cell: Address,
        parsed: Result<Formula, FormulaError>,
    ) {
        let binding = self.bind(model, cell, parsed);
        self.index.set(cell, binding.areas);
    }

    fn parse(&mut self, cell: Address, source: &str) -> Result<Formula, FormulaError> {
        if let Some(code) = self.adjacent_formula(cell, source) {
            self.reused += 1;
            Ok(code)
        } else {
            self.parsed += 1;
            formula::parse(source)
        }
    }

    fn bind<'m>(
        &mut self,
        model: &'m Model,
        cell: Address,
        parsed: Result<Formula, FormulaError>,
    ) -> dependencies::Binding<'m> {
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
        region: eval::Region,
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
            expansion = if self.region != region || self.previous_iteration != self.iteration {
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
            self.region = region;
            self.previous_iteration = self.iteration;
            for &id in model
                .order()
                .iter()
                .filter(|&&id| model.sheet(id).is_some())
            {
                let sheet = table(model, id)?;
                self.restore_scenarios(id, sheet, cancel)?;
            }
            self.load(snapshot, None, cancel)?;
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

    /// Marks the formulas and everything that reads them. Runs pass whole strips on.
    fn invalidate(&mut self, todo: &CellSet) -> CellSet {
        let mut seen = CellSet::new();
        let mut stack = Vec::new();
        let mut reached = todo.common(self.formulas.cells());
        while !reached.is_empty() {
            for s in reached.strips() {
                let rows = seen.insert_rows(s.table, s.first_row, s.column, s.rows);
                if rows != 0 {
                    stack.push(Strip {
                        table: s.table,
                        column: s.column,
                        first_row: s.first_row,
                        rows,
                    });
                }
            }
            let mut fresh = Vec::new();
            while let Some(strip) = stack.pop() {
                fresh.push(strip);
                self.formulas.dependents(strip, |s| {
                    let rows = seen.insert_rows(s.table, s.first_row, s.column, s.rows);
                    if rows != 0 {
                        stack.push(Strip { rows, ..s });
                    }
                });
            }
            let mut users = CellSet::new();
            self.index.readers(&fresh, &mut users);
            if !self.spills.is_empty() {
                for cell in fresh.iter().flat_map(|strip| strip.cells()) {
                    if let Some(&span) = self.spills.get(&cell) {
                        users.merge(&self.users_in(span));
                    }
                }
            }
            reached = users.common(self.formulas.cells());
        }
        self.dirty.merge(&seen);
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

    fn plan(&mut self, command: Command, snapshot: &Snapshot) -> CellSet {
        let mode = self.mode(snapshot, command);
        match command {
            Command::Edit | Command::Save if mode == Mode::Manual => CellSet::new(),
            Command::Range(range) => {
                let start = origin(range);
                let end = Address {
                    row: start.row + range.row_count - 1,
                    column: start.column + range.column_count - 1,
                    ..start
                };
                let mut explicit: CellSet = self.formulas.cells().range(range).collect();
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
                self.invalidate(&explicit);
                explicit
            }
            Command::Full | Command::Rebuild => {
                self.dirty.merge(self.formulas.cells());
                self.dirty.clone()
            }
            Command::Edit | Command::Save | Command::Recalculate => {
                if snapshot.model().calculation_settings().force_full_calc {
                    self.dirty.merge(self.formulas.cells());
                } else if command == Command::Save && mode == Mode::AutomaticExceptTables {
                    // Volatile precedents can still invalidate a table through its actual trial paths.
                    let mut volatile = self.volatile.clone();
                    volatile.subtract(&self.tables);
                    self.invalidate(&volatile);
                } else {
                    self.invalidate(&self.volatile.clone());
                }
                if mode == Mode::AutomaticExceptTables {
                    let mut roots = self.dirty.clone();
                    roots.subtract(&self.tables);
                    roots
                } else {
                    self.dirty.clone()
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
