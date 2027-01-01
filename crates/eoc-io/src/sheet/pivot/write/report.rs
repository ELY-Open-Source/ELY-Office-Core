//! The definition of a report in the layout of Excel, ECMA-376 Part 1 §18.10.
use std::collections::HashMap;

use eoc_model::{PivotField, PivotForm, PivotItem, PivotReport, PivotSort, PivotTable};
use eoc_table::pivot::{AxisItem, Frame, ItemKind, Report, arrange_keys, repeated};

use super::notes::{Notes, carry, copy, prefixes};
use super::{dictionary::Fields, filters, name, pair};
use crate::sheet::pivot::layout;
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result};

/// The place of each key in the item list of its field.
type Places = Vec<HashMap<PivotItem, usize>>;

struct Writer<'a> {
    xml: String,
    pivot: &'a PivotTable,
    maps: &'a Fields<'a>,
    notes: Option<&'a Notes<'a, 'a>>,
    places: Places,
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
            let written = [
                "name",
                "cacheId",
                "rowGrandTotals",
                "colGrandTotals",
                "grandTotalCaption",
                "rowHeaderCaption",
                "colHeaderCaption",
            ];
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
                self.put("compactData", "0");
            }
            if spec.rows.iter().any(|f| f.form != PivotForm::Tabular) {
                self.put("outline", "1");
                self.put("outlineData", "1");
            }
        }
        self.xml.push('>');
        Ok(())
    }

    fn location(&mut self, texts: &PivotReport) -> Result<()> {
        let spec = &self.pivot.layout;
        let frame = Frame::new(spec, texts);
        let mut body = self.pivot.output;
        body.first_row += frame.top;
        body.row_count = body
            .row_count
            .checked_sub(frame.top)
            .ok_or(Error::Unrepresentable)?;
        let bare = spec.columns.is_empty() && spec.values.len() > 1 && !texts.values_row;
        self.xml.push_str(&format!(
            r#"<location ref="{}" firstHeaderRow="{}" firstDataRow="{}" firstDataCol="{}""#,
            pair(body),
            u8::from(!bare),
            frame.header_rows,
            frame.first_data_column()
        ));
        if !spec.pages.is_empty() {
            self.put("rowPageCount", &spec.pages.len().to_string());
            self.put("colPageCount", "1");
        }
        self.xml.push_str("/>");
        Ok(())
    }

    fn fields(&mut self) -> Result<()> {
        let spec = &self.pivot.layout;
        let names = self.pivot.cache.fields();
        let maps = self.maps;
        self.xml
            .push_str(&format!(r#"<pivotFields count="{}">"#, maps.source.len()));
        for (index, &source) in maps.source.iter().enumerate() {
            let column = &maps.columns[source];
            let own = index == source;
            let old = self
                .notes
                .filter(|_| own)
                .and_then(|n| n.field(&names[source]))
                .map(|[view, _]| view);
            self.xml.push_str("<pivotField");
            let shown = column.field.filter(|_| index == column.slot);
            if let Some(field) = shown {
                if !column.axis.is_empty() {
                    self.put("axis", column.axis);
                }
                self.placement(field);
            }
            if own && spec.values.iter().any(|v| v.field as usize == source) {
                self.put("dataField", "1");
            }
            let mut written = vec!["axis", "dataField"];
            if shown.is_some() {
                written.extend([
                    "defaultSubtotal",
                    "compact",
                    "outline",
                    "subtotalTop",
                    "sortType",
                    "showAll",
                    "multipleItemSelectionAllowed",
                    "includeNewItemsInFilter",
                ]);
            }
            match old {
                Some(old) => carry(&mut self.xml, old, &written),
                None if shown.is_none() => self.put("showAll", "0"),
                None => {}
            }
            let Some(field) = shown else {
                self.xml.push_str("/>");
                continue;
            };
            let single = spec.pages.contains(field) && one_page(field);
            if field.include.is_some() && !single {
                self.put("multipleItemSelectionAllowed", "1");
            }
            let mut order = vec![0; column.keys().values.len()];
            for (index, key) in column.keys().values.iter().enumerate() {
                order[self.places[source][key]] = index;
            }
            let count = order.len() + usize::from(field.subtotal);
            self.xml.push_str(&format!(r#"><items count="{count}">"#));
            for index in order {
                let hidden = if column.hidden.contains(&index) && !single {
                    r#" h="1""#
                } else {
                    ""
                };
                self.xml
                    .push_str(&format!(r#"<item{hidden} x="{index}"/>"#));
            }
            if field.subtotal {
                self.xml.push_str(r#"<item t="default"/>"#);
            }
            self.xml.push_str("</items></pivotField>");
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
        match field.sort {
            PivotSort::Manual => {}
            PivotSort::Ascending => self.put("sortType", "ascending"),
            PivotSort::Descending => self.put("sortType", "descending"),
        }
    }

    fn axis(&mut self, axis: &str, fields: &[PivotField], items: &[AxisItem]) -> Result<()> {
        let measures = if axis == "col" {
            self.pivot.layout.values.len()
        } else {
            1
        };
        let several = measures > 1;
        let count = fields.len() + usize::from(several);
        if count > 0 {
            self.xml
                .push_str(&format!(r#"<{axis}Fields count="{count}">"#));
            for field in fields {
                let slot = self.maps.columns[field.field as usize].slot;
                self.xml.push_str(&format!(r#"<field x="{slot}"/>"#));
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
            let shared = repeated(items, index);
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
        fields: &[PivotField],
        item: &AxisItem,
        shared: usize,
        measure: Option<usize>,
    ) -> Result<()> {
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
            ItemKind::Subtotal => self.put("t", "default"),
            ItemKind::GrandTotal => self.put("t", "grand"),
        }
        if shared > 0 {
            self.put("r", &shared.to_string());
        }
        if !first {
            self.put("i", &measure.unwrap_or(0).to_string());
        }
        let mut members = Vec::new();
        for (field, key) in fields.iter().zip(&item.path).skip(shared) {
            let place = self.places[field.field as usize].get(key);
            members.push(*place.ok_or(Error::Unrepresentable)?);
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
            let source = page.field as usize;
            let column = &self.maps.columns[source];
            self.xml
                .push_str(&format!(r#"<pageField fld="{}""#, column.slot));
            if one_page(page) {
                let keys = column.keys();
                let index = (0..keys.values.len())
                    .find(|i| !column.hidden.contains(i))
                    .ok_or(Error::Unrepresentable)?;
                let place = self.places[source][&keys.values[index]];
                self.put("item", &place.to_string());
            }
            self.xml.push_str(r#" hier="-1"/>"#);
        }
        self.xml.push_str("</pageFields>");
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
            self.put("fld", &value.field.to_string());
            let function = layout::name(value.function);
            if function != "sum" {
                self.put("subtotal", function);
            }
            let mut stored = old
                .into_iter()
                .flat_map(|list| super::super::children(list, "dataField"));
            if let Some(node) = stored.find(|n| {
                n.attribute("name") == Some(value.caption.as_str())
                    && n.attribute("fld") == Some(value.field.to_string().as_str())
            }) {
                carry(&mut self.xml, node, &["name", "fld", "subtotal"]);
            }
            self.xml.push_str("/>");
        }
        self.xml.push_str("</dataFields>");
        Ok(())
    }
}

// Excel names the one selected item of a filter instead of hiding the others.
fn one_page(field: &PivotField) -> bool {
    field.group.is_none() && field.include.as_ref().is_some_and(|items| items.len() == 1)
}

pub(super) fn definition<'a>(
    class: Conformance,
    pivot: &'a PivotTable,
    report: &Report,
    maps: &'a Fields<'a>,
    id: u32,
    notes: Option<&'a Notes<'a, 'a>>,
) -> Result<String> {
    let spec = &pivot.layout;
    let texts = spec.report.as_ref().ok_or(Error::Unrepresentable)?;
    let mut places = Vec::new();
    for column in &maps.columns {
        let mut keys = column
            .field
            .map_or_else(Vec::new, |_| column.keys().values.clone());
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
    };
    writer.root(class, texts, id)?;
    writer.location(texts)?;
    writer.fields()?;
    writer.axis("row", &spec.rows, &report.rows)?;
    writer.axis("col", &spec.columns, &report.columns)?;
    writer.pages()?;
    writer.values()?;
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
    if let Some(notes) = notes {
        copy(&mut xml, notes.table, "extLst")?;
    }
    xml.push_str("</pivotTableDefinition>");
    Ok(xml)
}
