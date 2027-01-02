use super::*;
use crate::xml::blocks::{Blocks, List};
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
            if let Some(key) = rule.origin {
                pending.rules.entry(key).or_default().push(rule);
            }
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

pub(super) fn pair(range: CellRange) -> String {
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

/// Whether formulas are the same in the form of the file.
fn same(a: &[String], b: &[String]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a == b || stored_formula(a).is_ok_and(|a| stored_formula(b).is_ok_and(|b| a == b))
        })
}

fn apply_rule(
    rows: &[&SheetRule],
    key: &Rule<'_, '_>,
    kind: RuleKind,
    edits: &mut Edits,
    styles: &Differentials,
) -> Result<()> {
    let first = rows.first().ok_or(Error::Unrepresentable)?;
    if native::update(key, first, edits, styles)? {
        for (slot, formula) in key.formulas.iter().zip(&first.formulas) {
            if formula.strip_prefix('=') != Some(slot.raw.as_str()) {
                slot.replace(edits, &stored_formula(formula)?)?;
            }
        }
    }
    for row in rows {
        if row.kind != kind
            || row.formulas.len() != first.formulas.len()
            || row.settings != first.settings
        {
            return Err(Error::Unrepresentable);
        }
        for (initial, actual) in first.formulas.iter().zip(&row.formulas) {
            if relative(initial, first.range, row.range)? != *actual {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

fn original_ranges(source: &Scope<'_, '_>, rows: &[&SheetRule]) -> bool {
    let mut original = source.ranges.raw.split_ascii_whitespace();
    rows.iter().all(|rule| {
        original
            .next()
            .and_then(|s| area(s).ok())
            .is_some_and(|(r, c)| region(rule.range.table, r, c) == rule.range)
    }) && original.next().is_none()
}

fn range_list(rows: &[&SheetRule]) -> Result<String> {
    let mut text = String::new();
    for rule in rows {
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(&pair(rule.range));
        if text.len() > crate::MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    Ok(text)
}

// An explicit, distinct priority is required to turn areas of one cfRule into separate rules.
fn groups<'a>(key: &Rule<'_, '_>, rows: Vec<&'a SheetRule>) -> Result<Vec<Vec<&'a SheetRule>>> {
    let RuleSettings::Conditional(old) = &key.settings else {
        return Ok(vec![rows]);
    };
    if rows.len() < 2 {
        return Ok(vec![rows]);
    }
    let mut parts = BTreeMap::<u32, Vec<_>>::new();
    for row in rows {
        let RuleSettings::Conditional(settings) = &row.settings else {
            return Err(Error::Unrepresentable);
        };
        parts.entry(settings.priority).or_default().push(row);
    }
    if parts.len() > 1 && !native::duplicable(key.node) {
        return Err(Error::Unrepresentable);
    }
    let mut result = Vec::with_capacity(parts.len());
    if let Some(original) = parts.remove(&old.priority) {
        result.push(original);
    }
    result.extend(parts.into_values());
    Ok(result)
}

// Preserve inherited namespaces by reusing the container's own opening and closing tags.
fn separate(
    source: &Scope<'_, '_>,
    rule: &Rule<'_, '_>,
    rows: &[&SheetRule],
    styles: &Differentials,
) -> Result<String> {
    let parent = source.node;
    let ns = parent.tag_name().namespace().ok_or(Error::InvalidXml)?;
    if source.kind != RuleKind::ConditionalFormat
        || rule.settings.is_fixed()
        || parent
            .attributes()
            .any(|a| a.namespace().is_some() || !matches!(a.name(), "sqref" | "pivot"))
        || parent
            .children()
            .filter(Node::is_element)
            .any(|n| !n.has_tag_name((ns, "cfRule")) && !n.has_tag_name((XM, "sqref")))
        || rule.node.descendants().any(|n| n.has_tag_name((X14, "id")))
    {
        return Err(Error::Unrepresentable);
    }
    let mut changed = Edits::default();
    apply_rule(rows, rule, source.kind, &mut changed, styles)?;
    let mut body = changed.apply_node(rule.node)?;
    let mut wrapper = Edits::default();
    let ranges = range_list(rows)?;
    if ns == X14 {
        let list = parent
            .children()
            .find(|n| n.has_tag_name((XM, "sqref")))
            .ok_or(Error::Unrepresentable)?;
        if list.attributes().len() != 0 || list.children().any(|n| !n.is_text()) {
            return Err(Error::Unrepresentable);
        }
        let mut location = Edits::default();
        source.ranges.replace(&mut location, &ranges)?;
        body.push_str(&location.apply_node(list)?);
    } else {
        source.ranges.replace(&mut wrapper, &ranges)?;
    }
    wrapper.set_inner(parent, body)?;
    wrapper.apply_node(parent)
}

fn scope(
    pending: &mut Pending<'_>,
    source: &Scope<'_, '_>,
    edits: &mut Edits,
    styles: &Differentials,
) -> Result<bool> {
    let mut parts = Vec::new();
    for rule in &source.rules {
        let rows = pending.rules.remove(&rule.origin).unwrap_or_default();
        for (index, part) in groups(rule, rows)?.into_iter().enumerate() {
            parts.push((rule, part, index != 0));
        }
    }
    let Some((_, primary, _)) = parts
        .iter()
        .filter(|(_, rows, copy)| !copy && !rows.is_empty())
        .min_by_key(|(rule, rows, _)| {
            // Only a rule that the model knows can leave the others.
            (!rule.settings.is_fixed(), !original_ranges(source, rows))
        })
    else {
        return Ok(false);
    };
    let mut extra = String::new();
    for (rule, rows, copy) in &parts {
        if !*copy
            && rows
                .iter()
                .map(|v| v.range)
                .eq(primary.iter().map(|v| v.range))
        {
            apply_rule(rows, rule, source.kind, edits, styles)?;
            continue;
        }
        if !*copy {
            edits.replace(rule.node.range(), String::new());
        }
        if !rows.is_empty() {
            let fragment = separate(source, rule, rows, styles)?;
            if extra.len() + fragment.len() > crate::MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
            extra.push_str(&fragment);
        }
    }
    if !original_ranges(source, primary) {
        source.ranges.replace(edits, &range_list(primary)?)?;
    }
    if !extra.is_empty() {
        let end = source.node.range().end;
        edits.replace(end..end, extra);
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

// The model keeps a bar next to its extension, a file has all extensions behind the other rules.
fn ordered(data: &SheetAnnotations) -> Vec<&SheetRule> {
    fn place(rule: &SheetRule) -> (bool, bool, u32, [u32; 4], &[String]) {
        let priority = rule.settings.priority().unwrap_or(0);
        let range = rule.range;
        (
            rule.kind == RuleKind::Validation,
            rule.settings.is_extension(),
            priority,
            [
                range.first_row,
                range.first_column,
                range.row_count,
                range.column_count,
            ],
            &rule.formulas,
        )
    }
    let mut rules: Vec<_> = data.rules.iter().collect();
    rules.sort_by(|a, b| place(a).cmp(&place(b)));
    rules
}

pub(super) fn verify(
    model: &Model,
    id: ObjectId,
    input: &str,
    expected: &SheetAnnotations,
    styles: &Differentials,
) -> Result<()> {
    let doc = xml::parse(input)?;
    let root = doc.root_element();
    copy::check_priorities(
        root,
        root.tag_name().namespace().ok_or(Error::InvalidXml)?,
        &mut Default::default(),
    )?;
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    let value = read::scan(model, id, root, &mut remaining, Some(styles))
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
        || ordered(&value)
            .into_iter()
            .zip(ordered(expected))
            .any(|(a, b)| {
                a.kind != b.kind
                    || a.range != b.range
                    || !same(&a.formulas, &b.formulas)
                    || a.settings != b.settings
            })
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
    styles: &Differentials,
) -> Result<String> {
    let mut edits = Edits::default();
    let mut deleted = Vec::new();
    for group in &source.scopes {
        if !scope(pending, group, &mut edits, styles)? {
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
    styles: &Differentials,
) -> Result<String> {
    let target = table(model, id)?.annotations();
    let mut pending = Pending::new(target)?;
    let mut output = render(source, model, &mut pending, xml, styles)?;
    let owners: std::collections::BTreeSet<_> = pending
        .rules
        .keys()
        .chain(pending.lines.keys())
        .map(|k| k.sheet)
        .collect();
    for owner in owners {
        let donor = Blocks::split(original(owner)?, List::Rows)?.frame();
        let doc = xml::parse(&donor)?;
        let source = verified(before, owner, doc.root_element(), Some(styles))?;
        let projected = render(source, model, &mut pending, &donor, styles)?;
        output = copy::insert(&projected, &output)?;
    }
    if !pending.lines.is_empty() || !pending.rules.is_empty() {
        return Err(Error::Unrepresentable);
    }
    output = native::add(output, target, styles)?;
    verify(model, id, &output, &native::completed(target), styles)?;
    Ok(output)
}
