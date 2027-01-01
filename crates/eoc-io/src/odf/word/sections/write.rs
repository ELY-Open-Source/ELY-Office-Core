use std::collections::BTreeSet;

use eoc_model::{HeaderFooter, Model, Object, ObjectId, Section, SectionBreak};
use roxmltree::Node;

use super::super::{properties::attributes, protected, units};
use super::{
    Catalog, child,
    headers::{self, Pages},
    page,
};
use crate::odf::{self, CONTENT, OFFICE, STYLE, STYLES, TEXT};
use crate::xml::{self, Edits};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

#[derive(Default)]
struct Additions {
    reserved: BTreeSet<String>,
    next: u32,
    paragraphs: String,
    layouts: String,
    masters: String,
}

impl Additions {
    fn reserve(&mut self, root: Node<'_, '_>) {
        for node in root.descendants().filter(Node::is_element) {
            for attr in node.attributes() {
                if matches!(attr.namespace(), Some(STYLE | TEXT))
                    && matches!(
                        attr.name(),
                        "name"
                            | "style-name"
                            | "next-style-name"
                            | "parent-style-name"
                            | "page-layout-name"
                            | "master-page-name"
                    )
                {
                    self.reserved.insert(attr.value().to_owned());
                }
            }
        }
    }

    fn name(&mut self, prefix: &str) -> Result<String> {
        loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            let name = format!("Eoc{prefix}{}", self.next);
            if self.reserved.insert(name.clone()) {
                return Ok(name);
            }
        }
    }

    fn master(&mut self, section: Option<&Section>, version: &str) -> Result<String> {
        let layout = self.name("Layout")?;
        let name = self.name("Master")?;
        let Some(section) = section else {
            self.layouts.push_str(&format!(
                r#"<style:page-layout xmlns:style="{STYLE}" style:name="{layout}"/>"#
            ));
            self.masters.push_str(&format!(r#"<style:master-page xmlns:style="{STYLE}" style:name="{name}" style:page-layout-name="{layout}"/>"#));
            return Ok(name);
        };
        section.validate()?;
        let split = version == "1.2" && section.different_first;
        let sided = matches!(
            section.start,
            SectionBreak::OddPage | SectionBreak::EvenPage
        );
        if sided && section.different_first && !split {
            return Err(Error::Unrepresentable);
        }
        self.layouts
            .push_str(&page::xml(section, &layout, version, false)?);
        if split || sided {
            let next = self.name("Master")?;
            let following = self.name("Layout")?;
            let first = if split { Pages::First } else { Pages::Rest };
            self.masters.push_str(&headers::xml(
                section,
                &name,
                &layout,
                Some(&next),
                first,
                version,
            )?);
            self.layouts
                .push_str(&page::xml(section, &following, version, true)?);
            self.masters.push_str(&headers::xml(
                section,
                &next,
                &following,
                None,
                Pages::Rest,
                version,
            )?);
        } else {
            self.masters.push_str(&headers::xml(
                section,
                &name,
                &layout,
                None,
                Pages::All,
                version,
            )?);
        }
        if self.layouts.len() + self.masters.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        Ok(name)
    }

    fn attach(
        &mut self,
        catalog: &Catalog<'_, '_>,
        paragraph: Node<'_, '_>,
        master: Option<&str>,
        number: Option<u32>,
        edits: &mut Edits,
    ) -> Result<()> {
        if protected(paragraph)?
            || paragraph.has_attribute((TEXT, "cond-style-name"))
            || paragraph.has_attribute((TEXT, "class-names"))
        {
            return Err(Error::Unrepresentable);
        }
        let name = self.name("Section")?;
        let base = paragraph.attribute((TEXT, "style-name"));
        let number = number.map(|n| n.to_string());
        let page_attr = match number.as_deref() {
            Some(value) => format!(
                r#"<style:paragraph-properties xmlns:style="{STYLE}" style:page-number="{value}"/>"#
            ),
            None => String::new(),
        };
        if let Some(original) = base.and_then(|key| catalog.automatic.get(key)) {
            let original = original.ok_or(Error::Unrepresentable)?;
            if original.descendants().any(|node| {
                node.attributes()
                    .any(|a| matches!(a.name(), "id" | "href" | "display-name"))
            }) {
                return Err(Error::Unrepresentable);
            }
            let mut local = Edits::default();
            attributes(
                original,
                STYLE,
                "style",
                &[("name", Some(&name)), ("master-page-name", master)],
                &mut local,
            )?;
            if let Some(props) = child(original, STYLE, "paragraph-properties")? {
                attributes(
                    props,
                    STYLE,
                    "style",
                    &[("page-number", number.as_deref())],
                    &mut local,
                )?;
            } else if !page_attr.is_empty() {
                if let Some(node) = original.first_element_child() {
                    let at = node.range().start;
                    local.replace(at..at, page_attr);
                } else {
                    local.append(original, page_attr)?;
                }
            }
            self.paragraphs.push_str(&local.apply_node(original)?);
        } else {
            let parent = match base {
                Some(key) if catalog.common.get(key).is_some_and(Option::is_some) => {
                    format!(r#" style:parent-style-name="{}""#, xml::escape(key)?)
                }
                Some(_) => return Err(Error::Unrepresentable),
                None => String::new(),
            };
            let master = match master {
                Some(master) => format!(r#" style:master-page-name="{master}""#),
                None => String::new(),
            };
            self.paragraphs.push_str(&format!(
                r#"<style:style xmlns:style="{STYLE}" style:name="{name}" style:family="paragraph"{master}{parent}>{page_attr}</style:style>"#
            ));
        }
        if self.paragraphs.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        attributes(
            paragraph,
            TEXT,
            "text",
            &[("style-name", Some(&name))],
            edits,
        )
    }
}

fn automatic(root: Node<'_, '_>, xml: String, next: &str, edits: &mut Edits) -> Result<String> {
    if let Some(container) = child(root, OFFICE, "automatic-styles")? {
        edits.append(container, xml)?;
        return Ok(String::new());
    }
    let value = format!(
        r#"<office:automatic-styles xmlns:office="{OFFICE}">{xml}</office:automatic-styles>"#
    );
    if let Some(container) = child(root, OFFICE, next)? {
        let at = container.range().start;
        edits.replace(at..at, value);
        Ok(String::new())
    } else {
        Ok(value)
    }
}

fn missing_link(previous: &HeaderFooter, next: &HeaderFooter) -> bool {
    previous.odd.is_some() && next.odd.is_none()
        || previous.first.is_some() && next.first.is_none()
        || previous.even.is_some() && next.even.is_none()
}

pub(in crate::odf::word) fn write(
    parts: &Parts,
    before: &Model,
    after: &Model,
    out: &mut Parts,
    ids: &[(usize, ObjectId)],
) -> Result<()> {
    let mut changed = BTreeSet::new();
    for &(_, id) in ids {
        let old = if matches!(before.object(id), Ok(Object::Paragraph(_))) {
            before.paragraph_properties(id)?.section.as_deref()
        } else {
            None
        };
        if old != after.paragraph_properties(id)?.section.as_deref() {
            changed.insert(id);
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    let source = out.clone();
    let data = source.text(CONTENT)?;
    let doc = xml::parse(data)?;
    let root = doc.root_element();
    let version = root
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?;
    let blank =
        format!(r#"<office:document-styles xmlns:office="{OFFICE}" office:version="{version}"/>"#);
    let sheet = if source.contains(STYLES) {
        odf::styles(&source, version)?
    } else {
        xml::parse(&blank)?
    };
    let sheet_root = sheet.root_element();
    let catalog = Catalog::new(root, sheet_root)?;
    let body = odf::body(root, DocumentApp::Doc)?;
    let known = opened(parts, sheet_root)?;
    let mut additions = Additions::default();
    additions.reserve(root);
    additions.reserve(sheet_root);
    let mut edits = Edits::default();
    let mut targets = ids.iter().copied().peekable();
    let mut previous: Option<&Section> = None;
    for (index, p) in units(body).enumerate() {
        let Some((_, id)) = targets.next_if(|entry| entry.0 == index) else {
            continue;
        };
        let target = after.paragraph_properties(id)?.section.as_deref();
        if changed.contains(&id) {
            if index > 0 && additions.masters.is_empty() && catalog.default.is_none() {
                additions.master(None, version)?;
            }
            if let (Some(old), Some(next)) = (previous, target)
                && (missing_link(&old.header, &next.header)
                    || missing_link(&old.footer, &next.footer))
            {
                return Err(Error::Unrepresentable);
            }
            // The text goes on in the section before it, or takes over the pages that another paragraph opened.
            let master = match target {
                None if index > 0 => None,
                _ => {
                    match target.and_then(|section| known.iter().find(|(old, _)| old == section)) {
                        Some((_, name)) => Some(name.clone()),
                        None => Some(additions.master(target, version)?),
                    }
                }
            };
            additions.attach(
                &catalog,
                p,
                master.as_deref(),
                target.and_then(|s| s.number_start),
                &mut edits,
            )?;
        }
        if target.is_some() {
            previous = target;
        }
    }
    if targets.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    if !automatic(root, additions.paragraphs, "body", &mut edits)?.is_empty() {
        return Err(Error::InvalidPackage);
    }
    let updated = edits.apply(data)?;
    let mut edits = Edits::default();
    let mut tail = automatic(sheet_root, additions.layouts, "master-styles", &mut edits)?;
    if let Some(master) = child(sheet_root, OFFICE, "master-styles")? {
        edits.append(master, additions.masters)?;
    } else {
        tail.push_str(&format!(
            r#"<office:master-styles xmlns:office="{OFFICE}">{}</office:master-styles>"#,
            additions.masters
        ));
    }
    if !tail.is_empty() {
        edits.append(sheet_root, tail)?;
    }
    let styles = edits.apply(sheet.input_text())?;
    verify(&updated, &styles, ids, after, &changed)?;
    out.set(CONTENT, updated)?;
    odf::add_styles(out, styles)?;
    out.check_size()
}

/// The sections of the file as it was, each with the master page that holds it.
fn opened(parts: &Parts, sheet: Node<'_, '_>) -> Result<Vec<(Section, String)>> {
    let doc = xml::parse(parts.text(CONTENT)?)?;
    let root = doc.root_element();
    let catalog = Catalog::new(root, sheet)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut names = BTreeSet::new();
    let mut found = Vec::new();
    for (index, p) in units(odf::body(root, DocumentApp::Doc)?).enumerate() {
        let Some(name) = catalog.master_name(p, index == 0)? else {
            continue;
        };
        if names.insert(name.to_owned())
            && let Some(mut section) = catalog.section(name, &mut remaining)?
        {
            catalog.number(p, &mut section)?;
            found.push((section, name.to_owned()));
        }
    }
    Ok(found)
}

fn verify(
    content: &str,
    styles: &str,
    ids: &[(usize, ObjectId)],
    model: &Model,
    changed: &BTreeSet<ObjectId>,
) -> Result<()> {
    let doc = xml::parse(content)?;
    let sheet = xml::parse(styles)?;
    let root = doc.root_element();
    let catalog = Catalog::new(root, sheet.root_element())?;
    let paragraphs: Vec<_> = units(odf::body(root, DocumentApp::Doc)?).collect();
    let mut remaining = MAX_EXPANDED_BYTES;
    for &(index, id) in ids {
        if !changed.contains(&id) {
            continue;
        }
        let p = *paragraphs.get(index).ok_or(Error::Unrepresentable)?;
        let mut actual = match catalog.master_name(p, index == 0)? {
            Some(name) => catalog.section(name, &mut remaining)?,
            None => None,
        };
        if let Some(section) = &mut actual {
            catalog.number(p, section)?;
        }
        if actual.as_ref() != model.paragraph_properties(id)?.section.as_deref() {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}
