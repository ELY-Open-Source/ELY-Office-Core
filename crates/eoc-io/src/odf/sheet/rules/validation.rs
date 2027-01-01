//! ODF Part 3 §§9.4.5–9.4.8, 19.472 and 19.600. Definitions never invoke error macros.
mod condition;
mod expressions;
#[cfg(test)]
mod tests;

use eoc_model::{
    CellRange, Condition, Model, RulePrompt, RuleSettings, SheetRule, ValidationRule,
    ValidationSeverity,
};
use roxmltree::Node;

use super::super::{append_attribute, book::OF};
use crate::odf::{STYLE, TABLE, TEXT, text};
use crate::{Error, Result};
pub(super) use expressions::Titles;

fn attributes(node: Node<'_, '_>, names: &[&str]) -> Result<()> {
    if node
        .attributes()
        .any(|a| a.namespace() != Some(TABLE) || !names.contains(&a.name()))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn flag(node: Node<'_, '_>, name: &str, default: bool) -> Result<bool> {
    match node.attribute((TABLE, name)).map(str::trim) {
        None => Ok(default),
        Some("1" | "true") => Ok(true),
        Some("0" | "false") => Ok(false),
        _ => Err(Error::Unrepresentable),
    }
}

fn meaningful(node: &Node<'_, '_>) -> bool {
    !node.is_text() || node.text().is_none_or(|s| !s.chars().all(text::whitespace))
}

fn prompt(node: Node<'_, '_>) -> Result<RulePrompt> {
    let mut value = String::new();
    for (i, p) in node.children().filter(meaningful).enumerate() {
        if !p.has_tag_name((TEXT, "p"))
            || p.attributes().len() != 0
            || !p.children().all(text::plain)
        {
            return Err(Error::Unrepresentable);
        }
        if i != 0 {
            value.push('\n');
        }
        let remaining = (4 * 255usize)
            .checked_sub(value.len())
            .ok_or(Error::Unrepresentable)?;
        value.push_str(&text::read(p, remaining).map_err(|_| Error::Unrepresentable)?);
    }
    Ok(RulePrompt {
        title: node
            .attribute((TABLE, "title"))
            .unwrap_or_default()
            .to_owned(),
        text: value,
    })
}

pub(super) fn read(node: Node<'_, '_>, range: CellRange, titles: &Titles<'_>) -> Result<SheetRule> {
    if !node.has_tag_name((TABLE, "content-validation"))
        || node.attribute((TABLE, "name")).is_none_or(str::is_empty)
    {
        return Err(Error::Unrepresentable);
    }
    attributes(
        node,
        &[
            "name",
            "condition",
            "base-cell-address",
            "display-list",
            "allow-empty-cell",
        ],
    )?;
    let (kind, operator, formulas) = condition::validation(node, range, titles)?;
    let mut settings = ValidationRule {
        kind,
        operator,
        allow_blank: flag(node, "allow-empty-cell", true)?,
        show_dropdown: match node.attribute((TABLE, "display-list")) {
            None | Some("unsorted") => true,
            Some("none") => false,
            _ => return Err(Error::Unrepresentable),
        },
        show_input: false,
        show_error: false,
        ..ValidationRule::default()
    };
    let mut help = false;
    let mut error = false;
    for part in node.children().filter(meaningful) {
        if !help && !error && part.has_tag_name((TABLE, "help-message")) {
            attributes(part, &["display", "title"])?;
            settings.show_input = flag(part, "display", false)?;
            settings.input = prompt(part)?;
            help = true;
        } else if !error && part.has_tag_name((TABLE, "error-message")) {
            attributes(part, &["display", "title", "message-type"])?;
            settings.show_error = flag(part, "display", false)?;
            settings.error = prompt(part)?;
            settings.severity = match part.attribute((TABLE, "message-type")) {
                None | Some("stop") => ValidationSeverity::Stop,
                Some("warning") => ValidationSeverity::Warning,
                Some("information") => ValidationSeverity::Information,
                _ => return Err(Error::Unrepresentable),
            };
            error = true;
        } else {
            return Err(Error::Unrepresentable);
        }
    }
    let rule = SheetRule::validation(range, settings, formulas);
    rule.valid_settings()
        .then_some(rule)
        .ok_or(Error::Unrepresentable)
}

pub(super) fn test(
    node: Node<'_, '_>,
    range: CellRange,
    titles: &Titles<'_>,
) -> Result<(Condition, Vec<String>)> {
    if !node.has_tag_name((STYLE, "map")) {
        return Err(Error::Unrepresentable);
    }
    condition::style(node, range, titles)
}

pub(super) fn expression(rule: &SheetRule) -> Result<String> {
    let RuleSettings::Conditional(settings) = &rule.settings else {
        return Err(Error::Unrepresentable);
    };
    if !rule.valid_settings() {
        return Err(Error::Unrepresentable);
    }
    condition::encode_style(&settings.condition, &rule.formulas)
}

fn message(
    xml: &mut String,
    prompt: &RulePrompt,
    display: bool,
    severity: Option<ValidationSeverity>,
) -> Result<()> {
    let tag = if severity.is_some() {
        "error-message"
    } else {
        "help-message"
    };
    xml.push_str(&format!(
        r#"<table:{tag} table:display="{display}" table:title=""#
    ));
    append_attribute(xml, &prompt.title)?;
    xml.push('"');
    if let Some(severity) = severity {
        let code = match severity {
            ValidationSeverity::Stop => "stop",
            ValidationSeverity::Warning => "warning",
            ValidationSeverity::Information => "information",
        };
        xml.push_str(&format!(r#" table:message-type="{code}""#));
    }
    xml.push('>');
    for line in prompt.text.split('\n') {
        xml.push_str("<text:p>");
        xml.push_str(&text::content(line, false)?);
        xml.push_str("</text:p>");
    }
    xml.push_str(&format!("</table:{tag}>"));
    Ok(())
}

pub(super) fn write(rule: &SheetRule, model: &Model, name: &str) -> Result<String> {
    let RuleSettings::Validation(settings) = &rule.settings else {
        return Err(Error::Unrepresentable);
    };
    if !rule.valid_settings() || name.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let id = rule.range.table;
    let title = &model.sheet(id).ok_or(Error::Unrepresentable)?.name;
    let base = crate::chart::reference(
        CellRange {
            row_count: 1,
            column_count: 1,
            ..rule.range
        },
        &[(id, title.as_str())],
        true,
    )
    .map_err(|_| Error::Unrepresentable)?;
    let display = if settings.show_dropdown {
        "unsorted"
    } else {
        "none"
    };
    let mut xml = format!(
        r#"<table:content-validation xmlns:table="{TABLE}" xmlns:text="{TEXT}" xmlns:of="{OF}" table:name=""#
    );
    append_attribute(&mut xml, name)?;
    xml.push_str(r#"" table:base-cell-address=""#);
    append_attribute(&mut xml, &base)?;
    xml.push_str(&format!(
        r#"" table:display-list="{display}" table:allow-empty-cell="{}""#,
        settings.allow_blank
    ));
    if let Some(value) = condition::encode_validation(settings, &rule.formulas)? {
        xml.push_str(r#" table:condition=""#);
        append_attribute(&mut xml, &value)?;
        xml.push('"');
    }
    xml.push('>');
    message(&mut xml, &settings.input, settings.show_input, None)?;
    message(
        &mut xml,
        &settings.error,
        settings.show_error,
        Some(settings.severity),
    )?;
    xml.push_str("</table:content-validation>");
    Ok(xml)
}
