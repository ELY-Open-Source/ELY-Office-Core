use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Alignment, Format, ListLevel, ListSuffix, Marker, NumberFormat, Numbering};
use roxmltree::Node;

use super::{Catalog, Key, charge};
use crate::opc::{Opc, attach_word_xml};
use crate::word::flow::paragraph::namespace;
use crate::word::properties::{read_format, render_format};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Parts, Result};

fn attribute(value: &str) -> Result<String> {
    Ok(xml::escape(value)?
        .replace('\n', "&#10;")
        .replace('\t', "&#9;"))
}

fn render_level(index: usize, level: &ListLevel, style: Option<&str>, w: &str) -> Result<String> {
    let marker = match level.marker {
        Marker::Bullet => "bullet",
        Marker::Number(NumberFormat::Decimal) => "decimal",
        Marker::Number(NumberFormat::UpperRoman) => "upperRoman",
        Marker::Number(NumberFormat::LowerRoman) => "lowerRoman",
        Marker::Number(NumberFormat::UpperLetter) => "upperLetter",
        Marker::Number(NumberFormat::LowerLetter) => "lowerLetter",
    };
    let suffix = match level.suffix {
        ListSuffix::Tab => "tab",
        ListSuffix::Space => "space",
        ListSuffix::Nothing => "nothing",
    };
    let mut out = format!(
        r#"<w:lvl w:ilvl="{index}"><w:start w:val="{}"/><w:numFmt w:val="{marker}"/>"#,
        level.start
    );
    if let Some(parent) = level.restart_after {
        out.push_str(&format!(r#"<w:lvlRestart w:val="{parent}"/>"#));
    }
    if let Some(name) = style {
        out.push_str(&format!(r#"<w:pStyle w:val="{}"/>"#, attribute(name)?));
    }
    let first = if level.first_line < 0 {
        "hanging"
    } else {
        "firstLine"
    };
    let pattern = attribute(&level.pattern)?;
    out.push_str(&format!(
        r#"<w:suff w:val="{suffix}"/><w:lvlText w:val="{pattern}"/>"#
    ));
    if let Some(alignment) = level.alignment {
        let name = match alignment {
            Alignment::Start if w == Conformance::Transitional.word() => "left",
            Alignment::End if w == Conformance::Transitional.word() => "right",
            Alignment::Start => "start",
            Alignment::Center => "center",
            Alignment::End => "end",
            _ => return Err(Error::Unrepresentable),
        };
        out.push_str(&format!(r#"<w:lvlJc w:val="{name}"/>"#));
    }
    out.push_str("<w:pPr>");
    if let Some(tab) = level.tab {
        out.push_str(&format!(
            r#"<w:tabs><w:tab w:val="num" w:pos="{tab}"/></w:tabs>"#
        ));
    }
    out.push_str(&format!(
        r#"<w:ind w:start="{}" w:{first}="{}"/></w:pPr>"#,
        level.indent,
        level.first_line.unsigned_abs()
    ));
    if level.format != Format::default() {
        let blank = format!(r#"<w:rPr xmlns:w="{w}"/>"#);
        let context = xml::parse(&blank)?;
        let format = render_format(context.root_element(), w, &level.format)?;
        let fragment = format!(r#"<w:rPr xmlns:w="{w}">{format}</w:rPr>"#);
        if read_format(xml::parse(&fragment)?.root_element(), w)? != level.format {
            return Err(Error::Unrepresentable);
        }
        out.push_str(&fragment);
    }
    out.push_str("</w:lvl>");
    Ok(out)
}

struct Ids {
    next: u32,
    occupied: BTreeSet<u32>,
}

impl Ids {
    fn reserve<'a>(occupied: impl Iterator<Item = &'a u32>) -> Self {
        Self {
            next: 1,
            occupied: occupied.copied().collect(),
        }
    }

    fn allocate(&mut self) -> Result<u32> {
        while self.occupied.contains(&self.next) {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
        }
        let id = self.next;
        self.next = id.checked_add(1).ok_or(Error::Limit)?;
        Ok(id)
    }
}

#[derive(Default)]
struct Series {
    base: Option<u32>,
    current: Option<u32>,
    label: Option<String>,
}

type Identity<'m> = (&'m str, &'m [ListLevel]);

pub(in crate::word::flow) struct Writer<'m, 'a, 'i> {
    root: Option<Node<'a, 'i>>,
    w: &'static str,
    declaration: String,
    templates: String,
    instances: String,
    abstract_ids: Ids,
    num_ids: Ids,
    claimed: BTreeSet<u32>,
    groups: BTreeMap<Identity<'m>, Series>,
    links: BTreeMap<(Identity<'m>, u8), &'m str>,
    rebuild: BTreeSet<Identity<'m>>,
    names: BTreeSet<String>,
    next_name: usize,
    budget: usize,
}

impl<'m, 'a, 'i> Writer<'m, 'a, 'i> {
    pub fn new(source: &Catalog<'a, 'i>) -> Self {
        Self {
            root: source.root,
            w: source.w,
            declaration: source
                .root
                .map(|r| namespace(r, source.w))
                .unwrap_or_default(),
            templates: String::new(),
            instances: String::new(),
            abstract_ids: Ids::reserve(source.templates.keys()),
            num_ids: Ids::reserve(source.instances.keys()),
            claimed: BTreeSet::new(),
            groups: BTreeMap::new(),
            links: BTreeMap::new(),
            rebuild: BTreeSet::new(),
            names: BTreeSet::new(),
            next_name: 2,
            budget: MAX_EXPANDED_BYTES,
        }
    }

    pub fn link(&mut self, name: &'m str, target: &'m Numbering, changed: bool) -> Result<()> {
        if target.restart.is_some() {
            return Err(Error::Unrepresentable);
        }
        let identity = (target.instance.as_str(), target.levels.as_ref());
        if changed {
            self.rebuild.insert(identity);
        }
        if self.links.insert((identity, target.level), name).is_some() && target.level != 0 {
            return Err(Error::Unrepresentable);
        }
        Ok(())
    }

    fn label(&mut self, target: &Numbering) -> String {
        let mut label = target.instance.clone();
        while !self.names.insert(label.clone()) {
            label = format!("{}.{}", target.instance, self.next_name);
            self.next_name += 1;
        }
        label
    }

    fn template(&mut self, target: &Numbering, label: &str) -> Result<u32> {
        let id = self.abstract_ids.allocate()?;
        let name = attribute(label)?;
        let mut markers = target
            .levels
            .iter()
            .map(|level| level.marker == Marker::Bullet);
        let first = markers.next().ok_or(Error::Unrepresentable)?;
        let kind = if target.levels.len() == 1 {
            "singleLevel"
        } else if markers.any(|bullet| first != bullet) {
            "hybridMultilevel"
        } else {
            "multilevel"
        };
        let start = format!(
            r#"<w:abstractNum{} w:abstractNumId="{id}"><w:multiLevelType w:val="{kind}"/><w:name w:val="{name}"/>"#,
            self.declaration
        );
        charge(&mut self.budget, start.len())?;
        self.templates.push_str(&start);
        let identity = (target.instance.as_str(), target.levels.as_ref());
        for (index, level) in target.levels.iter().enumerate() {
            let linked = self.links.get(&(identity, index as u8)).copied();
            let content = render_level(index, level, linked, self.w)?;
            charge(&mut self.budget, content.len())?;
            self.templates.push_str(&content);
        }
        charge(&mut self.budget, "</w:abstractNum>".len())?;
        self.templates.push_str("</w:abstractNum>");
        Ok(id)
    }

    fn instance(&mut self, base: u32, target: &Numbering) -> Result<u32> {
        let id = self.num_ids.allocate()?;
        let mut content = format!(
            r#"<w:num{} w:numId="{id}"><w:abstractNumId w:val="{base}"/>"#,
            self.declaration
        );
        if let Some(start) = target.restart {
            content.push_str(&format!(
                r#"<w:lvlOverride w:ilvl="{}"><w:startOverride w:val="{start}"/></w:lvlOverride>"#,
                target.level
            ));
        }
        content.push_str("</w:num>");
        charge(&mut self.budget, content.len())?;
        self.instances.push_str(&content);
        Ok(id)
    }

    pub fn assign(
        &mut self,
        catalog: &Catalog<'_, '_>,
        old: Option<(Key, &Numbering)>,
        target: &'m Numbering,
    ) -> Result<Key> {
        let identity = (target.instance.as_str(), target.levels.as_ref());
        let existing = old.filter(|(_, value)| {
            !self.rebuild.contains(&identity)
                && value.instance == target.instance
                && value.levels == target.levels
        });
        let mut series = self.groups.remove(&identity).unwrap_or_default();
        if series.current.is_none() || target.restart.is_some() {
            let mut current = None;
            if let Some((key, previous)) = existing {
                let entry = &catalog.instances[&key.id];
                let source = catalog.cache[&key.id].as_ref().map_err(|e| *e)?;
                if !source.replaced
                    && super::value(catalog.templates[&entry.base], catalog.w, "name")?
                        == Some(target.instance.as_str())
                    && catalog.primary.get(&entry.base) != Some(&None)
                {
                    series.base = Some(entry.base);
                }
                if previous.restart == target.restart
                    && (previous.restart.is_none() || key.level == target.level)
                    && self.claimed.insert(key.id)
                {
                    current = Some(key.id);
                    self.names.insert(target.instance.clone());
                    series.label = Some(target.instance.clone());
                }
            }
            if current.is_none() {
                let base = match series.base {
                    Some(base) => base,
                    None => {
                        let label = series.label.get_or_insert_with(|| self.label(target));
                        let base = self.template(target, label)?;
                        series.base = Some(base);
                        base
                    }
                };
                current = Some(self.instance(base, target)?);
            }
            series.current = current;
        }
        let id = series.current.ok_or(Error::Unrepresentable)?;
        self.groups.insert(identity, series);
        Ok(Key {
            id,
            level: target.level,
        })
    }

    pub fn finish(self, book: &Opc<'_>, out: &mut Parts) -> Result<()> {
        if self.instances.is_empty() {
            return Ok(());
        }
        let w = book.class.word();
        let Some(root) = self.root else {
            let value = format!(
                r#"<w:numbering xmlns:w="{w}">{}{}</w:numbering>"#,
                self.templates, self.instances
            );
            attach_word_xml(book, out, "numbering", value)?;
            return Ok(());
        };
        let name = book
            .single_related(book.main, "numbering")?
            .ok_or(Error::InvalidPackage)?;
        if out.text(&name)? != root.document().input_text()
            || root.children().any(crate::word::wrapper)
        {
            return Err(Error::Unrepresentable);
        }
        let mut edits = Edits::default();
        let mut tail = String::new();
        let cleanup = crate::word::sections::one(root, w, "numIdMacAtCleanup")?;
        let first = root
            .children()
            .find(|n| n.has_tag_name((w, "num")))
            .or(cleanup);
        for (next, value) in [(first, self.templates), (cleanup, self.instances)] {
            if value.is_empty() {
                continue;
            }
            if let Some(next) = next {
                let at = next.range().start;
                edits.replace(at..at, value);
            } else {
                tail.push_str(&value);
            }
        }
        if !tail.is_empty() {
            edits.append(root, tail)?;
        }
        let updated = edits.apply(root.document().input_text())?;
        out.set(&name, updated)
    }
}
