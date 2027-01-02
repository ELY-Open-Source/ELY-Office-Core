use std::collections::HashSet;

use eoc_model::{CalculatedValue as Value, PivotGroup, PivotItem, PivotPeriod, PivotTable};
use eoc_table::format::DateSystem;

use super::dictionary::{Dictionary, Fields, Slot, datetime};
use super::notes::{Notes, carry, copy, prefixes};
use super::{name, pair};
use crate::sheet::pivot::show::Formats;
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

fn grouping(
    xml: &mut String,
    col: &Slot<'_>,
    values: &[PivotItem],
    labels: &Dictionary,
) -> Result<()> {
    let base = col.source;
    let field = col.maker.ok_or(Error::Unrepresentable)?;
    let group = field.group.as_ref().ok_or(Error::Unrepresentable)?;
    xml.push_str(&format!(r#"<fieldGroup base="{base}">"#));
    let texts = field.texts.as_ref().filter(|_| field.labelled());
    let mut fixed = String::new();
    if let Some(texts) = texts {
        for (name, limit) in [("autoStart", &texts.first), ("autoEnd", &texts.last)] {
            if limit.is_some() {
                fixed.push_str(&format!(r#" {name}="0""#));
            }
        }
    } else if matches!(group, PivotGroup::Numbers { .. }) {
        fixed.push_str(r#" autoStart="0" autoEnd="0""#);
    }
    match group {
        PivotGroup::Numbers { start, end, step } => {
            let a = start.as_number().ok_or(Error::Unrepresentable)?;
            let b = end.as_number().ok_or(Error::Unrepresentable)?;
            let n = step.as_number().ok_or(Error::Unrepresentable)?;
            xml.push_str(&format!(r#"<rangePr groupBy="range"{fixed} startNum="{a}" endNum="{b}" groupInterval="{n}"/>"#));
        }
        PivotGroup::Date { period, .. } => {
            let by = match period {
                PivotPeriod::Year => "years",
                PivotPeriod::Quarter => "quarters",
                PivotPeriod::Month => "months",
                PivotPeriod::Day => "days",
                PivotPeriod::Hour => "hours",
                PivotPeriod::Minute => "minutes",
                PivotPeriod::Second => "seconds",
            };
            let (a, b) = col.dates.as_ref().ok_or(Error::Unrepresentable)?;
            let step = match texts {
                Some(texts) if texts.days > 1 => format!(r#" groupInterval="{}""#, texts.days),
                _ => String::new(),
            };
            xml.push_str(&format!(
                r#"<rangePr groupBy="{by}"{fixed} startDate="{a}" endDate="{b}"{step}/>"#
            ));
        }
        PivotGroup::Items(_) => {
            let keys = eoc_table::pivot::grouped_items(field, values)
                .map_err(|_| Error::Unrepresentable)?;
            xml.push_str(&format!(r#"<discretePr count="{}">"#, keys.len()));
            for key in keys {
                let index = labels.indexes.get(&key).ok_or(Error::Unrepresentable)?;
                xml.push_str(&format!(r#"<x v="{index}"/>"#));
            }
            xml.push_str("</discretePr>");
        }
    }
    items(xml, "groupItems", &labels.values, None)?;
    xml.push_str("</fieldGroup>");
    Ok(())
}

pub(super) fn definition(
    class: Conformance,
    report: &PivotTable,
    maps: &Fields<'_>,
    sheet: &str,
    rid: &str,
    (system, formats): (DateSystem, &Formats),
    notes: Option<&Notes<'_, '_>>,
) -> Result<String> {
    let ns = class.sheet();
    let rel = class.rel();
    let id = escape(rid)?;
    let rows = report.cache.len();
    let fields = maps.slots.len();
    let width = maps.sources.len();
    let source = match &report.layout.source_name {
        Some(own) => format!(r#"name="{}""#, name(own)?),
        None => {
            let area = pair(report.layout.source);
            format!(r#"sheet="{}" ref="{area}""#, name(sheet)?)
        }
    };
    let mut origin =
        format!(r#"<cacheSource type="worksheet"><worksheetSource {source}/></cacheSource>"#);
    if let Some(lost) = &report.layout.lost {
        // A source that was gone before stays as it is in the file, with its link.
        let known = |notes: &Notes<'_, '_>| {
            let mut stored = notes.cache.descendants();
            stored.any(|node| {
                node.has_tag_name((ns, "worksheetSource"))
                    && node.attribute("sheet") == Some(sheet)
                    && node.attribute("ref") == Some(&*pair(report.layout.source))
            })
        };
        if let Some(notes) = notes.filter(|notes| known(notes)) {
            origin.clear();
            copy(&mut origin, notes.cache, "cacheSource")?;
        } else if lost.linked {
            return Err(Error::Unrepresentable);
        }
    }
    let excel = report.layout.report.is_some();
    let load = match notes {
        Some(notes) => crate::sheet::constraints::flag(notes.cache, "refreshOnLoad")? == Some(true),
        None => false,
    };
    let load = u8::from(load);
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
        r#"<pivotCacheDefinition xmlns="{ns}" xmlns:r="{rel}" r:id="{id}" recordCount="{rows}" saveData="1" refreshOnLoad="{load}" enableRefresh="1"{versions}>{origin}<cacheFields count="{fields}">"#
    );
    let mut names: HashSet<_> = report
        .cache
        .fields()
        .iter()
        .map(|s| s.to_lowercase())
        .collect();
    for (i, slot) in maps.slots.iter().enumerate() {
        let field = &report.cache.fields()[slot.source];
        let source = &maps.sources[slot.source];
        let values = &source.items.values;
        if i < width {
            xml.push_str(&format!(r#"<cacheField name="{}""#, name(field)?));
            match notes.and_then(|n| n.field(field)) {
                Some([_, old]) => carry(&mut xml, old, &["name", "databaseField"]),
                None if excel => {
                    let lost = report.layout.lost.as_ref();
                    let code = lost.and_then(|lost| lost.formats.get(i)?.as_deref());
                    // A format that only the removed cells had is not in the file any more.
                    let id = code.and_then(|code| formats.id(code).ok());
                    xml.push_str(&format!(r#" numFmtId="{}""#, id.unwrap_or(0)));
                }
                None => {}
            }
            xml.push('>');
            if !values.is_empty() {
                let dates = source.dated.then_some(system);
                items(&mut xml, "sharedItems", values, dates)?;
            }
            match maps.parent(i) {
                // A field cannot be grouped in place and be the base of another group.
                Some(_) if slot.groups.is_some() => return Err(Error::Unrepresentable),
                Some(parent) => xml.push_str(&format!(r#"<fieldGroup par="{parent}"/>"#)),
                None if slot.groups.is_some() => {
                    grouping(&mut xml, slot, values, maps.keys(i))?;
                }
                None => {}
            }
        } else if let Some(own) = slot
            .made
            .and_then(|made| report.layout.calculated.get(made))
        {
            if !names.insert(own.name.to_lowercase()) {
                return Err(Error::Unrepresentable);
            }
            let (own, formula) = (name(&own.name)?, name(&own.formula)?);
            xml.push_str(&format!(
                r#"<cacheField name="{own}" numFmtId="0" formula="{formula}" databaseField="0">"#
            ));
        } else {
            let label = match &slot.name {
                Some(own) if names.insert(own.to_lowercase()) => own.clone(),
                Some(_) => return Err(Error::Unrepresentable),
                None => (2..=u16::MAX)
                    .map(|v| format!("{field}{v}"))
                    .find(|n| names.insert(n.to_lowercase()))
                    .ok_or(Error::Limit)?,
            };
            let format = if slot.name.is_some() {
                r#" numFmtId="0""#
            } else {
                ""
            };
            xml.push_str(&format!(
                r#"<cacheField name="{}"{format} databaseField="0">"#,
                name(&label)?
            ));
            grouping(&mut xml, slot, values, maps.keys(i))?;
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
        for (value, source) in record.iter().zip(maps.sources.iter()) {
            if source.listed {
                let index = source
                    .items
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
