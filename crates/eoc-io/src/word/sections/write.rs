use std::collections::BTreeMap;

use eoc_model::{DocumentGrid, HeaderRun, Model, Object, ObjectId, Orientation, Section};
use roxmltree::Node;

use super::headers::{Catalog, SLOTS, Slot};
use super::{Flags, Site, Source, one, page, source};
use crate::opc::{self, Opc};
use crate::xml::{self, Edits};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

fn entries(model: &Model) -> Result<Vec<(ObjectId, &Section)>> {
    let mut values = Vec::new();
    for &id in model.order() {
        if matches!(model.object(id)?, Object::Paragraph(_))
            && let Some(section) = model.paragraph_properties(id)?.section.as_deref()
        {
            values.push((id, section));
        }
    }
    Ok(values)
}

pub(in crate::word) fn write(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    let previous = entries(before)?;
    let target = entries(after)?;
    if previous == target && (target.is_empty() || before.order() == after.order()) {
        return Ok(());
    }
    let flags = target
        .first()
        .map(|(_, section)| Flags::of(section))
        .unwrap_or_default();
    if target
        .iter()
        .any(|(_, section)| Flags::of(section) != flags)
    {
        return Err(Error::Unrepresentable);
    }
    let ids = super::super::body_ids(book, out, after)?;
    let text = out.text(book.main)?.to_owned();
    let doc = xml::parse(&text)?;
    let body = super::super::body(doc.root_element(), book.class)?;
    let w = book.class.word();
    // A marker may have gone with its paragraph, so the sections are taken from the file as it was.
    let first = xml::parse(book.xml(book.main)?)?;
    let opened = source(super::super::body(first.root_element(), book.class)?, w)?;
    if opened.markers.len() != previous.len() && !(previous.is_empty() && opened.empty_tail()) {
        return Err(Error::Unrepresentable);
    }
    let (mut original, mut implied) = (Vec::new(), None);
    for ((id, section), &(_, node)) in previous.into_iter().zip(&opened.markers) {
        match node {
            Some(node) => original.push((id, node, section)),
            None => implied = Some(section),
        }
    }
    let source = source(body, w)?;
    let mut starts = Vec::new();
    let mut next = target.into_iter().peekable();
    for (index, &(_, id)) in ids.iter().enumerate() {
        if let Some((_, section)) = next.next_if(|&(key, _)| key == id) {
            starts.push((index, id, section));
        }
    }
    if next.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    let mut initial = Section::default();
    if !ids.is_empty() && starts.first().is_none_or(|entry| entry.0 != 0) {
        initial.page.mirror = flags.mirror;
        initial.different_even = flags.even;
        starts.insert(0, (0, ids[0].1, &initial));
    }
    let mut output = BTreeMap::new();
    let mut catalog = Catalog::new(book)?;
    let mut budget = MAX_EXPANDED_BYTES;
    for (index, &(_, id, section)) in starts.iter().enumerate() {
        section.validate()?;
        let site = match starts.get(index + 1) {
            Some(&(pos, _, _)) => Site::Paragraph(ids[pos - 1].0),
            None => Site::Body,
        };
        let parent = match site {
            Site::Body => body,
            Site::Paragraph(i) => {
                let p = *source.paragraphs.get(i).ok_or(Error::Unrepresentable)?;
                one(p, w, "pPr")?.unwrap_or(p)
            }
        };
        let standing = source.markers.iter().find(|(place, _)| *place == site);
        let standing = standing.and_then(|(_, node)| *node);
        if site == Site::Body && standing.is_none() && implied == Some(section) {
            continue;
        }
        let standing = standing.map(|node| &text[node.range()]);
        let target = (id, section, standing);
        let models = (before, after);
        let value = render(book, out, &mut catalog, parent, &original, models, target)?;
        budget = budget.checked_sub(value.len()).ok_or(Error::Limit)?;
        output.insert(site, value);
    }
    let mut edits = Edits::default();
    for &(site, node) in &source.markers {
        let Some(node) = node else { continue };
        let value = output.remove(&site).unwrap_or_default();
        if text[node.range()] != value {
            if node.parent_element() != xml::parent(node) {
                return Err(Error::Unrepresentable);
            }
            edits.replace(node.range(), value);
        }
    }
    for (site, value) in output {
        install(&source, body, w, site, value, &mut edits)?;
    }
    let updated = edits.apply(&text)?;
    if updated != text {
        out.set(book.main, updated)?;
    }
    flags.write(book, out)
}

fn install(
    source: &Source<'_, '_>,
    body: Node<'_, '_>,
    w: &str,
    site: Site,
    value: String,
    edits: &mut Edits,
) -> Result<()> {
    let Site::Paragraph(index) = site else {
        return edits.append(body, value);
    };
    let p = *source.paragraphs.get(index).ok_or(Error::Unrepresentable)?;
    if let Some(properties) = one(p, w, "pPr")? {
        if properties.parent_element() != Some(p) {
            return Err(Error::Unrepresentable);
        }
        if let Some(change) = one(properties, w, "pPrChange")? {
            let at = change.range().start;
            edits.replace(at..at, value);
        } else {
            edits.append(properties, value)?;
        }
    } else {
        let properties = format!(r#"<w:pPr xmlns:w="{w}">{value}</w:pPr>"#);
        if let Some(first) = p.first_child() {
            let at = first.range().start;
            edits.replace(at..at, properties);
        } else {
            edits.append(p, properties)?;
        }
    }
    Ok(())
}

pub(in crate::word) fn attributes(
    node: Node<'_, '_>,
    w: &str,
    fields: &[(&str, Option<String>)],
    edits: &mut Edits,
) -> Result<()> {
    let mut missing = Vec::new();
    for (name, value) in fields {
        match (node.attribute_node((w, *name)), value) {
            (Some(attr), Some(new)) if new != attr.value() => {
                edits.replace(attr.range_value(), xml::escape(new)?);
            }
            (Some(attr), None) => edits.replace(attr.range(), String::new()),
            (None, Some(new)) => missing.push((name, new)),
            _ => {}
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let mut prefix = node.lookup_prefix(w).unwrap_or_default().to_owned();
    let mut extra = String::new();
    if prefix.is_empty() {
        prefix = "w".to_owned();
        let mut index = 0;
        while node.lookup_namespace_uri(Some(&prefix)).is_some() {
            index += 1;
            prefix = format!("w{index}");
        }
        extra.push_str(&format!(r#" xmlns:{prefix}="{w}""#));
    }
    for (key, value) in missing {
        extra.push_str(&format!(r#" {prefix}:{key}="{}""#, xml::escape(value)?));
    }
    let raw = &node.document().input_text()[node.range()];
    let offset = raw
        .find([' ', '\t', '\r', '\n', '/', '>'])
        .ok_or(Error::InvalidXml)?;
    let at = node.range().start + offset;
    edits.replace(at..at, extra);
    Ok(())
}

const ORDER: &[&str] = &[
    "headerReference",
    "footerReference",
    "footnotePr",
    "endnotePr",
    "type",
    "pgSz",
    "pgMar",
    "paperSrc",
    "pgBorders",
    "lnNumType",
    "pgNumType",
    "cols",
    "formProt",
    "vAlign",
    "noEndnote",
    "titlePg",
    "textDirection",
    "bidi",
    "rtlGutter",
    "docGrid",
    "printerSettings",
    "sectPrChange",
];

pub(super) struct Patch<'a, 'i> {
    pub(super) node: Node<'a, 'i>,
    pub(super) w: &'static str,
    pub(super) edits: Edits,
    tail: String,
}

impl<'a, 'i> Patch<'a, 'i> {
    /// The element of this name that stands in the section itself.
    fn own(&self, key: &str) -> Result<Option<Node<'a, 'i>>> {
        let found = one(self.node, self.w, key)?;
        if found.is_some_and(|node| node.parent_element() != Some(self.node)) {
            return Err(Error::Unrepresentable);
        }
        Ok(found)
    }

    pub(super) fn insert(&mut self, key: &str, child: String) -> Result<()> {
        let at = ORDER
            .iter()
            .position(|&item| item == key)
            .ok_or(Error::Unrepresentable)?;
        let next = self.node.children().find(|node| {
            let tag = node.tag_name();
            tag.namespace() == Some(self.w) && ORDER[at + 1..].contains(&tag.name())
        });
        if let Some(next) = next {
            let at = next.range().start;
            self.edits.replace(at..at, child);
        } else {
            self.tail.push_str(&child);
        }
        Ok(())
    }

    fn replace(
        &mut self,
        key: &str,
        source: Option<Node<'_, '_>>,
        block: Option<String>,
    ) -> Result<()> {
        match (source, block) {
            (Some(node), block) => {
                self.edits.replace(node.range(), block.unwrap_or_default());
                Ok(())
            }
            (None, Some(block)) => self.insert(key, block),
            (None, None) => Ok(()),
        }
    }

    fn leaf(&mut self, key: &str, fields: &[(&str, Option<String>)]) -> Result<()> {
        if let Some(node) = one(self.node, self.w, key)? {
            if node.parent_element() != Some(self.node) {
                return Err(Error::Unrepresentable);
            }
            return attributes(node, self.w, fields, &mut self.edits);
        }
        let mut tag = format!(r#"<w:{key} xmlns:w="{}""#, self.w);
        for (name, value) in fields {
            if let Some(value) = value {
                tag.push_str(&format!(r#" w:{name}="{}""#, xml::escape(value)?));
            }
        }
        tag.push_str("/>");
        self.insert(key, tag)
    }

    fn grid(&mut self, old: Option<&DocumentGrid>, new: Option<&DocumentGrid>) -> Result<()> {
        if old == new {
            return Ok(());
        }
        let Some(grid) = new else {
            let node = one(self.node, self.w, "docGrid")?.ok_or(Error::Unrepresentable)?;
            if node.parent_element() != Some(self.node)
                || !node.children().all(super::super::whitespace)
                || node.attributes().any(|a| {
                    a.namespace() != Some(self.w)
                        || !matches!(a.name(), "type" | "linePitch" | "charSpace")
                })
            {
                return Err(Error::Unrepresentable);
            }
            self.edits.replace(node.range(), String::new());
            return Ok(());
        };
        let mut fields = Vec::new();
        if old.is_none_or(|v| v.kind != grid.kind) {
            fields.push((
                "type",
                grid.kind.as_ref().map(|k| page::grid_name(k).to_owned()),
            ));
        }
        if old.is_none_or(|v| v.line_pitch != grid.line_pitch) {
            fields.push(("linePitch", grid.line_pitch.map(|v| v.to_string())));
        }
        if old.is_none_or(|v| v.char_space != grid.char_space) {
            fields.push(("charSpace", grid.char_space.map(|v| v.to_string())));
        }
        self.leaf("docGrid", &fields)
    }

    fn page(&mut self, old: Option<&Section>, section: &Section) -> Result<()> {
        let previous_notes = old.map(|s| s.notes).unwrap_or_default();
        super::notes::write(self, previous_notes, section.notes)?;
        if old.is_none_or(|value| value.start != section.start) {
            self.leaf(
                "type",
                &[("val", Some(page::break_name(section.start).into()))],
            )?;
        }
        let page = section.page;
        if old.is_none_or(|s| {
            (s.page.width, s.page.height, s.page.orientation)
                != (page.width, page.height, page.orientation)
        }) {
            let orientation = match page.orientation {
                Orientation::Portrait => "portrait",
                Orientation::Landscape => "landscape",
            };
            self.leaf(
                "pgSz",
                &[
                    ("w", Some(page.width.to_string())),
                    ("h", Some(page.height.to_string())),
                    ("orient", Some(orientation.into())),
                ],
            )?;
        }
        let margins = |p: eoc_model::Page| {
            (
                p.top, p.right, p.bottom, p.left, p.header, p.footer, p.gutter,
            )
        };
        if old.is_none_or(|s| margins(s.page) != margins(page)) {
            self.leaf(
                "pgMar",
                &[
                    ("top", Some(page.top.to_string())),
                    ("right", Some(page.right.to_string())),
                    ("bottom", Some(page.bottom.to_string())),
                    ("left", Some(page.left.to_string())),
                    ("header", Some(page.header.to_string())),
                    ("footer", Some(page.footer.to_string())),
                    ("gutter", Some(page.gutter.to_string())),
                ],
            )?;
        }
        let previous = old.and_then(|s| s.borders.as_ref());
        if previous != section.borders.as_ref() {
            let source = self.own("pgBorders")?;
            let block = section
                .borders
                .as_ref()
                .map(|new| crate::word::flow::page_border_block(previous, new, source, self.w))
                .transpose()?;
            self.replace("pgBorders", source, block)?;
        }
        if old.and_then(|s| s.line_numbers) != section.line_numbers {
            if let Some(new) = section.line_numbers {
                if !page::holds(new) {
                    return Err(Error::Unrepresentable);
                }
                self.leaf(
                    "lnNumType",
                    &[
                        ("countBy", Some(new.every.to_string())),
                        ("start", (new.start > 0).then(|| new.start.to_string())),
                        ("distance", new.distance.map(|n| n.to_string())),
                        ("restart", Some(page::restart_name(new.restart).into())),
                    ],
                )?;
            } else {
                let source = self.own("lnNumType")?;
                self.replace("lnNumType", source, None)?;
            }
        }
        if old.is_none_or(|s| {
            s.number_format != section.number_format || s.number_start != section.number_start
        }) {
            self.leaf(
                "pgNumType",
                &[
                    ("fmt", Some(page::format_name(section.number_format).into())),
                    ("start", section.number_start.map(|n| n.to_string())),
                ],
            )?;
        }
        if old.is_none_or(|s| s.columns != section.columns || s.separator != section.separator) {
            let value = page::columns_xml(section, self.w)?;
            if let Some(cols) = one(self.node, self.w, "cols")? {
                if cols.parent_element() != Some(self.node)
                    || cols
                        .children()
                        .any(|n| !n.has_tag_name((self.w, "col")) && !super::super::whitespace(n))
                    || cols.attributes().any(|a| {
                        a.namespace() != Some(self.w)
                            || !matches!(a.name(), "space" | "equalWidth" | "num" | "sep")
                    })
                {
                    return Err(Error::Unrepresentable);
                }
                self.edits.replace(cols.range(), value);
            } else {
                self.insert("cols", value)?;
            }
        }
        if old.map(|s| s.vertical_alignment).unwrap_or_default() != section.vertical_alignment {
            let value = match section.vertical_alignment {
                eoc_model::PageAlignment::Top => "top",
                eoc_model::PageAlignment::Center => "center",
                eoc_model::PageAlignment::Bottom => "bottom",
                eoc_model::PageAlignment::Justify => "both",
            };
            self.leaf("vAlign", &[("val", Some(value.into()))])?;
        }
        super::notes::trailing(self, previous_notes, section.notes)?;
        if old.is_none_or(|s| s.different_first != section.different_first) {
            self.leaf(
                "titlePg",
                &[("val", Some(u8::from(section.different_first).to_string()))],
            )?;
        }
        self.grid(old.and_then(|v| v.grid.as_ref()), section.grid.as_ref())
    }

    fn take_header(&mut self, slot: Slot, reference: Node<'_, '_>) -> Result<()> {
        let value = reference.document().input_text()[reference.range()].to_owned();
        if let Some(original) = slot.reference(self.node, self.w)? {
            self.edits.replace(original.range(), value);
            return Ok(());
        }
        self.insert(slot.tag(), value)
    }

    fn header(
        &mut self,
        book: &Opc<'_>,
        out: &mut Parts,
        catalog: &mut Catalog<'_>,
        slot: Slot,
        runs: Option<&[HeaderRun]>,
    ) -> Result<()> {
        let existing = slot.reference(self.node, self.w)?;
        if let Some(original) = existing {
            if original.parent_element() != Some(self.node) {
                return Err(Error::Unrepresentable);
            }
            catalog.check_edit(book, original, slot)?;
        }
        let Some(runs) = runs else {
            let node = existing.ok_or(Error::Unrepresentable)?;
            self.edits.replace(node.range(), String::new());
            return Ok(());
        };
        let id = opc::attach_word_xml(
            book,
            out,
            slot.kind,
            catalog.xml(book, existing, slot, runs)?,
        )?;
        let rel = book.class.rel();
        if let Some(reference) = existing {
            let attr = reference
                .attribute_node((rel, "id"))
                .ok_or(Error::InvalidPackage)?;
            self.edits.replace(attr.range_value(), xml::escape(&id)?);
        } else {
            let key = slot.tag();
            let value = format!(
                r#"<w:{key} xmlns:w="{}" xmlns:r="{rel}" w:type="{}" r:id="{}"/>"#,
                self.w,
                slot.variant,
                xml::escape(&id)?
            );
            self.insert(key, value)?;
        }
        Ok(())
    }
}

/// Markup of one place means the same in another one only if all its prefixes do.
fn check_names(node: Node<'_, '_>, place: Node<'_, '_>) -> Result<()> {
    let from = node.parent_element().ok_or(Error::InvalidPackage)?;
    // Names that only the old place uses do not matter.
    let text = &node.document().input_text()[node.range()];
    let used = |name: Option<&str>| match name {
        Some(name) => text.contains(&format!("{name}:")) || text.contains("Ignorable"),
        None => true,
    };
    if from != place
        && from
            .namespaces()
            .filter(|ns| used(ns.name()))
            .any(|ns| place.lookup_namespace_uri(ns.name()) != Some(ns.uri()))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn render(
    book: &Opc<'_>,
    out: &mut Parts,
    catalog: &mut Catalog<'_>,
    parent: Node<'_, '_>,
    original: &[(ObjectId, Node<'_, '_>, &Section)],
    (before, after): (&Model, &Model),
    (id, section, standing): (ObjectId, &Section, Option<&str>),
) -> Result<String> {
    let w = book.class.word();
    let blank = format!(r#"<w:sectPr xmlns:w="{w}"/>"#);
    let doc = xml::parse(&blank)?;
    let same_pages = |old: &Section| {
        *old == Section {
            header: old.header.clone(),
            footer: old.footer.clone(),
            ..section.clone()
        }
    };
    let own = original.iter().find(|(key, _, _)| *key == id);
    // A break that stands at this place already stays, even if one that went looks the same.
    let stays = |node: Node<'_, '_>| {
        standing.is_some_and(|text| text == &node.document().input_text()[node.range()])
    };
    let origin = original
        .iter()
        .rfind(|(_, node, old)| stays(*node) && same_pages(old))
        .or_else(|| own.filter(|(_, _, old)| same_pages(old)))
        .or_else(|| original.iter().find(|(_, _, old)| *old == section))
        .or_else(|| original.iter().find(|(_, _, old)| same_pages(old)))
        .or(own);
    let (node, old) = match origin {
        Some(&(_, node, previous)) => {
            check_names(node, parent)?;
            (node, Some(previous))
        }
        None => (doc.root_element(), None),
    };
    let mut patch = Patch {
        node,
        w,
        edits: Edits::default(),
        tail: String::new(),
    };
    for slot in SLOTS {
        let runs = slot.runs(section);
        let blocks = after.story(slot.story(id))?;
        // Two headers can have the same text and differ in all else, so their blocks tell which one this is.
        let same = |key: ObjectId| {
            blocks.is_empty() || before.story(slot.story(key)).is_ok_and(|old| old == blocks)
        };
        let equal = |(_, _, old): &&(ObjectId, Node<'_, '_>, &Section)| slot.runs(old) == runs;
        let exact = original.iter().filter(equal).find(|(key, _, _)| same(*key));
        if old.and_then(|s| slot.runs(s)) == runs
            && (exact.is_none() || origin.is_none_or(|(key, _, _)| same(*key)))
        {
            continue;
        }
        // A header that another section had goes over with its part, whatever that holds.
        let donor = exact.or_else(|| original.iter().find(equal));
        let reference = match donor {
            Some(&(_, node, _)) if runs.is_some() => slot.reference(node, w)?,
            _ => None,
        };
        if let Some(reference) = reference {
            check_names(reference, parent)?;
            patch.take_header(slot, reference)?;
        } else {
            patch.header(book, out, catalog, slot, runs)?;
        }
    }
    patch.page(old, section)?;
    if !patch.tail.is_empty() {
        patch.edits.append(node, patch.tail)?;
    }
    patch.edits.apply_node(node)
}
