use std::collections::HashSet;

use eoc_model::{CalculatedValue as Value, PivotGroup, PivotItem, PivotPeriod, PivotTable};
use eoc_table::format::DateSystem;

use super::dictionary::{Column, Fields, datetime};
use super::notes::{Notes, carry, copy, prefixes};
use super::{name, pair};
use crate::{
    Conformance, Error, MAX_EXPANDED_BYTES, Result,
    xml::{escape, number},
};

fn item(value: &PivotItem, dates: Option<DateSystem>) -> Result<String> {
    Ok(match value.value() {
        Value::Blank => "<m/>".into(),
        Value::Text(s) => format!(r#"<s v="{}"/>"#, name(&s)?),
        Value::Boolean(b) => format!(r#"<b v="{}"/>"#, u8::from(b)),
        Value::Error(code) => format!(r#"<e v="{}"/>"#, name(&code)?),
        Value::Number(n) => {
            if let Some(system) = dates {
                format!(r#"<d v="{}"/>"#, datetime(n, system)?)
            } else {
                format!(r#"<n v="{}"/>"#, number(n))
            }
        }
    })
}

fn items(
    xml: &mut String,
    kind: &str,
    values: &[PivotItem],
    dates: Option<DateSystem>,
) -> Result<()> {
    xml.push_str(&format!(r#"<{kind} count="{}""#, values.len()));
    if kind == "sharedItems" {
        let (mut number, mut date, mut string, mut other, mut blank, mut integer) =
            (false, false, false, false, false, true);
        for value in values {
            match value.value() {
                Value::Number(_) if dates.is_some() => date = true,
                Value::Number(n) => {
                    number = true;
                    integer &= n.fract() == 0.;
                }
                Value::Text(_) => string = true,
                Value::Blank => blank = true,
                Value::Boolean(_) | Value::Error(_) => other = true,
            }
        }
        let mixed = [number, date, string, other]
            .into_iter()
            .filter(|x| *x)
            .count()
            > 1;
        for (key, on) in [
            ("containsNumber", number),
            ("containsDate", date),
            ("containsString", string),
            ("containsInteger", number && integer),
            ("containsBlank", blank),
            ("containsNonDate", number || string || other),
            ("containsMixedTypes", mixed),
            ("containsSemiMixedTypes", blank || string || other),
        ] {
            xml.push_str(&format!(r#" {key}="{}""#, u8::from(on)));
        }
    }
    xml.push('>');
    for value in values {
        xml.push_str(&item(value, dates)?);
        if xml.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    xml.push_str(&format!("</{kind}>"));
    Ok(())
}

fn grouping(xml: &mut String, base: usize, col: &Column<'_>) -> Result<()> {
    let field = col.field.ok_or(Error::Unrepresentable)?;
    let group = field.group.as_ref().ok_or(Error::Unrepresentable)?;
    xml.push_str(&format!(r#"<fieldGroup base="{base}">"#));
    match group {
        PivotGroup::Numbers { start, end, step } => {
            let a = start.as_number().ok_or(Error::Unrepresentable)?;
            let b = end.as_number().ok_or(Error::Unrepresentable)?;
            let n = step.as_number().ok_or(Error::Unrepresentable)?;
            xml.push_str(&format!(r#"<rangePr groupBy="range" autoStart="0" autoEnd="0" startNum="{a}" endNum="{b}" groupInterval="{n}"/>"#));
        }
        PivotGroup::Date { period, .. } => {
            let by = match period {
                PivotPeriod::Year => "years",
                PivotPeriod::Quarter => "quarters",
                PivotPeriod::Month => "months",
                PivotPeriod::Day => "days",
            };
            let (a, b) = col.dates.as_ref().ok_or(Error::Unrepresentable)?;
            xml.push_str(&format!(
                r#"<rangePr groupBy="{by}" startDate="{a}" endDate="{b}"/>"#
            ));
        }
        PivotGroup::Items(_) => {
            let keys = eoc_table::pivot::grouped_items(field, &col.raw.values)
                .map_err(|_| Error::Unrepresentable)?;
            xml.push_str(&format!(r#"<discretePr count="{}">"#, keys.len()));
            for key in keys {
                let index = col.keys().indexes.get(&key).ok_or(Error::Unrepresentable)?;
                xml.push_str(&format!(r#"<x v="{index}"/>"#));
            }
            xml.push_str("</discretePr>");
        }
    }
    items(xml, "groupItems", &col.keys().values, None)?;
    xml.push_str("</fieldGroup>");
    Ok(())
}

pub(super) fn definition(
    class: Conformance,
    report: &PivotTable,
    maps: &Fields<'_>,
    sheet: &str,
    rid: &str,
    system: DateSystem,
    notes: Option<&Notes<'_, '_>>,
) -> Result<String> {
    let ns = class.sheet();
    let rel = class.rel();
    let id = escape(rid)?;
    let rows = report.cache.len();
    let fields = maps.source.len();
    let source = pair(report.layout.source);
    let sheet = name(sheet)?;
    let excel = report.layout.report.is_some();
    let mut versions = String::new();
    if let Some(notes) = notes {
        prefixes(&mut versions, notes.cache, &["r"])?;
        let written = [
            "recordCount",
            "saveData",
            "refreshOnLoad",
            "enableRefresh",
            "refreshOnChange",
            "invalid",
            "refreshedBy",
            "refreshedDate",
        ];
        carry(&mut versions, notes.cache, &written);
    } else if excel {
        versions.push_str(r#" createdVersion="6" refreshedVersion="6" minRefreshableVersion="3""#);
    }
    let mut xml = format!(
        r#"<pivotCacheDefinition xmlns="{ns}" xmlns:r="{rel}" r:id="{id}" recordCount="{rows}" saveData="1" refreshOnLoad="0" enableRefresh="1"{versions}><cacheSource type="worksheet"><worksheetSource sheet="{sheet}" ref="{source}"/></cacheSource><cacheFields count="{fields}">"#
    );
    let mut names: HashSet<_> = report
        .cache
        .fields()
        .iter()
        .map(|s| s.to_lowercase())
        .collect();
    for (i, &index) in maps.source.iter().enumerate() {
        let field = &report.cache.fields()[index];
        let col = &maps.columns[index];
        if i == index {
            xml.push_str(&format!(r#"<cacheField name="{}""#, name(field)?));
            match notes.and_then(|n| n.field(field)) {
                Some([_, old]) => carry(&mut xml, old, &["name", "databaseField"]),
                None if excel => xml.push_str(r#" numFmtId="0""#),
                None => {}
            }
            xml.push('>');
            if !col.raw.values.is_empty() {
                items(
                    &mut xml,
                    "sharedItems",
                    &col.raw.values,
                    col.date().then_some(system),
                )?;
            }
            if col.slot != index {
                xml.push_str(&format!(r#"<fieldGroup par="{}"/>"#, col.slot));
            } else if col.groups.is_some() {
                grouping(&mut xml, index, col)?;
            }
        } else {
            let label = (2..=u16::MAX)
                .map(|v| format!("{field}{v}"))
                .find(|n| names.insert(n.to_lowercase()))
                .ok_or(Error::Limit)?;
            xml.push_str(&format!(
                r#"<cacheField name="{}" databaseField="0">"#,
                name(&label)?
            ));
            grouping(&mut xml, index, col)?;
        }
        xml.push_str("</cacheField>");
        if xml.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    xml.push_str("</cacheFields>");
    if let Some(notes) = notes {
        copy(&mut xml, notes.cache, "extLst")?;
    }
    xml.push_str("</pivotCacheDefinition>");
    Ok(xml)
}

pub(super) fn records(
    class: Conformance,
    report: &PivotTable,
    maps: &Fields<'_>,
) -> Result<String> {
    let rows = report.cache.len();
    let mut xml = format!(
        r#"<pivotCacheRecords xmlns="{}" count="{rows}">"#,
        class.sheet()
    );
    for row in 0..rows {
        let record = report.cache.record(row).ok_or(Error::Unrepresentable)?;
        xml.push_str("<r>");
        for (value, column) in record.iter().zip(&maps.columns) {
            if column.field.is_some() {
                let index = column
                    .raw
                    .indexes
                    .get(value)
                    .ok_or(Error::Unrepresentable)?;
                xml.push_str(&format!(r#"<x v="{index}"/>"#));
            } else {
                xml.push_str(&item(value, None)?);
            }
            if xml.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
        xml.push_str("</r>");
    }
    xml.push_str("</pivotCacheRecords>");
    Ok(xml)
}
