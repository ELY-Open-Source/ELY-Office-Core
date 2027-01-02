use eoc_model::{CalculationMode, CalculationSettings, DateSystem};
use roxmltree::Node;

use super::{child, constraints::flag, root};
use crate::opc::{Opc, picture::set_attribute};
use crate::xml::{self, Edits};
use crate::{Error, MAX_PACKAGE_BYTES, Parts, Result};

fn unsigned(node: Node<'_, '_>, name: &str) -> Result<Option<u32>> {
    xml::unqualified(node, name)
        .map(|a| a.value())
        .map(|s| s.trim_ascii().parse().map_err(|_| Error::InvalidXml))
        .transpose()
}

const COMPATIBILITY: &str =
    "http://schemas.microsoft.com/office/spreadsheetml/2024/workbookCompatibilityVersion";
const COMPATIBILITY_URI: &str = "{D14903EA-33C4-47F7-8F05-3474C54BE107}";

const EXCEL_2013: &str = "http://schemas.microsoft.com/office/spreadsheetml/2010/11/main";

fn extension<'a, 'i>(workbook: Node<'a, 'i>, name: (&str, &str)) -> Option<Node<'a, 'i>> {
    let list = workbook
        .children()
        .find(|node| node.tag_name().name() == "extLst")?;
    list.children()
        .flat_map(|ext| ext.children())
        .find(|node| node.has_tag_name(name))
}

/// The version by which Excel decides how text functions count.
fn compatibility<'a, 'i>(workbook: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    extension(workbook, (COMPATIBILITY, "version"))
}

/// Whether formats of single points in charts go with their cells.
pub(crate) fn tracks_points(book: &Opc<'_>) -> Result<bool> {
    let doc = xml::parse(book.xml(book.main)?)?;
    let workbook = root(&doc, book.class.sheet(), "workbook")?;
    let own = extension(workbook, (EXCEL_2013, "workbookPr"));
    let stated = own.and_then(|node| node.attribute("chartTrackingRefBase"));
    Ok(matches!(stated, Some("1" | "true")))
}

fn set_compatibility(workbook: Node<'_, '_>, whole: bool, edits: &mut Edits) -> Result<()> {
    let version = if whole { "2" } else { "1" };
    if let Some(node) = compatibility(workbook) {
        return set_attribute(node, "setVersion", version, edits);
    }
    let ns = workbook.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let ext = format!(
        r#"<ext xmlns="{ns}" uri="{COMPATIBILITY_URI}" xmlns:xlwcv="{COMPATIBILITY}"><xlwcv:version setVersion="{version}"/></ext>"#
    );
    // The extension list closes the workbook.
    let last = workbook.last_element_child().ok_or(Error::InvalidXml)?;
    if last.tag_name().name() != "extLst" {
        let at = last.range().end;
        edits.replace(at..at, format!(r#"<extLst xmlns="{ns}">{ext}</extLst>"#));
        return Ok(());
    }
    edits.append(last, ext)
}

fn properties(workbook: Node<'_, '_>) -> Result<CalculationSettings> {
    let mut settings = CalculationSettings::default();
    if let Some(node) = child(workbook, "workbookPr")? {
        if flag(node, "date1904")?.unwrap_or(false) {
            settings.date_system = DateSystem::Excel1904;
        }
        flag(node, "dateCompatibility")?;
    }
    if let Some(node) = child(workbook, "calcPr")? {
        settings.mode = match xml::unqualified(node, "calcMode").map(|a| a.value()) {
            Some("auto") | None => CalculationMode::Automatic,
            Some("autoNoTable") => CalculationMode::AutomaticExceptTables,
            Some("manual") => CalculationMode::Manual,
            _ => return Err(Error::InvalidXml),
        };
        settings.calc_on_save = flag(node, "calcOnSave")?.unwrap_or(settings.calc_on_save);
        settings.full_calc_on_load =
            flag(node, "fullCalcOnLoad")?.unwrap_or(settings.full_calc_on_load);
        settings.force_full_calc = flag(node, "forceFullCalc")?.unwrap_or(settings.force_full_calc);
        settings.full_precision = flag(node, "fullPrecision")?.unwrap_or(settings.full_precision);
        settings.iterate = flag(node, "iterate")?.unwrap_or(settings.iterate);
        settings.iterate_count = unsigned(node, "iterateCount")?.unwrap_or(settings.iterate_count);
        if let Some(value) = xml::unqualified(node, "iterateDelta").map(|a| a.value()) {
            settings.iterate_delta = xml::finite_number(value)?;
        }
        // Keep the absence of calcId distinct from an explicit Excel version 0.
        settings.calc_id = unsigned(node, "calcId")?;
        flag(node, "calcCompleted")?;
        flag(node, "concurrentCalc")?;
        unsigned(node, "concurrentManualCount")?;
        if !matches!(
            xml::unqualified(node, "refMode").map(|a| a.value()),
            None | Some("A1" | "R1C1")
        ) {
            return Err(Error::InvalidXml);
        }
    }
    if let Some(node) = compatibility(workbook) {
        settings.whole_characters = unsigned(node, "setVersion")?.is_some_and(|n| n >= 2);
    }
    settings.validate().map_err(|_| Error::InvalidXml)?;
    Ok(settings)
}

pub(crate) fn read(book: &Opc<'_>) -> Result<CalculationSettings> {
    let doc = xml::parse(book.xml(book.main)?)?;
    properties(root(&doc, book.class.sheet(), "workbook")?)
}

pub(super) fn completed(workbook: Node<'_, '_>) -> Result<bool> {
    Ok(child(workbook, "calcPr")?
        .map(|node| flag(node, "calcCompleted"))
        .transpose()?
        .flatten()
        .unwrap_or(true))
}

// CT_Workbook puts workbookPr before protection and views, calcPr after the defined names.
fn insertion(workbook: Node<'_, '_>, tag: &str) -> Result<usize> {
    let mut anchor = child(workbook, "sheets")?.ok_or(Error::InvalidXml)?;
    let before = tag == "workbookPr";
    let neighbors: &[&str] = if before {
        &["bookViews", "workbookProtection"]
    } else {
        &["functionGroups", "externalReferences", "definedNames"]
    };
    for &name in neighbors {
        if let Some(node) = child(workbook, name)? {
            anchor = node;
        }
    }
    if anchor.parent() != Some(workbook) {
        return Err(Error::Unrepresentable);
    }
    Ok(if before {
        anchor.range().start
    } else {
        anchor.range().end
    })
}

fn patch(
    workbook: Node<'_, '_>,
    tag: &'static str,
    changes: &[(&str, Option<String>)],
    edits: &mut Edits,
) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    if let Some(node) = child(workbook, tag)? {
        if node.parent() != Some(workbook) {
            return Err(Error::Unrepresentable);
        }
        for (key, value) in changes {
            if let Some(text) = value {
                set_attribute(node, key, text, edits)?;
            } else if let Some(attr) = xml::unqualified(node, key) {
                edits.replace(attr.range(), String::new());
            }
        }
    } else {
        let at = insertion(workbook, tag)?;
        let ns = workbook.tag_name().namespace().ok_or(Error::InvalidXml)?;
        let mut element = format!(r#"<{tag} xmlns="{ns}""#);
        for (key, value) in changes {
            if let Some(text) = value {
                element.push_str(&format!(r#" {key}="{text}""#));
            }
        }
        element.push_str("/>");
        edits.replace(at..at, element);
    }
    Ok(())
}

fn update(
    workbook: Node<'_, '_>,
    before: CalculationSettings,
    after: CalculationSettings,
    complete: Option<bool>,
) -> Result<String> {
    let mut edits = Edits::default();
    if before.date_system != after.date_system {
        let enabled = after.date_system == DateSystem::Excel1904;
        patch(
            workbook,
            "workbookPr",
            &[("date1904", Some(u8::from(enabled).to_string()))],
            &mut edits,
        )?;
    }
    let mut changes = Vec::new();
    if let Some(value) = complete {
        changes.push(("calcCompleted", Some(u8::from(value).to_string())));
    }
    if before.calc_id != after.calc_id {
        changes.push(("calcId", after.calc_id.map(|v| v.to_string())));
    }
    if before.mode != after.mode {
        let value = match after.mode {
            CalculationMode::Automatic => "auto",
            CalculationMode::AutomaticExceptTables => "autoNoTable",
            CalculationMode::Manual => "manual",
        };
        changes.push(("calcMode", Some(value.into())));
    }
    for (key, old, new) in [
        ("calcOnSave", before.calc_on_save, after.calc_on_save),
        (
            "fullCalcOnLoad",
            before.full_calc_on_load,
            after.full_calc_on_load,
        ),
        (
            "forceFullCalc",
            before.force_full_calc,
            after.force_full_calc,
        ),
        ("iterate", before.iterate, after.iterate),
        ("fullPrecision", before.full_precision, after.full_precision),
    ] {
        if old != new {
            changes.push((key, Some(u8::from(new).to_string())));
        }
    }
    if before.iterate_count != after.iterate_count {
        changes.push(("iterateCount", Some(after.iterate_count.to_string())));
    }
    if before.iterate_delta != after.iterate_delta {
        changes.push(("iterateDelta", Some(after.iterate_delta.to_string())));
    }
    patch(workbook, "calcPr", &changes, &mut edits)?;
    if before.whole_characters != after.whole_characters {
        set_compatibility(workbook, after.whole_characters, &mut edits)?;
    }
    let source = workbook.document().input_text();
    let mut updated = edits.apply(source)?;
    if source.contains("AlternateContent")
        && let Some(merged) = xml::sync(source, &updated)?
    {
        updated = merged;
    }
    Ok(updated)
}

pub(crate) fn write(parts: &mut Parts, settings: CalculationSettings) -> Result<()> {
    write_cache(parts, settings, None)
}

pub(super) fn write_cache(
    parts: &mut Parts,
    settings: CalculationSettings,
    complete: Option<bool>,
) -> Result<()> {
    settings.validate().map_err(|_| Error::Unrepresentable)?;
    if !matches!(
        settings.date_system,
        DateSystem::Excel1900 | DateSystem::Excel1904
    ) {
        return Err(Error::Unrepresentable);
    }
    let book = Opc::open(parts)?;
    let source = xml::parse(book.xml(book.main)?)?;
    let workbook = root(&source, book.class.sheet(), "workbook")?;
    let before = properties(workbook)?;
    let old = completed(workbook)?;
    let complete = complete.filter(|&state| state != old);
    if before == settings && complete.is_none() {
        return Ok(());
    }
    let updated = update(workbook, before, settings, complete)?;
    let parsed = xml::parse(&updated)?;
    if properties(parsed.root_element())? != settings
        || completed(parsed.root_element())? != complete.unwrap_or(old)
    {
        return Err(Error::Unrepresentable);
    }
    let path = book.main.to_owned();
    parts
        .entries()
        .try_fold(MAX_PACKAGE_BYTES, |remaining, entry| {
            let size = if entry.name == path {
                updated.len()
            } else {
                entry.size
            };
            remaining.checked_sub(size).ok_or(Error::Limit)
        })?;
    parts.set(&path, updated)
}

#[cfg(test)]
mod tests;
