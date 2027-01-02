//! The definition of a report in the layout of Excel, ECMA-376 Part 1 §18.10.
use std::collections::{HashMap, HashSet};

use eoc_model::{
    PivotField, PivotForm, PivotItem, PivotRegion, PivotReport, PivotSort, PivotTable,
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
                    "measureFilter",
                    "numFmtId",
                ]);
            }
            match old {
                Some(old) => carry(&mut self.xml, old, &written),
                None if shown.is_none() => self.put("showAll", "0"),
                None => {}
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
            let count = order.len() + usize::from(field.subtotal);
            self.xml.push_str(&format!(r#"><items count="{count}">"#));
            for index in order {
                let hidden = if column.hidden.contains(&index) && !single {
                    r#" h="1""#
                } else {
                    ""
                };
                let shut = shut(closed.contains(&keys[index]));
                self.xml
                    .push_str(&format!(r#"<item{hidden}{shut} x="{index}"/>"#));
            }
            if field.subtotal {
                // Excel marks the subtotal too when the whole field is closed.
                let shut = shut(!keys.is_empty() && keys.iter().all(|key| closed.contains(key)));
                self.xml.push_str(&format!(r#"<item t="default"{shut}/>"#));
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
                let slot = self.maps.find(field)?;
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
            let place = self.places[self.maps.find(field)?].get(key);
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
            self.put("fld", &value.field.to_string());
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
                    && n.attribute("fld") == Some(value.field.to_string().as_str())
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
    if let Some(notes) = notes {
        copy(&mut xml, notes.table, "extLst")?;
    }
    xml.push_str("</pivotTableDefinition>");
    Ok(xml)
}
