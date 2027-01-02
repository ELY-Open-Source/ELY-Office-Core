use super::{Tabs, child, children, number, print_names};
use crate::{
    Error, Parts, Result,
    conversion::Sheet,
    opc::Opc,
    xml::{self, Edits},
};
use eoc_model::{
    DefinedName, DiagnosticKind, Location, Model, ModelError, ObjectId, OtherTab, SheetProtection,
    Tab, Worksheet,
};
use eoc_table::organize::{FILTER_DATABASE, filter_database};
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet};

/// Names in document order. Only the first sheet of a repeated name keeps it, loaded or not.
#[derive(Default)]
pub(crate) struct Names(BTreeSet<String>);

impl Names {
    pub(crate) fn skip(&mut self, spec: &Result<Sheet>) {
        if let Ok(tab) = spec {
            self.claim(&tab.name);
        }
    }

    fn claim(&mut self, name: &str) -> bool {
        !name.is_empty() && self.0.insert(name.to_uppercase())
    }
}

pub(crate) fn record(
    names: &mut Names,
    model: &mut Model,
    id: ObjectId,
    part: &str,
    node: Node<'_, '_>,
    spec: Result<Sheet>,
    protection: SheetProtection,
) -> Result<()> {
    match spec {
        Ok(tab) if names.claim(&tab.name) => {
            model.set_sheet(
                id,
                Worksheet {
                    name: tab.name,
                    visibility: tab.visibility,
                    protection,
                },
            )?;
        }
        Ok(_) | Err(Error::InvalidXml | Error::Unrepresentable) => {
            if protection != SheetProtection::None {
                model.report(DiagnosticKind::ProtectedRegion, Location::Object(id))?;
            }
            eprintln!("stage=sheet_properties object={id:?} code=Unrepresentable");
            model.report(
                DiagnosticKind::UnsupportedObject,
                Location::Source {
                    part: part.into(),
                    bytes: node.range(),
                    object: None,
                },
            )?;
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

pub(super) fn defined_names(
    root: Node<'_, '_>,
    model: &mut Model,
    start: usize,
    loaded: &[ObjectId],
    (positions, total): (&[usize], usize),
    remaining: &mut usize,
) -> Result<()> {
    let Some(list) = child(root, "definedNames")? else {
        return Ok(());
    };
    for node in children(list, "definedName") {
        let index = node
            .attribute("localSheetId")
            .map(number)
            .transpose()?
            .map(|i| i as usize);
        let sheet = match index {
            Some(i) if i >= total => return Err(Error::InvalidPackage),
            // Names of a tab without cells stay in the file.
            Some(i) => match positions
                .binary_search(&i)
                .ok()
                .and_then(|i| loaded.get(i.checked_sub(start)?))
            {
                Some(&id) => Some(id),
                None => continue,
            },
            None if start == 0 => None,
            None => continue,
        };
        let name = super::decode_name(node.attribute("name").ok_or(Error::InvalidXml)?)?;
        let expression = print_names::text(node, &name)?;
        if name.trim().is_empty()
            || expression.trim().is_empty()
            || model.defined_name(sheet, &name).is_some()
        {
            return Err(Error::InvalidXml);
        }
        let hidden = super::constraints::flag(node, "hidden")?.unwrap_or(false);
        if print_names::read(model, sheet, &name, &expression, remaining)? {
            continue;
        }
        model.set_defined_name(DefinedName {
            sheet,
            name: name.clone(),
            formula: format!("={expression}"),
        })?;
        if hidden {
            model.set_defined_name_hidden(sheet, &name, true)?;
        }
    }
    Ok(())
}

pub(super) fn names_changed(before: &Model, after: &Model) -> bool {
    !before.defined_names().eq(after.defined_names())
        || after.defined_names().any(|n| {
            before.defined_name_hidden(n.sheet, &n.name)
                != after.defined_name_hidden(n.sheet, &n.name)
        })
        || (!before.tabs().eq(after.tabs())
            && (!after.other_tabs().is_empty() || after.defined_names().any(|n| n.sheet.is_some())))
}

fn index(model: &Model, id: ObjectId) -> Result<usize> {
    model
        .tab_index(id)
        .ok_or(Error::Model(ModelError::MissingObject(id)))
}

/// Records chart, dialog and macro sheets, and reports each of them as not shown.
pub(super) fn other_tabs(book: &Opc<'_>, model: &mut Model, tabs: &Tabs<'_, '_>) -> Result<()> {
    let mut sheets_before = 0;
    for (node, kind, part) in &tabs.all {
        let Some(kind) = *kind else {
            sheets_before += 1;
            continue;
        };
        let size = book.xml(part)?.len();
        let location = Location::Source {
            part: part.as_str().into(),
            bytes: 0..size,
            object: None,
        };
        model.report(DiagnosticKind::UnsupportedObject, location)?;
        let spec = crate::conversion::sheets::xlsx_sheet(*node)?;
        let tab = OtherTab {
            name: spec.name,
            visibility: spec.visibility,
            kind,
            part: part.clone(),
            sheets_before,
            drawings: Vec::new(),
        };
        // A second tab of the same name is only reported. The writer refuses to change such a list.
        match model.record_tab(tab) {
            Err(ModelError::NameConflict) => {}
            result => result?,
        }
    }
    Ok(())
}

pub(super) fn definition(entry: &DefinedName, model: &Model, ns: &str) -> Result<String> {
    let scope = entry
        .sheet
        .map(|id| index(model, id))
        .transpose()?
        .map(|i| format!(r#" localSheetId="{i}""#))
        .unwrap_or_default();
    let name = super::encode_name(&entry.name)?;
    let hidden = if model.defined_name_hidden(entry.sheet, &entry.name) {
        r#" hidden="1""#
    } else {
        ""
    };
    let body = super::typed::formula_xml(&entry.formula)?;
    let space = crate::xml::space(&body);
    Ok(format!(
        r#"<definedName xmlns="{ns}" name="{name}"{scope}{hidden}{space}>{body}</definedName>"#
    ))
}

pub(super) fn write_names(
    before: &Model,
    after: &Model,
    parts: &mut Parts,
    path: &str,
) -> Result<()> {
    for &id in after.order() {
        if !after.defined_name_hidden(Some(id), FILTER_DATABASE) {
            continue;
        }
        let source = after.copy_source(id).unwrap_or(id);
        if matches!(filter_database(before, source), Ok(Some(_)))
            && !matches!(filter_database(after, id), Ok(Some(_)))
        {
            return Err(Error::Unrepresentable);
        }
    }
    if !names_changed(before, after) && !print_names::changed(before, after) {
        return Ok(());
    }
    let text = parts.text(path)?;
    let xml = xml::parse(text)?;
    let root = xml.root_element();
    let ns = root.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let list = child(root, "definedNames")?;
    let old_tabs = before.tabs().collect::<Vec<_>>();
    let mut edits = Edits::default();
    let printed = print_names::generated(after, root)?;
    let mut pending: BTreeMap<_, _> = after
        .defined_names()
        .chain(&printed)
        .map(|n| ((n.sheet, n.name.to_uppercase()), n))
        .collect();
    if let Some(list) = list {
        if list.parent() != Some(root) {
            return Err(Error::Unrepresentable);
        }
        for item in children(list, "definedName") {
            if item.parent() != Some(list) {
                return Err(Error::Unrepresentable);
            }
            let scope = item.attribute("localSheetId").map(number).transpose()?;
            let sheet = match scope.map(|n| old_tabs.get(n as usize)) {
                None => None,
                Some(Some(Tab::Sheet(id))) => Some(*id),
                Some(Some(Tab::Other(tab))) => {
                    let at = after
                        .tabs()
                        .position(|t| matches!(t, Tab::Other(new) if new.part == tab.part))
                        .ok_or(Error::Unrepresentable)?;
                    if Some(at) != scope.map(|n| n as usize) {
                        let attr = item
                            .attribute_node("localSheetId")
                            .ok_or(Error::InvalidXml)?;
                        edits.replace(attr.range_value(), at.to_string());
                    }
                    continue;
                }
                Some(None) => return Err(Error::InvalidXml),
            };
            let name = super::decode_name(item.attribute("name").ok_or(Error::InvalidXml)?)?;
            let printing = print_names::owned(before, sheet, &name);
            let Some(new) = pending.remove(&(sheet, name.to_uppercase())) else {
                if printing && !print_names::removable(item) {
                    return Err(Error::Unrepresentable);
                }
                edits.replace(item.range(), String::new());
                continue;
            };
            if printing != print_names::owned(after, sheet, &name) {
                return Err(Error::Unrepresentable);
            }
            if !printing && new.name != name {
                let attr = item.attribute_node("name").ok_or(Error::InvalidXml)?;
                edits.replace(attr.range_value(), super::encode_name(&new.name)?);
            }
            let hidden = after.defined_name_hidden(new.sheet, &new.name);
            if !printing && hidden != super::constraints::flag(item, "hidden")?.unwrap_or(false) {
                crate::opc::picture::set_attribute(
                    item,
                    "hidden",
                    if hidden { "1" } else { "0" },
                    &mut edits,
                )?;
            }
            if let Some(id) = sheet {
                let at = index(after, id)?;
                if Some(at) != scope.map(|n| n as usize) {
                    let attr = item
                        .attribute_node("localSheetId")
                        .ok_or(Error::InvalidXml)?;
                    edits.replace(attr.range_value(), at.to_string());
                }
                if printing && print_names::unchanged(before, after, id, &name) {
                    continue;
                }
            }
            let original = print_names::text(item, &name)?;
            if !super::workbook::formula_matches(&new.formula, Some(&original)) {
                if item.children().any(|n| !n.is_text()) {
                    return Err(Error::Unrepresentable);
                }
                let text = super::typed::formula_xml(&new.formula)?;
                crate::xml::keep_space(item, &text, &mut edits)?;
                edits.set_inner(item, text)?;
            }
        }
    }
    if !pending.is_empty() {
        let mut items = String::new();
        for definition_to_add in pending.values() {
            let node = definition(definition_to_add, after, ns)?;
            if items.len() + node.len() > crate::MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
            items.push_str(&node);
        }
        if let Some(list) = list {
            edits.append(list, items)?;
        } else {
            let mut anchor = child(root, "sheets")?.ok_or(Error::InvalidXml)?;
            for name in ["functionGroups", "externalReferences"] {
                if let Some(parent) = child(root, name)? {
                    anchor = parent;
                }
            }
            if anchor.parent() != Some(root) {
                return Err(Error::Unrepresentable);
            }
            let end = anchor.range().end;
            edits.replace(
                end..end,
                format!(r#"<definedNames xmlns="{ns}">{items}</definedNames>"#),
            );
        }
    }
    let updated = edits.apply(text)?;
    print_names::verify(after, xml::parse(&updated)?.root_element())?;
    parts.set(path, updated)
}
