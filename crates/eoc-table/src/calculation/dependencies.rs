mod binding;
mod changes;

use super::*;
pub(super) use binding::Binding;
use changes::Delta;
use eoc_model::ChangeSet;

/// Why dependency analysis had to expand beyond known input edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Expansion {
    ExternalInputs,
    CalculationVersion,
    CalculationSettings,
    SheetDimensions,
    NameLimit,
    Syntax,
    DynamicRange,
    VisibilityOption,
    MissingResult,
}

impl Calculator {
    fn unbind(&mut self, at: Address) {
        if let Some(old) = self.formulas.remove(at) {
            self.trees = self
                .trees
                .saturating_sub(old.as_ref().map_or(0, Formula::own_bytes));
            self.index.clear(at);
            self.volatile.remove(&at);
            self.tables.remove(&at);
            self.dirty.remove(&at);
        }
    }

    fn record_expansion(&mut self, reason: Expansion) {
        *self.expanded.entry(reason).or_default() += 1;
    }

    pub(super) fn refresh(
        &mut self,
        previous: &Snapshot,
        snapshot: &Snapshot,
        cancel: &AtomicBool,
    ) -> Result<Option<Expansion>, Error> {
        if previous.version().external != snapshot.version().external {
            // A refreshed external source withdraws the entire retained result set.
            return Ok(Some(Expansion::ExternalInputs));
        }
        if previous.version().calculation != snapshot.version().calculation {
            return Ok(Some(Expansion::CalculationVersion));
        }
        let old = previous.model();
        let model = snapshot.model();
        let skipped = previous.version() != snapshot.previous_version();
        let combined;
        let changes = if skipped {
            combined = ChangeSet::between(old, model);
            &combined
        } else {
            snapshot.changes()
        };
        if let Some(reason) = Delta::settings(old, model, changes) {
            return Ok(Some(reason));
        }
        let mut delta = Delta::between(old, model, changes)?;
        let mut affected = CellSet::new();
        let mut lost = Vec::new();
        for (&at, &area) in &self.spills {
            if snapshot.spill(at) != Some(area) {
                affected.merge(&self.users_in(area));
                affected.insert(at);
                lost.push(at);
            } else if delta.precision.contains(&at.table) {
                let a = table(old, at.table)?;
                let b = table(model, at.table)?;
                if members(area)
                    .any(|c| a.number_format(c.row, c.column) != b.number_format(c.row, c.column))
                {
                    affected.insert(at);
                }
            }
        }
        for at in lost {
            if let Some(old) = self.spills.remove(&at) {
                for c in members(old).skip(1) {
                    self.owners.remove(&c);
                }
            }
        }
        if skipped {
            // A formula edited and then restored has no source diff but its old result was withdrawn.
            let mut missing = self.formulas.cells().clone();
            missing.subtract(&self.dirty);
            missing.subtract(&CellSet::from(snapshot.results()));
            for at in missing.iter() {
                if delta.cells.insert(at) {
                    *self.expanded.entry(Expansion::MissingResult).or_default() += 1;
                }
            }
        }
        if !delta.groups.is_empty() || !delta.removed.is_empty() || !delta.added.is_empty() {
            self.scenarios.retain(|at, _| {
                self.temporary_tables.contains(at) && !delta.removed.contains(&at.table)
            });
            self.temporary_tables
                .retain(|at| self.scenarios.contains_key(at));
            for &id in model
                .order()
                .iter()
                .filter(|&&id| model.sheet(id).is_some())
            {
                self.restore_scenarios(id, table(model, id)?, cancel)?;
            }
        }
        if delta.metadata() {
            for run in self.formulas.runs() {
                let at = run.formula_anchor();
                let redirected = delta.bindings
                    && (!self.unnamed(model, run)
                        || Binding::read(model, at, &run.code)
                            != Binding::read(old, at, &run.code));
                if redirected {
                    for row in run.rows.clone() {
                        delta.cells.insert(Address { row, ..at });
                    }
                }
            }
            for (at, tree) in self.formulas.singles() {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Error::Cancelled);
                }
                if delta.cells.contains(&at) || delta.removed.contains(&at.table) {
                    continue;
                }
                let Ok(tree) = tree else { continue };
                let current = Binding::read(model, at, tree);
                let inputs = self.index.inputs(at);
                if delta.rebind(old, at, tree, &current) {
                    // Reinstall before the next range command, even in manual mode.
                    delta.cells.insert(at);
                    if let Some(reason) = current.uncertain {
                        *self.expanded.entry(reason).or_default() += 1;
                    }
                } else if delta.bindings && current.indirect {
                    affected.insert(at);
                    *self.expanded.entry(Expansion::DynamicRange).or_default() += 1;
                } else if delta.visibility_changed(inputs, &current) {
                    affected.insert(at);
                    if current.unknown_visibility {
                        *self
                            .expanded
                            .entry(Expansion::VisibilityOption)
                            .or_default() += 1;
                    }
                } else if delta.structure_changed(at, inputs, previous.result(at), tree) {
                    affected.insert(at);
                }
            }
            for &area in &delta.groups {
                affected.merge(&self.users_in(area));
            }
        }
        let mut formulas = CellSet::new();
        for &at in &delta.cells {
            if cancel.load(Ordering::Relaxed) {
                return Err(Error::Cancelled);
            }
            if let Some(&owner) = self.owners.get(&at) {
                affected.insert(owner);
            }
            affected.merge(&self.users([at]));
            self.unbind(at);
            if model.sheet(at.table).is_some()
                && table(model, at.table)?.formula(at.row, at.column).is_some()
            {
                formulas.insert(at);
            }
        }
        self.load(snapshot, Some(&formulas), cancel)?;
        affected.merge(&formulas);
        self.invalidate(&affected);
        if model.calculation_settings().force_full_calc {
            // Manual and range commands still carry the remaining forced work forward.
            self.dirty.merge(self.formulas.cells());
        }
        Ok(None)
    }
}

impl Delta {
    fn rebind(&self, before: &Model, at: Address, tree: &Formula, now: &Binding<'_>) -> bool {
        self.external && !now.external.is_empty()
            || self.bindings
                && (matches!(now.uncertain, Some(Expansion::NameLimit))
                    || *now != Binding::read(before, at, tree))
    }

    fn visibility_changed(&self, inputs: &[CellRange], binding: &Binding<'_>) -> bool {
        binding.visibility.iter().any(|&(site, hidden)| {
            inputs.iter().any(|&range| {
                site.is_none_or(|r| overlaps(r, range))
                    && self
                        .visibility
                        .get(&range.table)
                        .is_some_and(|v| v.intersects(site.unwrap_or(range), hidden))
            })
        })
    }

    fn structure_changed(
        &self,
        at: Address,
        inputs: &[CellRange],
        result: Option<&Value>,
        tree: &Formula,
    ) -> bool {
        if self.structures.is_empty() {
            return false;
        }
        let blocked = matches!(result,Some(Value::Error(e)) if e=="#SPILL!");
        self.structures.iter().any(|&area| {
            contains(area, at) && tree.array_result()
                || blocked
                    && inputs
                        .iter()
                        .any(|&input| contains(input, at) && overlaps(input, area))
        })
    }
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
    let changes = ChangeSet::between(before, model);
    if let Some(reason) = Delta::settings(before, model, &changes) {
        eprintln!(
            "stage=stale_caches reason={reason:?} expanded={}",
            cached.len()
        );
        return Ok(cached);
    }
    let mut delta = Delta::between(before, model, &changes)?;
    for &at in owners.keys() {
        if delta.changed_precision(before, model, at)? {
            delta.cells.insert(owners[&at]);
        }
    }
    if delta.cells.is_empty() && !delta.metadata() {
        return Ok(BTreeSet::new());
    }
    let mut graph = Calculator::default();
    let mut affected = CellSet::new();
    for &id in model
        .order()
        .iter()
        .filter(|&&id| model.sheet(id).is_some())
    {
        let sheet = table(model, id)?;
        for (row, column) in sheet.indexed_cells(CellKind::Formula) {
            let at = Address {
                table: id,
                row,
                column,
            };
            let source = sheet
                .formula(row, column)
                .ok_or(ModelError::InvalidCell(at))?;
            let parsed = graph.parse(at, source);
            let binding = graph.bind(model, at, parsed);
            let tree = graph
                .formulas
                .single(at)
                .ok_or(ModelError::InvalidCell(at))?;
            let uncertain = binding
                .uncertain
                .or_else(|| tree.is_err().then_some(Expansion::Syntax))
                .or_else(|| {
                    (delta.external && !binding.external.is_empty())
                        .then_some(Expansion::ExternalInputs)
                })
                .or_else(|| {
                    (binding.indirect && (delta.external || delta.bindings))
                        .then_some(Expansion::DynamicRange)
                });
            if let Some(reason) = uncertain {
                graph.record_expansion(reason);
                affected.insert(at);
            } else if delta.cells.contains(&at)
                && (!delta.span_only.contains(&at)
                    || tree.as_ref().is_ok_and(Formula::array_result)
                    || matches!(model.formula_cache(at),Some(Value::Error(e)) if e=="#SPILL!"))
                || graph.volatile.contains(&at)
                || tree.as_ref().is_ok_and(|tree| {
                    delta.rebind(before, at, tree, &binding)
                        || delta.visibility_changed(&binding.areas, &binding)
                        || delta.structure_changed(
                            at,
                            &binding.areas,
                            model.formula_cache(at),
                            tree,
                        )
                })
            {
                affected.insert(at);
            }
            graph.index.set(at, binding.areas);
            index_group_inputs(model, &mut graph.index, at)?;
        }
    }
    for &area in &delta.groups {
        affected.merge(&graph.users_in(area));
    }
    for cell in delta.cells {
        affected.merge(&graph.users([cell]));
    }
    let expired = graph.invalidate(&affected);
    cached.retain(|cell| expired.contains(owners.get(cell).unwrap_or(cell)));
    if !graph.expanded.is_empty() {
        eprintln!(
            "stage=stale_caches expanded={:?} invalidated={}",
            graph.expanded,
            cached.len()
        );
    }
    Ok(cached)
}
