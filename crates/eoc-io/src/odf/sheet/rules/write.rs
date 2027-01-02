use super::*;
use crate::xml::Edits;
use std::collections::BTreeSet;

#[derive(Default)]
pub(in crate::odf::sheet) struct Bindings {
    spans: Vec<(Range<u32>, Binding)>,
    events: BTreeMap<u32, Vec<usize>>,
    active: BTreeSet<usize>,
    values: BTreeMap<u32, Value>,
}

enum Binding {
    Validation(Option<String>),
    Map(Option<(u32, bool, String)>),
}

#[derive(Default)]
struct Value {
    validation: Option<Option<String>>,
    maps: Option<String>,
}

impl Bindings {
    fn add(&mut self, range: CellRange, binding: Binding) {
        let index = self.spans.len();
        self.spans.push((
            range.first_column..range.first_column + range.column_count,
            binding,
        ));
        for row in [range.first_row, range.first_row + range.row_count] {
            self.events.entry(row).or_default().push(index);
        }
    }

    pub(in crate::odf::sheet) fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }
    pub(in crate::odf::sheet) fn rows(&self) -> impl Iterator<Item = u32> + '_ {
        self.events.keys().copied()
    }
    pub(in crate::odf::sheet) fn width(&self) -> u32 {
        self.spans
            .iter()
            .map(|(c, _)| c.end)
            .max()
            .unwrap_or_default()
    }

    pub(in crate::odf::sheet) fn activate(
        &mut self,
        row: u32,
        remaining: &mut usize,
    ) -> Result<impl Iterator<Item = u32> + '_> {
        if let Some(events) = self.events.remove(&row) {
            for i in events {
                if !self.active.remove(&i) {
                    self.active.insert(i);
                }
            }
            *remaining = remaining
                .checked_sub(self.active.len())
                .ok_or(Error::Limit)?;
            let mut edges = BTreeMap::<u32, Vec<usize>>::new();
            for &i in &self.active {
                let cols = &self.spans[i].0;
                for col in [cols.start, cols.end] {
                    edges.entry(col).or_default().push(i);
                }
            }
            let mut active = BTreeSet::new();
            self.values.clear();
            for (col, indices) in edges {
                for i in indices {
                    if !active.remove(&i) {
                        active.insert(i);
                    }
                }
                *remaining = remaining.checked_sub(active.len()).ok_or(Error::Limit)?;
                let mut value = Value::default();
                let mut maps = BTreeMap::new();
                for &i in &active {
                    match &self.spans[i].1 {
                        Binding::Validation(name) => {
                            if value.validation.as_ref().is_some_and(Option::is_some)
                                && name.is_some()
                            {
                                return Err(Error::Unrepresentable);
                            }
                            if value.validation.is_none() || name.is_some() {
                                value.validation = Some(name.clone());
                            }
                        }
                        Binding::Map(map) => {
                            value.maps.get_or_insert_with(String::new);
                            if let Some((priority, stop, xml)) = map
                                && maps.insert(priority, (*stop, xml)).is_some()
                            {
                                return Err(Error::Unrepresentable);
                            }
                        }
                    }
                }
                if let Some(xml) = value.maps.as_mut() {
                    let mut allowed = true;
                    for (stop, part) in maps.into_values() {
                        if !allowed {
                            return Err(Error::Unrepresentable);
                        }
                        *remaining = remaining
                            .checked_sub(part.len().div_ceil(size_of::<(u32, u32)>()))
                            .ok_or(Error::Limit)?;
                        append(xml, part)?;
                        allowed = stop;
                    }
                }
                self.values.insert(col, value);
            }
        }
        Ok(self.values.keys().copied())
    }

    pub(in crate::odf::sheet) fn validation(&self, at: u32) -> Option<Option<&str>> {
        self.values
            .range(..=at)
            .next_back()?
            .1
            .validation
            .as_ref()
            .map(Option::as_deref)
    }

    pub(in crate::odf::sheet) fn maps(&self, at: u32) -> Option<&str> {
        self.values.range(..=at).next_back()?.1.maps.as_deref()
    }
}

pub(in crate::odf::sheet) struct Writer<'a, 'i> {
    body: Node<'a, 'i>,
    catalog: &'a Catalog<'a, 'i>,
    names: BTreeSet<&'a str>,
    next: u32,
    changed: BTreeSet<usize>,
    xml: String,
    styles: conditional::Styles,
}

impl<'a, 'i> Writer<'a, 'i> {
    pub(in crate::odf::sheet) fn new(
        body: Node<'a, 'i>,
        catalog: &'a Catalog<'a, 'i>,
    ) -> Result<Self> {
        let names = definitions(body)?
            .into_iter()
            .flat_map(|group| group.children())
            .filter_map(|n| n.attribute((TABLE, "name")))
            .collect();
        Ok(Self {
            body,
            catalog,
            names,
            next: 0,
            changed: BTreeSet::new(),
            xml: String::new(),
            styles: conditional::Styles::default(),
        })
    }

    pub(in crate::odf::sheet) fn sheet(
        &mut self,
        node: Node<'_, '_>,
        old: &[SheetRule],
        model: &Model,
        id: ObjectId,
    ) -> Result<Bindings> {
        let mut result = Bindings::default();
        let sheet = table(model, id)?;
        if !sheet.annotations().sparklines.is_empty() {
            return Err(Error::Unrepresentable);
        }
        let new = &sheet.annotations().rules;
        for kind in [RuleKind::Validation, RuleKind::ConditionalFormat] {
            let same = |r: &&SheetRule| r.kind == kind && !scales::scale(r);
            if old.iter().filter(same).eq(new.iter().filter(same)) {
                continue;
            }
            if kind == RuleKind::Validation {
                self.changed.insert(node.range().start);
            }
            for rule in old.iter().filter(same) {
                if rule.settings.is_fixed() {
                    return Err(Error::Unrepresentable);
                }
                result.add(
                    rule.range,
                    match kind {
                        RuleKind::Validation => Binding::Validation(None),
                        RuleKind::ConditionalFormat => Binding::Map(None),
                    },
                );
            }
            for rule in new.iter().filter(same) {
                let binding = match &rule.settings {
                    RuleSettings::Validation(_) => {
                        let name = loop {
                            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
                            let name = format!("ecv{}", self.next);
                            if !self.names.contains(name.as_str()) {
                                break name;
                            }
                        };
                        append(&mut self.xml, &validation::write(rule, model, &name)?)?;
                        Binding::Validation(Some(name))
                    }
                    RuleSettings::Conditional(settings) => {
                        let xml = self.styles.map(rule, model, self.catalog)?;
                        Binding::Map(Some((settings.priority, settings.stop_if_true, xml)))
                    }
                    RuleSettings::Preserved { .. } | RuleSettings::Drawn(_) => {
                        return Err(Error::Unrepresentable);
                    }
                };
                result.add(rule.range, binding);
            }
        }
        Ok(result)
    }

    pub(in crate::odf::sheet) fn save(self, edits: &mut Edits) -> Result<conditional::Styles> {
        if self.changed.is_empty() {
            return Ok(self.styles);
        }
        if let Some(group) = definitions(self.body)? {
            let mut removed = BTreeSet::new();
            let mut kept = BTreeSet::new();
            for tab in self
                .body
                .children()
                .filter(|n| n.has_tag_name((TABLE, "table")))
            {
                let changed = self.changed.contains(&tab.range().start);
                for cell in tab
                    .descendants()
                    .filter(|n| n.has_attribute((TABLE, VALIDATION)))
                {
                    let name = cell
                        .attribute((TABLE, VALIDATION))
                        .ok_or(Error::InvalidPackage)?;
                    if changed
                        && cell.ancestors().find(|n| n.has_tag_name((TABLE, "table"))) == Some(tab)
                    {
                        removed.insert(name);
                    } else {
                        kept.insert(name);
                    }
                }
            }
            let mut empty = self.xml.is_empty();
            for tag in group.children().filter(Node::is_element) {
                if tag.has_tag_name((TABLE, "content-validation"))
                    && tag
                        .attribute((TABLE, "name"))
                        .is_some_and(|n| removed.contains(n) && !kept.contains(n))
                {
                    continue;
                }
                empty = false;
            }
            if empty
                && group.attributes().len() == 0
                && group.children().all(|c| {
                    c.is_element() || c.is_text() && c.text().is_none_or(|s| s.trim().is_empty())
                })
            {
                edits.replace(group.range(), String::new());
            } else {
                for tag in group
                    .children()
                    .filter(|n| n.has_tag_name((TABLE, "content-validation")))
                {
                    if tag
                        .attribute((TABLE, "name"))
                        .is_some_and(|n| removed.contains(n) && !kept.contains(n))
                    {
                        edits.replace(tag.range(), String::new());
                    }
                }
                if !self.xml.is_empty() {
                    edits.append(group, self.xml)?;
                }
            }
        } else if !self.xml.is_empty() {
            let at = self
                .body
                .children()
                .find(|n| n.has_tag_name((TABLE, "table")))
                .ok_or(Error::InvalidPackage)?
                .range()
                .start;
            edits.replace(at..at,format!(r#"<table:content-validations xmlns:table="{TABLE}">{}</table:content-validations>"#,self.xml));
        }
        Ok(self.styles)
    }
}
