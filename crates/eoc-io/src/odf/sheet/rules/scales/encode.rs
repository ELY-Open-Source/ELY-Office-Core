use super::*;
use crate::MAX_EXPANDED_BYTES;
use crate::odf::{
    sheet::{append, append_attribute},
    write_rgb,
};
use std::collections::{BTreeMap, BTreeSet};

// Each column band stores the furthest row end of any condition and of a color scale.
pub(super) fn check_ranges(rules: &[SheetRule]) -> Result<()> {
    if !rules.iter().any(scale) {
        return Ok(());
    }
    let mut ordered = rules
        .iter()
        .filter(|r| r.kind == RuleKind::ConditionalFormat)
        .collect::<Vec<_>>();
    ordered.sort_unstable_by_key(|r| r.range.first_row);
    let mut priorities = BTreeSet::new();
    let mut bands = BTreeMap::from([(0u32, (0u32, 0u32))]);
    let mut remaining = MAX_EXPANDED_BYTES;
    for rule in ordered {
        let is_scale = scale(rule);
        if is_scale {
            let RuleSettings::Conditional(settings) = &rule.settings else {
                return Err(Error::Unrepresentable);
            };
            // A split would change the population for extrema and percentiles.
            if !rule.valid_settings() || !priorities.insert(settings.priority) {
                return Err(Error::Unrepresentable);
            }
        }
        let range = rule.range;
        let right = range
            .first_column
            .checked_add(range.column_count)
            .ok_or(Error::Unrepresentable)?;
        let bottom = range
            .first_row
            .checked_add(range.row_count)
            .ok_or(Error::Unrepresentable)?;
        for edge in [range.first_column, right] {
            let (_, &span) = bands
                .range(..=edge)
                .next_back()
                .ok_or(Error::Unrepresentable)?;
            bands.entry(edge).or_insert(span);
        }
        for (_, (any, colors)) in bands.range_mut(range.first_column..right) {
            remaining = remaining
                .checked_sub(size_of::<(u32, u32)>())
                .ok_or(Error::Limit)?;
            // There is no separate precedence channel between style:map and calcext.
            if *colors > range.first_row || is_scale && *any > range.first_row {
                return Err(Error::Unrepresentable);
            }
            *any = (*any).max(bottom);
            if is_scale {
                *colors = bottom;
            }
        }
    }
    Ok(())
}

// Calc Help, Conditional Formatting – All Cells, accompanying conditionalformatting.ods (content.xml).
fn serialize(model: &Model, rule: &SheetRule) -> Result<String> {
    let RuleSettings::Conditional(settings) = &rule.settings else {
        return Err(Error::Unrepresentable);
    };
    let Condition::ColorScale(stops) = &settings.condition else {
        return Err(Error::Unrepresentable);
    };
    let r = rule.range;
    if !r.fits(super::super::table(model, r.table)?) {
        return Err(Error::Unrepresentable);
    }
    let name = formula::quoted_sheet(&model.sheet(r.table).ok_or(Error::Unrepresentable)?.name);
    let a = crate::sheet::reference(r.first_row, r.first_column);
    let b = crate::sheet::reference(
        r.first_row + r.row_count - 1,
        r.first_column + r.column_count - 1,
    );
    let mut xml = format!(r#"<calcext:{ITEM} xmlns:calcext="{CALCEXT}" calcext:{TARGET}=""#);
    append_attribute(&mut xml, &format!("{name}.{a}:{name}.{b}"))?;
    xml.push_str(&format!(r#""><calcext:{PALETTE}>"#));
    let mut formulas = rule.formulas.iter();
    for stop in stops {
        let (kind, value) = match &stop.value {
            ScaleValue::Minimum => ("minimum", "0".into()),
            ScaleValue::Maximum => ("maximum", "0".into()),
            ScaleValue::Number(s) => ("number", s.to_owned()),
            ScaleValue::Percent(p) => ("percent", p.to_string()),
            ScaleValue::Percentile(p) => ("percentile", p.to_string()),
            ScaleValue::Automatic => return Err(Error::Unrepresentable),
            ScaleValue::Formula => {
                let text = formulas.next().ok_or(Error::Unrepresentable)?;
                if !formula_supported(text) {
                    return Err(Error::Unrepresentable);
                }
                let raw = formula::to_open_formula(text).map_err(|_| Error::Unrepresentable)?;
                (
                    "formula",
                    raw.strip_prefix("of:")
                        .ok_or(Error::Unrepresentable)?
                        .to_owned(),
                )
            }
        };
        let color = write_rgb(stop.color.rgb(model));
        append(
            &mut xml,
            &format!(
                r#"<calcext:{STOP} calcext:color="{color}" calcext:type="{kind}" calcext:value=""#
            ),
        )?;
        append_attribute(&mut xml, &value)?;
        xml.push_str(r#""/>"#);
    }
    xml.push_str(&format!("</calcext:{PALETTE}></calcext:{ITEM}>"));
    Ok(xml)
}

fn add_group(sheet: Node<'_, '_>, added: String, edits: &mut Edits) -> Result<()> {
    let xml = format!(r#"<calcext:{GROUP} xmlns:calcext="{CALCEXT}">{added}</calcext:{GROUP}>"#);
    if let Some(next) = sheet
        .children()
        .find(|n| n.has_tag_name((CALCEXT, "sparkline-groups")))
    {
        let at = next.range().start;
        edits.replace(at..at, xml);
        Ok(())
    } else {
        edits.append(sheet, xml)
    }
}

pub(super) fn patch(
    sheet: Node<'_, '_>,
    before: &[SheetRule],
    after: &[SheetRule],
    model: &Model,
    edits: &mut Edits,
) -> Result<()> {
    let mut groups = sheet
        .children()
        .filter(|n| n.has_tag_name((CALCEXT, GROUP)));
    let group = groups.next();
    if groups.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    let mut old = before.iter().filter(|r| scale(r));
    let new = after.iter().filter(|r| scale(r)).collect::<Vec<_>>();
    let id = old
        .clone()
        .next()
        .or_else(|| new.first().copied())
        .ok_or(Error::Unrepresentable)?
        .range
        .table;
    let mut by_origin = BTreeMap::new();
    for (index, rule) in new.iter().enumerate() {
        if rule.range.table != id {
            return Err(Error::Unrepresentable);
        }
        if let Some(origin) = rule.origin
            && by_origin.insert(origin, index).is_some()
        {
            return Err(Error::Unrepresentable);
        }
    }
    let mut retained = BTreeSet::new();
    let mut removed = Vec::new();
    let mut other = 0;
    if let Some(group) = group {
        for node in group.children().filter(|n| n.has_tag_name((CALCEXT, ITEM))) {
            let Some(range) = target(node, model, id) else {
                return Err(Error::Unrepresentable);
            };
            let Some(mut decoded) = decode(node, range, 1) else {
                other += 1;
                continue;
            };
            let previous = old.next().ok_or(Error::Unrepresentable)?;
            let RuleSettings::Conditional(settings) = &previous.settings else {
                return Err(Error::Unrepresentable);
            };
            decoded.origin = previous.origin;
            if let RuleSettings::Conditional(read) = &mut decoded.settings {
                read.priority = settings.priority;
            }
            if &decoded != previous {
                return Err(Error::Unrepresentable);
            }
            let Some(index) = previous.origin.and_then(|key| by_origin.remove(&key)) else {
                removed.push(node.range());
                continue;
            };
            retained.insert(index);
            let next = new[index];
            if previous != next {
                edits.replace(node.range(), serialize(model, next)?);
            }
        }
        if new.is_empty() && other == 0 {
            if !plain(group, GROUP, &[])
                || group
                    .children()
                    .any(|n| n.is_element() && !n.has_tag_name((CALCEXT, ITEM)))
            {
                return Err(Error::Unrepresentable);
            }
            if old.next().is_some() {
                return Err(Error::Unrepresentable);
            }
            edits.replace(group.range(), String::new());
            return Ok(());
        }
    }
    if old.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    for range in removed {
        edits.replace(range, String::new());
    }
    let mut added = String::new();
    for (index, rule) in new.into_iter().enumerate() {
        if !retained.contains(&index) {
            append(&mut added, &serialize(model, rule)?)?;
        }
    }
    if added.is_empty() {
        return Ok(());
    }
    if let Some(group) = group {
        edits.append(group, added)
    } else {
        add_group(sheet, added, edits)
    }
}
