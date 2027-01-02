use super::*;
use eoc_table::formula::{ExpressionKind, Target};

fn consume(remaining: &mut usize, bytes: usize) -> Result<()> {
    *remaining = remaining.checked_sub(bytes).ok_or(Error::Limit)?;
    Ok(())
}

fn one<'a, 'i>(node: Node<'a, 'i>, ns: &str, name: &str) -> Result<Node<'a, 'i>> {
    let mut nodes = node.children().filter(|n| n.has_tag_name((ns, name)));
    let result = nodes.next().ok_or(Error::Unsupported)?;
    if nodes.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(result)
}

impl Slot {
    fn text(node: Node<'_, '_>) -> Result<Self> {
        if node.children().any(|n| n.is_element()) {
            return Err(Error::Unsupported);
        }
        let mut parts = node.children().filter(Node::is_text);
        let text = parts.next().ok_or(Error::Unsupported)?;
        if parts.next().is_some() {
            return Err(Error::Unsupported);
        }
        let raw = text.text().ok_or(Error::InvalidXml)?.to_owned();
        Ok(Self {
            bytes: text.range(),
            raw,
        })
    }

    fn attribute(node: Node<'_, '_>, key: &str) -> Result<Self> {
        let field = node.attribute_node(key).ok_or(Error::Unsupported)?;
        Ok(Self {
            bytes: field.range_value(),
            raw: field.value().to_owned(),
        })
    }
}

fn checked(raw: &str) -> Result<String> {
    let text = format!("={raw}");
    let parsed = formula::parse(&text).map_err(|_| Error::Unsupported)?;
    if parsed
        .references()
        .iter()
        .any(|r| r.workbook.is_some() || matches!(r.target, Target::Structured(_)))
        || parsed.nodes().iter().any(|n| {
            matches!(&n.kind, ExpressionKind::Call { name, .. }
            if name.eq_ignore_ascii_case("INDIRECT") || name.eq_ignore_ascii_case("OFFSET"))
        })
    {
        return Err(Error::Unsupported);
    }
    Ok(text)
}

fn formulas(rule: Node<'_, '_>, kind: RuleKind) -> Result<Vec<Slot>> {
    let ns = rule.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let mut slots = Vec::new();
    match kind {
        RuleKind::Validation => {
            for name in ["formula1", "formula2"] {
                if let Some(node) = child(rule, name)? {
                    let inner = if ns == X14 { one(node, XM, "f")? } else { node };
                    slots.push(Slot::text(inner)?);
                }
            }
            for node in rule.children().filter(Node::is_element) {
                if !(node.has_tag_name((ns, "formula1"))
                    || node.has_tag_name((ns, "formula2"))
                    || ns == X14 && node.has_tag_name((XM, "sqref")))
                {
                    return Err(Error::Unsupported);
                }
            }
        }
        RuleKind::ConditionalFormat => {
            // The look of a rule in an extension stands beside its formulas and holds none.
            let look = |node: &Node<'_, '_>| {
                ns == X14 && node.ancestors().any(|n| n.has_tag_name((X14, "dxf")))
            };
            let parts = rule.descendants().skip(1).filter(Node::is_element);
            for node in parts.filter(|node| !look(node)) {
                if node.has_tag_name((ns, "formula")) && node.parent() == Some(rule) {
                    slots.push(Slot::text(node)?);
                } else if node.has_tag_name((ns, "cfvo")) {
                    if node.attribute("type") == Some("formula") {
                        slots.push(if ns == X14 {
                            Slot::text(one(node, XM, "f")?)?
                        } else {
                            Slot::attribute(node, "val")?
                        });
                    }
                } else if ns == X14 && node.has_tag_name((XM, "f")) {
                    if node.parent() == Some(rule) {
                        slots.push(Slot::text(node)?);
                    } else if !node.parent().is_some_and(|n| n.has_tag_name((ns, "cfvo"))) {
                        return Err(Error::Unsupported);
                    }
                } else if node.has_tag_name((X14, "id")) {
                    continue;
                } else if node.tag_name().namespace() != Some(ns)
                    || matches!(node.tag_name().name(), "formula" | "f" | "sqref")
                {
                    return Err(Error::Unsupported);
                }
            }
        }
    }
    Ok(slots)
}

fn origin(sheet: ObjectId, index: &mut u32) -> Result<AnnotationOrigin> {
    let current = *index;
    *index = index.checked_add(1).ok_or(Error::Limit)?;
    Ok(AnnotationOrigin {
        sheet,
        index: current,
    })
}

fn application(
    rule: Node<'_, '_>,
    id: ObjectId,
    budget: &mut usize,
) -> Result<(Slot, Vec<CellRange>)> {
    let ranges = if rule.tag_name().namespace() == Some(X14) {
        Slot::text(one(rule, XM, "sqref")?)?
    } else {
        Slot::attribute(rule, "sqref")?
    };
    consume(budget, ranges.raw.len())?;
    let mut cells = Vec::new();
    for raw in ranges.raw.split_ascii_whitespace() {
        consume(budget, size_of::<CellRange>())?;
        let (rows, cols) = area(raw)?;
        cells.push(region(id, rows, cols));
    }
    if cells.is_empty() {
        return Err(Error::InvalidXml);
    }
    Ok((ranges, cells))
}

fn spark_data(model: &Model, id: ObjectId, input: &str) -> Result<(CellRange, [bool; 4])> {
    let parsed = formula::parse(input).map_err(|_| Error::Unsupported)?;
    let [r] = parsed.references() else {
        return Err(Error::Unsupported);
    };
    if r.workbook.is_some() || r.end_sheet.is_some() || r.bytes != (0..input.len()) {
        return Err(Error::Unsupported);
    }
    let Target::Cells { first, last } = r.target else {
        return Err(Error::Unsupported);
    };
    let last = last.unwrap_or(first);
    if first.row.is_none()
        || first.column.is_none()
        || first.row > last.row
        || first.column > last.column
    {
        return Err(Error::Unsupported);
    }
    let source = match &r.sheet {
        Some(name) => model.sheet_by_name(name).ok_or(Error::Incomplete)?,
        None => id,
    };
    let range = r.range(source).ok_or(Error::InvalidXml)?;
    if range.row_count > 1 && range.column_count > 1 {
        return Err(Error::InvalidXml);
    }
    Ok((
        range,
        [
            first.absolute_row,
            first.absolute_column,
            last.absolute_row,
            last.absolute_column,
        ],
    ))
}

struct Reader<'a, 'i, 'm> {
    owner: ObjectId,
    index: u32,
    model: &'m Model,
    styles: Option<&'m Differentials>,
    prompts_disabled: bool,
    remaining: &'m mut usize,
    result: Source<'a, 'i>,
}

impl<'a, 'i> Reader<'a, 'i, '_> {
    fn scope(&mut self, node: Node<'a, 'i>, kind: RuleKind) -> Result<()> {
        let (ranges, cells) = application(node, self.owner, self.remaining)?;
        let mut rules = Vec::new();
        let mut add = |rule| -> Result<()> {
            let origin = origin(self.owner, &mut self.index)?;
            let slots = formulas(rule, kind)?;
            let input = slots
                .iter()
                .map(|s| checked(&s.raw))
                .collect::<Result<Vec<_>>>()?;
            let mut settings = match self.styles {
                Some(styles) => native::settings(rule, kind, styles)?,
                None => RuleSettings::default(),
            };
            if self.prompts_disabled
                && let RuleSettings::Validation(options) = &mut settings
            {
                options.show_input = false;
            }
            let bytes = native::heap(&settings);
            consume(self.remaining, bytes)?;
            for &range in &cells {
                consume(self.remaining, size_of::<SheetRule>())?;
                consume(self.remaining, bytes)?;
                let mut formulas = Vec::new();
                for formula in &input {
                    let text = relative(formula, cells[0], range)?;
                    consume(self.remaining, size_of::<String>() + text.len())?;
                    formulas.push(text);
                }
                let mut entry = SheetRule {
                    origin: Some(origin),
                    kind,
                    settings: settings.clone(),
                    range,
                    formulas,
                };
                if !entry.valid_settings() {
                    settings = native::preserved(entry.condition_kind(), rule, kind, None);
                    entry.settings = settings.clone();
                }
                self.result.value.rules.push(entry);
            }
            rules.push(Rule {
                node: rule,
                settings,
                origin,
                formulas: slots,
            });
            Ok(())
        };
        if kind == RuleKind::Validation {
            add(node)?;
        } else {
            for child in children(node, "cfRule") {
                add(child)?;
            }
        }
        if rules.is_empty() {
            return Err(Error::Unsupported);
        }
        self.result.scopes.push(Scope {
            node,
            kind,
            ranges,
            rules,
        });
        Ok(())
    }

    fn validations(&mut self, list: Node<'a, 'i>) -> Result<()> {
        let mut count = 0usize;
        for node in list.children().filter(Node::is_element) {
            if node.tag_name().namespace() != list.tag_name().namespace()
                || !node.has_tag_name("dataValidation")
            {
                return Err(Error::Unsupported);
            }
            self.scope(node, RuleKind::Validation)?;
            count += 1;
        }
        if list
            .attribute("count")
            .map(super::super::number)
            .transpose()?
            .is_some_and(|n| n as usize != count)
        {
            return Err(Error::InvalidXml);
        }
        Ok(())
    }

    fn sparks(&mut self, root: Node<'a, 'i>) -> Result<()> {
        for group in root.children().filter(Node::is_element) {
            if !group.has_tag_name((X14, "sparklineGroup"))
                || group.children().any(|n| n.has_tag_name((XM, "f")))
            {
                return Err(Error::Unsupported);
            }
            let look = std::sync::Arc::new(spark::look(group)?);
            consume(self.remaining, size_of::<eoc_model::SparkLook>())?;
            let lines = one(group, X14, "sparklines")?;
            for node in lines.children().filter(Node::is_element) {
                if !node.has_tag_name((X14, "sparkline"))
                    || node.children().filter(Node::is_element).count() != 2
                {
                    return Err(Error::Unsupported);
                }
                let data = Slot::text(one(node, XM, "f")?)?;
                let target = Slot::text(one(node, XM, "sqref")?)?;
                consume(
                    self.remaining,
                    size_of::<Line<'_, '_>>()
                        + size_of::<Sparkline>()
                        + data.raw.len()
                        + target.raw.len(),
                )?;
                let (row, column) = super::super::address(&target.raw)?;
                let (source, absolute) = spark_data(self.model, self.owner, &data.raw)?;
                let anchor = CellAddress {
                    table: self.owner,
                    row,
                    column,
                };
                let value = Sparkline {
                    anchor,
                    source,
                    absolute,
                    origin: Some(origin(self.owner, &mut self.index)?),
                    look: Some(look.clone()),
                };
                self.result.value.sparklines.push(value.clone());
                self.result.lines.push(Line {
                    node,
                    value,
                    data,
                    target,
                });
            }
        }
        Ok(())
    }

    fn extensions(&mut self, list: Node<'a, 'i>) -> Result<()> {
        let mut seen = std::collections::BTreeSet::new();
        for ext in children(list, "ext") {
            let Some(name) = extension(ext) else {
                if ext.descendants().any(|n| {
                    n.tag_name().namespace() == Some(X14)
                        && EXTENSIONS.iter().any(|&(_, name)| n.has_tag_name(name))
                }) {
                    return Err(Error::Unsupported);
                }
                continue;
            };
            if !seen.insert(name) || ext.children().filter(Node::is_element).count() != 1 {
                return Err(Error::Unsupported);
            }
            let payload = one(ext, X14, name)?;
            match name {
                "conditionalFormattings" => {
                    for scope in payload.children().filter(Node::is_element) {
                        if !scope.has_tag_name((X14, "conditionalFormatting")) {
                            return Err(Error::Unsupported);
                        }
                        self.scope(scope, RuleKind::ConditionalFormat)?;
                    }
                }
                "dataValidations" => self.validations(payload)?,
                "sparklineGroups" => self.sparks(payload)?,
                _ => return Err(Error::Unsupported),
            }
            self.result.sections.push(ext.range());
        }
        Ok(())
    }
}

pub(super) fn scan<'a, 'i>(
    model: &Model,
    id: ObjectId,
    sheet: Node<'a, 'i>,
    budget: &mut usize,
    styles: Option<&Differentials>,
) -> Result<Source<'a, 'i>> {
    let mut reader = Reader {
        owner: id,
        index: 0,
        model,
        styles,
        prompts_disabled: child(sheet, "dataValidations")?
            .map(|list| crate::sheet::constraints::flag(list, "disablePrompts"))
            .transpose()?
            .flatten()
            .unwrap_or(false),
        remaining: budget,
        result: Source::default(),
    };
    let ns = sheet.tag_name().namespace().ok_or(Error::InvalidXml)?;
    child(sheet, "extLst")?;
    for node in sheet.children().filter(Node::is_element) {
        if node.has_tag_name((ns, "conditionalFormatting")) {
            reader.scope(node, RuleKind::ConditionalFormat)?;
        } else if node.has_tag_name((ns, "dataValidations")) {
            reader.validations(node)?;
        } else if node.has_tag_name((ns, "extLst")) {
            reader.extensions(node)?;
            continue;
        } else if node.has_tag_name("AlternateContent")
            && node.descendants().any(|n| {
                matches!(
                    n.tag_name().name(),
                    "conditionalFormatting" | "dataValidations" | "sparklineGroups"
                )
            })
        {
            return Err(Error::Unsupported);
        } else {
            continue;
        }
        reader.result.sections.push(node.range());
    }
    Ok(reader.result)
}
