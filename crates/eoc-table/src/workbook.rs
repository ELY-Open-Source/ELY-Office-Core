use eoc_model::{
    CalculatedValue, CellAddress, CellKind, CellValue, CommentId, DefinedName, Document, Model,
    ModelError, Object, ObjectId, SheetDrawing, SheetPermissions, SheetProtection, SheetVisibility,
    Snapshot, Table, Transaction, Version, WORKSHEET_COLUMNS, WORKSHEET_ROWS, Worksheet,
};

use crate::formula::{self, Reference, quote_sheet, valid_name, valid_sheet_name};

pub fn table(model: &Model, id: ObjectId) -> Result<&Table, ModelError> {
    match model.object(id)? {
        Object::Table(table) if model.sheet(id).is_some() => Ok(table),
        _ => Err(ModelError::InvalidLocation),
    }
}

/// Like `table`, also for a sheet whose name the workbook cannot use, as when two have the same.
pub fn cells(model: &Model, id: ObjectId) -> Result<&Table, ModelError> {
    match model.object(id)? {
        Object::Table(table) => Ok(table),
        _ => Err(ModelError::InvalidLocation),
    }
}

fn properties(model: &Model, id: ObjectId) -> Result<&Worksheet, ModelError> {
    model.sheet(id).ok_or(ModelError::MissingObject(id))
}

fn available(model: &Model, name: &str, existing: Option<ObjectId>) -> Result<(), ModelError> {
    if !valid_sheet_name(name) {
        return Err(ModelError::InvalidSheetName);
    }
    if model
        .sheet_by_name(name)
        .is_some_and(|id| Some(id) != existing)
    {
        return Err(ModelError::NameConflict);
    }
    Ok(())
}

fn empty() -> Result<Table, ModelError> {
    Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).map_err(|_| ModelError::InvalidLocation)
}

fn named(name: &str) -> Worksheet {
    Worksheet {
        name: name.to_owned(),
        visibility: SheetVisibility::Visible,
        protection: SheetProtection::None,
    }
}

/// The result of a formula. Before its calculation this is the value that the file holds.
/// It can be out of date, so what shows it has to say so. None for a formula without any value.
pub fn last_value(snapshot: &Snapshot, at: CellAddress) -> Option<CalculatedValue> {
    if let Some(value) = snapshot.shown_result(at) {
        return Some(value.clone());
    }
    let Object::Table(table) = snapshot.model().object(at.table).ok()? else {
        return None;
    };
    let cell = table.cell(at.row, at.column)?;
    let formula = matches!(table.value(at.row, at.column), CellValue::Formula(_));
    (formula && !cell.text.is_empty()).then(|| CalculatedValue::Text(cell.text.clone()))
}

pub fn new_workbook() -> Result<Document, ModelError> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(empty()?))?;
    model.set_sheet(id, named("Sheet1"))?;
    Document::new(model)
}

pub fn add_sheet(tx: &mut Transaction<'_>, name: &str) -> Result<ObjectId, ModelError> {
    available(tx.model(), name, None)?;
    let id = tx.insert(Object::Table(empty()?))?;
    tx.set_sheet(id, named(name))?;
    Ok(id)
}

pub fn move_sheet(tx: &mut Transaction<'_>, id: ObjectId, index: usize) -> Result<(), ModelError> {
    properties(tx.model(), id)?;
    let position = tx
        .model()
        .order()
        .iter()
        .enumerate()
        .filter(|(_, key)| tx.model().sheet(**key).is_some())
        .nth(index)
        .ok_or(ModelError::InvalidLocation)?
        .0;
    rewrite(tx, id, SheetChange::Move(position))?;
    tx.move_to(id, position)
}

pub fn copy_sheet(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    name: &str,
) -> Result<ObjectId, ModelError> {
    available(tx.model(), name, None)?;
    let mut copy = properties(tx.model(), id)?.clone();
    crate::controls::check_copy(tx.model(), id)?;
    let new = tx.duplicate(id)?;
    copy.name = name.to_owned();
    let permissions = tx.model().sheet_permissions(id);
    tx.set_sheet(new, copy)?;
    tx.set_sheet_permissions(new, permissions)?;
    rewrite(tx, id, SheetChange::Copy(new, name))?;
    crate::controls::copied(tx, id, new)?;
    Ok(new)
}

fn has_other_visible(model: &Model, id: ObjectId) -> bool {
    model.order().iter().any(|&other| {
        other != id
            && model
                .sheet(other)
                .is_some_and(|s| s.visibility == SheetVisibility::Visible)
    }) || model
        .other_tabs()
        .iter()
        .any(|tab| tab.visibility == SheetVisibility::Visible)
}

pub fn set_visibility(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    visibility: SheetVisibility,
) -> Result<(), ModelError> {
    let mut spec = properties(tx.model(), id)?.clone();
    if visibility != SheetVisibility::Visible && !has_other_visible(tx.model(), id) {
        return Err(ModelError::LastSheet);
    }
    spec.visibility = visibility;
    tx.set_sheet(id, spec)
}

pub(crate) fn is_protected(model: &Model, id: ObjectId) -> bool {
    model
        .sheet(id)
        .is_some_and(|sheet| sheet.protection != SheetProtection::None)
}

/// Copies bring their formats unless the protection of the worksheet refuses formats.
pub(crate) fn takes_formats(model: &Model, id: ObjectId) -> bool {
    !is_protected(model, id) || model.sheet_permissions(id).format_cells
}

pub fn protect_sheet(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    protect: bool,
) -> Result<(), ModelError> {
    let mut spec = properties(tx.model(), id)?.clone();
    spec.protection = if protect {
        SheetProtection::Locked
    } else {
        SheetProtection::None
    };
    tx.set_sheet(id, spec)?;
    // The plain protection locks only cells and the structure.
    let permissions = SheetPermissions {
        objects: protect,
        scenarios: protect,
        ..SheetPermissions::default()
    };
    tx.set_sheet_permissions(id, permissions)
}

pub fn define_name(
    tx: &mut Transaction<'_>,
    sheet: Option<ObjectId>,
    name: &str,
    source: &str,
) -> Result<(), ModelError> {
    if !valid_name(name) {
        return Err(ModelError::InvalidSheetName);
    }
    if tx.model().defined_name(sheet, name).is_some() {
        return Err(ModelError::NameConflict);
    }
    let source = crate::edit::entered(tx.model(), sheet, source)?;
    tx.set_defined_name(DefinedName {
        sheet,
        name: name.to_owned(),
        formula: if source.starts_with('=') {
            source
        } else {
            format!("={source}")
        },
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SheetImpact {
    Formula(CellAddress),
    Comment(CommentId),
    Rule {
        sheet: ObjectId,
        index: usize,
    },
    Sparkline(CellAddress),
    Name {
        sheet: Option<ObjectId>,
        name: String,
    },
    Object(ObjectId),
    /// A control that loses its cells, a slicer that goes with its table, or a slicer or timeline that
    /// stays without its pivot table.
    Drawing {
        sheet: ObjectId,
        index: usize,
    },
}

pub struct SheetRemoval {
    version: Version,
    id: ObjectId,
    impacts: Vec<SheetImpact>,
}

impl SheetRemoval {
    pub fn impacts(&self) -> &[SheetImpact] {
        &self.impacts
    }

    pub fn confirm(&self, document: &Document) -> Result<Snapshot, ModelError> {
        document.edit(self.version, |tx| {
            if self
                .impacts
                .iter()
                .any(|i| matches!(i, SheetImpact::Object(_) | SheetImpact::Sparkline(_)))
            {
                return Err(ModelError::SheetInUse(self.id));
            }
            for impact in &self.impacts {
                if let SheetImpact::Comment(key) = impact {
                    tx.remove_comment(*key)?;
                }
            }
            crate::controls::forget(tx, self.id)?;
            crate::slicers::forget(tx, self.id)?;
            crate::slicers::leave(tx, self.id)?;
            rewrite(tx, self.id, SheetChange::Delete)?;
            crate::pivot::lose_source(tx, self.id)?;
            tx.remove(self.id)?;
            Ok(())
        })
    }
}

fn names_sheet(model: &Model, id: ObjectId, reference: &Reference) -> bool {
    reference.workbook.is_none()
        && [reference.sheet.as_ref(), reference.end_sheet.as_ref()]
            .into_iter()
            .flatten()
            .any(|name| model.sheet_by_name(name) == Some(id))
}

fn span(model: &Model, reference: &Reference) -> Option<(usize, usize)> {
    if reference.workbook.is_some() {
        return None;
    }
    let index = |name: &str| {
        let target = model.sheet_by_name(name)?;
        model.order().iter().position(|&key| key == target)
    };
    Some((
        index(reference.sheet.as_deref()?)?,
        index(reference.end_sheet.as_deref()?)?,
    ))
}

fn affected(model: &Model, source: &str, id: ObjectId) -> Result<bool, ModelError> {
    if !source.contains('!') {
        return Ok(false);
    }
    let parsed = formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
    Ok(parsed.references().iter().any(|r| {
        names_sheet(model, id, r)
            || span(model, r).is_some_and(|(a, b)| model.order()[a.min(b)..=a.max(b)].contains(&id))
    }))
}

#[derive(Clone, Copy)]
enum SheetChange<'a> {
    Rename(&'a str),
    Copy(ObjectId, &'a str),
    Move(usize),
    Delete,
}

impl SheetChange<'_> {
    fn applies(self, owner: Option<ObjectId>, id: ObjectId) -> bool {
        match self {
            Self::Copy(copy, _) => owner == Some(copy),
            Self::Delete => owner != Some(id),
            _ => true,
        }
    }
}

fn changed_formula(
    model: &Model,
    source: &str,
    id: ObjectId,
    change: SheetChange<'_>,
) -> Result<Option<String>, ModelError> {
    if !source.contains('!') {
        return Ok(None);
    }
    let parsed = formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
    let mut updated = None;
    for reference in parsed
        .references()
        .iter()
        .rev()
        .filter(|r| names_sheet(model, id, r))
    {
        let ends = span(model, reference);
        let new = match change {
            SheetChange::Rename(name) => Some(name),
            SheetChange::Copy(_, _) if ends.is_some_and(|(a, b)| a != b) => continue,
            SheetChange::Copy(_, name) => Some(name),
            SheetChange::Move(to) => {
                let Some((a, b)) = ends else { continue };
                let (old, other) = if model.order()[a] == id {
                    (a, b)
                } else {
                    (b, a)
                };
                if !((old < other && to >= other) || (old > other && to <= other)) {
                    continue;
                }
                None
            }
            SheetChange::Delete => None,
        };
        let output = updated.get_or_insert_with(|| source.to_owned());
        let survivor = ends.and_then(|(a, b)| {
            if a == b {
                return None;
            }
            let (removed, other) = if model.order()[a] == id {
                (a, b)
            } else {
                (b, a)
            };
            let mut iter = model.order()[a.min(b)..=a.max(b)]
                .iter()
                .filter_map(|&key| (key != id).then(|| model.sheet(key)).flatten());
            if removed < other {
                iter.next()
            } else {
                iter.next_back()
            }
        });
        if let Some(name) = new.or_else(|| survivor.map(|s| s.name.as_str())) {
            let start = reference
                .sheet
                .as_deref()
                .ok_or(ModelError::InvalidFormula)?;
            let select = |title: &str| {
                if model.sheet_by_name(title) == Some(id) {
                    name.to_owned()
                } else {
                    title.to_owned()
                }
            };
            let mut title = select(start);
            if let Some(end) = &reference.end_sheet
                && select(end) != title
            {
                title.push(':');
                title.push_str(&select(end));
            }
            let span = reference
                .qualifier
                .clone()
                .ok_or(ModelError::InvalidFormula)?;
            output.replace_range(span, &quote_sheet(&title));
        } else {
            output.replace_range(reference.bytes.clone(), "#REF!");
        }
    }
    if let Some(text) = &updated {
        formula::parse(text).map_err(|_| ModelError::InvalidFormula)?;
    }
    Ok(updated)
}

pub fn removal(snapshot: &Snapshot, id: ObjectId) -> Result<SheetRemoval, ModelError> {
    let model = snapshot.model();
    model.check_complete()?;
    properties(model, id)?;
    if !has_other_visible(model, id) {
        return Err(ModelError::LastSheet);
    }
    let mut impacts = Vec::new();
    for &key in model.order() {
        if key == id || model.sheet(key).is_none() {
            continue;
        }
        let sheet = table(model, key)?;
        for (index, rule) in sheet.annotations().rules.iter().enumerate() {
            for source in &rule.formulas {
                if affected(model, source, id)? {
                    impacts.push(SheetImpact::Rule { sheet: key, index });
                    break;
                }
            }
        }
        for spark in &sheet.annotations().sparklines {
            if spark.source.table == id {
                impacts.push(SheetImpact::Sparkline(spark.anchor));
            }
        }
        let bound = |drawing: &SheetDrawing| {
            crate::slicers::shows_pivot_of(drawing, id)
                && !crate::slicers::outlives(model, drawing, id)
        };
        if sheet.plotted_ranges().any(|range| range.table == id)
            || sheet.drawings().iter().any(bound)
        {
            impacts.push(SheetImpact::Object(key));
        }
        impacts.extend(
            sheet
                .drawings()
                .iter()
                .enumerate()
                .filter(|(_, drawing)| {
                    crate::controls::uses(drawing, id)
                        || crate::slicers::belongs_to(model, drawing, id)
                        || crate::slicers::shows_pivot_of(drawing, id)
                })
                .map(|(index, _)| SheetImpact::Drawing { sheet: key, index }),
        );
        for (row, column) in sheet.indexed_cells(CellKind::Formula) {
            let source = sheet
                .formula(row, column)
                .ok_or(ModelError::InvalidFormula)?;
            if affected(model, source, id)? {
                impacts.push(SheetImpact::Formula(CellAddress {
                    table: key,
                    row,
                    column,
                }));
            }
        }
    }
    for name in model.defined_names() {
        if name.sheet == Some(id) || affected(model, &name.formula, id)? {
            impacts.push(SheetImpact::Name {
                sheet: name.sheet,
                name: name.name.clone(),
            });
        }
    }
    impacts.extend(
        model
            .cell_comments(id)
            .map(|(_, key)| SheetImpact::Comment(key)),
    );
    impacts.extend(model.dependents(id)?.map(SheetImpact::Object));
    Ok(SheetRemoval {
        version: snapshot.version(),
        id,
        impacts,
    })
}

fn rewrite(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    change: SheetChange<'_>,
) -> Result<(), ModelError> {
    let model = tx.model();
    model.check_complete()?;
    let mut replacements = Vec::new();
    for &key in model.order() {
        if !change.applies(Some(key), id) || model.sheet(key).is_none() {
            continue;
        }
        let current = table(model, key)?;
        let mut updated = None;
        for (row, column) in current.indexed_cells(CellKind::Formula) {
            let source = current
                .formula(row, column)
                .ok_or(ModelError::InvalidFormula)?;
            if let Some(source) = changed_formula(model, source, id, change)? {
                let next = updated.get_or_insert_with(|| current.clone());
                next.set_value(row, column, eoc_model::CellValue::Formula(source))
                    .map_err(|_| ModelError::InvalidFormula)?;
            }
        }
        if !current.annotations().rules.is_empty() {
            let mut annotations = current.annotations().clone();
            for rule in &mut annotations.rules {
                for source in &mut rule.formulas {
                    if let Some(formula) = changed_formula(model, source, id, change)? {
                        *source = formula;
                    }
                }
            }
            if &annotations != current.annotations() {
                updated
                    .get_or_insert_with(|| current.clone())
                    .set_annotations(annotations)
                    .map_err(|_| ModelError::InvalidLocation)?;
            }
        }
        crate::structured::map_templates(current, &mut updated, |source| {
            changed_formula(model, source, id, change)
        })?;
        if let Some(mut sheet) = updated {
            crate::remap::rewritten(current, &mut sheet)?;
            replacements.push((key, sheet));
        }
    }
    let mut names = Vec::new();
    for name in model.defined_names() {
        if change.applies(name.sheet, id)
            && let Some(formula) = changed_formula(model, &name.formula, id, change)?
        {
            names.push(DefinedName {
                formula,
                ..name.clone()
            });
        }
    }
    for (key, sheet) in replacements {
        tx.replace(key, Object::Table(sheet))?;
    }
    for name in names {
        tx.set_defined_name(name)?;
    }
    Ok(())
}

pub fn rename_sheet(tx: &mut Transaction<'_>, id: ObjectId, name: &str) -> Result<(), ModelError> {
    available(tx.model(), name, Some(id))?;
    let mut spec = properties(tx.model(), id)?.clone();
    if spec.name == name {
        return Ok(());
    }
    rewrite(tx, id, SheetChange::Rename(name))?;
    spec.name = name.to_owned();
    tx.set_sheet(id, spec)
}
