use super::*;
use eoc_model::{FilterColumn, FilterCondition, FilterCriterion, FilterOperator};

mod encode;
pub(super) use encode::filter;

fn plain(node: Node<'_, '_>, keys: &[&str]) -> Result<()> {
    if node
        .attributes()
        .any(|a| a.namespace() != Some(TABLE) || !keys.contains(&a.name()))
        || node.children().any(|n| {
            !(n.is_element() || n.is_text() && n.text().is_some_and(|s| s.trim().is_empty()))
        })
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn value<'a>(node: Node<'a, '_>) -> Result<&'a str> {
    node.attribute((TABLE, "value")).ok_or(Error::InvalidXml)
}

fn escaped(raw: &str) -> String {
    let mut text = String::new();
    for ch in raw.chars() {
        if matches!(ch, '~' | '*' | '?') {
            text.push('~');
        }
        text.push(ch);
    }
    text
}

fn criterion(operator: &str, raw: &str, numeric: bool) -> Result<FilterCriterion> {
    use FilterOperator::*;
    let (operator, value) = match operator {
        "=" => (Equal, escaped(raw)),
        "!=" => (NotEqual, escaped(raw)),
        "<" => (Less, raw.into()),
        "<=" => (LessOrEqual, raw.into()),
        ">" => (Greater, raw.into()),
        ">=" => (GreaterOrEqual, raw.into()),
        "!empty" => (NotEqual, String::new()),
        "begins" | "!begins" | "ends" | "!ends" | "contains" | "!contains"
            if !numeric && !raw.is_empty() =>
        {
            let op = operator.strip_prefix('!').unwrap_or(operator);
            let mut text = escaped(raw);
            if op != "begins" {
                text.insert(0, '*');
            }
            if op != "ends" {
                text.push('*');
            }
            (
                if operator.starts_with('!') {
                    NotEqual
                } else {
                    Equal
                },
                text,
            )
        }
        _ => return Err(Error::Unsupported),
    };
    if numeric && !value.is_empty() && !value.parse::<f64>().is_ok_and(f64::is_finite) {
        return Err(Error::Unsupported);
    }
    Ok(FilterCriterion { operator, value })
}

fn condition(node: Node<'_, '_>, width: u32) -> Result<FilterColumn> {
    if !node.has_tag_name((TABLE, "filter-condition")) {
        return Err(Error::Unsupported);
    }
    plain(
        node,
        &[
            "case-sensitive",
            "data-type",
            "field-number",
            "operator",
            "value",
        ],
    )?;
    let column = node
        .attribute((TABLE, "field-number"))
        .ok_or(Error::InvalidXml)?
        .trim()
        .parse::<u32>()
        .map_err(|_| Error::InvalidXml)?;
    if column >= width {
        return Err(Error::InvalidXml);
    }
    let mut items = Vec::new();
    for child in node.children().filter(Node::is_element) {
        if !child.has_tag_name((TABLE, "filter-set-item")) || child.has_children() {
            return Err(Error::Unsupported);
        }
        plain(child, &["value"])?;
        items.push(value(child)?.to_owned());
    }
    // ODF §9.5.5 ignores scalar attributes when filter-set-item supplies the values.
    let numeric = items.is_empty()
        && match node.attribute((TABLE, "data-type")).unwrap_or("text") {
            "number" => true,
            "text" => false,
            _ => return Err(Error::Unsupported),
        };
    if !numeric && flag(node, "case-sensitive", false)? {
        return Err(Error::Unsupported);
    }
    let condition = if !items.is_empty() {
        FilterCondition::Values {
            items,
            blank: false,
        }
    } else {
        let op = node
            .attribute((TABLE, "operator"))
            .ok_or(Error::InvalidXml)?;
        if op == "empty" {
            FilterCondition::Values { items, blank: true }
        } else {
            let raw = if op == "!empty" { "" } else { value(node)? };
            FilterCondition::Custom {
                first: criterion(op, raw, numeric)?,
                second: None,
                and: false,
            }
        }
    };
    Ok(FilterColumn { column, condition })
}

fn combine(left: &mut FilterCondition, right: FilterCondition, and: bool) -> Result<()> {
    use FilterCondition::*;
    match (left, right) {
        (
            Custom {
                second,
                and: conjunction,
                ..
            },
            Custom {
                first,
                second: None,
                ..
            },
        ) if second.is_none() => {
            *second = Some(first);
            *conjunction = and;
        }
        (
            Values { items, blank },
            Values {
                items: more,
                blank: empty,
            },
        ) if !and => {
            items.extend(more);
            *blank |= empty;
        }
        _ => return Err(Error::Unsupported),
    }
    Ok(())
}

fn clause(node: Node<'_, '_>, width: u32) -> Result<FilterColumn> {
    if !node.has_tag_name((TABLE, "filter-or")) {
        return condition(node, width);
    }
    plain(node, &[])?;
    let mut items = node.children().filter(Node::is_element);
    let mut first = condition(items.next().ok_or(Error::InvalidXml)?, width)?;
    for child in items {
        let next = condition(child, width)?;
        if first.column != next.column {
            return Err(Error::Unsupported);
        }
        combine(&mut first.condition, next.condition, false)?;
    }
    Ok(first)
}

pub(super) fn parse(
    node: Node<'_, '_>,
    width: u32,
    remaining: &mut usize,
) -> Result<Vec<FilterColumn>> {
    plain(node, &["condition-source", "display-duplicates"])?;
    if node
        .attribute((TABLE, "condition-source"))
        .is_some_and(|s| s != "self")
        || !flag(node, "display-duplicates", true)?
    {
        return Err(Error::Unsupported);
    }
    let mut items = node.children().filter(Node::is_element);
    let Some(root) = items.next() else {
        return Ok(Vec::new());
    };
    if items.next().is_some() {
        return Err(Error::Unsupported);
    }
    let bytes = node.range().len().saturating_mul(2).saturating_add(
        node.descendants()
            .count()
            .saturating_mul(size_of::<FilterColumn>()),
    );
    *remaining = remaining.checked_sub(bytes).ok_or(Error::Limit)?;
    if !root.has_tag_name((TABLE, "filter-and")) {
        return Ok(vec![clause(root, width)?]);
    }
    plain(root, &[])?;
    let mut columns = BTreeMap::new();
    for entry in root.children().filter(Node::is_element) {
        let next = clause(entry, width)?;
        if let Some(old) = columns.get_mut(&next.column) {
            combine(old, next.condition, true)?;
        } else {
            columns.insert(next.column, next.condition);
        }
    }
    Ok(columns
        .into_iter()
        .map(|(column, condition)| FilterColumn { column, condition })
        .collect())
}
