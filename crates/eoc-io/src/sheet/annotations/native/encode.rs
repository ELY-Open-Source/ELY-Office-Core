use super::*;
use crate::sheet::styles::stated_color;
use crate::xml::{Edits, escape};
use eoc_model::{DrawnRule, RuleDrawing};
use std::collections::{BTreeMap, BTreeSet};

type Attributes = BTreeMap<&'static str, String>;

fn name<T: Copy + Eq>(values: &[(T, &'static str)], value: T) -> Result<&'static str> {
    values
        .iter()
        .find_map(|&(v, s)| (v == value).then_some(s))
        .ok_or(Error::Unrepresentable)
}

/// Text in an attribute, where plain breaks and tabs would read as spaces.
fn line(text: &str) -> Result<String> {
    Ok(strings::encode(text)?
        .replace('\n', "&#10;")
        .replace('\t', "&#9;"))
}

fn properties(
    settings: &RuleSettings,
    styles: &Differentials,
    extension: bool,
) -> Result<Attributes> {
    let mut attrs = Attributes::new();
    match settings {
        RuleSettings::Preserved { .. } | RuleSettings::Drawn(_) => {
            return Err(Error::Unrepresentable);
        }
        RuleSettings::Validation(rule) => {
            attrs.insert("type", name(&VALIDATIONS, rule.kind)?.to_owned());
            attrs.insert("operator", name(&OPERATORS, rule.operator)?.to_owned());
            attrs.insert("errorStyle", name(&SEVERITIES, rule.severity)?.to_owned());
            for (key, flag) in [
                ("allowBlank", rule.allow_blank),
                ("showInputMessage", rule.show_input),
                ("showErrorMessage", rule.show_error),
                (
                    "showDropDown",
                    if extension {
                        rule.show_dropdown
                    } else {
                        !rule.show_dropdown
                    },
                ),
            ] {
                attrs.insert(key, u8::from(flag).to_string());
            }
            for (key, text) in [
                ("promptTitle", &rule.input.title),
                ("prompt", &rule.input.text),
                ("errorTitle", &rule.error.title),
                ("error", &rule.error.text),
            ] {
                if !text.is_empty() {
                    attrs.insert(key, line(text)?);
                }
            }
        }
        RuleSettings::Conditional(rule) => {
            attrs.insert("priority", rule.priority.to_string());
            attrs.insert("stopIfTrue", u8::from(rule.stop_if_true).to_string());
            let kind = match &rule.condition {
                Condition::Expression => "expression",
                Condition::CellIs(op) => {
                    attrs.insert("operator", name(&OPERATORS, *op)?.to_owned());
                    "cellIs"
                }
                Condition::ColorScale(_) => "colorScale",
                Condition::Text(test, text) => {
                    let known = TEXTS.iter().find(|entry| entry.0 == *test);
                    let (_, kind, operator) = known.ok_or(Error::Unrepresentable)?;
                    attrs.insert("operator", (*operator).to_owned());
                    attrs.insert("text", line(text)?);
                    *kind
                }
                Condition::Blanks(true) => "containsBlanks",
                Condition::Blanks(false) => "notContainsBlanks",
                Condition::Errors(true) => "containsErrors",
                Condition::Errors(false) => "notContainsErrors",
                Condition::TimePeriod(period) => {
                    attrs.insert("timePeriod", name(&PERIODS, *period)?.to_owned());
                    "timePeriod"
                }
                Condition::Average {
                    above,
                    equal,
                    deviations,
                } => {
                    if !above {
                        attrs.insert("aboveAverage", "0".to_owned());
                    }
                    if *equal {
                        attrs.insert("equalAverage", "1".to_owned());
                    }
                    if *deviations != 0 {
                        attrs.insert("stdDev", deviations.to_string());
                    }
                    "aboveAverage"
                }
                Condition::Top {
                    rank,
                    percent,
                    bottom,
                } => {
                    attrs.insert("rank", rank.to_string());
                    for (key, set) in [("percent", percent), ("bottom", bottom)] {
                        if *set {
                            attrs.insert(key, "1".to_owned());
                        }
                    }
                    "top10"
                }
                Condition::Duplicates { unique: false } => "duplicateValues",
                Condition::Duplicates { unique: true } => "uniqueValues",
            };
            attrs.insert("type", kind.to_owned());
            if rule.style != ConditionalStyle::default() && !extension {
                attrs.insert("dxfId", styles.index(&rule.style)?.to_string());
            }
        }
    }
    Ok(attrs)
}

fn attr(text: &mut String, key: &str, encoded: &str) {
    text.push(' ');
    text.push_str(key);
    text.push_str("=\"");
    text.push_str(encoded);
    text.push('"');
}

fn scale(settings: &RuleSettings) -> Option<&[ScaleStop]> {
    match settings {
        RuleSettings::Conditional(ConditionalRule {
            condition: Condition::ColorScale(stops),
            ..
        }) => Some(stops),
        _ => None,
    }
}

fn body(rule: &SheetRule, ns: &str) -> Result<String> {
    let mut out = String::new();
    if let Some(stops) = scale(&rule.settings) {
        let mut formulas = rule.formulas.iter();
        out.push_str(&format!(r#"<colorScale xmlns="{ns}">"#));
        for stop in stops {
            let (kind, value) = match &stop.value {
                ScaleValue::Minimum => ("min", None),
                ScaleValue::Maximum => ("max", None),
                ScaleValue::Percent(n) => ("percent", Some(n.to_string())),
                ScaleValue::Percentile(n) => ("percentile", Some(n.to_string())),
                ScaleValue::Number(n) => ("num", Some(escape(n)?)),
                ScaleValue::Formula => (
                    "formula",
                    Some(
                        formula_xml(formulas.next().ok_or(Error::Unrepresentable)?)?
                            .replace('\n', "&#10;")
                            .replace('\t', "&#9;"),
                    ),
                ),
                ScaleValue::Automatic => return Err(Error::Unrepresentable),
            };
            out.push_str(&format!(r#"<cfvo type="{kind}""#));
            if let Some(value) = value {
                attr(&mut out, "val", &value);
            }
            out.push_str("/>");
        }
        for stop in stops {
            out.push_str(&stated_color("color", stop.color));
        }
        out.push_str("</colorScale>");
    } else {
        for (index, text) in rule.formulas.iter().enumerate() {
            let name = if rule.kind == RuleKind::Validation {
                format!("formula{}", index + 1)
            } else {
                "formula".to_owned()
            };
            let text = formula_xml(text)?;
            let space = xml::space(&text);
            out.push_str(&format!(r#"<{name} xmlns="{ns}"{space}>{text}</{name}>"#));
        }
    }
    Ok(out)
}

fn simple(node: Node<'_, '_>) -> bool {
    let ns = node.tag_name().namespace();
    node.descendants().skip(1).all(|n| {
        if n.is_text() {
            return n.text().is_none_or(|s| s.trim().is_empty())
                || n.parent_element().is_some_and(|p| {
                    matches!(p.tag_name().name(), "formula" | "formula1" | "formula2")
                });
        }
        if !n.is_element() || n.tag_name().namespace() != ns {
            return false;
        }
        match n.tag_name().name() {
            "formula" | "formula1" | "formula2" => n.attributes().all(|a| xml::is_space(&a)),
            "colorScale" => n.attributes().len() == 0,
            "cfvo" => n
                .attributes()
                .all(|a| a.namespace().is_none() && matches!(a.name(), "type" | "val")),
            "color" => n.attributes().all(|a| {
                let known = ["rgb", "theme", "tint", "indexed", "auto"];
                a.namespace().is_none() && known.contains(&a.name())
            }),
            _ => false,
        }
    })
}

// Only a plain rule may be duplicated. Moving the original does not duplicate attributes.
pub(in crate::sheet::annotations) fn duplicable(node: Node<'_, '_>) -> bool {
    node.tag_name().namespace() != Some(X14)
        && node.attributes().all(|a| {
            a.namespace().is_none()
                && matches!(
                    a.name(),
                    "type"
                        | "priority"
                        | "operator"
                        | "stopIfTrue"
                        | "dxfId"
                        | "text"
                        | "timePeriod"
                        | "aboveAverage"
                        | "equalAverage"
                        | "stdDev"
                        | "rank"
                        | "percent"
                        | "bottom"
                )
        })
        && simple(node)
}

// Return true when the original formula slots are still in place.
pub(in crate::sheet::annotations) fn update(
    source: &Rule<'_, '_>,
    new: &SheetRule,
    edits: &mut Edits,
    styles: &Differentials,
) -> Result<bool> {
    if source.settings == new.settings {
        if source.formulas.len() != new.formulas.len() {
            return Err(Error::Unrepresentable);
        }
        return Ok(true);
    }
    let node = source.node;
    if source.settings.is_fixed() {
        let mut moved = source.settings.clone();
        let place = new.settings.priority().ok_or(Error::Unrepresentable)?;
        moved.set_priority(place);
        let field = node
            .attribute_node("priority")
            .filter(|_| moved == new.settings)
            .ok_or(Error::Unrepresentable)?;
        edits.replace(field.range_value(), place.to_string());
        return Ok(true);
    }
    let ns = node.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let look = |settings: &RuleSettings| match settings {
        RuleSettings::Conditional(rule) => Some(rule.style.clone()),
        _ => None,
    };
    // The extension of 2009 holds the look in the rule itself, where it stays as it is.
    if ns == X14 && look(&source.settings) != look(&new.settings) {
        return Err(Error::Unrepresentable);
    }
    let old = properties(&source.settings, styles, ns == X14)?;
    let new_attrs = properties(&new.settings, styles, ns == X14)?;
    let mut additions = String::new();
    for &key in old
        .keys()
        .chain(new_attrs.keys())
        .copied()
        .collect::<BTreeSet<_>>()
        .iter()
    {
        let value = new_attrs.get(key);
        if old.get(key) == value {
            continue;
        }
        match (node.attribute_node(key), value) {
            (Some(field), Some(text)) => edits.replace(field.range_value(), text.clone()),
            (Some(field), None) => edits.replace(field.range(), String::new()),
            (None, Some(text)) => attr(&mut additions, key, text),
            (None, None) => {}
        }
    }
    if !additions.is_empty() {
        crate::sheet::update::insert_attr(edits, node, additions)?;
    }
    if source.formulas.len() != new.formulas.len()
        || scale(&source.settings) != scale(&new.settings)
    {
        if ns == X14 || !simple(node) {
            return Err(Error::Unrepresentable);
        }
        edits.set_inner(node, body(new, ns)?)?;
        return Ok(false);
    }
    Ok(true)
}

fn added_rule(rule: &SheetRule, range: &str, ns: &str, styles: &Differentials) -> Result<String> {
    let mut props = String::new();
    for (key, value) in properties(&rule.settings, styles, false)? {
        attr(&mut props, key, &value);
    }
    let body = body(rule, ns)?;
    Ok(match rule.kind {
        RuleKind::ConditionalFormat => format!(
            r#"<conditionalFormatting xmlns="{ns}" sqref="{range}"><cfRule{props}>{body}</cfRule></conditionalFormatting>"#
        ),
        RuleKind::Validation => format!(
            r#"<dataValidation xmlns="{ns}" sqref="{range}"{props}>{body}</dataValidation>"#
        ),
    })
}

/// An identifier that the sheet does not use yet.
fn fresh_id(source: &str, priority: u32) -> String {
    (0u32..)
        .map(|turn| format!("{{00000000-0000-4000-8000-{turn:04X}{priority:08X}}}"))
        .find(|id| !source.contains(id.as_str()))
        .unwrap_or_default()
}

/// Puts rules into the extension of 2009, which may not be there yet.
fn extend(sheet: Node<'_, '_>, edits: &mut Edits, rules: String) -> Result<()> {
    let (uri, name) = EXTENSIONS[0];
    let list = child(sheet, "extLst")?;
    let known = list.and_then(|list| children(list, "ext").find(|&n| extension(n) == Some(name)));
    if let Some(known) = known {
        let mut payload = known.children().filter(|n| n.has_tag_name((X14, name)));
        return edits.append(payload.next().ok_or(Error::Unrepresentable)?, rules);
    }
    let ns = sheet.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let ext = format!(
        r#"<ext xmlns="{ns}" xmlns:x14="{X14}" uri="{uri}"><x14:{name}>{rules}</x14:{name}></ext>"#
    );
    match list {
        Some(list) => edits.append(list, ext),
        None => edits.append(sheet, format!(r#"<extLst xmlns="{ns}">{ext}</extLst>"#)),
    }
}

/// The rules that a file holds once new data bars have the parts that complete them.
pub(in crate::sheet::annotations) fn completed(rules: &SheetAnnotations) -> SheetAnnotations {
    let mut all = rules.clone();
    for rule in &rules.rules {
        if let RuleSettings::Drawn(drawn) = &rule.settings
            && matches!(drawn.drawing, RuleDrawing::Bar(_))
            && rule.origin.is_none()
        {
            all.rules.push(SheetRule {
                settings: RuleSettings::Drawn(DrawnRule {
                    priority: 1,
                    stop_if_true: false,
                    drawing: RuleDrawing::Extension,
                }),
                ..rule.clone()
            });
        }
    }
    all
}

pub(in crate::sheet::annotations) fn add(
    source: String,
    target: &SheetAnnotations,
    styles: &Differentials,
) -> Result<String> {
    if target.rules.iter().all(|r| r.origin.is_some()) {
        return Ok(source);
    }
    let doc = xml::parse(&source)?;
    let sheet = doc.root_element();
    let ns = sheet.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let mut edits = Edits::default();
    let mut validation = String::new();
    let mut count = 0usize;
    let mut conditional = String::new();
    let mut groups = BTreeMap::<u32, (&SheetRule, String)>::new();
    for rule in target.rules.iter().filter(|r| r.origin.is_none()) {
        let range = write::pair(rule.range);
        if let Some(priority) = rule.settings.priority() {
            let (first, ranges) = groups
                .entry(priority)
                .or_insert_with(|| (rule, String::new()));
            if !first.shares_condition(rule) || first.formulas.len() != rule.formulas.len() {
                return Err(Error::Unrepresentable);
            }
            for (base, value) in first.formulas.iter().zip(&rule.formulas) {
                if relative(base, first.range, rule.range)? != *value {
                    return Err(Error::Unrepresentable);
                }
            }
            if !ranges.is_empty() {
                ranges.push(' ');
            }
            ranges.push_str(&range);
            if ranges.len() > crate::MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        } else {
            validation.push_str(&added_rule(rule, &range, ns, styles)?);
            count += 1;
            if validation.len() > crate::MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
    }
    let mut extended = String::new();
    for (first, ranges) in groups.into_values() {
        if let RuleSettings::Drawn(drawn) = &first.settings {
            let id = fresh_id(&source, drawn.priority);
            let written = drawn::write(drawn, &first.formulas, &ranges, ns, &id)?;
            conditional.push_str(&written.rule.unwrap_or_default());
            extended.push_str(&written.extension.unwrap_or_default());
        } else {
            conditional.push_str(&added_rule(first, &ranges, ns, styles)?);
        }
        if extended.len() + validation.len() + conditional.len() > crate::MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    if count != 0 {
        if let Some(list) = child(sheet, "dataValidations")? {
            if let Some(field) = list.attribute_node("count") {
                count += children(list, "dataValidation").count();
                edits.replace(field.range_value(), count.to_string());
            }
            edits.append(list, validation)?;
        } else {
            conditional.push_str(&format!(
                r#"<dataValidations xmlns="{ns}" count="{count}">{validation}</dataValidations>"#
            ));
        }
    }
    if !conditional.is_empty() {
        copy::append_after(sheet, &mut edits, conditional)?;
    }
    if !extended.is_empty() {
        extend(sheet, &mut edits, extended)?;
    }
    edits.apply(&source)
}
