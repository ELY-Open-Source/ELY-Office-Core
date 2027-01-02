use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellKind, Model, ObjectId, Tab as Place};
use eoc_table::formula;
use roxmltree::Document;

use super::{Opc, TYPES, declaration};
use crate::xml::{Edits, escape, parse, selected};
use crate::{Error, Parts, Result, sheet};

#[derive(Debug, PartialEq, Eq)]
struct Tab<'a> {
    name: String,
    id: u32,
    link: &'a str,
    state: &'a str,
}

fn tabs<'a>(book: &Opc<'_>, tree: &'a Document<'_>) -> Result<Vec<Tab<'a>>> {
    let mut names = BTreeSet::new();
    let mut tabs = Vec::new();
    for (node, kind, _) in sheet::Tabs::read(book, tree.root_element())?.all {
        let name = sheet::decode_name(node.attribute("name").ok_or(Error::InvalidXml)?)?;
        if !names.insert(name.to_uppercase()) {
            return Err(Error::Unrepresentable);
        }
        if kind.is_some() {
            continue;
        }
        tabs.push(Tab {
            name,
            id: node
                .attribute("sheetId")
                .ok_or(Error::InvalidXml)?
                .parse()
                .map_err(|_| Error::InvalidXml)?,
            link: node
                .attribute((book.class.rel(), "id"))
                .ok_or(Error::InvalidPackage)?,
            state: node.attribute("state").unwrap_or("visible"),
        });
    }
    Ok(tabs)
}

/// The sheets that lost their names, each with its new one. A removed sheet has none.
type Names = BTreeMap<String, Option<String>>;

fn lost(before: &Model, after: &Model) -> Names {
    let sheets = before.order().iter().filter_map(|&id| {
        let old = &before.sheet(id)?.name;
        let new = after.sheet(id).map(|sheet| sheet.name.clone());
        (new.as_ref() != Some(old)).then(|| (old.to_uppercase(), new))
    });
    sheets.collect()
}

fn named<'a>(reference: &'a formula::Reference, names: &'a Names) -> Option<&'a Option<String>> {
    if reference.workbook.is_some() {
        return None;
    }
    names.get(&reference.sheet.as_ref()?.to_uppercase())
}

/// A reference of a chart with the new names of its sheets. Excel writes #REF! for a removed one.
fn renamed(value: &str, names: &Names) -> Result<Option<String>> {
    let Ok(parsed) = formula::parse(value) else {
        return Ok(None);
    };
    let mut updated = None;
    for reference in parsed.references().iter().rev() {
        let Some(name) = named(reference, names) else {
            continue;
        };
        if reference.end_sheet.is_some() {
            return Err(Error::Unrepresentable);
        }
        let text: &mut String = updated.get_or_insert_with(|| value.to_owned());
        match name {
            Some(name) => {
                let place = reference.qualifier.clone().ok_or(Error::Unrepresentable)?;
                text.replace_range(place, &formula::quote_sheet(name));
            }
            None => text.replace_range(reference.bytes.clone(), "#REF!"),
        }
    }
    Ok(updated)
}

/// The workbook part of `[Book.xlsx]Sheet!Table`, and the sheet.
fn pivot_source(value: &str) -> Option<(&str, &str, &str)> {
    let (sheet, table) = value.rsplit_once('!')?;
    let at = sheet.find(']').map_or(0, |at| at + 1);
    Some((&sheet[..at], &sheet[at..], table))
}

fn is_reference(node: roxmltree::Node<'_, '_>) -> bool {
    matches!(node.tag_name().name(), "f" | "sqref")
}

/// Excel keeps one point of a series without cells, and no categories.
fn lost_points(cache: roxmltree::Node<'_, '_>) -> String {
    let Some(ns) = cache
        .tag_name()
        .namespace()
        .filter(|_| cache.tag_name().name() == "numCache")
    else {
        return String::new();
    };
    format!(
        r#"<numCache xmlns="{ns}"><formatCode>General</formatCode><ptCount val="1"/><pt idx="0"><v>1</v></pt></numCache>"#
    )
}

/// `fresh` parts still have the references of the source file. The others were changed with the model.
fn carry(source: &str, names: &Names, fresh: bool) -> Result<String> {
    let doc = parse(source)?;
    let mut edits = Edits::default();
    for node in doc.descendants().filter(roxmltree::Node::is_element) {
        match node.tag_name().name() {
            "worksheetSource" | "rangeSet" if fresh => {
                // Without its sheet a pivot table keeps its records and the name, as in Excel.
                if let Some(attr) = node.attribute_node("sheet")
                    && let Some(Some(name)) =
                        names.get(&sheet::decode_name(attr.value())?.to_uppercase())
                {
                    edits.replace(attr.range_value(), sheet::encode_name(name)?);
                }
            }
            "name"
                if node
                    .parent_element()
                    .is_some_and(|n| n.tag_name().name() == "pivotSource") =>
            {
                if let Some((book, tab, table)) = node.text().and_then(pivot_source)
                    && let Some(Some(name)) = names.get(&tab.to_uppercase())
                {
                    edits.set_inner(node, escape(&format!("{book}{name}!{table}"))?)?;
                }
            }
            _ if fresh && is_reference(node) => {
                let text = node.text().unwrap_or_default();
                if let Some(text) = renamed(text, names)? {
                    edits.set_inner(node, escape(&text)?)?;
                    let parent = node.parent().ok_or(Error::InvalidXml)?;
                    if text.contains("#REF!") {
                        for cache in parent
                            .children()
                            .filter(|n| n.tag_name().name().ends_with("Cache"))
                        {
                            edits.replace(cache.range(), lost_points(cache));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    edits.apply(source)
}

fn check_source(node: roxmltree::Node<'_, '_>, names: &Names, ids: &BTreeSet<u32>) -> Result<()> {
    if let Some(name) = node.attribute("sheet")
        && let Some(Some(_)) = names.get(&sheet::decode_name(name)?.to_uppercase())
    {
        return Err(Error::Unrepresentable);
    }
    if let Some(number) = node.attribute("sheetId")
        && ids.contains(&number.parse::<u32>().map_err(|_| Error::InvalidXml)?)
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

/// Refuses text that still names a sheet that is gone.
fn validate_formula(value: &str, names: &Names) -> Result<()> {
    let stale = match formula::parse(value) {
        Ok(parsed) => {
            let mut references = parsed.references().iter();
            references.any(|r| r.end_sheet.is_some() || named(r, names).is_some())
        }
        Err(_) => {
            let text = value.to_uppercase();
            let quoted = |name: &String| text.contains(&name.replace('\'', "''"));
            text.contains('!') && names.keys().any(quoted)
        }
    };
    if stale {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

const DEPENDENT: [&str; 5] = [
    "chart",
    "chartEx",
    "pivotCacheDefinition",
    "pivotTable",
    "calcChain",
];

/// The parts besides worksheets that name sheets, each once, with the kind of its relation.
fn dependent_parts(book: &Opc<'_>) -> Result<BTreeMap<String, &'static str>> {
    let mut found = BTreeMap::new();
    for (from, links) in &book.links {
        for link in links.values().filter(|link| !link.external) {
            let kind = link.kind.rsplit('/').next().ok_or(Error::InvalidPackage)?;
            let Some(kind) = DEPENDENT.into_iter().find(|known| *known == kind) else {
                continue;
            };
            // The cache writer removes only the workbook's dedicated calculation chain.
            if from != book.main || !link.matches(book.class, "calcChain") {
                found.insert(link.internal(from, book.parts)?, kind);
            }
        }
    }
    Ok(found)
}

fn check_part(source: &str, kind: &str, names: &Names, ids: &BTreeSet<u32>) -> Result<()> {
    let tree = parse(source)?;
    for n in tree
        .descendants()
        .filter(|n| n.is_element() && selected(*n))
    {
        match n.tag_name().name() {
            "worksheetSource" | "rangeSet" => check_source(n, names, ids)?,
            _ if matches!(kind, "chart" | "chartEx") && is_reference(n) => {
                validate_formula(n.text().unwrap_or_default(), names)?;
            }
            "c" if kind == "calcChain" => {
                if let Some(sheet) = n.attribute("i")
                    && ids.contains(&sheet.parse::<u32>().map_err(|_| Error::InvalidXml)?)
                {
                    return Err(Error::Unrepresentable);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn check_formula(
    value: &str,
    previous: Option<&str>,
    before: &Model,
    after: &Model,
    written: &BTreeMap<String, ObjectId>,
) -> Result<()> {
    if !value.contains('!') && !value.contains('(') {
        return Ok(());
    }
    let parsed = formula::parse(value).map_err(|_| Error::Unrepresentable)?;
    // A text for INDIRECT is read when the workbook is calculated, so it stays as it was typed.
    let unchanged = previous == Some(value);
    let mut original = BTreeSet::new();
    if let Some(old) = previous.filter(|old| !unchanged && old.contains('!')) {
        for reference in formula::parse(old)
            .map_err(|_| Error::Unrepresentable)?
            .references()
        {
            if reference.workbook.is_none() {
                for name in [reference.sheet.as_ref(), reference.end_sheet.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    original.insert(name.to_uppercase());
                }
            }
        }
    }
    for reference in parsed.references() {
        if reference.workbook.is_some() {
            return Err(Error::Unrepresentable);
        }
        // The verified tab order and two unique internal endpoints determine the entire inclusive span.
        let span = reference.end_sheet.is_some();
        for name in [reference.sheet.as_ref(), reference.end_sheet.as_ref()]
            .into_iter()
            .flatten()
        {
            let key = name.to_uppercase();
            let target = written.get(&key).copied();
            if target != after.sheet_by_name(name)
                || ((unchanged || original.contains(&key)) && target != before.sheet_by_name(name))
                || (target.is_none() && (span || !unchanged))
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

fn bindings(
    book: &Opc<'_>,
    tree: &Document<'_>,
    paths: &[String],
    before: &Model,
    after: &Model,
    tabs: &[sheet::workbook::Tab],
    renamed: bool,
) -> Result<()> {
    let written: BTreeMap<_, _> = tabs
        .iter()
        .zip(after.order())
        .map(|(tab, &id)| (tab.name.to_uppercase(), id))
        .collect();
    let reordered = before.order() != after.order();
    sheet::print_names::verify(after, tree.root_element())?;
    let mut scopes = BTreeSet::new();
    if let Some(list) = sheet::child(tree.root_element(), "definedNames")? {
        for item in sheet::children(list, "definedName") {
            let scope = item
                .attribute("localSheetId")
                .map(|value| {
                    let index = value.parse::<usize>().map_err(|_| Error::InvalidXml)?;
                    after.tabs().nth(index).ok_or(Error::Unrepresentable)
                })
                .transpose()?;
            let scope = match scope {
                None => None,
                Some(Place::Sheet(id)) => Some(id),
                Some(Place::Other(_)) => continue,
            };
            let name = sheet::decode_name(item.attribute("name").ok_or(Error::InvalidXml)?)?;
            if sheet::print_names::owned(after, scope, &name) {
                continue;
            }
            let entry = after
                .defined_name(scope, &name)
                .ok_or(Error::Unrepresentable)?;
            if entry.name != name
                || !sheet::workbook::formula_matches(&entry.formula, item.text())
                || item.children().any(|n| !n.is_text())
                || !scopes.insert((scope, name))
            {
                return Err(Error::Unrepresentable);
            }
            if renamed || reordered {
                let old = before
                    .defined_name(scope, &entry.name)
                    .map(|n| n.formula.as_str());
                check_formula(&entry.formula, old, before, after, &written)?;
            }
        }
    }
    if scopes.len() != after.defined_names().count() {
        return Err(Error::Unrepresentable);
    }
    for ((tab, path), &id) in tabs.iter().zip(paths).zip(after.order()) {
        let table = eoc_table::workbook::table(after, id)?;
        let stored = sheet::signs::lowered(after, id, table)?;
        sheet::workbook::check_formulas(book, path, &stored)?;
        if renamed || reordered {
            let old = tab
                .source
                .map(|i| eoc_table::workbook::table(before, before.order()[i]))
                .transpose()?;
            for (r, c) in table.indexed_cells(CellKind::Formula) {
                let source = table.formula(r, c).ok_or(Error::Unrepresentable)?;
                check_formula(
                    source,
                    old.and_then(|t| t.formula(r, c)),
                    before,
                    after,
                    &written,
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn check(book: &Opc<'_>, out: &Parts, before: &Model, after: &Model) -> Result<()> {
    let written = Opc::open(out)?;
    let (old_xml, old_paths) = sheet::worksheets(book)?;
    let (new_xml, paths) = sheet::worksheets(&written)?;
    let old = tabs(book, &old_xml)?;
    let new = tabs(&written, &new_xml)?;
    let planned = sheet::workbook::plan(before, after)?;
    if old.len() != before.order().len()
        || new.len() != planned.len()
        || old.len() != old_paths.len()
        || new.len() != paths.len()
    {
        return Err(Error::Unrepresentable);
    }
    let types = parse(out.text(TYPES)?)?;
    let mut original = BTreeMap::new();
    let mut old_ids = BTreeSet::new();
    let mut old_links = BTreeSet::new();
    for (i, (&id, tab)) in before.order().iter().zip(&old).enumerate() {
        let spec = before.sheet(id).ok_or(Error::Unrepresentable)?;
        if tab.name != spec.name || tab.state != sheet::workbook::state(spec.visibility) {
            return Err(Error::Unrepresentable);
        }
        original.insert(id, i);
        old_ids.insert(tab.id);
        old_links.insert(tab.link);
    }
    let mut renamed = false;
    for (((id, path), tab), target) in after.order().iter().zip(&paths).zip(&new).zip(&planned) {
        if declaration(types.root_element(), path)?.attribute("ContentType")
            != Some(sheet::WORKSHEET)
            || tab.name != target.name
            || tab.state != sheet::workbook::state(target.visibility)
        {
            return Err(Error::Unrepresentable);
        }
        if let Some(i) = original.remove(id) {
            if old_paths[i] != *path || old[i].id != tab.id || old[i].link != tab.link {
                return Err(Error::Unrepresentable);
            }
            if old[i].name != tab.name {
                renamed = true;
            }
        } else {
            if book.parts.contains(path)
                || old_ids.contains(&tab.id)
                || old_links.contains(tab.link)
            {
                return Err(Error::Unrepresentable);
            }
            renamed = true;
        }
    }
    for &i in original.values() {
        if out.contains(&old_paths[i]) {
            return Err(Error::Unrepresentable);
        }
        renamed = true;
    }
    bindings(&written, &new_xml, &paths, before, after, &planned, renamed)?;
    if book.single_related(book.main, "calcChain")?.is_some() {
        super::chain::check_removal(book)?;
    }
    Ok(())
}

/// No chart or pivot cache may still name a sheet that is gone once every part is written.
pub(crate) fn dependents(
    source: &Parts,
    out: &mut Parts,
    before: &Model,
    after: &Model,
) -> Result<()> {
    let names = lost(before, after);
    let stage = out.clone();
    let (book, written) = (Opc::open(source)?, Opc::open(&stage)?);
    let (old, _) = sheet::worksheets(&book)?;
    let (new, _) = sheet::worksheets(&written)?;
    let now = tabs(&written, &new)?;
    let was = tabs(&book, &old)?;
    let ids = was
        .iter()
        .filter(|old| now.iter().all(|tab| tab.id != old.id))
        .map(|tab| tab.id)
        .collect::<BTreeSet<_>>();
    if names.is_empty() && ids.is_empty() {
        return Ok(());
    }
    // A name that another sheet took over cannot be told from a stale one any more.
    let gone = names
        .iter()
        .filter(|(name, _)| now.iter().all(|tab| tab.name.to_uppercase() != **name))
        .map(|(name, new)| (name.clone(), new.clone()))
        .collect::<Names>();
    for (path, kind) in dependent_parts(&written)? {
        let text = written.xml(&path)?;
        let fresh = source.contains(&path) && source.bytes(&path)? == stage.bytes(&path)?;
        let updated = carry(text, &names, fresh)?;
        check_part(&updated, kind, &gone, &ids)?;
        if updated != text {
            out.set(&path, updated)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod three_d;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Conformance, DocumentApp};

    #[test]
    fn linked_ranges_cannot_acquire_or_lose_a_target() -> Result<()> {
        let names = Names::from([("A'B".into(), Some("C D".into())), ("数据".into(), None)]);
        for value in ["'A''B'!$A$1", "数据!A3", "X:Y!B2"] {
            assert_eq!(validate_formula(value, &names), Err(Error::Unrepresentable));
        }
        for value in ["'X'!A1:B2", "(X!B2,Y!C3)", "_xlchart.v1.0", "#REF!"] {
            validate_formula(value, &names)?;
            assert_eq!(renamed(value, &names)?, None);
        }
        let moved = renamed("('A''B'!$A$1,X!B2)", &names)?;
        assert_eq!(moved.as_deref(), Some("('C D'!$A$1,X!B2)"));
        assert_eq!(renamed("数据!A3", &names)?.as_deref(), Some("#REF!"));
        let cache = parse("<worksheetSource sheet='A&apos;B' ref='A1:B2'/>")?;
        assert_eq!(
            check_source(cache.root_element(), &names, &BTreeSet::new()),
            Err(Error::Unrepresentable)
        );
        let text = carry(cache.input_text(), &names, true)?;
        assert_eq!(text, "<worksheetSource sheet='C D' ref='A1:B2'/>");
        Ok(())
    }

    #[test]
    fn keeping_a_sheet_id_cannot_change_its_name_or_type() -> Result<()> {
        for class in [Conformance::Transitional, Conformance::Strict] {
            let input = super::super::blank(DocumentApp::Table, class)?;
            let book = Opc::open(&input)?;
            let mut model = Model::default();
            let mut remaining = crate::MAX_EXPANDED_BYTES;
            book.read_range(0..1, &mut model, &mut remaining)?;
            check(&book, &input, &model, &model)?;
            for (key, value) in [(book.main, "Sheet1"), (TYPES, sheet::WORKSHEET)] {
                let mut out = input.clone();
                out.set(key, out.text(key)?.replace(value, "X"))?;
                assert_eq!(
                    check(&book, &out, &model, &model),
                    Err(Error::Unrepresentable)
                );
            }
        }
        Ok(())
    }
}
