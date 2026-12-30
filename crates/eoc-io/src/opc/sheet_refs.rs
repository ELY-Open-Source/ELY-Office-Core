use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellKind, Model, ObjectId};
use eoc_table::formula;
use roxmltree::Document;

use super::{Opc, TYPES, declaration};
use crate::xml::{parse, selected};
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
    let ns = book.class.sheet();
    let mut tabs = Vec::new();
    for node in tree
        .descendants()
        .filter(|n| n.has_tag_name((ns, "sheet")) && selected(*n))
    {
        let name = sheet::decode_name(node.attribute("name").ok_or(Error::InvalidXml)?)?;
        if !names.insert(name.to_uppercase()) {
            return Err(Error::Unrepresentable);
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

fn check_source(
    node: roxmltree::Node<'_, '_>,
    names: &BTreeSet<&str>,
    ids: &BTreeSet<u32>,
) -> Result<()> {
    if let Some(name) = node.attribute("sheet")
        && names.contains(sheet::decode_name(name)?.to_uppercase().as_str())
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

fn validate_formula(value: &str, changed: &BTreeSet<&str>) -> Result<()> {
    let Some((prefix, _)) = value.split_once('!') else {
        return Err(Error::Unrepresentable);
    };
    let formula = prefix.trim().trim_start_matches('=');
    let name = match formula
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
    {
        Some(quoted) => quoted.replace("''", "'"),
        None => formula.to_owned(),
    };
    if name.contains([':', '[', ']', '(', ')', ',', ';'])
        || value.matches('!').count() != 1
        || changed.contains(name.to_uppercase().as_str())
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn dependent_parts(book: &Opc<'_>, names: &BTreeSet<&str>, ids: &BTreeSet<u32>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for (from, links) in &book.links {
        for link in links.values() {
            if link.external {
                continue;
            }
            let kind = link.kind.rsplit('/').next().ok_or(Error::InvalidPackage)?;
            if !matches!(
                kind,
                "chart" | "chartEx" | "pivotCacheDefinition" | "pivotTable" | "calcChain"
            ) {
                continue;
            }
            if from == book.main && link.matches(book.class, "calcChain") {
                // The cache writer removes only the workbook's dedicated calculation chain.
                super::chain::check_removal(book)?;
                continue;
            }
            let path = link.internal(from, book.parts)?;
            if !seen.insert(path.clone()) {
                continue;
            }
            let tree = parse(book.xml(&path)?)?;
            for n in tree
                .descendants()
                .filter(|n| n.is_element() && selected(*n))
            {
                match n.tag_name().name() {
                    "worksheetSource" | "rangeSet" => check_source(n, names, ids)?,
                    "f" if matches!(kind, "chart" | "chartEx") => {
                        validate_formula(n.text().ok_or(Error::Unrepresentable)?, names)?;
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
    for node in parsed.nodes() {
        let formula::ExpressionKind::Call { name, arguments } = &node.kind else {
            continue;
        };
        if !name
            .rsplit('.')
            .next()
            .is_some_and(|n| n.eq_ignore_ascii_case("INDIRECT"))
        {
            continue;
        }
        let [id] = arguments.as_slice() else {
            return Err(Error::Unrepresentable);
        };
        let formula::ExpressionKind::Text(text) = &parsed.nodes()[*id].kind else {
            return Err(Error::Unrepresentable);
        };
        let address = formula::parse(text).map_err(|_| Error::Unrepresentable)?;
        let formula::ExpressionKind::Reference(index) = address.nodes()[address.root()].kind else {
            return Err(Error::Unrepresentable);
        };
        let reference = &address.references()[index];
        if text.starts_with('=')
            || reference.workbook.is_some()
            || reference.end_sheet.is_some()
            || !matches!(reference.target, formula::Target::Cells { .. })
        {
            return Err(Error::Unrepresentable);
        }
        if let Some(sheet) = &reference.sheet {
            let target = written
                .get(&sheet.to_uppercase())
                .copied()
                .ok_or(Error::Unrepresentable)?;
            if Some(target) != after.sheet_by_name(sheet)
                || previous.is_some() && Some(target) != before.sheet_by_name(sheet)
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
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
                    after
                        .order()
                        .get(index)
                        .copied()
                        .ok_or(Error::Unrepresentable)
                })
                .transpose()?;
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
        sheet::workbook::check_formulas(book, path, table)?;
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
        || !new.iter().any(|tab| tab.state == "visible")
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
    let mut names = BTreeSet::new();
    let mut ids = BTreeSet::new();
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
                names.insert(old[i].name.to_uppercase());
                names.insert(tab.name.to_uppercase());
            }
        } else {
            if book.parts.contains(path)
                || old_ids.contains(&tab.id)
                || old_links.contains(tab.link)
            {
                return Err(Error::Unrepresentable);
            }
            names.insert(tab.name.to_uppercase());
            ids.insert(tab.id);
        }
    }
    for &i in original.values() {
        if out.contains(&old_paths[i]) {
            return Err(Error::Unrepresentable);
        }
        names.insert(old[i].name.to_uppercase());
        ids.insert(old[i].id);
    }
    bindings(
        &written,
        &new_xml,
        &paths,
        before,
        after,
        &planned,
        !names.is_empty(),
    )?;
    dependent_parts(book, &names.iter().map(String::as_str).collect(), &ids)
}

#[cfg(test)]
mod three_d;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Conformance, DocumentApp};

    #[test]
    fn linked_ranges_cannot_acquire_or_lose_a_target() -> Result<()> {
        let names = BTreeSet::from(["A'B", "数据"]);
        for value in ["'A''B'!$A$1", "数据!A3", "X:Y!B2", "X!B2,Y!C3"] {
            assert_eq!(validate_formula(value, &names), Err(Error::Unrepresentable));
        }
        validate_formula("'X'!A1:B2", &names)?;
        let cache = parse("<worksheetSource sheet='数据' ref='A1:B2'/>")?;
        assert_eq!(
            check_source(cache.root_element(), &names, &BTreeSet::new()),
            Err(Error::Unrepresentable)
        );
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
