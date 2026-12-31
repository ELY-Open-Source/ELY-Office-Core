use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Model, SlideId};

use super::super::{Opc, attach, relationship};
use super::{SLIDE, navigation};
use crate::xml::{Edits, children, escape, parse};
use crate::{Error, Parts, Result, slides};

struct Pages {
    offsets: BTreeMap<SlideId, usize>,
    paths: BTreeMap<SlideId, String>,
    numbers: BTreeMap<SlideId, u32>,
    rels: BTreeMap<SlideId, String>,
}

impl Pages {
    fn read(book: &Opc<'_>, model: &Model) -> Result<Self> {
        let mut pages = Self {
            offsets: BTreeMap::new(),
            paths: BTreeMap::new(),
            numbers: BTreeMap::new(),
            rels: BTreeMap::new(),
        };
        let doc = parse(book.xml(book.main)?)?;
        let nodes = super::pages(book, doc.root_element())?;
        if nodes.len() != model.slides().len() {
            return Err(Error::InvalidSlideIndex);
        }
        for (index, (page, &id)) in nodes.into_iter().zip(model.slides()).enumerate() {
            pages.offsets.insert(id, index);
            pages.paths.insert(id, page.path);
            let n = page
                .node
                .attribute("id")
                .ok_or(Error::InvalidPackage)?
                .parse()
                .map_err(|_| Error::InvalidPackage)?;
            pages.numbers.insert(id, n);
            pages.rels.insert(id, page.rel.to_owned());
        }
        Ok(pages)
    }

    fn append(
        &mut self,
        book: &Opc<'_>,
        out: &mut Parts,
        before: &Model,
        after: &Model,
    ) -> Result<()> {
        let p = book.class.presentation();
        let r = book.class.rel();
        let used: BTreeSet<_> = self.numbers.values().copied().collect();
        let mut free = (256..=2_147_483_647u32).filter(|n| !used.contains(n));
        let mut xml = String::new();
        let mut remaining = crate::MAX_EXPANDED_BYTES;
        for &page in after.slides() {
            if self.offsets.contains_key(&page) {
                continue;
            }
            let number = free.next().ok_or(Error::Limit)?;
            let origin = after
                .slide_source(page)
                .filter(|id| before.slides().contains(id));
            let old = origin.map(|id| self.paths[&id].as_str());
            let source = match old {
                Some(path) => book.xml(path)?.to_owned(),
                None => format!(
                    r#"<p:sld xmlns:p="{p}"><p:cSld>{}</p:cSld></p:sld>"#,
                    slides::EMPTY_TREE
                ),
            };
            remaining = remaining.checked_sub(source.len()).ok_or(Error::Limit)?;
            let rel = attach::attach_part(
                book,
                out,
                book.main,
                "slide",
                "xml",
                SLIDE,
                source.into_bytes(),
            )?;
            let path = Opc::open(out)?.related(book.main, &rel, "slide")?;
            let rel_path = relationship::path(&path);
            if let Some(from) = old {
                copy_edges(book, from, &path, number, out)?;
            } else if let Some(from) = before.slides().first()
                && let Some(layout) = book.single_related(&self.paths[from], "slideLayout")?
            {
                let link = attach::relationship_xml(book.class, "rId1", &layout, "slideLayout")?;
                out.add(
                    &rel_path,
                    attach::append_relationships(out, &rel_path, link)?,
                )?;
            }
            slides::write_added(book, out, before, after, origin.zip(old), page, &path)?;
            let index = self.offsets.len();
            self.offsets.insert(page, index);
            self.paths.insert(page, path);
            self.numbers.insert(page, number);
            xml.push_str(&format!(
                r#"<p:sldId xmlns:p="{p}" xmlns:r="{r}" id="{number}" r:id="{}"/>"#,
                escape(&rel)?
            ));
            self.rels.insert(page, rel);
        }
        if !xml.is_empty() {
            let doc = parse(out.text(book.main)?)?;
            let mut edits = Edits::default();
            let root = doc.root_element();
            if let Some(list) = children(root).find(|n| n.has_tag_name((p, "sldIdLst"))) {
                edits.append(list, xml)?;
            } else if let Some(at) = children(root)
                .find(|n| n.has_tag_name((p, "sldSz")) || n.has_tag_name((p, "notesSz")))
            {
                let pos = at.range().start;
                edits.replace(
                    pos..pos,
                    format!(r#"<p:sldIdLst xmlns:p="{p}">{xml}</p:sldIdLst>"#),
                );
            } else {
                return Err(Error::InvalidPackage);
            }
            out.set(book.main, edits.apply(doc.input_text())?)?;
        }
        Ok(())
    }
}

fn copy_edges(book: &Opc<'_>, from: &str, to: &str, number: u32, out: &mut Parts) -> Result<()> {
    let path = relationship::path(from);
    if !book.parts.contains(&path) {
        return Ok(());
    }
    let doc = parse(book.xml(&path)?)?;
    let mut edits = Edits::default();
    for node in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((relationship::NS, "Relationship")))
    {
        let id = node.attribute("Id").ok_or(Error::InvalidPackage)?;
        let edge = book
            .links
            .get(from)
            .and_then(|m| m.get(id))
            .ok_or(Error::InvalidPackage)?;
        if let Some(new) = slides::review::copy_private(book, out, from, to, edge, number)? {
            let target = crate::xml::unqualified(node, "Target").ok_or(Error::InvalidPackage)?;
            edits.replace(target.range_value(), format!("/{}", escape(&new)?));
            continue;
        }
        if edge.external {
            continue;
        }
        let (target, fragment) = edge
            .target
            .split_once('#')
            .map_or((edge.target.as_str(), ""), |(head, _)| {
                (head, &edge.target[head.len()..])
            });
        if target.is_empty()
            || target.starts_with('/')
            || from.rsplit_once('/').map(|v| v.0) == to.rsplit_once('/').map(|v| v.0)
        {
            continue;
        }
        let full = relationship::resolve(from, target)?;
        let attr = node.attribute_node("Target").ok_or(Error::InvalidPackage)?;
        edits.replace(
            attr.range_value(),
            format!("/{}{}", escape(&full)?, escape(fragment)?),
        );
    }
    out.add(&relationship::path(to), edits.apply(doc.input_text())?)
}

pub(crate) fn write_properties(
    source: &Parts,
    out: &mut Parts,
    before: &Model,
    after: &Model,
) -> Result<()> {
    properties(source, out, before, after, false)?;
    super::show::write(out, before, after)
}

pub(crate) fn converted(out: &mut Parts, after: &Model) -> Result<()> {
    // Conversion already allocated every page and its layout in display order.
    let before = Model::default();
    properties(&out.clone(), out, &before, after, true)?;
    super::show::write(out, &before, after)
}

fn properties(
    source: &Parts,
    out: &mut Parts,
    before: &Model,
    after: &Model,
    prepared: bool,
) -> Result<()> {
    let order = !prepared && before.slides() != after.slides();
    let sections = before.slide_sections() != after.slide_sections()
        || order && !after.slide_sections().is_empty();
    let shows = before.custom_shows() != after.custom_shows();
    let size = before.slide_size() != after.slide_size();
    let setup = before.slide_setup() != after.slide_setup();
    let mut local = false;
    for &page in after.slides() {
        if order || (!prepared && before.slide_hidden(page)?) != after.slide_hidden(page)? {
            local = true;
            break;
        }
    }
    if !local && !sections && !shows && !size && !setup {
        for &id in after.order() {
            if after.slide_link(id)?.is_some()
                || after.show_action(id)?.is_some()
                || (before.object(id).is_ok()
                    && (before.slide_link(id)?.is_some() || before.show_action(id)?.is_some()))
            {
                local = true;
                break;
            }
        }
        if !local {
            return Ok(());
        }
    }
    let book = Opc::open(source)?;
    let mut pages = Pages::read(&book, if prepared { after } else { before })?;
    if order {
        pages.append(&book, out, before, after)?;
        crate::graft::retarget(out, &pages.paths, before, after)?;
    }
    for &page in after.slides() {
        let path = pages.paths.get(&page).ok_or(Error::InvalidSlideIndex)?;
        let old = if before.slides().contains(&page) {
            Some(page)
        } else {
            after
                .slide_source(page)
                .filter(|id| before.slides().contains(id))
        };
        let hidden = after.slide_hidden(page)?;
        if old
            .map(|id| before.slide_hidden(id))
            .transpose()?
            .unwrap_or(false)
            != hidden
        {
            navigation::visibility(out, path, hidden)?;
        }
    }
    if size || sections || shows || setup {
        let updated = Opc::open(out)?;
        let mut edits = Edits::default();
        if setup {
            navigation::setup(&updated, before, after, &mut edits)?;
        }
        if size {
            navigation::resize(
                &updated,
                after.slide_size().ok_or(Error::InvalidSlideIndex)?,
                &mut edits,
            )?;
        }
        if shows {
            navigation::shows(&updated, after, &pages.rels, &mut edits)?;
        }
        if sections {
            navigation::sections(&updated, after, &pages.numbers, &mut edits)?;
        }
        out.set(book.main, edits.apply(updated.xml(book.main)?)?)?;
    }
    let groups = after.page_objects()?;
    let ids = super::show::ids(&Opc::open(out)?)?;
    for &page in after.slides() {
        let path = pages.paths.get(&page).ok_or(Error::InvalidSlideIndex)?;
        navigation::links(out, path, &pages.paths, &ids, before, after, &groups[&page])?;
    }
    if shows {
        super::show::check_removed(&book, out)?;
    }
    if order {
        let indices = after
            .slides()
            .iter()
            .map(|page| {
                pages
                    .offsets
                    .get(page)
                    .copied()
                    .ok_or(Error::InvalidSlideIndex)
            })
            .collect::<Result<Vec<_>>>()?;
        super::reorder(out, &indices)?;
    }
    let current = Opc::open(out)?;
    if slides::paths(&current)?
        .iter()
        .ne(after.slides().iter().map(|id| &pages.paths[id]))
    {
        return Err(Error::InvalidSlideIndex);
    }
    Ok(())
}
