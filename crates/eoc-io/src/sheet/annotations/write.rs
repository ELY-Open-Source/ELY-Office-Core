use super::*;
use crate::xml::{Edits, escape};
use std::collections::BTreeMap;

#[derive(Default)]
struct Pending<'a> {
    rules: BTreeMap<AnnotationOrigin, Vec<&'a SheetRule>>,
    lines: BTreeMap<AnnotationOrigin, Vec<&'a Sparkline>>,
}

impl<'a> Pending<'a> {
    fn new(value: &'a SheetAnnotations) -> Result<Self> {
        let mut pending = Self::default();
        for rule in &value.rules {
            let key = rule.origin.ok_or(Error::Unrepresentable)?;
            pending.rules.entry(key).or_default().push(rule);
        }
        for line in &value.sparklines {
            let key = line.origin.ok_or(Error::Unrepresentable)?;
            pending.lines.entry(key).or_default().push(line);
        }
        Ok(pending)
    }
}

impl Slot {
    fn replace(&self, edits: &mut Edits, value: &str) -> Result<()> {
        if self.raw != value {
            edits.replace(self.bytes.clone(), escape(value)?);
        }
        Ok(())
    }
}

fn pair(range: CellRange) -> String {
    let a = reference(range.first_row, range.first_column);
    if range.row_count == 1 && range.column_count == 1 {
        return a;
    }
    let b = reference(
        range.first_row + range.row_count - 1,
        range.first_column + range.column_count - 1,
    );
    format!("{a}:{b}")
}

fn apply_rule(
    pending: &mut Pending<'_>,
    key: &Rule,
    kind: RuleKind,
    edits: &mut Edits,
) -> Result<Vec<CellRange>> {
    let rows = pending.rules.remove(&key.origin).unwrap_or_default();
    let Some(first) = rows.first() else {
        return Ok(Vec::new());
    };
    if first.formulas.len() != key.formulas.len() {
        return Err(Error::Unrepresentable);
    }
    for (slot, formula) in key.formulas.iter().zip(&first.formulas) {
        slot.replace(
            edits,
            formula.strip_prefix('=').ok_or(Error::Unrepresentable)?,
        )?;
    }
    let mut ranges = Vec::new();
    for row in &rows {
        if row.kind != kind || row.formulas.len() != first.formulas.len() {
            return Err(Error::Unrepresentable);
        }
        for (initial, actual) in first.formulas.iter().zip(&row.formulas) {
            if relative(initial, first.range, row.range)? != *actual {
                return Err(Error::Unrepresentable);
            }
        }
        ranges.push(row.range);
    }
    Ok(ranges)
}

fn scope(pending: &mut Pending<'_>, source: &Scope<'_, '_>, edits: &mut Edits) -> Result<bool> {
    let mut shared = None;
    for rule in &source.rules {
        let target = apply_rule(pending, rule, source.kind, edits)?;
        if let Some(previous) = &shared {
            if previous != &target {
                return Err(Error::Unrepresentable);
            }
        } else {
            shared = Some(target);
        }
    }
    let ranges = shared.ok_or(Error::Unrepresentable)?;
    if ranges.is_empty() {
        return Ok(false);
    }
    let mut original = source.ranges.raw.split_ascii_whitespace();
    let same = ranges.iter().all(|range| {
        original
            .next()
            .and_then(|s| area(s).ok())
            .is_some_and(|(r, c)| region(range.table, r, c) == *range)
    }) && original.next().is_none();
    if !same {
        let mut text = String::new();
        for range in ranges {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&pair(range));
            if text.len() > crate::MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
        source.ranges.replace(edits, &text)?;
    }
    Ok(true)
}

fn point(row: u32, col: u32, absolute_row: bool, absolute_col: bool) -> String {
    let mut value = reference(row, col);
    if absolute_row {
        let split = value.bytes().take_while(u8::is_ascii_alphabetic).count();
        value.insert(split, '$');
    }
    if absolute_col {
        value.insert(0, '$');
    }
    value
}

fn source_text(model: &Model, old: &Line<'_, '_>, line: &Sparkline) -> Result<String> {
    let source = line.source;
    let title = &model
        .sheet(source.table)
        .ok_or(Error::Unrepresentable)?
        .name;
    let expression = formula::parse(&old.data.raw).map_err(|_| Error::Unrepresentable)?;
    let [r] = expression.references() else {
        return Err(Error::Unrepresentable);
    };
    let local = source.table == line.anchor.table;
    let same_prefix = match &r.sheet {
        Some(name) => name == title,
        None => local,
    };
    let start = r.target_bytes().start;
    let mut value = if same_prefix {
        old.data.raw[..start].to_owned()
    } else {
        format!("{}!", formula::quote_sheet(title))
    };
    if r.range(source.table) == Some(source) && old.value.absolute == line.absolute {
        value.push_str(&old.data.raw[start..]);
    } else {
        let [r0, c0, r1, c1] = line.absolute;
        value.push_str(&point(source.first_row, source.first_column, r0, c0));
        if source.row_count > 1
            || source.column_count > 1
            || r0 != r1
            || c0 != c1
            || old.data.raw[start..].contains(':')
        {
            value.push(':');
            value.push_str(&point(
                source.first_row + source.row_count - 1,
                source.first_column + source.column_count - 1,
                r1,
                c1,
            ));
        }
    }
    Ok(value)
}

fn line_edits(
    model: &Model,
    old: &Line<'_, '_>,
    line: &Sparkline,
    edits: &mut Edits,
) -> Result<()> {
    old.target
        .replace(edits, &reference(line.anchor.row, line.anchor.column))?;
    old.data.replace(edits, &source_text(model, old, line)?)
}

fn remove(mut nodes: Vec<Node<'_, '_>>, edits: &mut Edits) -> Result<()> {
    while !nodes.is_empty() {
        let mut groups = BTreeMap::new();
        for node in std::mem::take(&mut nodes) {
            let parent = node.parent_element().ok_or(Error::Unrepresentable)?;
            groups
                .entry(parent.range().start)
                .or_insert_with(|| (parent, Vec::new()))
                .1
                .push(node);
        }
        for (_, (parent, children)) in groups {
            let name = parent.tag_name().name();
            if matches!(
                name,
                "dataValidations"
                    | "conditionalFormattings"
                    | "sparklines"
                    | "sparklineGroup"
                    | "sparklineGroups"
                    | "ext"
            ) {
                let count = parent.children().filter(Node::is_element).count();
                if count == children.len() || name == "sparklineGroup" {
                    nodes.push(parent);
                    continue;
                }
                if name == "dataValidations"
                    && let Some(attr) = parent.attribute_node("count")
                {
                    edits.replace(attr.range_value(), (count - children.len()).to_string());
                }
            }
            for node in children {
                edits.replace(node.range(), String::new());
            }
        }
    }
    Ok(())
}

fn verify(model: &Model, id: ObjectId, input: &str, expected: &SheetAnnotations) -> Result<()> {
    let doc = xml::parse(input)?;
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    let value = read::scan(model, id, doc.root_element(), &mut remaining)
        .map_err(|e| {
            if e == Error::Limit {
                e
            } else {
                Error::Unrepresentable
            }
        })?
        .value;
    if value.rules.len() != expected.rules.len()
        || value.sparklines.len() != expected.sparklines.len()
        || value
            .rules
            .iter()
            .zip(&expected.rules)
            .any(|(a, b)| a.kind != b.kind || a.range != b.range || a.formulas != b.formulas)
        || value
            .sparklines
            .iter()
            .zip(&expected.sparklines)
            .any(|(a, b)| a.anchor != b.anchor || a.source != b.source || a.absolute != b.absolute)
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn render(
    source: Source<'_, '_>,
    model: &Model,
    pending: &mut Pending<'_>,
    xml: &str,
) -> Result<String> {
    let mut edits = Edits::default();
    let mut deleted = Vec::new();
    for group in &source.scopes {
        if !scope(pending, group, &mut edits)? {
            deleted.push(group.node);
        }
    }
    let mut budget = crate::MAX_EXPANDED_BYTES;
    for line in &source.lines {
        let key = line.value.origin.ok_or(Error::Unrepresentable)?;
        let Some(values) = pending.lines.remove(&key) else {
            deleted.push(line.node);
            continue;
        };
        line_edits(model, line, values[0], &mut edits)?;
        let mut copies = String::new();
        for next in &values[1..] {
            let mut extra = Edits::default();
            line_edits(model, line, next, &mut extra)?;
            let text = extra.apply_node(line.node)?;
            budget = budget.checked_sub(text.len()).ok_or(Error::Limit)?;
            copies.push_str(&text);
        }
        if !copies.is_empty() {
            let end = line.node.range().end;
            edits.replace(end..end, copies);
        }
    }
    remove(deleted, &mut edits)?;
    edits.apply(xml)
}

pub(super) fn patch<'a>(
    source: Source<'_, '_>,
    before: &Model,
    model: &Model,
    id: ObjectId,
    xml: &str,
    original: impl Fn(ObjectId) -> Result<&'a str>,
) -> Result<String> {
    let target = table(model, id)?.annotations();
    let mut pending = Pending::new(target)?;
    let mut output = render(source, model, &mut pending, xml)?;
    let owners: std::collections::BTreeSet<_> = pending
        .rules
        .keys()
        .chain(pending.lines.keys())
        .map(|k| k.sheet)
        .collect();
    for owner in owners {
        let donor = original(owner)?;
        let doc = xml::parse(donor)?;
        let source = verified(before, owner, doc.root_element())?;
        let projected = render(source, model, &mut pending, donor)?;
        output = copy::insert(&projected, &output)?;
    }
    if !pending.lines.is_empty() || !pending.rules.is_empty() {
        return Err(Error::Unrepresentable);
    }
    verify(model, id, &output, target)?;
    Ok(output)
}
