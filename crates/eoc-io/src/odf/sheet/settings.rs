//! ODF 1.3 and 1.4 Part 3 §§9.4.1–3, 19.618, 19.670, 19.696, 19.726, 19.728.
use eoc_model::{CalculationMode, CalculationSettings, DateSystem};
use roxmltree::Node;

use super::{OFFICE, TABLE, dates, positive};
use crate::odf::{CONTENT, body};
use crate::xml::{Edits, finite_number, parse};
use crate::{DocumentApp, Error, Parts, Result};

mod rebase;
#[cfg(test)]
mod tests;

fn child<'a, 'i>(parent: Node<'a, 'i>, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut nodes = parent.children().filter(|n| n.has_tag_name((TABLE, name)));
    let first = nodes.next();
    if nodes.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(first)
}

fn flag(node: Node<'_, '_>, name: &str) -> Result<Option<bool>> {
    match node.attribute((TABLE, name)).map(str::trim) {
        Some("true") => Ok(Some(true)),
        Some("false") => Ok(Some(false)),
        None => Ok(None),
        _ => Err(Error::InvalidXml),
    }
}

fn spreadsheet<'a, 'i>(root: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    if !root.has_tag_name((OFFICE, "document-content")) {
        return Err(Error::InvalidPackage);
    }
    body(root, DocumentApp::Table)
}

fn validate_source(settings: Node<'_, '_>) -> Result<()> {
    positive(settings, "null-year")?;
    for name in [
        "case-sensitive",
        "automatic-find-labels",
        "search-criteria-must-apply-to-whole-cell",
    ] {
        flag(settings, name)?;
    }
    let wildcards = flag(settings, "use-wildcards")?;
    let patterns = flag(settings, "use-regular-expressions")?;
    if wildcards == Some(true) && patterns == Some(true) {
        return Err(Error::InvalidXml);
    }
    let date = child(settings, "null-date")?;
    let iteration = child(settings, "iteration")?;
    if date.is_some_and(|d| {
        d.attribute((TABLE, "value-type"))
            .is_some_and(|ty| ty.trim() != "date")
            || iteration.is_some_and(|i| d.range().start > i.range().start)
    }) {
        return Err(Error::InvalidXml);
    }
    for parent in [Some(settings), date, iteration].into_iter().flatten() {
        if parent.children().any(|n| {
            n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty())
                || n.has_tag_name((TABLE, "calculation-settings"))
                || parent != settings
                    && (n.has_tag_name((TABLE, "iteration"))
                        || n.has_tag_name((TABLE, "null-date")))
        }) {
            return Err(Error::InvalidXml);
        }
    }
    Ok(())
}

pub(crate) fn read(root: Node<'_, '_>) -> Result<CalculationSettings> {
    let book = spreadsheet(root)?;
    let mut result = CalculationSettings {
        date_system: dates::epoch(root)?,
        ..CalculationSettings::default()
    };
    if let Some(settings) = child(book, "calculation-settings")? {
        validate_source(settings)?;
        result.full_precision = !flag(settings, "precision-as-shown")?.unwrap_or(false);
        if let Some(iteration) = child(settings, "iteration")? {
            result.iterate = match iteration.attribute((TABLE, "status")).map(str::trim) {
                Some("enable") => true,
                Some("disable") | None => false,
                _ => return Err(Error::InvalidXml),
            };
            if iteration.has_attribute((TABLE, "steps")) {
                result.iterate_count = positive(iteration, "steps")?;
            }
            if let Some(delta) = iteration.attribute((TABLE, "maximum-difference")) {
                result.iterate_delta = finite_number(delta)?;
            }
        }
    }
    result.validate().map_err(|_| Error::InvalidXml)?;
    Ok(result)
}

// A default namespace does not qualify attributes. Add one local binding for all missing fields.
fn attributes(node: Node<'_, '_>, fields: &[(&str, String)], edits: &mut Edits) -> Result<()> {
    let mut missing = Vec::new();
    for (name, value) in fields {
        if let Some(attr) = node.attribute_node((TABLE, *name)) {
            edits.replace(attr.range_value(), value.clone());
        } else {
            missing.push((name, value));
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let mut extra = String::new();
    let prefix = if let Some(prefix) = node.lookup_prefix(TABLE) {
        prefix.to_owned()
    } else {
        let mut candidate = "t".to_owned();
        let mut index = 0;
        while node.lookup_namespace_uri(Some(&candidate)).is_some() {
            index += 1;
            candidate = format!("t{index}");
        }
        extra.push_str(&format!(r#" xmlns:{candidate}="{TABLE}""#));
        candidate
    };
    for (name, value) in missing {
        extra.push_str(&format!(r#" {prefix}:{name}="{value}""#));
    }
    let range = node.range();
    let pos = range.start
        + node.document().input_text()[range]
            .find([' ', '\t', '\r', '\n', '/', '>'])
            .ok_or(Error::InvalidXml)?;
    edits.replace(pos..pos, extra);
    Ok(())
}

fn patch(
    book: Node<'_, '_>,
    old: CalculationSettings,
    new: CalculationSettings,
    edits: &mut Edits,
) -> Result<()> {
    let DateSystem::Odf { year, month, day } = new.date_system else {
        return Err(Error::Unrepresentable);
    };
    let settings = child(book, "calculation-settings")?;
    let mut content = String::new();
    let iteration =
        settings.and_then(|s| s.children().find(|n| n.has_tag_name((TABLE, "iteration"))));
    if old.date_system != new.date_system {
        let value = format!("{year:04}-{month:02}-{day:02}");
        if let Some(date) =
            settings.and_then(|s| s.children().find(|n| n.has_tag_name((TABLE, "null-date"))))
        {
            attributes(date, &[("date-value", value)], edits)?;
        } else {
            let xml = format!(r#"<t:null-date xmlns:t="{TABLE}" t:date-value="{value}"/>"#);
            if let Some(next) = iteration {
                let at = next.range().start;
                edits.replace(at..at, xml);
            } else {
                content.push_str(&xml);
            }
        }
    }
    let status = if new.iterate { "enable" } else { "disable" };
    if let Some(iteration) = iteration {
        let mut fields = Vec::new();
        if new.iterate != old.iterate {
            fields.push(("status", status.to_owned()));
        }
        if new.iterate_count != old.iterate_count {
            fields.push(("steps", new.iterate_count.to_string()));
        }
        if new.iterate_delta != old.iterate_delta {
            fields.push(("maximum-difference", new.iterate_delta.to_string()));
        }
        attributes(iteration, &fields, edits)?;
    } else if new.iterate != old.iterate
        || new.iterate_count != old.iterate_count
        || new.iterate_delta != old.iterate_delta
    {
        content.push_str(&format!(
            r#"<t:iteration xmlns:t="{TABLE}" t:status="{status}" t:steps="{}" t:maximum-difference="{}"/>"#,
            new.iterate_count, new.iterate_delta
        ));
    }
    if let Some(settings) = settings {
        if old.full_precision != new.full_precision {
            attributes(
                settings,
                &[("precision-as-shown", (!new.full_precision).to_string())],
                edits,
            )?;
        }
        if !content.is_empty() {
            edits.append(settings, content)?;
        }
    } else {
        let precision = if new.full_precision {
            ""
        } else {
            r#" t:precision-as-shown="true""#
        };
        let xml = format!(
            r#"<t:calculation-settings xmlns:t="{TABLE}"{precision}>{content}</t:calculation-settings>"#
        );
        // office-spreadsheet-content-prelude places table-decls after tracked changes and text-decls.
        if let Some(next) = book.children().find(|n| {
            n.tag_name().namespace() == Some(TABLE) && !n.has_tag_name((TABLE, "tracked-changes"))
        }) {
            let at = next.range().start;
            edits.replace(at..at, xml);
        } else {
            edits.append(book, xml)?;
        }
    }
    Ok(())
}

pub(crate) fn write(parts: &mut Parts, settings: CalculationSettings) -> Result<()> {
    settings.validate().map_err(|_| Error::Unrepresentable)?;
    if settings.mode != CalculationMode::Automatic
        || !settings.calc_on_save
        || settings.full_calc_on_load
        || settings.force_full_calc
        || settings.calc_id.is_some()
    {
        return Err(Error::Unrepresentable);
    }
    let source = parts.text(CONTENT)?;
    let doc = parse(source)?;
    let root = doc.root_element();
    let original = read(root)?;
    if original == settings {
        return Ok(());
    }
    let mut edits = Edits::default();
    let book = spreadsheet(root)?;
    patch(book, original, settings, &mut edits)?;
    if original.date_system != settings.date_system {
        rebase::apply(book, original.date_system, settings.date_system, &mut edits)?;
    }
    let updated = edits.apply(source)?;
    parts
        .entries()
        .filter(|entry| entry.name != CONTENT)
        .try_fold(
            crate::MAX_EXPANDED_BYTES - updated.len(),
            |remaining, entry| remaining.checked_sub(entry.size).ok_or(Error::Limit),
        )?;
    if read(parse(&updated)?.root_element())? != settings {
        return Err(Error::Unrepresentable);
    }
    parts.set(CONTENT, updated)
}
