use super::*;

fn pattern(raw: &str, negative: bool) -> Result<(&'static str, String)> {
    let mut chars = raw.chars().peekable();
    let leading = chars.next_if_eq(&'*').is_some();
    let mut trailing = false;
    let mut text = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '~' if matches!(chars.peek(), Some('~' | '*' | '?')) => {
                text.push(chars.next().ok_or(Error::Unrepresentable)?)
            }
            '*' if chars.peek().is_none() => trailing = true,
            '*' | '?' => return Err(Error::Unrepresentable),
            _ => text.push(ch),
        }
    }
    if (leading || trailing) && text.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let op = match (leading, trailing, negative) {
        (false, false, false) => "=",
        (false, false, true) => "!=",
        (false, true, false) => "begins",
        (false, true, true) => "!begins",
        (true, false, false) => "ends",
        (true, false, true) => "!ends",
        (true, true, false) => "contains",
        (true, true, true) => "!contains",
    };
    Ok((op, text))
}

fn condition(
    xml: &mut String,
    column: u32,
    op: &str,
    value: &str,
    numeric: bool,
    items: &[String],
) -> Result<()> {
    let kind = if numeric { "number" } else { "text" };
    let op = crate::xml::escape(op)?;
    append(
        xml,
        &format!(
            r#"<table:filter-condition table:field-number="{column}" table:operator="{op}" table:data-type="{kind}" table:value=""#
        ),
    )?;
    append_attribute(xml, value)?;
    if items.is_empty() {
        return append(xml, r#""/>"#);
    }
    append(xml, r#"">"#)?;
    for item in items {
        append(xml, r#"<table:filter-set-item table:value=""#)?;
        append_attribute(xml, item)?;
        append(xml, r#""/>"#)?;
    }
    append(xml, "</table:filter-condition>")
}

fn custom(xml: &mut String, column: u32, c: &FilterCriterion) -> Result<()> {
    use FilterOperator::*;
    let (op, value) = match c.operator {
        Equal | NotEqual => pattern(&c.value, c.operator == NotEqual)?,
        Less => ("<", c.value.clone()),
        LessOrEqual => ("<=", c.value.clone()),
        Greater => (">", c.value.clone()),
        GreaterOrEqual => (">=", c.value.clone()),
    };
    let numeric = matches!(op, "=" | "!=" | "<" | ">" | "<=" | ">=")
        && value.parse::<f64>().is_ok_and(f64::is_finite);
    condition(xml, column, op, &value, numeric, &[])
}

fn disjunction(rule: &FilterCondition) -> bool {
    match rule {
        FilterCondition::Values { items, blank } => *blank && !items.is_empty(),
        FilterCondition::Custom { second, and, .. } => second.is_some() && !and,
        FilterCondition::Dates { .. } | FilterCondition::Preserved => false,
    }
}

pub(in crate::odf::sheet::filters) fn filter(columns: &[FilterColumn]) -> Result<String> {
    if columns.is_empty() {
        return Ok(String::new());
    }
    let conjunction = columns.len() > 1
        || matches!(
            &columns[0].condition,
            FilterCondition::Custom {
                second: Some(_),
                and: true,
                ..
            }
        );
    let mut xml = format!(r#"<table:filter xmlns:table="{TABLE}">"#);
    if conjunction {
        append(&mut xml, "<table:filter-and>")?;
    }
    for rule in columns {
        let column = rule.column;
        let or = disjunction(&rule.condition);
        if or {
            append(&mut xml, "<table:filter-or>")?;
        }
        match &rule.condition {
            FilterCondition::Values { items, blank } => {
                if let Some(first) = items.first() {
                    condition(&mut xml, column, "=", first, false, items)?;
                }
                if *blank {
                    condition(&mut xml, column, "empty", "", false, &[])?;
                }
            }
            FilterCondition::Custom { first, second, .. } => {
                custom(&mut xml, column, first)?;
                if let Some(c) = second {
                    custom(&mut xml, column, c)?;
                }
            }
            FilterCondition::Dates { .. } | FilterCondition::Preserved => {
                return Err(Error::Unrepresentable);
            }
        }
        if or {
            append(&mut xml, "</table:filter-or>")?;
        }
    }
    if conjunction {
        append(&mut xml, "</table:filter-and>")?;
    }
    append(&mut xml, "</table:filter>")?;
    Ok(xml)
}
