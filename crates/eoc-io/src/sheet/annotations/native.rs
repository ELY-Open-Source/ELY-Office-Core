mod encode;
pub(super) use encode::{add, duplicable, update};

use super::*;
use crate::sheet::{constraints::flag, strings};
use eoc_model::{
    Condition, ConditionKind, ConditionalRule, ConditionalStyle, RuleOperator, RulePrompt,
    ScaleStop, ScaleValue, ValidationKind, ValidationRule, ValidationSeverity,
};

const OPERATORS: [(RuleOperator, &str); 8] = [
    (RuleOperator::Between, "between"),
    (RuleOperator::NotBetween, "notBetween"),
    (RuleOperator::Equal, "equal"),
    (RuleOperator::NotEqual, "notEqual"),
    (RuleOperator::LessThan, "lessThan"),
    (RuleOperator::LessThanOrEqual, "lessThanOrEqual"),
    (RuleOperator::GreaterThan, "greaterThan"),
    (RuleOperator::GreaterThanOrEqual, "greaterThanOrEqual"),
];

const VALIDATIONS: [(ValidationKind, &str); 8] = [
    (ValidationKind::Any, "none"),
    (ValidationKind::Whole, "whole"),
    (ValidationKind::Decimal, "decimal"),
    (ValidationKind::Date, "date"),
    (ValidationKind::Time, "time"),
    (ValidationKind::List, "list"),
    (ValidationKind::TextLength, "textLength"),
    (ValidationKind::Custom, "custom"),
];

const SEVERITIES: [(ValidationSeverity, &str); 3] = [
    (ValidationSeverity::Stop, "stop"),
    (ValidationSeverity::Warning, "warning"),
    (ValidationSeverity::Information, "information"),
];

fn find<T: Copy>(values: &[(T, &str)], key: &str) -> Result<T> {
    values
        .iter()
        .find_map(|&(v, s)| (s == key).then_some(v))
        .ok_or(Error::Unsupported)
}

pub(super) fn heap(settings: &RuleSettings) -> usize {
    match settings {
        RuleSettings::Validation(v) => {
            v.input.title.len() + v.input.text.len() + v.error.title.len() + v.error.text.len()
        }
        RuleSettings::Conditional(ConditionalRule {
            condition: Condition::ColorScale(stops),
            ..
        }) => {
            stops.len() * size_of::<ScaleStop>()
                + stops
                    .iter()
                    .map(|s| match &s.value {
                        ScaleValue::Number(n) => n.len(),
                        _ => 0,
                    })
                    .sum::<usize>()
        }
        _ => 0,
    }
}

fn validation(node: Node<'_, '_>) -> Result<RuleSettings> {
    let field = |key: &str| strings::decode(node.attribute(key).unwrap_or(""));
    let prompt = |title: &str, text: &str| -> Result<RulePrompt> {
        Ok(RulePrompt {
            title: field(title)?,
            text: field(text)?,
        })
    };
    let dropdown = flag(node, "showDropDown")?.unwrap_or(false);
    let disabled = flag(
        node.parent_element().ok_or(Error::InvalidXml)?,
        "disablePrompts",
    )?
    .unwrap_or(false);
    if child(node, "formula2")?.is_some() && child(node, "formula1")?.is_none() {
        return Err(Error::Unsupported);
    }
    Ok(RuleSettings::Validation(ValidationRule {
        kind: find(&VALIDATIONS, node.attribute("type").unwrap_or("none"))?,
        operator: find(&OPERATORS, node.attribute("operator").unwrap_or("between"))?,
        allow_blank: flag(node, "allowBlank")?.unwrap_or(false),
        show_input: flag(node, "showInputMessage")?.unwrap_or(false) && !disabled,
        show_error: flag(node, "showErrorMessage")?.unwrap_or(false),
        // Excel's original SpreadsheetML attribute suppresses the arrow when set.
        show_dropdown: if node.tag_name().namespace() == Some(X14) {
            dropdown
        } else {
            !dropdown
        },
        input: prompt("promptTitle", "prompt")?,
        error: prompt("errorTitle", "error")?,
        severity: find(&SEVERITIES, node.attribute("errorStyle").unwrap_or("stop"))?,
    }))
}

fn stop(node: Node<'_, '_>) -> Result<ScaleValue> {
    if !flag(node, "gte")?.unwrap_or(true) {
        return Err(Error::Unsupported);
    }
    let value = || {
        if node.tag_name().namespace() == Some(X14) {
            node.children()
                .find(|n| n.has_tag_name((XM, "f")))
                .and_then(|n| n.text())
        } else {
            node.attribute("val")
        }
        .ok_or(Error::Unsupported)
    };
    match node.attribute("type") {
        Some("min") => Ok(ScaleValue::Minimum),
        Some("max") => Ok(ScaleValue::Maximum),
        Some("num") => Ok(ScaleValue::Number(value()?.to_owned())),
        Some("formula") => Ok(ScaleValue::Formula),
        Some("percent" | "percentile") => {
            let n = value()?.parse::<f64>().map_err(|_| Error::Unsupported)?;
            if !(0.0..=100.0).contains(&n) || n.fract() != 0.0 {
                return Err(Error::Unsupported);
            }
            if node.attribute("type") == Some("percent") {
                Ok(ScaleValue::Percent(n as u8))
            } else {
                Ok(ScaleValue::Percentile(n as u8))
            }
        }
        _ => Err(Error::Unsupported),
    }
}

fn scale(node: Node<'_, '_>) -> Result<Condition> {
    let scale = child(node, "colorScale")?.ok_or(Error::Unsupported)?;
    let mut stops = Vec::new();
    let mut colors = children(scale, "color");
    for cfvo in children(scale, "cfvo") {
        if stops.len() >= 3 {
            return Err(Error::Unsupported);
        }
        let rgb = colors
            .next()
            .and_then(differential::rgb)
            .ok_or(Error::Unsupported)?;
        stops.push(ScaleStop {
            value: stop(cfvo)?,
            rgb,
        });
    }
    if colors.next().is_some()
        || scale.children().filter(Node::is_element).count() != 2 * stops.len()
    {
        return Err(Error::Unsupported);
    }
    Ok(Condition::ColorScale(stops))
}

fn conditional(node: Node<'_, '_>, styles: &Differentials) -> Result<RuleSettings> {
    if child(node, "dxf")?.is_some()
        || node
            .parent_element()
            .is_some_and(|n| matches!(n.attribute("pivot"), Some("1" | "true")))
    {
        return Err(Error::Unsupported);
    }
    let condition = match node.attribute("type") {
        Some("cellIs") => Condition::CellIs(find(
            &OPERATORS,
            node.attribute("operator").ok_or(Error::Unsupported)?,
        )?),
        Some("expression") => Condition::Expression,
        Some("colorScale") => scale(node)?,
        _ => return Err(Error::Unsupported),
    };
    let style = match node.attribute("dxfId") {
        Some(id) => styles
            .style(id.parse().map_err(|_| Error::Unsupported)?)?
            .clone(),
        None => ConditionalStyle::default(),
    };
    let priority = node
        .attribute("priority")
        .ok_or(Error::Unsupported)?
        .parse()
        .map_err(|_| Error::Unsupported)?;
    Ok(RuleSettings::Conditional(ConditionalRule {
        priority,
        style,
        condition,
        stop_if_true: flag(node, "stopIfTrue")?.unwrap_or(false),
    }))
}

fn condition_kind(node: Node<'_, '_>, kind: RuleKind) -> ConditionKind {
    if kind == RuleKind::Validation {
        return ConditionKind::Unknown;
    }
    match node.attribute("type") {
        Some("expression") => ConditionKind::Expression,
        Some("cellIs") => ConditionKind::CellIs,
        Some("colorScale") => ConditionKind::ColorScale,
        Some("dataBar") => ConditionKind::DataBar,
        Some("iconSet") => ConditionKind::IconSet,
        Some("top10") => ConditionKind::TopBottom,
        Some("aboveAverage") => ConditionKind::Average,
        Some("duplicateValues" | "uniqueValues") => ConditionKind::Duplicates,
        Some("containsText" | "notContainsText" | "beginsWith" | "endsWith") => ConditionKind::Text,
        Some("containsBlanks" | "notContainsBlanks") => ConditionKind::Blanks,
        Some("containsErrors" | "notContainsErrors") => ConditionKind::Errors,
        Some("timePeriod") => ConditionKind::TimePeriod,
        _ => ConditionKind::Unknown,
    }
}

pub(super) fn settings(
    node: Node<'_, '_>,
    kind: RuleKind,
    styles: &Differentials,
) -> Result<RuleSettings> {
    match match kind {
        RuleKind::Validation => validation(node),
        RuleKind::ConditionalFormat => conditional(node, styles),
    } {
        Err(Error::Unsupported) => Ok(RuleSettings::Preserved(condition_kind(node, kind))),
        result => result,
    }
}
