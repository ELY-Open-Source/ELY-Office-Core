mod drawn;
mod encode;
pub(super) use encode::{add, completed, duplicable, update};

use super::*;
use crate::sheet::{constraints::flag, strings, styles::Colors};
use eoc_model::{
    Condition, ConditionKind, ConditionalRule, ConditionalStyle, RuleOperator, RulePrompt,
    ScaleStop, ScaleValue, TextTest, TimePeriod, ValidationKind, ValidationRule,
    ValidationSeverity,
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

/// The type of a rule and its operator.
const TEXTS: [(TextTest, &str, &str); 4] = [
    (TextTest::Contains, "containsText", "containsText"),
    (TextTest::NotContains, "notContainsText", "notContains"),
    (TextTest::BeginsWith, "beginsWith", "beginsWith"),
    (TextTest::EndsWith, "endsWith", "endsWith"),
];

const PERIODS: [(TimePeriod, &str); 10] = [
    (TimePeriod::Today, "today"),
    (TimePeriod::Yesterday, "yesterday"),
    (TimePeriod::Tomorrow, "tomorrow"),
    (TimePeriod::Last7Days, "last7Days"),
    (TimePeriod::LastWeek, "lastWeek"),
    (TimePeriod::ThisWeek, "thisWeek"),
    (TimePeriod::NextWeek, "nextWeek"),
    (TimePeriod::LastMonth, "lastMonth"),
    (TimePeriod::ThisMonth, "thisMonth"),
    (TimePeriod::NextMonth, "nextMonth"),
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
        RuleSettings::Preserved {
            shown: Some(shown), ..
        } => size_of::<RuleSettings>() + heap(shown),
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
        RuleSettings::Conditional(ConditionalRule {
            condition: Condition::Text(_, text),
            ..
        }) => text.len(),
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
    limit(node)
}

fn limit(node: Node<'_, '_>) -> Result<ScaleValue> {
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
        Some("autoMin" | "autoMax") => Ok(ScaleValue::Automatic),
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

fn scale(node: Node<'_, '_>, palette: &Colors) -> Result<Condition> {
    let scale = child(node, "colorScale")?.ok_or(Error::Unsupported)?;
    let mut stops = Vec::new();
    let mut colors = children(scale, "color");
    for cfvo in children(scale, "cfvo") {
        if stops.len() >= 3 {
            return Err(Error::Unsupported);
        }
        let color = palette.stated(colors.next().ok_or(Error::Unsupported)?, [0; 3])?;
        stops.push(ScaleStop {
            value: stop(cfvo)?,
            color,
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
    let set = |key| -> Result<bool> { Ok(flag(node, key)?.unwrap_or(false)) };
    let count = |key: &str| -> Result<Option<u32>> {
        let value = node.attribute(key).map(str::parse::<u32>).transpose();
        value.map_err(|_| Error::Unsupported)
    };
    let condition = match node.attribute("type") {
        Some("cellIs") => Condition::CellIs(find(
            &OPERATORS,
            node.attribute("operator").ok_or(Error::Unsupported)?,
        )?),
        Some("expression") => Condition::Expression,
        Some("colorScale") => scale(node, styles.colors())?,
        Some("containsBlanks") => Condition::Blanks(true),
        Some("notContainsBlanks") => Condition::Blanks(false),
        Some("containsErrors") => Condition::Errors(true),
        Some("notContainsErrors") => Condition::Errors(false),
        Some("timePeriod") => Condition::TimePeriod(find(
            &PERIODS,
            node.attribute("timePeriod").ok_or(Error::Unsupported)?,
        )?),
        Some("aboveAverage") => Condition::Average {
            above: flag(node, "aboveAverage")?.unwrap_or(true),
            equal: set("equalAverage")?,
            deviations: u8::try_from(count("stdDev")?.unwrap_or(0))
                .map_err(|_| Error::Unsupported)?,
        },
        Some("top10") => Condition::Top {
            rank: count("rank")?.ok_or(Error::Unsupported)?,
            percent: set("percent")?,
            bottom: set("bottom")?,
        },
        Some("duplicateValues") => Condition::Duplicates { unique: false },
        Some("uniqueValues") => Condition::Duplicates { unique: true },
        Some(kind) => {
            let known = TEXTS.iter().find(|entry| entry.1 == kind);
            let (test, ..) = known.ok_or(Error::Unsupported)?;
            let text = node.attribute("text").ok_or(Error::Unsupported)?;
            Condition::Text(*test, strings::decode(text)?)
        }
        None => return Err(Error::Unsupported),
    };
    // A rule in the extension of 2009 states its look itself.
    let style = match (child(node, "dxf")?, node.attribute("dxfId")) {
        (Some(own), _) => styles.stated(own)?,
        (None, Some(id)) => styles
            .style(id.parse().map_err(|_| Error::Unsupported)?)?
            .clone(),
        (None, None) => ConditionalStyle::default(),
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

pub(super) fn preserved(
    condition: ConditionKind,
    node: Node<'_, '_>,
    kind: RuleKind,
    shown: Option<Box<RuleSettings>>,
) -> RuleSettings {
    let place = node
        .attribute("priority")
        .filter(|_| kind == RuleKind::ConditionalFormat);
    RuleSettings::Preserved {
        kind: condition,
        priority: place.and_then(|text| text.parse().ok()),
        shown,
    }
}

pub(super) fn settings(
    node: Node<'_, '_>,
    kind: RuleKind,
    styles: &Differentials,
) -> Result<RuleSettings> {
    let pivoted = |n: Node<'_, '_>| matches!(n.attribute("pivot"), Some("1" | "true"));
    let owned = node.parent_element().is_some_and(pivoted);
    match match kind {
        RuleKind::Validation => validation(node),
        RuleKind::ConditionalFormat => match node.attribute("type") {
            Some("dataBar" | "iconSet") => drawn::read(node, styles.colors()),
            _ => conditional(node, styles),
        },
    } {
        Err(Error::Unsupported) => Ok(preserved(condition_kind(node, kind), node, kind, None)),
        Ok(found) if owned && !found.is_extension() => {
            let shown = Some(Box::new(found));
            Ok(preserved(condition_kind(node, kind), node, kind, shown))
        }
        result => result,
    }
}
