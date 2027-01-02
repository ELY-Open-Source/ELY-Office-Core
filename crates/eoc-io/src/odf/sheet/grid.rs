use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    CellDirection, CellReading, GridPanes, GridTracks, Model, Object, SheetProtection,
    SheetVisibility, Table, WorksheetGrid,
};
use roxmltree::Node;

use super::rules;
use super::{
    COLUMN_GROUPS, COLUMN_REPEAT, COLUMNS, OFFICE, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, append,
    axis, cells, extent,
};
use crate::odf::{CONTENT, STYLES, body, guard, units};
use crate::xml::{Edits, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

mod emit;
mod font;
mod look;
pub(super) mod merge;
mod numbers;

pub(in crate::odf) fn writes_number(code: &str, since_13: bool) -> bool {
    numbers::encode(code, "n", since_13).is_ok()
}
pub(crate) use numbers::{NS as NUMBER, decode as decode_number, encode as encode_number};
mod print;
pub(super) use print::addresses as print_addresses;
mod read;
mod settings;
pub(super) mod styles;
#[cfg(test)]
mod tests;

const SHEET: &str = "table";
const ROW: &str = "table-row";
const COLUMN: &str = "table-column";
const CELL: &str = "table-cell";
const DEFAULT: &str = "default-cell-style-name";

pub(super) fn checkpoint(step: usize) -> Result<()> {
    if step.is_multiple_of(256) {
        crate::stream::checkpoint()?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Axis {
    family: &'static str,
    repeat: &'static str,
    groups: &'static [&'static str],
    group: &'static str,
    limit: u32,
}

const ROW_AXIS: Axis = Axis {
    family: ROW,
    repeat: ROW_REPEAT,
    groups: ROW_GROUPS,
    group: "table-row-group",
    limit: ROWS,
};
const COLUMN_AXIS: Axis = Axis {
    family: COLUMN,
    repeat: COLUMN_REPEAT,
    groups: COLUMN_GROUPS,
    group: "table-column-group",
    limit: COLUMNS,
};

#[derive(Default)]
pub(in crate::odf) struct Reader<'a, 'i> {
    pub(super) catalog: styles::Catalog<'a, 'i>,
    pages: print::Pages<'a, 'i>,
    views: BTreeMap<String, settings::View>,
    system: Option<eoc_table::format::DateSystem>,
}

impl<'a, 'i> Reader<'a, 'i> {
    pub(in crate::odf) fn new(
        root: Node<'a, 'i>,
        styles: Option<Node<'a, 'i>>,
        parts: &Parts,
    ) -> Result<Self> {
        Ok(Self {
            catalog: styles::Catalog::new(root, styles)?,
            pages: print::Pages::new(styles)?,
            views: settings::read(parts)?,
            system: Some(super::dates::epoch(root)?),
        })
    }

    /// The font of cells without a style.
    pub(in crate::odf) fn text_defaults(&self) -> eoc_model::Format {
        self.catalog.plain.defaults()
    }

    pub(super) fn epoch(&self) -> eoc_table::format::DateSystem {
        self.system.unwrap_or(eoc_table::format::DateSystem::ODF)
    }

    pub(super) fn read_print(
        &self,
        sheet: Node<'_, '_>,
        id: eoc_model::ObjectId,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        let (value, unknown) = print::read(self, sheet, id, remaining)?;
        if value != eoc_model::SheetPrintSettings::default() {
            let Object::Table(table) = model.object(id)? else {
                return Err(Error::InvalidPackage);
            };
            let mut table = table.clone();
            table
                .set_print_settings(value)
                .map_err(|_| Error::InvalidPackage)?;
            model.replace(id, Object::Table(table))?;
        }
        if unknown | self.catalog.unread.take() {
            model.report(
                eoc_model::DiagnosticKind::UnknownLayoutOption,
                eoc_model::Location::Object(id),
            )?;
        }
        Ok(())
    }

    pub(super) fn apply(
        &self,
        sheet: Node<'_, '_>,
        table: &mut Table,
        remaining: &mut usize,
    ) -> Result<()> {
        let view = sheet
            .attribute((TABLE, "name"))
            .and_then(|name| self.views.get(name))
            .copied()
            .unwrap_or_default();
        let mut grid = read::load(sheet, &self.catalog, view, remaining)?;
        numbers::read(sheet, &self.catalog, Some(table), &mut grid, remaining)?;
        if grid != WorksheetGrid::default() {
            *table.grid_mut() = grid;
        }
        Ok(())
    }
}

pub(in crate::odf) fn write(before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    save(Some(before), after, out)
}

pub(super) fn convert(model: &Model, out: &mut Parts) -> Result<()> {
    save(None, model, out)
}

fn save(before: Option<&Model>, model: &Model, out: &mut Parts) -> Result<()> {
    font::write_defaults(before, model, out)?;
    let source = out.text(CONTENT)?;
    let tree = parse(source)?;
    let root = tree.root_element();
    let version = root
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?;
    let external = out
        .contains(STYLES)
        .then(|| crate::odf::styles(out, version))
        .transpose()?;
    let extended = version == "1.4"
        && (crate::odf::extension(root).is_some()
            || external
                .as_ref()
                .is_some_and(|s| crate::odf::extension(s.root_element()).is_some()));
    let reader = Reader::new(root, external.as_ref().map(|doc| doc.root_element()), out)?;
    let mut display = crate::conversion::sheets::table_styles(
        root,
        external.as_ref().map(|doc| doc.root_element()),
    )?;
    let mut styles = styles::Writer::new(&reader.catalog);
    let mut edits = Edits::default();
    let mut views = Vec::new();
    let mut changed = BTreeSet::new();
    let mut remaining = MAX_EXPANDED_BYTES;
    let body = body(root, DocumentApp::Table)?;
    let mut rules = rules::Writer::new(body, &reader.catalog)?;
    let mut sheets = units(body, DocumentApp::Table);
    let empty = WorksheetGrid::default();
    for &id in model.order() {
        crate::stream::checkpoint()?;
        let node = sheets.next().ok_or(Error::Unrepresentable)?;
        let Object::Table(table) = model.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        let name = node.attribute((TABLE, "name")).unwrap_or_default();
        let old_name = before
            .and_then(|old| old.sheet(id))
            .map(|s| s.name.as_str());
        let old_view = old_name
            .and_then(|previous| reader.views.get(previous))
            .copied()
            .unwrap_or_default();
        let mut view = old_view;
        let old = read::load(node, &reader.catalog, old_view, &mut remaining)?;
        let table = &*anchored(table)?;
        let formats = numbers::changes(node, &reader.catalog, table, &mut remaining)?;
        let old_rules = match before.map(|m| m.object(id)) {
            Some(Ok(Object::Table(t))) => t.annotations().rules.as_slice(),
            None | Some(Err(eoc_model::ModelError::MissingObject(_))) => &[],
            _ => return Err(Error::Unrepresentable),
        };
        // Shapes stay as stored, so a change of their cells or chart ranges has no written form.
        if let Some(before) = before {
            let kept = match before.object(model.copy_source(id).unwrap_or(id)) {
                Ok(Object::Table(old)) => old.drawings(),
                _ => &[],
            };
            if kept != table.drawings() {
                let changed = eoc_model::changed_charts(kept, table.drawings());
                return Err(match changed.first() {
                    Some(&(drawing, loss)) => {
                        Error::Model(eoc_model::ModelError::chart_loss(id, Some(drawing), loss))
                    }
                    None => Error::Unrepresentable,
                });
            }
        }
        let new_rules = &table.annotations().rules;
        let bindings = rules.sheet(node, old_rules, model, id)?;
        let new = table.grid().unwrap_or(&empty);
        new.validate(ROWS, COLUMNS)?;
        let grid_changed = !old.same_layout(new);
        let mut visible = None;
        if before.is_some()
            && let Some(spec) = model.sheet(id)
        {
            if spec.visibility == SheetVisibility::VeryHidden {
                return Err(Error::Unrepresentable);
            }
            if crate::conversion::sheets::ods_sheet(node, &mut display)?.visibility
                != spec.visibility
            {
                visible = Some(spec.visibility == SheetVisibility::Visible);
                styles::attr(node, TABLE, "display", None, &mut edits)?;
            }
        }
        if old.rtl != new.rtl || visible.is_some() {
            let name = styles.sheet(node, (old.rtl != new.rtl).then_some(new.rtl), visible)?;
            styles::attr(node, TABLE, "style-name", Some(&name), &mut edits)?;
        }
        let previous = super::protection(node)?;
        if previous != SheetProtection::None
            && model.sheet(id).is_none()
            && !matches!(before.map(|old| old.object(id)).transpose()?, Some(Object::Table(source)) if source == table)
        {
            return Err(Error::Unrepresentable);
        }
        let target = model.sheet(id).map_or(previous, |s| s.protection);
        // Only what the user changed matters. Protecting a worksheet sets the last two options itself.
        if target != SheetProtection::None
            && let Some(before) = before
        {
            let old = before.sheet_permissions(id).options();
            let new = model.sheet_permissions(id).options();
            let changed = old.iter().zip(&new).take(11).find(|(a, b)| a != b);
            if let Some((_, (option, _))) = changed {
                return Err(Error::UnsupportedPermission { sheet: id, option });
            }
        }
        let key = super::key(node)?;
        let new_key = match before {
            Some(_) => model.protection_key(Some(id)),
            None => key.as_ref(),
        };
        let relocked = previous != target || key.as_ref() != new_key;
        if relocked
            || visible.is_some()
            || grid_changed
            || !formats.is_empty()
            || old_rules != new_rules
            || old_view != settings::View::default()
        {
            changed.insert(id);
        }
        if relocked {
            if matches!(previous, SheetProtection::Source)
                || matches!(target, SheetProtection::Source)
                || name.is_empty()
            {
                return Err(Error::Unrepresentable);
            }
            styles::attr(
                node,
                TABLE,
                "protected",
                (target == SheetProtection::Locked).then_some("true"),
                &mut edits,
            )?;
            let values = guard::values(new_key)?;
            for (name, value) in guard::KEYS.into_iter().zip(&values) {
                styles::attr(node, TABLE, name, value.as_deref(), &mut edits)?;
            }
        }
        if grid_changed || !formats.is_empty() || !bindings.is_empty() {
            if previous == SheetProtection::Source {
                return Err(Error::Unrepresentable);
            }
            emit::patch(node, &old, new, formats, bindings, &mut styles, &mut edits)?;
            if old.rows.default_size() != new.rows.default_size() {
                view.rows = new.rows.default_size();
            }
            if old.columns.default_size() != new.columns.default_size() {
                view.columns = new.columns.default_size();
            }
            view.panes = new.panes();
        }
        if old_rules != new_rules {
            if previous == SheetProtection::Source {
                return Err(Error::Unrepresentable);
            }
            rules::scales::write(node, old_rules, new_rules, model, &mut edits, extended)?;
        }
        if old_view != view || old_name.is_some_and(|s| s != name && out.contains(settings::PATH)) {
            if name.is_empty() {
                return Err(Error::Unrepresentable);
            }
            views.push(settings::Change {
                old: old_name.map(str::to_owned),
                name: name.to_owned(),
                before: old_view,
                after: view,
            });
        }
    }
    if sheets.count() != 0 {
        return Err(Error::Unrepresentable);
    }
    styles.save(root, &mut edits)?;
    let conditional = rules.save(&mut edits)?;
    let content = crate::odf::preserve_extension(root, edits.apply(source)?)?;
    let version = version.to_owned();
    if content != source {
        parse(&content)?;
        out.set(CONTENT, content)?;
    }
    conditional.save(out, &version)?;
    settings::write(before, model, out, &version, views)?;
    print::save(before, model, out, &mut changed)?;
    if !changed.is_empty() {
        verify(model, out, &version, &changed, before.is_some())?;
    }
    Ok(())
}

// Merged outlines belong to the anchor in this format, so all outer cells must agree on them.
fn anchored(table: &Table) -> Result<Cow<'_, Table>> {
    if table
        .grid()
        .is_none_or(|grid| grid.anchor_borders || grid.looks().next().is_none())
    {
        return Ok(Cow::Borrowed(table));
    }
    let (grid, uneven) = table.with_anchor_borders(true)?;
    if !uneven.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let mut next = table.clone();
    *next.grid_mut() = grid;
    Ok(Cow::Owned(next))
}

fn verify(
    model: &Model,
    out: &Parts,
    version: &str,
    changed: &BTreeSet<eoc_model::ObjectId>,
    native: bool,
) -> Result<()> {
    let tree = parse(out.text(CONTENT)?)?;
    let root = tree.root_element();
    let external = out
        .contains(STYLES)
        .then(|| crate::odf::styles(out, version))
        .transpose()?;
    let styles = external.as_ref().map(|doc| doc.root_element());
    let reader = Reader::new(root, styles, out)?;
    let rulebook = rules::Reader::new(body(root, DocumentApp::Table)?, &reader)?;
    let mut display = crate::conversion::sheets::table_styles(root, styles)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let empty = WorksheetGrid::default();
    for (node, &id) in units(body(root, DocumentApp::Table)?, DocumentApp::Table).zip(model.order())
    {
        crate::stream::checkpoint()?;
        if !changed.contains(&id) {
            continue;
        }
        let Object::Table(table) = model.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        let view = node
            .attribute((TABLE, "name"))
            .and_then(|name| reader.views.get(name))
            .copied()
            .unwrap_or_default();
        let written = rulebook.rules(node, model, id, &mut remaining)?;
        rules::verify(&table.annotations().rules, &written, true)?;
        let (printed, _) = print::read(&reader, node, id, &mut remaining)?;
        if !printed.equivalent(table.print_settings()) {
            return Err(Error::Unrepresentable);
        }
        let actual = read::load(node, &reader.catalog, view, &mut remaining)?;
        let expected = anchored(table)?;
        if !emit::equivalent(node, expected.grid().unwrap_or(&empty), &actual)? {
            return Err(Error::Unrepresentable);
        }
        if !numbers::changes(node, &reader.catalog, table, &mut remaining)?.is_empty() {
            return Err(Error::Unrepresentable);
        }
        if let Some(spec) = model.sheet(id)
            && (super::protection(node)? != spec.protection
                || native && super::key(node)?.as_ref() != model.protection_key(Some(id))
                || native
                    && crate::conversion::sheets::ods_sheet(node, &mut display)?.visibility
                        != spec.visibility)
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}
