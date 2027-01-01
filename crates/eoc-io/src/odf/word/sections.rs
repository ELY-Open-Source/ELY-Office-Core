//! OpenDocument Part 3 §§16.5–16.15 and 17.2–17.5. A paragraph style selects a master page.
mod headers;
mod page;
mod write;

use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{Model, ObjectId, RunningPages, Section};
use roxmltree::Node;

use crate::odf::{self, OFFICE, STYLE, STYLES, TEXT};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(super) use write::write;

fn child<'a, 'i>(node: Node<'a, 'i>, ns: &str, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut items = node.children().filter(|n| n.has_tag_name((ns, name)));
    let first = items.next();
    if items.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(first)
}

type Names<'a, 'i> = BTreeMap<&'a str, Option<Node<'a, 'i>>>;

fn styles<'a, 'i>(root: Node<'a, 'i>, group: &str, key: &str) -> Result<Names<'a, 'i>> {
    let mut result = BTreeMap::new();
    if let Some(parent) = child(root, OFFICE, group)? {
        for style in parent.children().filter(|n| n.has_tag_name((STYLE, key))) {
            if key == "style" && style.attribute((STYLE, "family")) != Some("paragraph") {
                continue;
            }
            if let Some(name) = style.attribute((STYLE, "name")) {
                result
                    .entry(name)
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some(style));
            }
        }
    }
    Ok(result)
}

struct Catalog<'a, 'i> {
    automatic: Names<'a, 'i>,
    common: Names<'a, 'i>,
    layouts: Names<'a, 'i>,
    masters: Names<'a, 'i>,
    default: Option<&'a str>,
}

impl<'a, 'i> Catalog<'a, 'i> {
    fn new(root: Node<'a, 'i>, sheet: Node<'a, 'i>) -> Result<Self> {
        let default = child(sheet, OFFICE, "master-styles")?
            .and_then(|group| {
                group
                    .children()
                    .find(|n| n.has_tag_name((STYLE, "master-page")))
            })
            .and_then(|node| node.attribute((STYLE, "name")));
        Ok(Self {
            automatic: styles(root, "automatic-styles", "style")?,
            common: styles(sheet, "styles", "style")?,
            layouts: styles(sheet, "automatic-styles", "page-layout")?,
            masters: styles(sheet, "master-styles", "master-page")?,
            default,
        })
    }

    fn master_name(&self, p: Node<'_, '_>, first: bool) -> Result<Option<&'a str>> {
        let mut current = p
            .attribute((TEXT, "style-name"))
            .and_then(|name| self.automatic.get(name).or_else(|| self.common.get(name)));
        let mut depth = 0;
        while let Some(entry) = current {
            depth += 1;
            if depth > 128 {
                return Err(Error::Limit);
            }
            let style = entry.ok_or(Error::InvalidPackage)?;
            if let Some(name) = style
                .attribute((STYLE, "master-page-name"))
                .filter(|s| !s.is_empty())
            {
                return Ok(Some(name));
            }
            current = style
                .attribute((STYLE, "parent-style-name"))
                .and_then(|name| self.common.get(name));
        }
        Ok(if first { self.default } else { None })
    }

    fn master(&self, name: &str) -> Result<Node<'a, 'i>> {
        self.masters
            .get(name)
            .copied()
            .flatten()
            .ok_or(Error::InvalidPackage)
    }

    fn number(&self, p: Node<'_, '_>, section: &mut Section) -> Result<()> {
        if let Some(style) = p
            .attribute((TEXT, "style-name"))
            .and_then(|name| self.automatic.get(name).or_else(|| self.common.get(name)))
            .copied()
            .flatten()
            && let Some(props) = child(style, STYLE, "paragraph-properties")?
            && let Some(value) = props.attribute((STYLE, "page-number"))
        {
            section.number_start = if value == "auto" {
                None
            } else {
                Some(value.parse().map_err(|_| Error::InvalidPackage)?)
            };
        }
        Ok(())
    }

    fn layout(&self, master: Node<'_, '_>) -> Result<Node<'a, 'i>> {
        let name = master
            .attribute((STYLE, "page-layout-name"))
            .ok_or(Error::InvalidPackage)?;
        self.layouts
            .get(name)
            .copied()
            .flatten()
            .ok_or(Error::InvalidPackage)
    }

    /// What the headers and footers of a master page show in the source but not in the model.
    fn unread(&self, name: &str, owner: ObjectId, model: &mut Model) -> Result<()> {
        let part: Arc<str> = STYLES.into();
        let master = self.master(name)?;
        let next = master
            .attribute((STYLE, "next-style-name"))
            .filter(|&next| next != name);
        let mut record = |master: Node<'_, '_>, first: bool| -> Result<()> {
            for (key, footer) in [("header", false), ("footer", true)] {
                for (suffix, pages) in [
                    ("", RunningPages::Odd),
                    ("-left", RunningPages::Even),
                    ("-first", RunningPages::First),
                ] {
                    let pages = if first { RunningPages::First } else { pages };
                    let Some(holder) = child(master, STYLE, &format!("{key}{suffix}"))? else {
                        continue;
                    };
                    let hidden =
                        matches!(holder.attribute((STYLE, "display")), Some("false" | "0"));
                    if !hidden && !(first && suffix == "-left") {
                        super::unread::running(model, &part, holder, owner, (footer, pages))?;
                    }
                }
            }
            Ok(())
        };
        record(master, next.is_some())?;
        if let Some(next) = next {
            record(self.master(next)?, false)?;
        }
        Ok(())
    }

    fn section(&self, name: &str, remaining: &mut usize) -> Result<Option<Section>> {
        let master = self.master(name)?;
        let layout = self.layout(master)?;
        if master.first_element_child().is_none()
            && layout.first_element_child().is_none()
            && !master.has_attribute((STYLE, "next-style-name"))
            && !layout.has_attribute((STYLE, "page-usage"))
        {
            return Ok(None);
        }
        *remaining = remaining
            .checked_sub(size_of::<Section>())
            .ok_or(Error::Limit)?;
        let mut section = page::read(layout, remaining)?;
        headers::read(master, &mut section, remaining)?;
        if let Some(next) = master
            .attribute((STYLE, "next-style-name"))
            .filter(|&n| n != name)
        {
            let following = self.master(next)?;
            let mut regular = page::read(self.layout(following)?, remaining)?;
            headers::read(following, &mut regular, remaining)?;
            if regular.page != section.page
                || regular.columns != section.columns
                || regular.separator != section.separator
                || regular.number_format != section.number_format
                || regular.start != eoc_model::SectionBreak::NextPage
                || regular.different_first
                || section.different_first
                || following
                    .attribute((STYLE, "next-style-name"))
                    .is_some_and(|n| n != next)
            {
                return Err(Error::Unsupported);
            }
            if regular.header != section.header || regular.footer != section.footer {
                regular.header.first = section.header.odd;
                regular.footer.first = section.footer.odd;
                regular.different_first = true;
            }
            regular.number_start = section.number_start;
            regular.start = section.start;
            section = regular;
        }
        section.validate()?;
        Ok(Some(section))
    }
}

pub(super) fn read(
    parts: &Parts,
    paragraphs: &[(Node<'_, '_>, ObjectId)],
    model: &mut Model,
) -> Result<()> {
    let Some(&(first, _)) = paragraphs.first() else {
        return Ok(());
    };
    let root = first.document().root_element();
    if !parts.contains(STYLES) {
        if root.descendants().any(|n| {
            n.has_tag_name((STYLE, "style"))
                && n.attribute((STYLE, "family")) == Some("paragraph")
                && n.attribute((STYLE, "master-page-name"))
                    .is_some_and(|v| !v.is_empty())
        }) {
            return Err(Error::InvalidPackage);
        }
        return Ok(());
    }
    let version = root
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?;
    let sheet = odf::styles(parts, version)?;
    let catalog = Catalog::new(root, sheet.root_element())?;
    let body = odf::body(root, crate::DocumentApp::Doc)?;
    let initial = super::units(body).next();
    let mut remaining = MAX_EXPANDED_BYTES;
    for &(p, id) in paragraphs {
        let Some(name) = catalog.master_name(p, Some(p) == initial)? else {
            continue;
        };
        let mut props = model.paragraph_properties(id)?.clone();
        props.section = catalog.section(name, &mut remaining)?.map(Box::new);
        if let Some(section) = props.section.as_deref_mut() {
            catalog.number(p, section)?;
        }
        let running = props.section.is_some();
        model.set_paragraph_properties(id, props)?;
        if running {
            catalog.unread(name, id, model)?;
        }
    }
    Ok(())
}
