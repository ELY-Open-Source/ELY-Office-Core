use super::*;
use crate::xml::{Edits, escape, parse};
use std::collections::BTreeSet;

// Restore inherited namespace bindings on the copied root, leaving all local declarations untouched.
fn fragment(node: Node<'_, '_>, destination: Node<'_, '_>) -> Result<String> {
    let parent = node.parent_element().ok_or(Error::Unrepresentable)?;
    // The id of a rule joins its two parts on one sheet. Other ids would lead out of it.
    let taken = |id: &str| destination.document().input_text().contains(id);
    for n in node.descendants().filter(Node::is_element) {
        let rule = n.has_tag_name((X14, "cfRule"));
        let tied = n.attributes().any(|a| {
            a.name().eq_ignore_ascii_case("id")
                && !(rule && a.namespace().is_none() && !taken(a.value()))
        });
        if tied || n.has_tag_name((X14, "id")) && n.text().is_none_or(|id| taken(id.trim())) {
            return Err(Error::Unrepresentable);
        }
    }
    let mut bindings = String::new();
    for ns in node.namespaces() {
        if parent.lookup_namespace_uri(ns.name()) != Some(ns.uri())
            || destination.lookup_namespace_uri(ns.name()) == Some(ns.uri())
        {
            continue;
        }
        bindings.push_str(" xmlns");
        if let Some(prefix) = ns.name() {
            bindings.push(':');
            bindings.push_str(prefix);
        }
        bindings.push_str("=\"");
        bindings.push_str(&escape(ns.uri())?);
        bindings.push('"');
    }
    let mut edits = Edits::default();
    if !bindings.is_empty() {
        super::super::update::insert_attr(&mut edits, node, bindings)?;
    }
    edits.apply_node(node)
}

pub(super) fn append_after(sheet: Node<'_, '_>, edits: &mut Edits, value: String) -> Result<()> {
    let ns = sheet.tag_name().namespace();
    let previous = sheet
        .children()
        .rfind(|n| {
            n.tag_name().namespace() == ns
                && matches!(
                    n.tag_name().name(),
                    "sheetData"
                        | "sheetCalcPr"
                        | "sheetProtection"
                        | "protectedRanges"
                        | "scenarios"
                        | "autoFilter"
                        | "sortState"
                        | "dataConsolidate"
                        | "customSheetViews"
                        | "mergeCells"
                        | "phoneticPr"
                        | "conditionalFormatting"
                )
        })
        .ok_or(Error::Unrepresentable)?;
    let end = previous.range().end;
    edits.replace(end..end, value);
    Ok(())
}

fn append(out: &mut String, fragment: String) -> Result<()> {
    if out.len() + fragment.len() > crate::MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    out.push_str(&fragment);
    Ok(())
}

fn properties(node: Node<'_, '_>) -> BTreeSet<(Option<String>, String, String)> {
    node.attributes()
        .filter(|a| a.name() != "count" || a.namespace().is_some())
        .map(|a| {
            (
                a.namespace().map(str::to_owned),
                a.name().to_owned(),
                a.value().to_owned(),
            )
        })
        .collect()
}

fn collection(edits: &mut Edits, origin: Node<'_, '_>, existing: Node<'_, '_>) -> Result<()> {
    if properties(origin) != properties(existing) {
        return Err(Error::Unrepresentable);
    }
    let mut children = String::new();
    let mut count = existing.children().filter(Node::is_element).count();
    for item in origin.children().filter(Node::is_element) {
        append(&mut children, fragment(item, existing)?)?;
        count += 1;
    }
    if let Some(attr) = existing.attribute_node("count") {
        edits.replace(attr.range_value(), count.to_string());
    }
    edits.append(existing, children)
}

fn extensions(source: Node<'_, '_>, sheet: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
    let Some(list) = child(source, "extLst")? else {
        return Ok(());
    };
    let target = child(sheet, "extLst")?;
    let mut added = String::new();
    for ext in children(list, "ext") {
        let Some(name) = extension(ext) else {
            continue;
        };
        if let Some(existing) =
            target.and_then(|s| children(s, "ext").find(|&e| extension(e) == Some(name)))
        {
            let payload = |n: Node<'_, '_>| n.has_tag_name((X14, name));
            let new = ext
                .children()
                .find(|&n| payload(n))
                .ok_or(Error::Unrepresentable)?;
            let old = existing
                .children()
                .find(|&n| payload(n))
                .ok_or(Error::Unrepresentable)?;
            if properties(existing) != properties(ext) {
                return Err(Error::Unrepresentable);
            }
            collection(edits, new, old)?;
        } else {
            append(&mut added, fragment(ext, target.unwrap_or(sheet))?)?;
        }
    }
    if added.is_empty() {
        return Ok(());
    }
    if let Some(list) = target {
        edits.append(list, added)
    } else {
        let ns = sheet.tag_name().namespace().ok_or(Error::InvalidXml)?;
        edits.append(sheet, format!(r#"<extLst xmlns="{ns}">{added}</extLst>"#))
    }
}

pub(super) fn check_priorities(
    doc: Node<'_, '_>,
    ns: &str,
    used: &mut BTreeSet<u32>,
) -> Result<()> {
    for rule in doc
        .descendants()
        .filter(|n| n.has_tag_name((ns, "cfRule")) || n.has_tag_name((X14, "cfRule")))
    {
        if let Some(priority) = rule.attribute("priority") {
            let key = super::super::number(priority)?;
            if !used.insert(key) {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

pub(super) fn insert(donor: &str, destination: &str) -> Result<String> {
    let input = parse(donor)?;
    let output = parse(destination)?;
    let source = input.root_element();
    let sheet = output.root_element();
    let ns = sheet.tag_name().namespace().ok_or(Error::InvalidXml)?;
    if !source.has_tag_name((ns, "worksheet")) {
        return Err(Error::Unrepresentable);
    }
    let mut priority = BTreeSet::new();
    check_priorities(source, ns, &mut priority)?;
    check_priorities(sheet, ns, &mut priority)?;
    let mut edits = Edits::default();
    let mut formatting = String::new();
    for node in children(source, "conditionalFormatting") {
        append(&mut formatting, fragment(node, sheet)?)?;
    }
    if !formatting.is_empty() {
        append_after(sheet, &mut edits, formatting)?;
    }
    if let Some(list) = child(source, "dataValidations")? {
        if let Some(existing) = child(sheet, "dataValidations")? {
            collection(&mut edits, list, existing)?;
        } else {
            append_after(sheet, &mut edits, fragment(list, sheet)?)?;
        }
    }
    extensions(source, sheet, &mut edits)?;
    edits.apply(destination)
}
