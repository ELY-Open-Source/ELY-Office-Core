use super::*;
use crate::odf::{STYLE, STYLES};
use eoc_model::CellKind;
use eoc_table::formula::ExpressionKind;

fn inspect(raw: &str, mut visit: impl FnMut(&str) -> Result<()>) -> Result<()> {
    let parsed = formula::parse(raw).map_err(|_| Error::Unrepresentable)?;
    for node in parsed.nodes() {
        if let ExpressionKind::Call { name, .. } = &node.kind
            && name
                .rsplit('.')
                .next()
                .is_some_and(|n| n.eq_ignore_ascii_case("INDIRECT"))
        {
            return Err(Error::Unrepresentable);
        }
    }
    for r in parsed.references() {
        if r.workbook.is_some() {
            continue;
        }
        for title in [r.sheet.as_deref(), r.end_sheet.as_deref()]
            .into_iter()
            .flatten()
        {
            visit(title)?;
        }
    }
    Ok(())
}

// ODF 1.3 Part 3 §§16.3, 19.468 and 19.472. The base cell is independent of the condition.
fn condition(node: Node<'_, '_>, value: &str) -> Result<String> {
    let mut expr = value;
    if let Some((prefix, body)) = value.split_once(':')
        && !prefix.contains(['(', '[', '\'', '"'])
    {
        if node.lookup_namespace_uri(Some(prefix)) != Some(OF) {
            return Err(Error::Unrepresentable);
        }
        expr = body;
    }
    let expr = expr.trim();
    let expression = if let Some(test) = expr.strip_prefix("is-true-formula(") {
        test.strip_suffix(')').ok_or(Error::Unrepresentable)?
    } else if let Some(compare) = expr.strip_prefix("cell-content()") {
        ["<=", ">=", "!=", "=", "<", ">"]
            .into_iter()
            .find_map(|op| compare.trim_start().strip_prefix(op))
            .ok_or(Error::Unrepresentable)?
    } else {
        expr
    };
    from_open_formula(expression.trim()).map_err(|_| Error::Unrepresentable)
}

fn preserved_styles(before: &Model, after: &Model, parts: &Parts) -> Result<()> {
    let stable = |name: &str| {
        if before.sheet_by_name(name) != after.sheet_by_name(name) {
            return Err(Error::Unrepresentable);
        }
        Ok(())
    };
    for path in [CONTENT, STYLES] {
        if !parts.contains(path) {
            continue;
        }
        let doc = parse(parts.text(path)?)?;
        for node in doc.descendants().filter(Node::is_element) {
            if node.has_tag_name((STYLE, "map"))
                && node
                    .parent_element()
                    .is_some_and(|p| p.attribute((STYLE, "family")) == Some("table-cell"))
            {
                if let Some(base) = node.attribute((STYLE, "base-cell-address")) {
                    let address = from_open_formula(&format!("[{base}]"))
                        .map_err(|_| Error::Unrepresentable)?;
                    inspect(&address, stable)?;
                }
                let value = node
                    .attribute((STYLE, "condition"))
                    .ok_or(Error::Unrepresentable)?;
                inspect(&condition(node, value)?, stable)?;
            } else if matches!(
                node.tag_name().name(),
                "conditional-format"
                    | "conditional-formats"
                    | "sparkline"
                    | "sparkline-group"
                    | "sparkline-groups"
            ) {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

fn check_formula(before: &Model, after: &Model, old: Option<&str>, current: &str) -> Result<()> {
    if !current.contains(['!', '(']) {
        return Ok(());
    }
    let mut names = BTreeSet::new();
    if let Some(previous) = old.filter(|s| *s != current && s.contains('!')) {
        inspect(previous, |name| {
            names.insert(name.to_uppercase());
            Ok(())
        })?;
    }
    inspect(current, |name| {
        let target = after.sheet_by_name(name);
        if old == Some(current) || names.contains(&name.to_uppercase()) {
            if before.sheet_by_name(name) != target {
                return Err(Error::Unrepresentable);
            }
        } else if target.is_none() {
            return Err(Error::Unrepresentable);
        }
        Ok(())
    })
}

pub(super) fn check(before: &Model, after: &Model, out: &Parts) -> Result<()> {
    preserved_styles(before, after, out)?;
    for name in after.defined_names() {
        let old = before
            .defined_name(name.sheet, &name.name)
            .map(|v| v.formula.as_str());
        check_formula(before, after, old, &name.formula)?;
    }
    for &id in after.order() {
        let Object::Table(current) = after.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        let previous = match before.object(id) {
            Ok(Object::Table(table)) => Some(table),
            _ => None,
        };
        for (row, col) in current.indexed_cells(CellKind::Formula) {
            let source = current.formula(row, col).ok_or(Error::Unrepresentable)?;
            check_formula(
                before,
                after,
                previous.and_then(|v| v.formula(row, col)),
                source,
            )?;
        }
    }
    Ok(())
}

pub(super) fn needs_base(node: Node<'_, '_>) -> Result<bool> {
    let formula = formula::parse(&definition(node)?).map_err(|_| Error::Unrepresentable)?;
    Ok(formula.references().iter().any(|r| {
        let Target::Cells { first, last } = r.target else {
            return true;
        };
        r.sheet.is_none()
            || [first, last.unwrap_or(first)].iter().any(|point| {
                (point.row.is_some() && !point.absolute_row)
                    || (point.column.is_some() && !point.absolute_column)
            })
    }))
}
