//! The definition of a report in the layout of Excel, ECMA-376 Part 1 §18.10.
use std::collections::{HashMap, HashSet};

use eoc_model::{
    CalculatedValue, PivotAxis, PivotField, PivotForm, PivotItem, PivotMeasure, PivotRegion,
    PivotReport, PivotSort, PivotTable,
};
use eoc_table::pivot::{AxisItem, Frame, ItemKind, Report, arrange_keys, repeated};

use super::notes::{Notes, carry, copy, prefixes};
use super::{dictionary::Fields, filters, name, pair};
use crate::sheet::number;
use crate::sheet::pivot::{child, children};
use crate::sheet::pivot::{extension, layout, limits, painted, show, show::Formats};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result};

/// The place of each key in the item list of its field.
type Places = Vec<HashMap<PivotItem, usize>>;

struct Writer<'a> {
    xml: String,
    pivot: &'a PivotTable,
    maps: &'a Fields<'a>,
    notes: Option<&'a Notes<'a, 'a>>,
    places: Places,
    formats: &'a Formats,
}

impl Writer<'_> {
    fn check(&self) -> Result<()> {
        if self.xml.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        Ok(())
    }

    fn put(&mut self, key: &str, value: &str) {
        self.xml.push_str(&format!(r#" {key}="{value}""#));
    }

    fn root(&mut self, class: Conformance, texts: &PivotReport, id: u32) -> Result<()> {
        let spec = &self.pivot.layout;
        self.xml.push_str(&format!(
            r#"<pivotTableDefinition xmlns="{}""#,
            class.sheet()
        ));
        if let Some(notes) = self.notes {
            prefixes(&mut self.xml, notes.table, &[])?;
        }
        self.put("name", &name(&spec.name)?);
        self.put("cacheId", &id.to_string());
        for (key, on) in [
            ("rowGrandTotals", spec.column_grand_totals),
            ("colGrandTotals", spec.row_grand_totals),
        ] {
            if !on {
                self.put(key, "0");
            }
        }
        if spec.page_wrap > 0 {
            self.put("pageWrap", &spec.page_wrap.to_string());
        }
        if spec.pages_across {
            self.put("pageOverThenDown", "1");
        }
        let stack = spec.stack();
        if let Some(stack) = stack {
            let (fields, rows) = match stack.axis {
                PivotAxis::Rows => (spec.rows.len(), true),
                _ => (spec.columns.len(), false),
            };
            if rows {
                self.put("dataOnRows", "1");
            }
            if (stack.position as usize) < fields {
                self.put("dataPosition", &stack.position.to_string());
            }
            if stack.form != PivotForm::Compact {
                self.put("compactData", "0");
            }
            if stack.form != PivotForm::Tabular {
                self.put("outlineData", "1");
            }
        }
        if let Some(text) = &spec.grand_total_caption {
            self.put("grandTotalCaption", &name(text)?);
        }
        for (key, text) in [
            ("rowHeaderCaption", &texts.rows),
            ("colHeaderCaption", &texts.columns),
        ] {
            // Without the attribute Excel supplies the word of its own language.
            let own = self.notes.is_none_or(|n| n.table.has_attribute(key));
            if let Some(text) = text.as_ref().filter(|_| own) {
                self.put(key, &name(text)?);
            }
        }
        if let Some(notes) = self.notes {
            let mut written = vec![
                "name",
                "cacheId",
                "rowGrandTotals",
                "colGrandTotals",
                "grandTotalCaption",
                "rowHeaderCaption",
                "colHeaderCaption",
                "dataOnRows",
                "dataPosition",
                "pageWrap",
                "pageOverThenDown",
            ];
            if stack.is_some() {
                written.extend(["compactData", "outlineData"]);
            }
            carry(&mut self.xml, notes.table, &written);
        } else {
            let caption = texts.values.as_ref().unwrap_or(&spec.values[0].caption);
            self.put("dataCaption", &name(caption)?);
            for (key, value) in [
                ("updatedVersion", "6"),
                ("minRefreshableVersion", "3"),
                ("createdVersion", "6"),
                ("indent", "0"),
            ] {
                self.put(key, value);
            }
            if spec.rows.iter().all(|f| f.form != PivotForm::Compact) {
                self.put("compact", "0");
                if stack.is_none() {
                    self.put("compactData", "0");
                }
            }
            if spec.rows.iter().any(|f| f.form != PivotForm::Tabular) {
                self.put("outline", "1");
                if stack.is_none() {
                    self.put("outlineData", "1");
                }
            }
        }
        self.xml.push('>');
        Ok(())
    }

    fn location(&mut self, texts: &PivotReport) -> Result<()> {
        let spec = &self.pivot.layout;
        let frame = Frame::new(spec, texts);
        let mut body = self.pivot.output;
        body.column_count = self.pivot.body_columns;
        body.first_row += frame.top;
        body.row_count = body
            .row_count
            .checked_sub(frame.top)
            .ok_or(Error::Unrepresentable)?;
        let beside = spec.values.len() > 1 && spec.stack().is_none();
        let bare = spec.columns.is_empty() && beside && !texts.values_row;
        self.xml.push_str(&format!(
            r#"<location ref="{}" firstHeaderRow="{}" firstDataRow="{}" firstDataCol="{}""#,
            pair(body),
            u8::from(!bare),
            frame.header_rows,
            frame.first_data_column()
        ));
        if !spec.pages.is_empty() {
            let (rows, columns) = spec.page_size();
            self.put("rowPageCount", &rows.to_string());
            self.put("colPageCount", &columns.to_string());
        }
        self.xml.push_str("/>");
        Ok(())
    }

    fn fields(&mut self) -> Result<()> {
        let spec = &self.pivot.layout;
        let names = self.pivot.cache.fields();
        let maps = self.maps;
        self.xml
            .push_str(&format!(r#"<pivotFields count="{}">"#, maps.slots.len()));
        for (slot, column) in maps.slots.iter().enumerate() {
            let source = column.source;
            let own = slot < maps.sources.len();
            let title = column.name.as_ref().unwrap_or(&names[source]);
            let old = self
                .notes
                .filter(|_| own || column.name.is_some())
                .and_then(|n| n.field(title))
                .map(|[view, _]| view);
            self.xml.push_str("<pivotField");
            let shown = column.field;
            if let Some(field) = shown {
                if !column.axis.is_empty() {
                    self.put("axis", column.axis);
                }
                if let Some(heading) = &field.heading {
                    self.put("name", &name(heading)?);
                }
                if let Some(caption) = &field.subtotal_caption {
                    self.put("subtotalCaption", &name(caption)?);
                }
                self.placement(field);
            }
            let added = |v: &PivotMeasure| maps.value(v.field).is_ok_and(|value| value == slot);
            if spec.values.iter().any(added) {
                self.put("dataField", "1");
            }
            let mut written = vec!["axis", "dataField"];
            if shown.is_some() {
                written.extend([
                    "name",
                    "subtotalCaption",
                    "defaultSubtotal",
                    "compact",
                    "outline",
                    "subtotalTop",
                    "sumSubtotal",
                    "countASubtotal",
                    "avgSubtotal",
                    "maxSubtotal",
                    "minSubtotal",
                    "productSubtotal",
                    "countSubtotal",
                    "stdDevSubtotal",
                    "stdDevPSubtotal",
                    "varSubtotal",
                    "varPSubtotal",
                    "sortType",
                    "showAll",
                    "multipleItemSelectionAllowed",
                    "includeNewItemsInFilter",
                    "measureFilter",
                    "numFmtId",
                ]);
            }
            match old {
                Some(old) => carry(&mut self.xml, old, &written),
                None if column.made.is_some() => {
                    for key in [
                        "dragToRow",
                        "dragToCol",
                        "dragToPage",
                        "showAll",
                        "defaultSubtotal",
                    ] {
                        self.put(key, "0");
                    }
                }
                None if shown.is_none() => self.put("showAll", "0"),
                None => {}
            }
            // One field in the compact form is enough for Excel to replace the names in the headings.
            if old.is_none() && shown.is_none() {
                for (key, off) in [
                    ("compact", PivotForm::Compact),
                    ("outline", PivotForm::Outline),
                ] {
                    let used = |f: &PivotField| f.form == PivotForm::Compact || f.form == off;
                    if !spec.rows.iter().any(used) {
                        self.put(key, "0");
                    }
                }
            }
            let Some(field) = shown else {
                self.xml.push('>');
                if let Some(old) = old {
                    copy(&mut self.xml, old, "extLst")?;
                }
                self.xml.push_str("</pivotField>");
                continue;
            };
            if let Some(code) = &field.format {
                self.put("numFmtId", &self.formats.id(code)?.to_string());
            }
            let measured = spec.limits.iter().any(|limit| {
                limit.rule.measure().is_some()
                    && maps.key(&limit.field).is_ok_and(|own| own == slot)
            });
            if measured {
                self.put("measureFilter", "1");
            }
            let single = spec.pages.contains(field) && one_page(field);
            if field.include.is_some() && !single {
                self.put("multipleItemSelectionAllowed", "1");
            }
            let keys = &maps.keys(slot).values;
            let mut order = vec![0; keys.len()];
            for (index, key) in keys.iter().enumerate() {
                order[self.places[slot][key]] = index;
            }
            let closed: HashSet<_> = field.closed.iter().collect();
            let shut = |on: bool| if on { r#" sd="0""# } else { "" };
            let totals = match field.totals.len() {
                0 => usize::from(field.subtotal),
                chosen => chosen,
            };
            let count = order.len() + totals;
            self.xml.push_str(&format!(r#"><items count="{count}">"#));
            for index in order {
                let hidden = if column.hidden.contains(&index) && !single {
                    r#" h="1""#
                } else {
                    ""
                };
                let shut = shut(closed.contains(&keys[index]));
                let caption = match field.caption(&keys[index]) {
                    Some(caption) => format!(r#" n="{}""#, name(caption)?),
                    None => String::new(),
                };
                self.xml
                    .push_str(&format!(r#"<item{caption}{hidden}{shut} x="{index}"/>"#));
            }
            if field.subtotal {
                // Excel marks the subtotal too when the whole field is closed.
                let shut = shut(!keys.is_empty() && keys.iter().all(|key| closed.contains(key)));
                if field.totals.is_empty() {
                    self.xml.push_str(&format!(r#"<item t="default"{shut}/>"#));
                }
                for (_, _, kind) in chosen(field) {
                    self.xml.push_str(&format!(r#"<item t="{kind}"{shut}/>"#));
                }
            }
            self.xml.push_str("</items>");
            if let Some(by) = &field.by {
                let mut line = Vec::new();
                for (key, item) in &by.line {
                    let slot = maps.key(key)?;
                    let place = self.places[slot].get(item).ok_or(Error::Unrepresentable)?;
                    line.push((slot, *place));
                }
                self.xml.push_str(&limits::scope(by, &line));
            }
            if field.repeat {
                let (uri, space) = (extension::FIELD, show::X14);
                self.xml.push_str(&format!(
                    r#"<extLst><ext uri="{uri}" xmlns:x14="{space}"><x14:pivotField fillDownLabels="1"/></ext></extLst>"#
                ));
            }
            self.xml.push_str("</pivotField>");
            self.check()?;
        }
        self.xml.push_str("</pivotFields>");
        Ok(())
    }

    fn placement(&mut self, field: &PivotField) {
        for (key, on) in [
            ("defaultSubtotal", field.subtotal),
            ("compact", field.form == PivotForm::Compact),
            ("outline", field.form != PivotForm::Tabular),
            ("subtotalTop", field.subtotal_top),
            ("showAll", false),
        ] {
            if !on {
                self.put(key, "0");
            }
        }
        for (_, name, _) in chosen(field) {
            self.put(name, "1");
        }
        match field.sort {
            PivotSort::Manual => {}
            PivotSort::Ascending => self.put("sortType", "ascending"),
            PivotSort::Descending => self.put("sortType", "descending"),
        }
    }

    fn axis(&mut self, axis: &str, fields: &[PivotField], items: &[AxisItem]) -> Result<()> {
        let spec = &self.pivot.layout;
        let stack = spec.stack();
        let measures = if axis == "col" && stack.is_none() {
            spec.values.len()
        } else {
            1
        };
        let several = measures > 1;
        // None stands for the values.
        let mut fields: Vec<_> = fields.iter().map(Some).collect();
        if let Some(stack) = stack.filter(|own| (own.axis == PivotAxis::Rows) == (axis == "row")) {
            fields.insert(stack.position as usize, None);
        }
        let fields = &fields[..];
        let count = fields.len() + usize::from(several);
        if count > 0 {
            self.xml
                .push_str(&format!(r#"<{axis}Fields count="{count}">"#));
            for field in fields {
                match field {
                    Some(field) => {
                        let slot = self.maps.find(field)?;
                        self.xml.push_str(&format!(r#"<field x="{slot}"/>"#));
                    }
                    None => self.xml.push_str(r#"<field x="-2"/>"#),
                }
            }
            if several {
                self.xml.push_str(r#"<field x="-2"/>"#);
            }
            self.xml.push_str(&format!("</{axis}Fields>"));
        }
        self.xml.push_str(&format!(
            r#"<{axis}Items count="{}">"#,
            items.len() * measures
        ));
        for (index, item) in items.iter().enumerate() {
            let before = index.checked_sub(1).map(|before| items[before].kind);
            let shared = match (item.kind, before) {
                (ItemKind::Across, Some(ItemKind::Across)) => fields.len() - 1,
                (ItemKind::Across, _) => 0,
                _ => repeated(items, index),
            };
            for measure in 0..measures {
                self.line(fields, item, shared, several.then_some(measure))?;
            }
            self.check()?;
        }
        self.xml.push_str(&format!("</{axis}Items>"));
        Ok(())
    }

    fn line(
        &mut self,
        fields: &[Option<&PivotField>],
        item: &AxisItem,
        shared: usize,
        measure: Option<usize>,
    ) -> Result<()> {
        let values = &self.pivot.layout.values;
        let caption = |key: &PivotItem| {
            let mut all = values.iter();
            all.position(|value| key.value() == CalculatedValue::Text(value.caption.clone()))
        };
        let place = fields.iter().position(Option::is_none);
        let stacked = match (item.value, place.and_then(|place| item.path.get(place))) {
            (Some(value), _) => Some(value as usize),
            (None, Some(key)) => Some(caption(key).ok_or(Error::Unrepresentable)?),
            (None, None) => None,
        };
        let data = matches!(item.kind, ItemKind::Detail | ItemKind::Heading);
        let first = measure.is_none_or(|n| n == 0);
        let shared = if data && !first {
            item.path.len()
        } else {
            shared
        };
        self.xml.push_str("<i");
        match item.kind {
            ItemKind::Detail | ItemKind::Heading => {}
            ItemKind::Subtotal | ItemKind::Across => {
                let mut known = layout::SUBTOTALS.iter();
                let kind = item
                    .function
                    .and_then(|own| known.find(|(f, ..)| *f == own));
                self.put("t", kind.map_or("default", |(.., kind)| kind));
            }
            ItemKind::GrandTotal => self.put("t", "grand"),
        }
        if shared > 0 {
            self.put("r", &shared.to_string());
        }
        if let Some(value) = measure.or(stacked).filter(|value| *value > 0) {
            self.put("i", &value.to_string());
        }
        let mut members = Vec::new();
        if let (ItemKind::Across, Some(key), Some(Some(field))) =
            (item.kind, item.path.first(), fields.last())
        {
            members.resize(fields.len() - 1 - shared, layout::EVERY as usize);
            let place = self.places[self.maps.find(field)?].get(key);
            members.push(*place.ok_or(Error::Unrepresentable)?);
        } else {
            for (field, key) in fields.iter().zip(&item.path).skip(shared) {
                let place = match field {
                    Some(field) => self.places[self.maps.find(field)?].get(key).copied(),
                    None => stacked,
                };
                members.push(place.ok_or(Error::Unrepresentable)?);
            }
        }
        if data {
            members.extend(measure);
        } else if item.path.is_empty() {
            members.push(0);
        }
        if members.is_empty() {
            self.xml.push_str("/>");
            return Ok(());
        }
        self.xml.push('>');
        for place in members {
            if place == 0 {
                self.xml.push_str("<x/>");
            } else {
                self.xml.push_str(&format!(r#"<x v="{place}"/>"#));
            }
        }
        self.xml.push_str("</i>");
        Ok(())
    }

    fn pages(&mut self) -> Result<()> {
        let pages = &self.pivot.layout.pages;
        if pages.is_empty() {
            return Ok(());
        }
        self.xml
            .push_str(&format!(r#"<pageFields count="{}">"#, pages.len()));
        for page in pages {
            let slot = self.maps.find(page)?;
            let column = &self.maps.slots[slot];
            self.xml.push_str(&format!(r#"<pageField fld="{slot}""#));
            if one_page(page) {
                let keys = self.maps.keys(slot);
                let index = (0..keys.values.len())
                    .find(|i| !column.hidden.contains(i))
                    .ok_or(Error::Unrepresentable)?;
                let place = self.places[slot][&keys.values[index]];
                self.put("item", &place.to_string());
            }
            self.xml.push_str(r#" hier="-1"/>"#);
        }
        self.xml.push_str("</pageFields>");
        Ok(())
    }

    /// The looks given by hand. The file keeps them, and only the numbers of fields and items change.
    fn painted(&mut self) -> Result<()> {
        let painted = &self.pivot.layout.painted;
        if painted.is_empty() {
            return Ok(());
        }
        let list = match self.notes {
            Some(notes) => child(notes.table, "formats")?,
            None => None,
        };
        let list = list.ok_or(Error::Unrepresentable)?;
        self.xml
            .push_str(&format!(r#"<formats count="{}">"#, painted.len()));
        for paint in painted {
            let format = children(list, "format").nth(paint.place as usize);
            let format = format.ok_or(Error::Unrepresentable)?;
            let area = child(format, "pivotArea")?.ok_or(Error::InvalidXml)?;
            self.xml.push_str("<format");
            carry(&mut self.xml, format, &[]);
            self.xml.push_str("><pivotArea");
            carry(&mut self.xml, area, &["field"]);
            if let PivotRegion::Button(key) = &paint.region {
                let slot = self.maps.key(key)?;
                self.put("field", &slot.to_string());
            }
            let count = paint.picks.len() + usize::from(!paint.measures.is_empty());
            if count == 0 {
                self.xml.push_str("/></format>");
                continue;
            }
            self.xml
                .push_str(&format!(r#"><references count="{count}">"#));
            let mut picks = paint.picks.iter();
            let stored = child(area, "references")?.ok_or(Error::InvalidXml)?;
            for reference in children(stored, "reference") {
                let values = reference.attribute("field").map(number).transpose()?;
                let (slot, places) = if values == Some(painted::VALUES) {
                    let places = paint.measures.iter().map(|place| *place as usize);
                    (painted::VALUES as usize, places.collect())
                } else {
                    let (key, items) = picks.next().ok_or(Error::Unrepresentable)?;
                    let slot = self.maps.key(key)?;
                    let place = |item| self.places[slot].get(item).copied();
                    let places: Option<Vec<_>> = items.iter().map(place).collect();
                    (slot, places.ok_or(Error::Unrepresentable)?)
                };
                let count = places.len();
                self.xml
                    .push_str(&format!(r#"<reference field="{slot}" count="{count}""#));
                carry(&mut self.xml, reference, &["field", "count"]);
                self.xml.push('>');
                for place in places {
                    self.xml.push_str(&format!(r#"<x v="{place}"/>"#));
                }
                self.xml.push_str("</reference>");
            }
            self.xml.push_str("</references></pivotArea></format>");
        }
        self.xml.push_str("</formats>");
        Ok(())
    }

    fn values(&mut self) -> Result<()> {
        let spec = &self.pivot.layout;
        let notes = self
            .notes
            .filter(|n| n.same_fields(self.pivot.cache.fields()));
        let old = match notes {
            Some(notes) => super::super::child(notes.table, "dataFields")?,
            None => None,
        };
        self.xml
            .push_str(&format!(r#"<dataFields count="{}">"#, spec.values.len()));
        for value in &spec.values {
            let caption = name(&value.caption)?;
            self.xml.push_str("<dataField");
            self.put("name", &caption);
            let field = self.maps.value(value.field)?.to_string();
            self.put("fld", &field);
            let function = layout::name(value.function);
            if function != "sum" {
                self.put("subtotal", function);
            }
            let mut written = vec!["name", "fld", "subtotal", "showDataAs", "numFmtId"];
            let mut later = None;
            if let Some(show) = &value.show {
                let (kind, extended, field, base) = show::parts(show);
                if extended {
                    later = Some(kind);
                } else {
                    self.put("showDataAs", kind);
                }
                let field = field.map(|key| self.maps.key(key)).transpose()?;
                let places = &self.places[field.unwrap_or(0)];
                let item = show::line(base, |item| places.get(item).copied())?;
                self.put("baseField", &field.unwrap_or(0).to_string());
                self.put("baseItem", &item.to_string());
                written.extend(["baseField", "baseItem"]);
            }
            if let Some(code) = &value.format {
                self.put("numFmtId", &self.formats.id(code)?.to_string());
            }
            let mut stored = old
                .into_iter()
                .flat_map(|list| super::super::children(list, "dataField"));
            if let Some(node) = stored.find(|n| {
                n.attribute("name") == Some(value.caption.as_str())
                    && n.attribute("fld") == Some(field.as_str())
            }) {
                carry(&mut self.xml, node, &written);
            }
            if let Some(kind) = later {
                let (uri, space) = (show::LATER, show::X14);
                self.xml.push_str(&format!(
                    r#"><extLst><ext uri="{uri}" xmlns:x14="{space}"><x14:dataField pivotShowAs="{kind}"/></ext></extLst></dataField>"#
                ));
            } else {
                self.xml.push_str("/>");
            }
        }
        self.xml.push_str("</dataFields>");
        Ok(())
    }
}

fn chosen(
    field: &PivotField,
) -> impl Iterator<Item = (eoc_model::PivotFunction, &'static str, &'static str)> + '_ {
    let all = layout::SUBTOTALS.into_iter();
    all.filter(|(function, ..)| field.totals.contains(function))
}

// Excel names the one selected item of a filter instead of hiding the others.
fn one_page(field: &PivotField) -> bool {
    (field.group.is_none() || field.labelled())
        && field.include.as_ref().is_some_and(|items| items.len() == 1)
}

pub(super) fn definition<'a>(
    class: Conformance,
    pivot: &'a PivotTable,
    report: &Report,
    maps: &'a Fields<'a>,
    id: u32,
    notes: Option<&'a Notes<'a, 'a>>,
    formats: &'a Formats,
) -> Result<String> {
    let spec = &pivot.layout;
    let texts = spec.report.as_ref().ok_or(Error::Unrepresentable)?;
    let mut places = Vec::new();
    for (slot, column) in maps.slots.iter().enumerate() {
        let mut keys = column
            .field
            .map_or_else(Vec::new, |_| maps.keys(slot).values.clone());
        if let Some(field) = column.field {
            arrange_keys(field, &mut keys);
        }
        places.push(keys.into_iter().zip(0..).collect());
    }
    let mut writer = Writer {
        xml: String::new(),
        pivot,
        maps,
        notes,
        places,
        formats,
    };
    writer.root(class, texts, id)?;
    writer.location(texts)?;
    writer.fields()?;
    writer.axis("row", &spec.rows, &report.rows)?;
    writer.axis("col", &spec.columns, &report.columns)?;
    writer.pages()?;
    writer.values()?;
    writer.painted()?;
    let mut xml = writer.xml;
    let styled = match notes {
        Some(notes) => {
            copy(&mut xml, notes.table, "chartFormats")?;
            copy(&mut xml, notes.table, "pivotTableStyleInfo")?;
            true
        }
        None => false,
    };
    if !styled {
        xml.push_str(r#"<pivotTableStyleInfo name="PivotStyleLight16" showRowHeaders="1" showColHeaders="1" showRowStripes="0" showColStripes="0"/>"#);
    }
    filters::write(&mut xml, pivot, maps, notes)?;
    let bare = spec.columns.is_empty() && spec.values.len() > 1 && spec.stack().is_none();
    if let Some(notes) = notes {
        copy(&mut xml, notes.table, "extLst")?;
    } else if bare && !texts.values_row {
        let (uri, space) = (extension::TABLE, show::X14);
        xml.push_str(&format!(
            r#"<extLst><ext uri="{uri}" xmlns:x14="{space}"><x14:pivotTableDefinition hideValuesRow="1"/></ext></extLst>"#
        ));
    }
    xml.push_str("</pivotTableDefinition>");
    Ok(xml)
}
