//! Formulas from another workbook, written as Excel writes them after a paste: references to their
//! own sheet follow the cells, and other sheets become links to the source workbook.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use eoc_model::{
    CalculatedValue, CellAddress, CellRange, CellValue, DefinedName, Model, ModelError, Object,
    ObjectId, Snapshot, Transaction,
};

use super::super::Result;
use crate::formula::{self, Target, quote_sheet};

/// Names that refer to each other deeper than this are not followed.
const MAX_DEPTH: usize = 32;

/// Cells looked at for the copies that links keep. Beyond it a link keeps none.
const MAX_LINKED: usize = 1 << 20;

type Sheets = BTreeMap<String, BTreeMap<(u32, u32), CalculatedValue>>;
type Found = Vec<((u32, u32), CalculatedValue)>;

pub(super) struct Foreign<'a> {
    snapshot: &'a Snapshot,
    source: &'a Model,
    /// The copied sheet.
    from: ObjectId,
    target: &'a Model,
    to: ObjectId,
    /// Where the source workbook can be found. Without it a link has nothing to point to.
    address: Option<&'a str>,
    /// Whether the target can hold links at all.
    links: bool,
    slots: BTreeMap<String, String>,
    added: Vec<(String, String)>,
    names: Vec<DefinedName>,
    /// Names that came along, and whether they reach another workbook.
    seen: HashMap<String, bool>,
    /// The link of the source behind a link of the target, or none for the source itself.
    origins: BTreeMap<String, Option<String>>,
    /// What the pasted formulas read in other workbooks.
    cells: BTreeMap<String, Sheets>,
    read: HashSet<(String, String, CellRange)>,
    /// Links with a cell whose value is not known. A partial copy would show it as empty.
    unknown: BTreeSet<String>,
    left: usize,
}

pub(super) struct Rewritten {
    pub text: String,
    /// Its result depends on another workbook.
    pub linked: bool,
}

impl<'a> Foreign<'a> {
    pub(super) fn new(
        (snapshot, from): (&'a Snapshot, ObjectId),
        (target, to): (&'a Model, ObjectId),
        address: Option<&'a str>,
        links: bool,
    ) -> Self {
        let slots = target.workbook_links();
        let slots = slots.map(|(slot, link)| (link.to_owned(), slot.to_owned()));
        Self {
            snapshot,
            source: snapshot.model(),
            from,
            target,
            to,
            address,
            links,
            slots: slots.collect(),
            added: Vec::new(),
            names: Vec::new(),
            seen: HashMap::new(),
            origins: BTreeMap::new(),
            cells: BTreeMap::new(),
            read: HashSet::new(),
            unknown: BTreeSet::new(),
            left: MAX_LINKED,
        }
    }

    /// None if the target cannot say what the formula means.
    pub(super) fn formula(&mut self, text: &str) -> Result<Option<Rewritten>> {
        self.keep(text, |_| true)
    }

    /// The formula of a rule, which must not read another workbook.
    pub(super) fn rule(&mut self, text: &str) -> Result<Option<String>> {
        let written = self.keep(text, |written| !written.linked)?;
        Ok(written.map(|written| written.text))
    }

    fn keep(&mut self, text: &str, fits: fn(&Rewritten) -> bool) -> Result<Option<Rewritten>> {
        let (links, names) = (self.added.len(), self.names.len());
        let written = self.rewrite(text, None, 0)?.filter(fits);
        if written.is_none() {
            for (slot, link) in self.added.drain(links..) {
                debug_assert_eq!(self.slots.get(&link), Some(&slot));
                self.slots.remove(&link);
            }
            for name in self.names.drain(names..) {
                self.seen.remove(&name.name.to_uppercase());
            }
        }
        Ok(written)
    }

    fn slot(&mut self, link: &str) -> Option<String> {
        if !self.links {
            return None;
        }
        if let Some(slot) = self.slots.get(link) {
            return Some(slot.clone());
        }
        let used = self.slots.values().filter_map(|slot| slot.parse().ok());
        let slot = (used.max().unwrap_or(0_u32) + 1).to_string();
        self.slots.insert(link.to_owned(), slot.clone());
        self.added.push((slot.clone(), link.to_owned()));
        Some(slot)
    }

    /// `own` replaces the name of the copied sheet, which a formula in a cell reaches by a link.
    fn rewrite(
        &mut self,
        text: &str,
        own: Option<&str>,
        depth: usize,
    ) -> Result<Option<Rewritten>> {
        let source = self.source;
        let parsed = formula::parse(text).map_err(|_| ModelError::InvalidFormula)?;
        let mut linked = false;
        let mut edits = Vec::new();
        for reference in parsed.references() {
            if reference.end_sheet.is_some() {
                return Ok(None);
            }
            let prefix = match (&reference.workbook, &reference.sheet) {
                (None, None) => None,
                (_, Some(_)) if !matches!(reference.target, Target::Cells { .. }) => {
                    return Ok(None);
                }
                (None, Some(sheet))
                    if own.is_some() && source.sheet_by_name(sheet) == Some(self.from) =>
                {
                    own.map(quote_sheet)
                }
                (book, Some(sheet)) => {
                    let link = match book {
                        Some(slot) => source.workbook_link(slot),
                        None => self.address,
                    };
                    let Some(slot) = link.and_then(|link| self.slot(link)) else {
                        return Ok(None);
                    };
                    self.origins.insert(slot.clone(), book.clone());
                    linked = true;
                    Some(quote_sheet(&format!("[{slot}]{sheet}")))
                }
                (Some(_), None) => return Ok(None),
            };
            if let (Some(prefix), Some(old)) = (prefix, &reference.qualifier) {
                edits.push((old.clone(), prefix));
                continue;
            }
            match &reference.target {
                Target::Cells { .. } => {}
                Target::Structured(_) => return Ok(None),
                Target::Name(name) => match self.name(name, depth)? {
                    Some(reaches) => linked |= reaches,
                    None => return Ok(None),
                },
            }
        }
        let mut written = text.to_owned();
        for (range, prefix) in edits.into_iter().rev() {
            written.replace_range(range, &prefix);
        }
        Ok(Some(Rewritten {
            text: written,
            linked,
        }))
    }

    /// Takes a name along unless the target has its own. Says whether it reaches another workbook.
    fn name(&mut self, name: &str, depth: usize) -> Result<Option<bool>> {
        if self.source.structured_table(name).is_some() {
            return Ok(None);
        }
        let find = |model: &'a Model, sheet| {
            let local = model.defined_name(Some(sheet), name);
            local.or_else(|| model.defined_name(None, name))
        };
        let Some(entry) = find(self.source, self.from) else {
            // A parameter of LET or LAMBDA, or a name that nobody knows.
            return Ok(Some(false));
        };
        if find(self.target, self.to).is_some() {
            return Ok(Some(false));
        }
        let key = name.to_uppercase();
        if let Some(&linked) = self.seen.get(&key) {
            return Ok(Some(linked));
        }
        if depth == MAX_DEPTH {
            return Ok(None);
        }
        let Some(sheet) = self.target.sheet(self.to) else {
            return Ok(None);
        };
        self.seen.insert(key.clone(), false);
        let Some(written) = self.rewrite(&entry.formula, Some(&sheet.name), depth + 1)? else {
            self.seen.remove(&key);
            return Ok(None);
        };
        self.names.push(DefinedName {
            sheet: entry.sheet.map(|_| self.to),
            name: entry.name.clone(),
            formula: written.text,
        });
        self.seen.insert(key, written.linked);
        Ok(Some(written.linked))
    }

    /// Notes the values that a formula at its new place reads in other workbooks.
    pub(super) fn note(&mut self, text: &str) -> Result<()> {
        let parsed = formula::parse(text).map_err(|_| ModelError::InvalidFormula)?;
        for reference in parsed.references() {
            let (Some(slot), Some(sheet)) = (&reference.workbook, &reference.sheet) else {
                continue;
            };
            if self.unknown.contains(slot) {
                continue;
            }
            let origin = self.origins.get(slot).cloned();
            let known = match (origin, reference.range(self.from)) {
                (Some(origin), Some(range)) => {
                    if !self
                        .read
                        .insert((slot.clone(), sheet.to_uppercase(), range))
                    {
                        continue;
                    }
                    self.values(origin.as_deref(), sheet, range)
                }
                _ => None,
            };
            match known {
                Some((name, values)) => {
                    let sheets = self.cells.entry(slot.clone()).or_default();
                    sheets.entry(name).or_default().extend(values);
                }
                None => drop(self.unknown.insert(slot.clone())),
            }
        }
        Ok(())
    }

    /// The sheet as its workbook writes it and the cells of a range that hold something.
    fn values(
        &mut self,
        origin: Option<&str>,
        sheet: &str,
        range: CellRange,
    ) -> Option<(String, Found)> {
        let rows = range.first_row..range.first_row + range.row_count;
        let columns = range.first_column..range.first_column + range.column_count;
        let mut found = Vec::new();
        if let Some(slot) = origin {
            let same = |name: &&String| name.to_uppercase() == sheet.to_uppercase();
            let sheets = self.source.linked_cells(slot)?;
            let name = sheets.keys().find(same)?;
            for (&(row, column), value) in sheets[name].range((rows.start, 0)..(rows.end, 0)) {
                self.left = self.left.checked_sub(1)?;
                if columns.contains(&column) {
                    found.push(((row, column), value.clone()));
                }
            }
            return Some((name.clone(), found));
        }
        let id = self.source.sheet_by_name(sheet)?;
        let Ok(Object::Table(table)) = self.source.object(id) else {
            return None;
        };
        for ((row, column), _) in table.cells_in(rows.clone(), columns.clone()) {
            self.left = self.left.checked_sub(1)?;
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            let value = match table.value(row, column) {
                CellValue::Blank => continue,
                CellValue::Number(number) => CalculatedValue::Number(number),
                CellValue::Text(text) => CalculatedValue::Text(text),
                CellValue::Boolean(value) => CalculatedValue::Boolean(value),
                CellValue::Error(code) => CalculatedValue::Error(code),
                CellValue::Formula(_) => self.snapshot.known_result(at)?.clone(),
            };
            found.push(((row, column), value));
        }
        // Results that spill into cells without content of their own.
        for (at, _) in self.snapshot.results_in(id, rows, columns) {
            self.left = self.left.checked_sub(1)?;
            if table.cell(at.row, at.column).is_none() {
                let value = self.snapshot.confirmed_result(at)?;
                found.push(((at.row, at.column), value.clone()));
            }
        }
        Some((self.source.sheet(id)?.name.clone(), found))
    }

    pub(super) fn finish(mut self, tx: &mut Transaction<'_>) -> Result<()> {
        for name in std::mem::take(&mut self.names) {
            self.note(&name.formula)?;
            self.names.push(name);
        }
        for (slot, link) in self.added {
            tx.set_workbook_link(&slot, &link)?;
        }
        for (slot, sheets) in self.cells {
            if self.unknown.contains(&slot) {
                continue;
            }
            let mut all = match tx.model().linked_cells(&slot) {
                Some(known) => (**known).clone(),
                None => Sheets::new(),
            };
            for (name, cells) in sheets {
                all.entry(name).or_default().extend(cells);
            }
            tx.set_linked_cells(&slot, all.into())?;
        }
        self.names
            .into_iter()
            .try_for_each(|name| tx.set_defined_name(name))
    }
}
