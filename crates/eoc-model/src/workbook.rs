use crate::{CellRange, Diagnostic, Location, PivotTable, Table};
use perennial::OrdMap;
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::{
    CalculatedValue, Capability, CellAddress, ChangeSet, DiagnosticKind, Model, ModelError, Object,
    ObjectId, Transaction, valid_sheet_name,
};

pub const WORKSHEET_ROWS: u32 = 1_048_576;
pub const WORKSHEET_COLUMNS: u32 = 16_384;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SheetVisibility {
    #[default]
    Visible,
    Hidden,
    VeryHidden,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SheetProtection {
    #[default]
    None,
    Locked,
    Source,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Worksheet {
    pub name: String,
    pub visibility: SheetVisibility,
    pub protection: SheetProtection,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DefinedName {
    pub sheet: Option<ObjectId>,
    pub name: String,
    pub formula: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Workbook {
    pub(super) settings: crate::CalculationSettings,
    sheets: OrdMap<ObjectId, Worksheet>,
    pub(super) locked: OrdMap<ObjectId, Vec<Diagnostic>>,
    assigned: perennial::OrdSet<ObjectId>,
    titles: OrdMap<String, ObjectId>,
    names: OrdMap<(Option<ObjectId>, String), DefinedName>,
    hidden_names: perennial::OrdSet<(Option<ObjectId>, String)>,
    pub(super) links: OrdMap<String, String>,
    linked: OrdMap<String, LinkedCells>,
    pub(super) kept: Option<Arc<[crate::KeptPivot]>>,
}

/// Cells of another workbook by sheet name, as a formula here last read them.
pub type LinkedCells = Arc<BTreeMap<String, BTreeMap<(u32, u32), CalculatedValue>>>;

impl Workbook {
    pub(crate) fn append(&mut self, other: &Self) -> Result<(), ModelError> {
        let first = self.sheets.is_empty();
        if first {
            self.settings = other.settings;
        } else if !other.sheets.is_empty() && self.settings != other.settings {
            return Err(ModelError::InvalidCalculationSettings);
        }
        for (id, sheet) in &other.sheets {
            self.set(*id, sheet.clone())?;
        }
        for (id, issues) in &other.locked {
            self.locked.insert(*id, issues.clone());
        }
        for (key, entry) in &other.names {
            if self.names.insert(key.clone(), entry.clone()).is_some() {
                return Err(ModelError::NameConflict);
            }
            if other.hidden_names.contains(key) {
                self.hidden_names.insert(key.clone());
            }
        }
        // Every batch of sheets knows all links of the file, which the first one has stored.
        for (key, link) in other.links.iter().filter(|_| first) {
            if self.links.insert(key.clone(), link.clone()).is_some() {
                return Err(ModelError::NameConflict);
            }
        }
        for (key, cells) in &other.linked {
            self.linked.insert(key.clone(), cells.clone());
        }
        if let Some(more) = &other.kept {
            let own = self.kept.iter().flat_map(|kept| kept.iter());
            self.kept = Some(own.chain(more.iter()).cloned().collect());
        }
        Ok(())
    }

    fn set(&mut self, id: ObjectId, sheet: Worksheet) -> Result<(), ModelError> {
        let key = sheet.name.to_uppercase();
        if self.titles.get(&key).is_some_and(|&old| old != id) {
            return Err(ModelError::NameConflict);
        }
        if let Some(previous) = self.sheets.insert(id, sheet) {
            self.titles.remove(&previous.name.to_uppercase());
        }
        self.titles.insert(key, id);
        self.assigned.insert(id);
        Ok(())
    }

    pub(crate) fn remove_sheet(&mut self, id: ObjectId) {
        if let Some(old) = self.sheets.remove(&id) {
            self.titles.remove(&old.name.to_uppercase());
            self.assigned.remove(&id);
            self.locked.remove(&id);
            for (key, _) in self
                .names
                .clone()
                .iter()
                .filter(|(key, _)| key.0 == Some(id))
            {
                self.names.remove(key);
                self.hidden_names.remove(key);
            }
        }
    }

    pub(crate) fn duplicate_sheet(&mut self, source: ObjectId, copy: ObjectId) {
        let Some(mut spec) = self.sheets.get(&source).cloned() else {
            return;
        };
        for i in 2..=self.sheets.len() + 2 {
            let suffix = i.to_string();
            let mut units = suffix.len();
            let mut name = spec
                .name
                .chars()
                .take_while(|c| {
                    units += c.len_utf16();
                    units <= 31
                })
                .collect::<String>();
            name.push_str(&suffix);
            if !self.titles.contains_key(&name.to_uppercase()) {
                spec.name = name;
                break;
            }
        }
        self.titles.insert(spec.name.to_uppercase(), copy);
        self.sheets.insert(copy, spec);
        for ((_, name), entry) in self
            .names
            .clone()
            .iter()
            .filter(|(key, _)| key.0 == Some(source))
        {
            if self.hidden_names.contains(&(Some(source), name.clone())) {
                self.hidden_names.insert((Some(copy), name.clone()));
            }
            self.names.insert(
                (Some(copy), name.clone()),
                DefinedName {
                    sheet: Some(copy),
                    ..entry.clone()
                },
            );
        }
    }
}

fn locks(id: ObjectId, t: &Table) -> Result<Vec<Diagnostic>, ModelError> {
    let mut changes = BTreeMap::new();
    if let Some(grid) = t.grid() {
        for (rows, cols) in grid.unlocked() {
            changes
                .entry(rows.start)
                .or_insert_with(Vec::new)
                .push((cols.clone(), true));
            changes
                .entry(rows.end)
                .or_insert_with(Vec::new)
                .push((cols, false));
        }
    }
    if changes.is_empty() {
        return Ok(vec![Diagnostic::new(
            DiagnosticKind::ProtectedRegion,
            Location::Object(id),
        )]);
    }
    changes.entry(t.rows()).or_default();
    let mut active = BTreeMap::<(u32, u32), usize>::new();
    let mut first = 0;
    let mut result = Vec::new();
    for (end, deltas) in changes {
        let mut col = 0;
        if first < end {
            for &(left, right) in active
                .keys()
                .chain(std::iter::once(&(t.columns(), t.columns())))
            {
                if col < left {
                    let range = CellRange {
                        table: id,
                        first_row: first,
                        first_column: col,
                        row_count: end - first,
                        column_count: left - col,
                    };
                    if result.len() == 1_048_576 {
                        return Err(ModelError::ResourceLimit);
                    }
                    result
                        .try_reserve(1)
                        .map_err(|_| ModelError::ResourceLimit)?;
                    result.push(Diagnostic::new(
                        DiagnosticKind::ProtectedRegion,
                        Location::Cells(range),
                    ));
                }
                col = col.max(right);
            }
        }
        for (span, add) in deltas {
            let key = (span.start, span.end);
            if add {
                *active.entry(key).or_default() += 1;
            } else {
                let count = active.get_mut(&key).ok_or(ModelError::InvalidLocation)?;
                *count -= 1;
                if *count == 0 {
                    active.remove(&key);
                }
            }
        }
        first = end;
    }
    Ok(result)
}

fn denied(id: ObjectId) -> ModelError {
    ModelError::Restricted {
        object: Some(id),
        level: Capability::ReadOnly,
        reason: DiagnosticKind::ProtectedRegion,
    }
}

impl Model {
    pub fn sheet(&self, id: ObjectId) -> Option<&Worksheet> {
        self.workbook.sheets.get(&id)
    }

    pub fn sheet_name_assigned(&self, id: ObjectId) -> bool {
        self.workbook.assigned.contains(&id)
    }

    pub fn sheet_by_name(&self, name: &str) -> Option<ObjectId> {
        self.workbook.titles.get(&name.to_uppercase()).copied()
    }

    pub fn set_sheet(&mut self, id: ObjectId, sheet: Worksheet) -> Result<(), ModelError> {
        if !matches!(self.object(id)?, Object::Table(table) if !table.has_stories())
            || self.owners.contains_key(&id)
            || sheet.name.is_empty()
        {
            return Err(ModelError::InvalidLocation);
        }
        let locked = if sheet.protection == SheetProtection::Locked {
            let Object::Table(t) = self.object(id)? else {
                return Err(ModelError::InvalidLocation);
            };
            Some(locks(id, t)?)
        } else {
            None
        };
        self.workbook.set(id, sheet)?;
        self.calculation_chain = None;
        if let Some(issues) = locked {
            self.workbook.locked.insert(id, issues);
        } else {
            self.workbook.locked.remove(&id);
        }
        Ok(())
    }

    pub(super) fn check_sheet_copy(&self, id: ObjectId) -> Result<(), ModelError> {
        if self.workbook.locked.contains_key(&id) {
            return Err(denied(id));
        }
        Ok(())
    }

    pub fn defined_names(&self) -> impl Iterator<Item = &DefinedName> {
        self.workbook.names.values()
    }

    pub fn defined_name(&self, sheet: Option<ObjectId>, name: &str) -> Option<&DefinedName> {
        self.workbook.names.get(&(sheet, name.to_uppercase()))
    }

    pub fn defined_name_hidden(&self, sheet: Option<ObjectId>, name: &str) -> bool {
        self.workbook
            .hidden_names
            .contains(&(sheet, name.to_uppercase()))
    }

    pub fn set_defined_name_hidden(
        &mut self,
        sheet: Option<ObjectId>,
        name: &str,
        hidden: bool,
    ) -> Result<(), ModelError> {
        let key = (sheet, name.to_uppercase());
        if !self.workbook.names.contains_key(&key) {
            return Err(ModelError::InvalidLocation);
        }
        if hidden {
            self.workbook.hidden_names.insert(key);
        } else {
            self.workbook.hidden_names.remove(&key);
        }
        Ok(())
    }

    pub fn resolve_name(
        &self,
        sheet: ObjectId,
        name: &str,
    ) -> Result<Option<&DefinedName>, ModelError> {
        self.sheet(sheet).ok_or(ModelError::MissingObject(sheet))?;
        Ok(self
            .defined_name(Some(sheet), name)
            .or_else(|| self.defined_name(None, name)))
    }

    pub fn set_defined_name(&mut self, value: DefinedName) -> Result<(), ModelError> {
        self.check_table_name(&value.name)?;
        if let Some(id) = value.sheet {
            self.sheet(id).ok_or(ModelError::MissingObject(id))?;
        }
        if value.name.trim().is_empty()
            || !value.formula.starts_with('=')
            || value.formula[1..].trim().is_empty()
        {
            return Err(ModelError::InvalidLocation);
        }
        self.workbook
            .names
            .insert((value.sheet, value.name.to_uppercase()), value);
        self.calculation_chain = None;
        Ok(())
    }

    pub fn workbook_links(&self) -> impl Iterator<Item = (&str, &str)> {
        self.workbook
            .links
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    pub fn workbook_link(&self, name: &str) -> Option<&str> {
        self.workbook
            .links
            .get(&name.to_uppercase())
            .map(String::as_str)
    }

    pub fn set_workbook_link(&mut self, name: &str, target: &str) -> Result<(), ModelError> {
        if name.trim().is_empty()
            || target.trim().is_empty()
            || name.contains(['[', ']'])
            || target.chars().any(char::is_control)
        {
            return Err(ModelError::InvalidLocation);
        }
        let key = name.to_uppercase();
        let previous = self.workbook.links.insert(key.clone(), target.to_owned());
        if previous.is_some_and(|previous| previous != target) {
            self.workbook.linked.remove(&key);
        }
        Ok(())
    }

    /// What is known of the workbook behind a link. Other programs show it until they update the
    /// link, and calculations here do not read it.
    pub fn linked_cells(&self, name: &str) -> Option<&LinkedCells> {
        self.workbook.linked.get(&name.to_uppercase())
    }

    pub fn set_linked_cells(&mut self, name: &str, cells: LinkedCells) -> Result<(), ModelError> {
        let key = name.to_uppercase();
        if !self.workbook.links.contains_key(&key) {
            return Err(ModelError::InvalidLocation);
        }
        self.workbook.linked.insert(key, cells);
        Ok(())
    }

    pub(super) fn check_pivot_output(&self, cell: CellAddress) -> Result<(), ModelError> {
        if let Object::Table(t) = self.object(cell.table)?
            && t.pivots().iter().any(|p| {
                let r = p.output;
                (r.first_row..r.first_row + r.row_count).contains(&cell.row)
                    && (r.first_column..r.first_column + r.column_count).contains(&cell.column)
            })
        {
            return Err(denied(cell.table));
        }
        Ok(())
    }

    /// Whether a protected sheet keeps the formula of this cell from the user.
    pub fn conceals_formula(&self, cell: CellAddress) -> bool {
        let sheet = self.sheet(cell.table);
        sheet.is_some_and(|sheet| sheet.protection != SheetProtection::None)
            && matches!(self.object(cell.table), Ok(Object::Table(table))
                if table.grid().is_some_and(|grid| grid.is_concealed(cell.row, cell.column)))
    }

    pub(super) fn check_locked_cell(&self, cell: CellAddress) -> Result<(), ModelError> {
        if self
            .sheet(cell.table)
            .is_some_and(|s| s.protection == SheetProtection::Locked)
            && let Object::Table(t) = self.object(cell.table)?
            && t.grid().is_none_or(|grid| {
                let (r, c) = t.covering_anchor(cell.row, cell.column);
                if grid.is_locked(r, c) {
                    return true;
                }
                let Some(merged) = t.cell(r, c).filter(|v| v.row_span > 1 || v.column_span > 1)
                else {
                    return false;
                };
                let covered = grid
                    .unlocked()
                    .map(|(rows, cols)| {
                        let h = rows
                            .end
                            .min(r + merged.row_span)
                            .saturating_sub(rows.start.max(r));
                        let w = cols
                            .end
                            .min(c + merged.column_span)
                            .saturating_sub(cols.start.max(c));
                        u64::from(w) * u64::from(h)
                    })
                    .sum::<u64>();
                covered != u64::from(merged.row_span) * u64::from(merged.column_span)
            })
        {
            return Err(denied(cell.table));
        }
        Ok(())
    }

    pub(super) fn check_sheet_changes(
        &self,
        after: &Self,
        changes: &ChangeSet,
    ) -> Result<(), ModelError> {
        if changes.workbook
            && self
                .workbook
                .sheets
                .values()
                .any(|s| s.visibility == SheetVisibility::Visible)
            && !after
                .workbook
                .sheets
                .values()
                .any(|s| s.visibility == SheetVisibility::Visible)
        {
            return Err(ModelError::LastSheet);
        }
        for &id in &changes.removed {
            if self.workbook.locked.contains_key(&id) {
                return Err(denied(id));
            }
        }
        for &id in &changes.updated {
            if self.sheet(id).is_none() {
                continue;
            }
            let (Object::Table(a), Object::Table(b)) = (self.object(id)?, after.object(id)?) else {
                return Err(ModelError::InvalidLocation);
            };
            // Cells of a report change only together with its layout or with a newly read cache.
            let kept = |p: &PivotTable| {
                let same = |q: &PivotTable| Arc::ptr_eq(&q.cache, &p.cache) && q == p;
                b.pivots().iter().any(same)
            };
            if a.pivots()
                .iter()
                .any(|p| changes.contains_change(p.output) && kept(p))
            {
                return Err(denied(id));
            }
            if self
                .sheet(id)
                .is_some_and(|s| s.protection == SheetProtection::Locked)
                && (a.rows() != b.rows()
                    || a.columns() != b.columns()
                    || a.merged != b.merged
                    || !changes.same_settings(id, a, b)
                    || a.document_layout() != b.document_layout()
                    || self.object_style(id)? != after.object_style(id)?)
            {
                return Err(denied(id));
            }
        }
        for cell in changes.cells.iter() {
            self.check_locked_cell(cell)?;
        }
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn set_sheet(&mut self, id: ObjectId, sheet: Worksheet) -> Result<(), ModelError> {
        let previous = self.model().sheet(id);
        if !valid_sheet_name(&sheet.name) && previous.is_none_or(|s| s.name != sheet.name) {
            return Err(ModelError::InvalidSheetName);
        }
        if previous.is_some_and(|s| s.protection == SheetProtection::Source)
            != (sheet.protection == SheetProtection::Source)
        {
            return Err(denied(id));
        }
        self.0.set_sheet(id, sheet)
    }

    pub fn set_defined_name(&mut self, value: DefinedName) -> Result<(), ModelError> {
        self.0.set_defined_name(value)
    }

    pub fn remove_defined_name(
        &mut self,
        sheet: Option<ObjectId>,
        name: &str,
    ) -> Result<DefinedName, ModelError> {
        let key = (sheet, name.to_uppercase());
        let old = self
            .0
            .workbook
            .names
            .remove(&key)
            .ok_or(ModelError::InvalidLocation)?;
        self.0.workbook.hidden_names.remove(&key);
        self.0.calculation_chain = None;
        Ok(old)
    }

    pub fn set_workbook_link(&mut self, name: &str, target: &str) -> Result<(), ModelError> {
        self.0.set_workbook_link(name, target)
    }

    pub fn set_linked_cells(&mut self, name: &str, cells: LinkedCells) -> Result<(), ModelError> {
        self.0.set_linked_cells(name, cells)
    }

    pub fn remove_workbook_link(&mut self, name: &str) -> Result<String, ModelError> {
        self.0.workbook.linked.remove(&name.to_uppercase());
        self.0
            .workbook
            .links
            .remove(&name.to_uppercase())
            .ok_or(ModelError::InvalidLocation)
    }
}
