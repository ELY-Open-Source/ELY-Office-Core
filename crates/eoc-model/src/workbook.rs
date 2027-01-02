use crate::{CellRange, Diagnostic, Location, PivotTable, SheetDrawing, SheetGraphic, Table};
use perennial::OrdMap;
use std::collections::{BTreeMap, BTreeSet};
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

/// What a protected worksheet still allows besides typing into unlocked cells. Excel names these in the
/// dialog that protects a worksheet.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SheetPermissions {
    pub format_cells: bool,
    pub format_columns: bool,
    pub format_rows: bool,
    pub insert_columns: bool,
    pub insert_rows: bool,
    pub insert_links: bool,
    pub delete_columns: bool,
    pub delete_rows: bool,
    pub sort: bool,
    /// Changes the criteria of filters that exist, also through a slicer on any worksheet.
    pub filter: bool,
    /// Changes the pivot tables of this worksheet, also through a slicer or timeline on any worksheet.
    pub pivots: bool,
    /// Inserts, moves and changes drawings. Clicks on controls need no permission.
    pub objects: bool,
    pub scenarios: bool,
}

impl SheetPermissions {
    /// Every option by the name of its field.
    pub fn options(&self) -> [(&'static str, bool); 13] {
        [
            ("format_cells", self.format_cells),
            ("format_columns", self.format_columns),
            ("format_rows", self.format_rows),
            ("insert_columns", self.insert_columns),
            ("insert_rows", self.insert_rows),
            ("insert_links", self.insert_links),
            ("delete_columns", self.delete_columns),
            ("delete_rows", self.delete_rows),
            ("sort", self.sort),
            ("filter", self.filter),
            ("pivots", self.pivots),
            ("objects", self.objects),
            ("scenarios", self.scenarios),
        ]
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Worksheet {
    pub name: String,
    pub visibility: SheetVisibility,
    pub protection: SheetProtection,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum TabKind {
    Chart,
    Dialog,
    /// Excel 4 macros. They are kept and never run.
    Macro,
}

/// A tab without cells. It is not an object and not part of `Model::order`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OtherTab {
    pub name: String,
    pub visibility: SheetVisibility,
    pub kind: TabKind,
    /// The part of the source file that holds it, which also identifies it.
    pub part: String,
    /// How many worksheets come before it.
    pub sheets_before: usize,
    /// The chart of a chart sheet, whose cells lie on worksheets.
    pub drawings: Vec<SheetDrawing>,
}

/// One tab of a workbook in the order that its file and its user see.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tab<'a> {
    Sheet(ObjectId),
    Other(&'a OtherTab),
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
    others: Arc<Vec<OtherTab>>,
    pub(super) locked: OrdMap<ObjectId, Vec<Diagnostic>>,
    permissions: OrdMap<ObjectId, SheetPermissions>,
    /// Keys of worksheets, and of the structure without one.
    pub(super) keys: OrdMap<Option<ObjectId>, crate::StoredKey>,
    pub(super) structure: SheetProtection,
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
    /// Whether the two differ in nothing but what is protected, how and with which key.
    pub(super) fn same_but_protection(&self, other: &Self) -> bool {
        let mut other = other.clone();
        for (id, sheet) in &self.sheets {
            if let Some(new) = other.sheets.get_mut(id) {
                new.protection = sheet.protection;
            }
        }
        other.locked = self.locked.clone();
        other.permissions = self.permissions.clone();
        other.keys = self.keys.clone();
        other.structure = self.structure;
        *self == other
    }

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
        if !other.others.is_empty() {
            self.others = other.others.clone();
        }
        for (id, issues) in &other.locked {
            self.locked.insert(*id, issues.clone());
        }
        for (id, permissions) in &other.permissions {
            self.permissions.insert(*id, *permissions);
        }
        // Every batch names the protection of the structure again.
        if other.structure != SheetProtection::None {
            self.structure = other.structure;
        }
        for (part, key) in &other.keys {
            self.keys.insert(*part, key.clone());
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

    fn names_other(&self, key: &str) -> bool {
        self.others.iter().any(|tab| tab.name.to_uppercase() == key)
    }

    pub(crate) fn sheet_inserted(&mut self, at: usize) {
        if self.others.iter().any(|tab| tab.sheets_before > at) {
            for tab in Arc::make_mut(&mut self.others) {
                tab.sheets_before += usize::from(tab.sheets_before > at);
            }
        }
    }

    /// Charts on tabs of their own lose what they showed of a removed worksheet.
    pub(super) fn release_drawings(&mut self, sheet: ObjectId) {
        let shown = |drawing: &SheetDrawing| {
            let mut tables: Vec<_> = drawing
                .references
                .iter()
                .flatten()
                .map(|r| r.table)
                .collect();
            if let SheetGraphic::Chart(chart) = &drawing.graphic {
                for series in &chart.series {
                    tables.extend(series.values.map(|r| r.table));
                    tables.extend(series.categories.map(|r| r.table));
                    tables.extend(series.name_cell.map(|at| at.table));
                }
            }
            tables
        };
        let loses = |drawing: &SheetDrawing| shown(drawing).contains(&sheet);
        if !self.others.iter().flat_map(|tab| &tab.drawings).any(loses) {
            return;
        }
        for drawing in Arc::make_mut(&mut self.others)
            .iter_mut()
            .flat_map(|tab| &mut tab.drawings)
            .filter(|drawing| loses(drawing))
        {
            // What it still shows of other worksheets has no record any more.
            drawing.untracked |= shown(drawing).iter().any(|table| *table != sheet);
            drawing.graphic = SheetGraphic::Unsupported;
            drawing.references.clear();
        }
    }

    pub(crate) fn sheet_removed(&mut self, at: usize) {
        if self.others.iter().any(|tab| tab.sheets_before > at) {
            for tab in Arc::make_mut(&mut self.others) {
                tab.sheets_before -= usize::from(tab.sheets_before > at);
            }
        }
    }

    fn set(&mut self, id: ObjectId, sheet: Worksheet) -> Result<(), ModelError> {
        let key = sheet.name.to_uppercase();
        if self.titles.get(&key).is_some_and(|&old| old != id) || self.names_other(&key) {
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
            if let Some(kept) = &self.kept {
                let others = kept.iter().filter(|pivot| pivot.output.table != id);
                let others: Vec<_> = others.cloned().collect();
                self.kept = (!others.is_empty()).then(|| Arc::from(others));
            }
            self.permissions.remove(&id);
            self.keys.remove(&Some(id));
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
        for i in 2..=self.sheets.len() + self.others.len() + 2 {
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
            let key = name.to_uppercase();
            if !self.titles.contains_key(&key) && !self.names_other(&key) {
                spec.name = name;
                break;
            }
        }
        self.titles.insert(spec.name.to_uppercase(), copy);
        self.sheets.insert(copy, spec);
        if let Some(permissions) = self.permissions.get(&source).copied() {
            self.permissions.insert(copy, permissions);
        }
        if let Some(key) = self.keys.get(&Some(source)).cloned() {
            self.keys.insert(Some(copy), key);
        }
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

pub(super) fn denied(id: ObjectId) -> ModelError {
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

    /// Tabs that are not worksheets, in order.
    pub fn other_tabs(&self) -> &[OtherTab] {
        &self.workbook.others
    }

    /// Records the next tab that is not a worksheet, after every worksheet of the load was inserted.
    pub fn record_tab(&mut self, tab: OtherTab) -> Result<(), ModelError> {
        let key = tab.name.to_uppercase();
        if tab.name.is_empty() || tab.part.is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        let others = &self.workbook.others;
        if others
            .last()
            .is_some_and(|last| last.sheets_before > tab.sheets_before)
            || others.iter().any(|old| old.part == tab.part)
        {
            return Err(ModelError::InvalidLocation);
        }
        if self.workbook.titles.contains_key(&key) || self.workbook.names_other(&key) {
            return Err(ModelError::NameConflict);
        }
        Arc::make_mut(&mut self.workbook.others).push(tab);
        Ok(())
    }

    /// `part` identifies the tab.
    pub fn set_tab_drawings(
        &mut self,
        part: &str,
        drawings: Vec<SheetDrawing>,
    ) -> Result<(), ModelError> {
        let index = self.workbook.others.iter().position(|tab| tab.part == part);
        let index = index.ok_or(ModelError::InvalidLocation)?;
        if self.workbook.others[index].drawings != drawings {
            Arc::make_mut(&mut self.workbook.others)[index].drawings = drawings;
        }
        Ok(())
    }

    /// What the protection of this worksheet allows. It counts only while the worksheet is protected.
    pub fn sheet_permissions(&self, id: ObjectId) -> SheetPermissions {
        let permissions = self.workbook.permissions.get(&id);
        permissions.copied().unwrap_or_default()
    }

    pub fn set_sheet_permissions(
        &mut self,
        id: ObjectId,
        permissions: SheetPermissions,
    ) -> Result<(), ModelError> {
        if self.sheet(id).is_none() {
            return Err(ModelError::MissingObject(id));
        }
        if permissions == SheetPermissions::default() {
            self.workbook.permissions.remove(&id);
        } else {
            self.workbook.permissions.insert(id, permissions);
        }
        Ok(())
    }

    /// Every tab in order, which is what sheet indexes of a file count.
    pub fn tabs(&self) -> impl Iterator<Item = Tab<'_>> {
        let order = self.order();
        let mut others = self.workbook.others.iter().peekable();
        let mut at = 0;
        std::iter::from_fn(move || {
            if let Some(tab) = others.next_if(|tab| tab.sheets_before <= at || at >= order.len()) {
                return Some(Tab::Other(tab));
            }
            at += 1;
            order.get(at - 1).copied().map(Tab::Sheet)
        })
    }

    pub fn tab_index(&self, sheet: ObjectId) -> Option<usize> {
        if self.workbook.others.is_empty() {
            return self.order().iter().position(|&id| id == sheet);
        }
        self.tabs().position(|tab| tab == Tab::Sheet(sheet))
    }

    /// Whether the user may insert, move and change drawings of this worksheet.
    pub fn check_drawings(&self, id: ObjectId) -> Result<(), ModelError> {
        let sheet = self.sheet(id).ok_or(ModelError::MissingObject(id))?;
        if sheet.protection == SheetProtection::None {
            return self.check_edit_target(crate::EditTarget::Object(id));
        }
        if !self.sheet_permissions(id).objects {
            return Err(denied(id));
        }
        Ok(())
    }

    /// Whether the protection of a worksheet allows all that differs in the other version. The criteria
    /// of a filter and the results of a pivot table may change below locked cells.
    pub(super) fn permits(&self, after: &Self, changes: &ChangeSet, id: ObjectId) -> bool {
        if self.permits_cells(after, changes, id) {
            return true;
        }
        let permissions = self.sheet_permissions(id);
        if permissions == SheetPermissions::default() {
            return false;
        }
        let (Ok(Object::Table(a)), Ok(Object::Table(b))) = (self.object(id), after.object(id))
        else {
            return false;
        };
        let same = a.rows() == b.rows()
            && a.columns() == b.columns()
            && a.merged == b.merged
            && a.document_layout() == b.document_layout()
            && self.entry_style(id) == after.entry_style(id);
        if !same {
            return false;
        }
        let drawn = a.drawings() == b.drawings();
        let still = changes.table_cells(id).next().is_none();
        if still && a.same_cell_settings(b) {
            return !drawn && permissions.objects;
        }
        // Drawings keep their place when a filter hides rows or a report changes its columns.
        let kept = drawn || a.drawings().len() == b.drawings().len();
        if permissions.filter && still && kept && a.differs_only_in_criteria(b) {
            return true;
        }
        permissions.pivots
            && kept
            && a.differs_only_in_reports(b)
            && changes.table_cells(id).all(|cell| {
                let mut reports = a.pivots().iter().chain(b.pivots());
                reports.any(|pivot| pivot.covers(cell.row, cell.column))
            })
    }

    fn entry_style(&self, id: ObjectId) -> Option<crate::StyleId> {
        self.object_style(id).ok().flatten()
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
        if sheet.protection != SheetProtection::Locked {
            self.workbook.keys.remove(&Some(id));
        }
        self.workbook.set(id, sheet)?;
        self.calculation_chain = None;
        if let Some(issues) = locked {
            self.workbook.locked.insert(id, issues);
        } else {
            self.workbook.locked.remove(&id);
        }
        Ok(())
    }

    /// Protected worksheets without a secret.
    pub(super) fn keyless_sheets(&self) -> Vec<ObjectId> {
        let locked = self.workbook.locked.keys().copied();
        locked
            .filter(|id| self.protection_key(Some(*id)).is_none())
            .collect()
    }

    /// Protected worksheets that are free in the other version.
    pub(super) fn lifted_sheets(&self, after: &Self) -> Vec<ObjectId> {
        let free = |id: &ObjectId| {
            let sheet = after.sheet(*id);
            sheet.is_some_and(|sheet| sheet.protection == SheetProtection::None)
        };
        self.workbook.locked.keys().copied().filter(free).collect()
    }

    /// Takes these protections off a copy that nobody sees.
    pub(super) fn open_sheets(&mut self, sheets: &[ObjectId]) {
        for id in sheets {
            if let Some(sheet) = self.workbook.sheets.get_mut(id) {
                sheet.protection = SheetProtection::None;
            }
            self.workbook.locked.remove(id);
            self.workbook.keys.remove(&Some(*id));
        }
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
            && t.pivots().iter().any(|p| p.covers(cell.row, cell.column))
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
            .is_some_and(|s| s.protection != SheetProtection::None)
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
        let permitted: BTreeSet<_> = changes
            .updated
            .iter()
            .copied()
            .filter(|id| self.permits(after, changes, *id))
            .collect();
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
                .any(|p| p.areas().iter().any(|area| changes.contains_change(*area)) && kept(p))
            {
                return Err(denied(id));
            }
            if permitted.contains(&id) {
                continue;
            }
            if self.only_formats(after, changes, id) {
                return Err(denied(id));
            }
            if self
                .sheet(id)
                .is_some_and(|s| s.protection == SheetProtection::Locked)
                && (a.rows() != b.rows()
                    || a.columns() != b.columns()
                    || a.merged != b.merged
                    // This kind of protection leaves the objects above the cells free.
                    || !(a.same_cell_settings(b) || changes.same_settings(id, a, b))
                    || a.document_layout() != b.document_layout()
                    || self.object_style(id)? != after.object_style(id)?)
            {
                return Err(denied(id));
            }
        }
        for cell in changes.cells.iter() {
            if !permitted.contains(&cell.table) {
                self.check_locked_cell(cell)?;
            }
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
        if previous.is_some_and(|s| s.protection != sheet.protection) {
            self.check_key(id)?;
        }
        self.0.set_sheet(id, sheet)
    }

    /// The chart of a chart sheet, by the part of its tab.
    pub fn set_tab_drawings(
        &mut self,
        part: &str,
        drawings: Vec<SheetDrawing>,
    ) -> Result<(), ModelError> {
        self.0.set_tab_drawings(part, drawings)
    }

    /// A protection that the source describes in its own way keeps its permissions.
    pub fn set_sheet_permissions(
        &mut self,
        id: ObjectId,
        permissions: SheetPermissions,
    ) -> Result<(), ModelError> {
        let sheet = self.model().sheet(id);
        if sheet.is_some_and(|s| s.protection == SheetProtection::Source) {
            return Err(denied(id));
        }
        self.check_key(id)?;
        self.0.set_sheet_permissions(id, permissions)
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
        if key.0.is_none() {
            self.0.slicer_gaps.remove(&key.1);
        }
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
