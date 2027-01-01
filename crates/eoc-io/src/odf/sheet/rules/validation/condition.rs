use super::expressions::{self, Base, Titles};
use super::{STYLE, TABLE};
use crate::{Error, Result};
use eoc_model::{CellRange, Condition, RuleOperator as Op, ValidationKind as Kind, ValidationRule};
use roxmltree::Node;

const TYPE_TESTS: [(&str, Kind); 4] = [
    ("cell-content-is-whole-number()", Kind::Whole),
    ("cell-content-is-decimal-number()", Kind::Decimal),
    ("cell-content-is-date()", Kind::Date),
    ("cell-content-is-time()", Kind::Time),
];
const SIGNS: [(&str, Op); 6] = [
    ("<=", Op::LessThanOrEqual),
    (">=", Op::GreaterThanOrEqual),
    ("!=", Op::NotEqual),
    ("<", Op::LessThan),
    (">", Op::GreaterThan),
    ("=", Op::Equal),
];
const LENGTH: &str = "cell-content-text-length";
const CELL: &str = "cell-content";

fn call<'a>(source: &'a str, head: &str) -> Option<&'a str> {
    source
        .strip_prefix(head)?
        .strip_prefix('(')?
        .strip_suffix(')')
}

fn comparison(base: &Base, source: &str, head: &str) -> Result<(Op, Vec<String>)> {
    let rest = source.strip_prefix(head).ok_or(Error::Unrepresentable)?;
    if let Some(tail) = rest.strip_prefix("()") {
        for (sign, op) in SIGNS {
            if let Some(value) = tail.trim_start().strip_prefix(sign) {
                return Ok((op, vec![base.formula(value)?]));
            }
        }
    }
    for (word, op) in [
        ("-is-between", Op::Between),
        ("-is-not-between", Op::NotBetween),
    ] {
        if let Some(values) = call(rest, word) {
            let args = expressions::arguments(values, true)?;
            return Ok((op, vec![base.formula(args[0])?, base.formula(args[1])?]));
        }
    }
    Err(Error::Unrepresentable)
}

pub(super) fn validation(
    node: Node<'_, '_>,
    range: CellRange,
    titles: &Titles<'_>,
) -> Result<(Kind, Op, Vec<String>)> {
    let base = Base::new(node, TABLE, range, titles)?;
    let Some(raw) = node.attribute((TABLE, "condition")) else {
        return Ok((Kind::Any, Op::default(), Vec::new()));
    };
    let body = expressions::body(node, raw)?;
    if let Some(value) = call(body, "cell-content-is-in-list") {
        return Ok((Kind::List, Op::default(), vec![base.list(value)?]));
    }
    if let Some(value) = call(body, "is-true-formula") {
        return Ok((Kind::Custom, Op::default(), vec![base.formula(value)?]));
    }
    if body.starts_with(LENGTH) {
        let (op, args) = comparison(&base, body, LENGTH)?;
        return Ok((Kind::TextLength, op, args));
    }
    for (test, kind) in TYPE_TESTS {
        if let Some(tail) = body.strip_prefix(test) {
            let value = tail
                .trim_start()
                .strip_prefix("and")
                .ok_or(Error::Unrepresentable)?;
            let (op, args) = comparison(&base, value.trim_start(), CELL)?;
            return Ok((kind, op, args));
        }
    }
    Err(Error::Unrepresentable)
}

pub(super) fn style(
    node: Node<'_, '_>,
    range: CellRange,
    titles: &Titles<'_>,
) -> Result<(Condition, Vec<String>)> {
    let base = Base::new(node, STYLE, range, titles)?;
    let raw = node
        .attribute((STYLE, "condition"))
        .ok_or(Error::Unrepresentable)?;
    let body = expressions::body(node, raw)?;
    if let Some(value) = call(body, "is-true-formula") {
        return Ok((Condition::Expression, vec![base.formula(value)?]));
    }
    let (op, args) = comparison(&base, body, CELL)?;
    Ok((Condition::CellIs(op), args))
}

fn compare(head: &str, op: Op, values: &[String]) -> Result<String> {
    let first = expressions::open(&values[0])?;
    if matches!(op, Op::Between | Op::NotBetween) {
        let negative = if op == Op::NotBetween { "not-" } else { "" };
        let last = expressions::open(&values[1])?;
        return Ok(format!("{head}-is-{negative}between({first},{last})"));
    }
    let (sign, _) = SIGNS
        .into_iter()
        .find(|(_, kind)| *kind == op)
        .ok_or(Error::Unrepresentable)?;
    Ok(format!("{head}(){sign}{first}"))
}

fn truth(value: &str) -> Result<String> {
    Ok(format!("of:is-true-formula({})", expressions::open(value)?))
}

pub(super) fn encode_style(condition: &Condition, values: &[String]) -> Result<String> {
    match condition {
        Condition::Expression => truth(&values[0]),
        Condition::CellIs(op) => Ok(format!("of:{}", compare(CELL, *op, values)?)),
        Condition::ColorScale(_) => Err(Error::Unrepresentable),
    }
}

pub(super) fn encode_validation(
    settings: &ValidationRule,
    values: &[String],
) -> Result<Option<String>> {
    let op = settings.operator;
    if matches!(settings.kind, Kind::Any | Kind::List | Kind::Custom) && op != Op::default() {
        return Err(Error::Unrepresentable);
    }
    let value = match settings.kind {
        Kind::Any => return Ok(None),
        Kind::Custom => truth(&values[0])?,
        Kind::List => format!(
            "of:cell-content-is-in-list({})",
            expressions::open_list(&values[0])?
        ),
        Kind::TextLength => format!("of:{}", compare(LENGTH, op, values)?),
        kind => {
            let (test, _) = TYPE_TESTS
                .into_iter()
                .find(|(_, k)| *k == kind)
                .ok_or(Error::Unrepresentable)?;
            format!("of:{test} and {}", compare(CELL, op, values)?)
        }
    };
    Ok(Some(value))
}
