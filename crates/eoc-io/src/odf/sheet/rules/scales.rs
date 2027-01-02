//! OpenDocument-v1.4+libreoffice-schema.rng, calcext:conditional-formats. OFFICE-3785 remains a proposal.
mod encode;

use eoc_model::{
    CellRange, Condition, ConditionalRule, ConditionalStyle, Model, ObjectId, RuleKind,
    RuleSettings, ScaleStop, ScaleValue, SheetRule,
};
use eoc_table::formula;
use roxmltree::Node;

use crate::odf::{CALCEXT, OFFICE, read_rgb};
use crate::xml::Edits;
use crate::{Error, Result};

const GROUP: &str = "conditional-formats";
const ITEM: &str = "conditional-format";
const TARGET: &str = "target-range-address";
const PALETTE: &str = "color-scale";
const STOP: &str = "color-scale-entry";

pub(super) fn scale(rule: &SheetRule) -> bool {
    matches!(
        &rule.settings,
        RuleSettings::Conditional(ConditionalRule {
            condition: Condition::ColorScale(_),
            ..
        })
    )
}

fn preserved(range: CellRange) -> SheetRule {
    SheetRule {
        range,
        origin: None,
        kind: RuleKind::ConditionalFormat,
        formulas: Vec::new(),
        settings: RuleSettings::default(),
    }
}

fn target(node: Node<'_, '_>, model: &Model, id: ObjectId) -> Option<CellRange> {
    let sheet = &model.sheet(id)?.name;
    let raw = node.attribute((CALCEXT, TARGET))?;
    crate::chart::parse_reference(raw, &[(id, sheet.as_str())], true).ok()
}

fn plain(node: Node<'_, '_>, tag: &str, keys: &[&str]) -> bool {
    node.has_tag_name((CALCEXT, tag))
        && node.attributes().len() == keys.len()
        && node
            .attributes()
            .all(|a| a.namespace() == Some(CALCEXT) && keys.contains(&a.name()))
        && node.children().all(|child| {
            child.is_element()
                || child.is_text() && child.text().is_some_and(|text| text.trim().is_empty())
        })
}

fn formula_supported(value: &str) -> bool {
    formula::parse(value).is_ok_and(|parsed| {
        !parsed.legacy_array() && parsed.references().iter().all(|r| r.workbook.is_none())
    })
}

fn stop(node: Node<'_, '_>, formulas: &mut Vec<String>) -> Option<ScaleStop> {
    if !plain(node, STOP, &["type", "color", "value"]) || node.first_element_child().is_some() {
        return None;
    }
    let raw = node.attribute((CALCEXT, "value"))?;
    let rgb = read_rgb(node.attribute((CALCEXT, "color"))?).ok()?;
    let number = || raw.parse::<f64>().ok().filter(|n| n.is_finite());
    let value = match node.attribute((CALCEXT, "type"))? {
        "minimum" if number()? == 0.0 => ScaleValue::Minimum,
        "maximum" if number()? == 0.0 => ScaleValue::Maximum,
        "number" if number().is_some() => ScaleValue::Number(raw.to_owned()),
        mode @ ("percent" | "percentile") => {
            let n = number()?;
            if n.fract() != 0. || !(0.0..=100.).contains(&n) {
                return None;
            }
            if mode == "percent" {
                ScaleValue::Percent(n as u8)
            } else {
                ScaleValue::Percentile(n as u8)
            }
        }
        "formula" => {
            raw.strip_prefix('=')?;
            let value = formula::from_open_formula(raw).ok()?;
            if !formula_supported(&value) {
                return None;
            }
            formulas.push(value);
            ScaleValue::Formula
        }
        _ => return None,
    };
    let color = rgb.into();
    Some(ScaleStop { value, color })
}

fn decode(node: Node<'_, '_>, range: CellRange, priority: u32) -> Option<SheetRule> {
    if !plain(node, ITEM, &[TARGET]) {
        return None;
    }
    let mut children = node.children().filter(Node::is_element);
    let colors = children.next()?;
    if children.next().is_some() || !plain(colors, PALETTE, &[]) {
        return None;
    }
    let mut stops = Vec::new();
    let mut formulas = Vec::new();
    for entry in colors.children().filter(Node::is_element) {
        if stops.len() == 3 {
            return None;
        }
        stops.push(stop(entry, &mut formulas)?);
    }
    let rule = SheetRule::conditional(
        range,
        ConditionalRule {
            priority,
            stop_if_true: true,
            condition: Condition::ColorScale(stops),
            style: ConditionalStyle::default(),
        },
        formulas,
    );
    rule.valid_settings().then_some(rule)
}

pub(super) fn read(
    sheet: Node<'_, '_>,
    model: &Model,
    id: ObjectId,
    remaining: &mut usize,
) -> Result<Vec<SheetRule>> {
    let mut rules = Vec::new();
    for group in sheet
        .children()
        .filter(|n| n.has_tag_name((CALCEXT, GROUP)))
    {
        for entry in group.children().filter(|n| n.has_tag_name((CALCEXT, ITEM))) {
            *remaining = remaining
                .checked_sub(size_of::<SheetRule>() + entry.range().len())
                .ok_or(Error::Limit)?;
            let priority = u32::try_from(rules.len() + 1).map_err(|_| Error::Limit)?;
            let rule = if let Some(range) = target(entry, model, id) {
                decode(entry, range, priority).unwrap_or_else(|| preserved(range))
            } else {
                // An unlocatable condition must not expose the rest of the sheet as safe for new rules.
                let table = super::table(model, id)?;
                preserved(CellRange {
                    table: id,
                    first_row: 0,
                    first_column: 0,
                    row_count: table.rows(),
                    column_count: table.columns(),
                })
            };
            rules.push(rule);
        }
    }
    Ok(rules)
}

pub(in crate::odf::sheet) fn write(
    sheet: Node<'_, '_>,
    before: &[SheetRule],
    after: &[SheetRule],
    model: &Model,
    edits: &mut Edits,
    extended: bool,
) -> Result<()> {
    let conditional = |rule: &&SheetRule| rule.kind == RuleKind::ConditionalFormat;
    if before
        .iter()
        .filter(conditional)
        .eq(after.iter().filter(conditional))
        || !before.iter().chain(after).any(scale)
    {
        return Ok(());
    }
    encode::check_ranges(after)?;
    if before
        .iter()
        .filter(|r| scale(r))
        .eq(after.iter().filter(|r| scale(r)))
    {
        return Ok(());
    }
    let root = sheet.document().root_element();
    if root.attribute((OFFICE, "version")) != Some("1.4") || !extended {
        return Err(Error::Unrepresentable);
    }
    encode::patch(sheet, before, after, model, edits)
}
