use std::collections::{BTreeMap, BTreeSet};

use eoc_model::Model;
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
        let name =
            sheet::decode_name(node.attribute("name").ok_or(Error::InvalidXml)?)?.to_uppercase();
        if !names.insert(name.clone()) {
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

pub(super) fn check(book: &Opc<'_>, out: &Parts, before: &Model, after: &Model) -> Result<()> {
    let written = Opc::open(out)?;
    let (old_xml, old_paths) = sheet::worksheets(book)?;
    let (new_xml, paths) = sheet::worksheets(&written)?;
    let old = tabs(book, &old_xml)?;
    let new = tabs(&written, &new_xml)?;
    if old.len() != before.order().len()
        || new.len() != after.order().len()
        || old.len() != old_paths.len()
        || new.len() != paths.len()
        || !new.iter().any(|tab| tab.state == "visible")
    {
        return Err(Error::Unrepresentable);
    }
    let types = parse(out.text(TYPES)?)?;
    let original: BTreeMap<_, _> = before.order().iter().copied().zip(0..).collect();
    let mut removed: BTreeSet<_> = before.order().iter().copied().collect();
    let mut names = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for ((id, path), tab) in after.order().iter().zip(&paths).zip(&new) {
        if declaration(types.root_element(), path)?.attribute("ContentType")
            != Some(sheet::WORKSHEET)
        {
            return Err(Error::Unrepresentable);
        }
        if let Some(&i) = original.get(id) {
            if old_paths[i] != *path || old[i] != *tab {
                return Err(Error::Unrepresentable);
            }
            removed.remove(id);
        } else {
            let source = after.copy_source(*id).ok_or(Error::Unrepresentable)?;
            if !original.contains_key(&source)
                || book.parts.contains(path)
                || tab.state != "visible"
            {
                return Err(Error::Unrepresentable);
            }
            names.insert(tab.name.as_str());
            ids.insert(tab.id);
        }
    }
    for id in removed {
        let i = original[&id];
        if old[i].state != "visible"
            || out.contains(&old_paths[i])
            || !names.insert(old[i].name.as_str())
            || !ids.insert(old[i].id)
        {
            return Err(Error::Unrepresentable);
        }
    }
    dependent_parts(book, &names, &ids)
}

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
