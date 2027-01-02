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

/// Excel opens no file with a longer text in a field that does not say so.
const LONG: &str = r#" longText="1""#;

fn long(item: &PivotItem) -> bool {
    let longer = |text: &str| text.len() > 255 && text.encode_utf16().count() > 255;
    item.text().is_some_and(longer)
}

fn items(
    xml: &mut String,
    kind: &str,
    values: &[PivotItem],
    dates: Option<DateSystem>,
) -> Result<()> {
    xml.push_str(&format!(r#"<{kind} count="{}""#, values.len()));
    if kind == "sharedItems" {
        let (mut number, mut date, mut string, mut blank, mut integer) =
            (false, false, false, false, true);
        for value in values {
            match value.value() {
                Value::Number(_) if dates.is_some() => date = true,
                Value::Number(n) => {
                    number = true;
                    integer &= n.fract() == 0.;
                }
                Value::Blank => blank = true,
                // Excel counts them as one type and opens no file that calls them mixed.
                Value::Text(_) | Value::Boolean(_) | Value::Error(_) => string = true,
            }
        }
        let mixed = [number, date, string].into_iter().filter(|x| *x).count() > 1;
        for (key, on) in [
            ("containsNumber", number),
            ("containsDate", date),
            ("containsString", string),
            ("containsInteger", number && integer),
            ("containsBlank", blank),
            ("containsNonDate", number || string),
            ("containsMixedTypes", mixed),
            ("containsSemiMixedTypes", blank || string),
        ] {
            xml.push_str(&format!(r#" {key}="{}""#, u8::from(on)));
        }
        if values.iter().any(long) {
            xml.push_str(LONG);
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
    }
    // Records without a version may only have short texts.
    let bare = notes.is_none_or(|notes| !notes.cache.has_attribute("createdVersion"));
    let extended = |field| report.cache.column(field).any(long);
    if bare && (excel && notes.is_none() || (0..width as u32).any(extended)) {
        for (key, version) in [
            ("createdVersion", 6),
            ("refreshedVersion", 6),
            ("minRefreshableVersion", 3),
        ] {
            if notes.is_none_or(|notes| !notes.cache.has_attribute(key)) {
                versions.push_str(&format!(r#" {key}="{version}""#));
            }
        }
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
            } else if report.cache.column(i as u32).any(long) {
                xml.push_str(&format!("<sharedItems{LONG}/>"));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The attributes of Excel 16.0.20625 for a field with these values, without its defaults.
    #[test]
    fn a_field_declares_its_types_like_excel() {
        let text = || Value::Text("North".into());
        let error = || Value::Error("#N/A".into());
        let (yes, blank, number) = (Value::Boolean(true), Value::Blank, Value::Number);
        for (values, dated, expected) in [
            (vec![yes.clone()], false, ""),
            (vec![yes.clone(), error()], false, ""),
            (vec![text(), yes.clone()], false, ""),
            (vec![blank.clone(), yes.clone()], false, "Blank"),
            (
                vec![number(5.), yes.clone()],
                false,
                "MixedTypes Number Integer",
            ),
            (vec![number(2.5), yes], false, "MixedTypes Number"),
            (vec![number(5.), text()], false, "MixedTypes Number Integer"),
            (
                vec![blank.clone(), number(5.)],
                false,
                "!String Blank Number Integer",
            ),
            (vec![blank], false, "!String !NonDate Blank"),
            (vec![number(46_086.), text()], true, "MixedTypes Date"),
            (
                vec![number(46_086.)],
                true,
                "!SemiMixedTypes !String !NonDate Date",
            ),
        ] {
            let all: Vec<_> = values
                .into_iter()
                .map(|v| PivotItem::try_from(v).unwrap())
                .collect();
            let mut xml = String::new();
            let dates = dated.then_some(DateSystem::Excel1900);
            items(&mut xml, "sharedItems", &all, dates).unwrap();
            let node = crate::xml::parse(&xml).unwrap();
            let mut found = HashSet::new();
            for (name, default) in [
                ("SemiMixedTypes", true),
                ("NonDate", true),
                ("String", true),
                ("Date", false),
                ("Blank", false),
                ("MixedTypes", false),
                ("Number", false),
                ("Integer", false),
            ] {
                let stored = node.root_element().attribute(&*format!("contains{name}"));
                if stored.map_or(default, |stored| stored == "1") != default {
                    found.insert(format!("{}{name}", if default { "!" } else { "" }));
                }
            }
            let expected: HashSet<_> = expected.split_whitespace().map(str::to_owned).collect();
            assert_eq!(found, expected, "{xml}");
        }
    }
    #[test]
    fn a_field_with_a_text_over_255_characters_says_so() {
        for (text, expected) in [
            ("z".repeat(255), false),
            ("z".repeat(256), true),
            ("界".repeat(255), false),
            ("界".repeat(256), true),
            ("z".repeat(5_000), true),
        ] {
            let all = [Value::Text(text), Value::Number(1.)];
            let all = all.map(|value| PivotItem::try_from(value).unwrap());
            let mut xml = String::new();
            items(&mut xml, "sharedItems", &all, None).unwrap();
            assert_eq!(xml.contains(r#" longText="1""#), expected);
        }
    }
}
