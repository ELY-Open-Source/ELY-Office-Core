use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    CalculatedValue, CalculationSettings, CellAddress, CellKind, CellValue, DateSystem, Model,
    Object,
};
use eoc_table::format::{Locale, NumberFormat, Token};
use eoc_table::formula::{ExpressionKind, parse};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::{Error, FileFormat, Parts, Result, odf, opc, sheet, xml};

const ODF_1904: DateSystem = DateSystem::Odf {
    year: 1904,
    month: 1,
    day: 1,
};

fn mapped(source: CalculationSettings, target: FileFormat) -> Result<CalculationSettings> {
    source.validate()?;
    Ok(match target {
        FileFormat::Xlsx(_) => CalculationSettings {
            date_system: match source.date_system {
                DateSystem::Excel1900 | DateSystem::ODF => DateSystem::Excel1900,
                DateSystem::Excel1904 | ODF_1904 => DateSystem::Excel1904,
                DateSystem::Odf { .. } => return Err(Error::Unrepresentable),
            },
            ..source
        },
        FileFormat::Ods(_) => CalculationSettings {
            date_system: match source.date_system {
                DateSystem::Excel1900 => DateSystem::ODF,
                DateSystem::Excel1904 => ODF_1904,
                system => system,
            },
            iterate: source.iterate,
            iterate_count: source.iterate_count,
            iterate_delta: source.iterate_delta,
            full_precision: source.full_precision,
            ..CalculationSettings::default()
        },
        _ => return Err(Error::Unsupported),
    })
}

pub(crate) fn write_settings(model: &Model, parts: &mut Parts, target: FileFormat) -> Result<()> {
    let settings = mapped(model.calculation_settings(), target)?;
    match target {
        FileFormat::Xlsx(_) => sheet::settings::write(parts, settings),
        FileFormat::Ods(_) => odf::sheet::settings::write(parts, settings),
        _ => Err(Error::Unsupported),
    }
}

pub(super) fn verify(before: &Model, after: &Model, target: FileFormat) -> Result<()> {
    if mapped(before.calculation_settings(), target)? != after.calculation_settings() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(super) fn plan(
    model: &Model,
    target: FileFormat,
    differences: &mut Vec<ConversionDifference>,
) -> Result<()> {
    let source = model.calculation_settings();
    let dest = mapped(source, target)?;
    if source.date_system != dest.date_system {
        check_dates(model, source.date_system, dest.date_system)?;
    }
    for (changed, key) in [
        (source.mode != dest.mode, "calcMode"),
        (source.calc_on_save != dest.calc_on_save, "calcOnSave"),
        (
            source.force_full_calc != dest.force_full_calc,
            "forceFullCalc",
        ),
        (source.calc_id != dest.calc_id, "calcId"),
    ] {
        if changed {
            differences.push(ConversionDifference {
                subject: ConversionSubject::CalculationSetting(key),
                effect: ConversionEffect::Discard,
            });
        }
    }
    if source.full_calc_on_load != dest.full_calc_on_load {
        differences.push(ConversionDifference {
            subject: ConversionSubject::Recalculation,
            effect: ConversionEffect::Discard,
        });
    }
    Ok(())
}

fn date_formula(source: &str) -> bool {
    let Ok(formula) = parse(source) else {
        return false;
    };
    let mut node = formula.root();
    loop {
        match &formula.nodes()[node].kind {
            ExpressionKind::Group(inner) => node = *inner,
            ExpressionKind::Call { name, .. } => {
                let name = name.rsplit('.').next().unwrap_or(name);
                return name.eq_ignore_ascii_case("DATE") || name.eq_ignore_ascii_case("EDATE");
            }
            _ => return false,
        }
    }
}

// Keep the stored number intact. The two 1900 calendars disagree before 1 March.
fn check_dates(model: &Model, source: DateSystem, dest: DateSystem) -> Result<()> {
    let mut formats = BTreeMap::new();
    for &id in model.order() {
        let Object::Table(sheet) = model.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        for ((row, column), cell) in sheet.cells() {
            let n = match sheet.cell_kind(row, column) {
                CellKind::Number => {
                    let CellValue::Number(n) = sheet.value(row, column) else {
                        return Err(Error::Unrepresentable);
                    };
                    n
                }
                CellKind::Formula => match model.formula_cache(CellAddress {
                    table: id,
                    row,
                    column,
                }) {
                    Some(CalculatedValue::Number(n)) => *n,
                    _ => continue,
                },
                _ => continue,
            };
            if n >= 61.0 || n >= 0.0 && matches!(source, DateSystem::Excel1904 | ODF_1904) {
                continue;
            }
            let raw = cell.text.as_bytes();
            if (raw.get(4) == Some(&b'-') && raw.get(7) == Some(&b'-')
                || sheet.formula(row, column).is_some_and(date_formula))
                && source.date(n.floor() as i64) != dest.date(n.floor() as i64)
            {
                return Err(Error::Unrepresentable);
            }
            let Some(code) = sheet.number_format(row, column) else {
                continue;
            };
            let format = match formats.entry(code) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    let parsed = NumberFormat::parse(code).map_err(|_| Error::Unrepresentable)?;
                    let calendar = (0..3)
                        .filter_map(|i| parsed.tokens(i))
                        .flatten()
                        .any(|t| matches!(t, Token::Date(_, _) | Token::Elapsed(_, _)));
                    entry.insert(calendar.then_some(parsed))
                }
            };
            if let Some(format) = format {
                let value = CalculatedValue::Number(n);
                if format.render(&value, Locale::EnUs, source)
                    != format.render(&value, Locale::EnUs, dest)
                {
                    return Err(Error::Unrepresentable);
                }
            }
        }
    }
    Ok(())
}

// An XLSX can retain stale values and request a recalculation. ODS has no matching flag.
pub(super) fn clear_stale(
    model: &Model,
    parts: &mut Parts,
    mut stale: BTreeSet<CellAddress>,
) -> Result<()> {
    let (_, paths) = sheet::worksheets(&opc::Opc::open(parts)?)?;
    if paths.len() != model.order().len() {
        return Err(Error::Unrepresentable);
    }
    for (&table, path) in model.order().iter().zip(paths) {
        let edge = |n| CellAddress {
            table,
            row: n,
            column: n,
        };
        if stale.range(edge(0)..=edge(u32::MAX)).next().is_none() {
            continue;
        }
        let source = parts.text(&path)?;
        let doc = xml::parse(source)?;
        let data = sheet::child(doc.root_element(), "sheetData")?.ok_or(Error::InvalidXml)?;
        let mut edits = xml::Edits::default();
        for item in sheet::rows(data) {
            let (row, record) = item?;
            for item in sheet::cells(record, row) {
                let (column, cell) = item?;
                if !stale.remove(&CellAddress { table, row, column }) {
                    continue;
                }
                if !sheet::cache::ordinary(cell)?
                    || record.parent() != Some(data)
                    || cell.parent() != Some(record)
                {
                    return Err(Error::Unrepresentable);
                }
                if let Some(v) = sheet::child(cell, "v")? {
                    let f = sheet::child(cell, "f")?.ok_or(Error::Unrepresentable)?;
                    if v.parent() != Some(cell)
                        || !sheet::strings::plain_value(v)
                        || v.range().start < f.range().end
                    {
                        return Err(Error::Unrepresentable);
                    }
                    edits.replace(v.range(), String::new());
                }
            }
        }
        parts.set(&path, edits.apply(source)?)?;
    }
    if !stale.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}
