use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    CustomShow, Model, ObjectId, ShowAction, SlideId, SlideNavigation, SlideSection, SlideSize,
};
use roxmltree::Node;

use super::super::{Opc, attach, picture::set_attribute, relationship};
use crate::xml::{self, Edits, children, escape, parse};
use crate::{Error, Parts, Result, slides};

pub(super) const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";
const SECTIONS: &str = "{521415D9-36F7-43E2-AB2F-B90AF26B5E84}";
const JUMP: &str = "ppaction://hlinksldjump";

pub(super) fn one<'a, 'i>(
    node: Node<'a, 'i>,
    ns: &str,
    name: &str,
) -> Result<Option<Node<'a, 'i>>> {
    let mut hits = children(node).filter(|n| n.has_tag_name((ns, name)));
    let first = hits.next();
    if hits.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(first)
}

fn required<'a, 'i>(node: Node<'a, 'i>, ns: &str, name: &str) -> Result<Node<'a, 'i>> {
    one(node, ns, name)?.ok_or(Error::InvalidXml)
}

pub(super) fn number(node: Node<'_, '_>, attr: &str) -> Result<u32> {
    node.attribute(attr)
        .ok_or(Error::InvalidXml)?
        .parse()
        .map_err(|_| Error::InvalidXml)
}

pub(crate) fn read_properties(
    parts: &Parts,
    model: &mut Model,
    start: usize,
    total: usize,
) -> Result<()> {
    let book = Opc::open(parts)?;
    let doc = parse(book.xml(book.main)?)?;
    let p = book.class.presentation();
    let size = match one(doc.root_element(), p, "sldSz")? {
        None => SlideSize {
            width_emu: 9144000,
            height_emu: 6858000,
        },
        Some(s) => SlideSize {
            width_emu: number(s, "cx")?.into(),
            height_emu: number(s, "cy")?.into(),
        },
    };
    model.set_slide_size(size)?;
    let root = doc.root_element();
    let first_number = root
        .attribute("firstSlideNum")
        .map(|n| n.trim().parse().map_err(|_| Error::InvalidXml))
        .transpose()?
        .unwrap_or(1);
    let notes_size = one(root, p, "notesSz")?
        .map(|n| -> Result<_> {
            Ok(SlideSize {
                width_emu: number(n, "cx")?.into(),
                height_emu: number(n, "cy")?.into(),
            })
        })
        .transpose()?;
    model.set_slide_setup(eoc_model::SlideSetup {
        first_number,
        notes_size,
    })?;
    let paths = slides::paths(&book)?;
    if paths.len() != total || start + model.slides().len() > total {
        return Err(Error::InvalidSlideIndex);
    }
    super::guides::load(&book, model, &paths[start..start + model.slides().len()])?;
    for (i, path) in paths
        .iter()
        .skip(start)
        .take(model.slides().len())
        .enumerate()
    {
        let page = parse(book.xml(path)?)?;
        match page.root_element().attribute("show") {
            Some("false" | "0") => model.set_slide_hidden(model.slides()[i], true)?,
            Some("true" | "1") | None => {}
            _ => return Err(Error::InvalidXml),
        }
    }
    Ok(())
}

pub(super) fn section_list<'a, 'i>(root: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let mut all = root
        .descendants()
        .filter(|n| n.has_tag_name((P14, "sectionLst")) && xml::selected(*n));
    let first = all.next();
    if all.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(first)
}

pub(super) fn properties<'a, 'i>(root: Node<'a, 'i>, p: &str) -> Vec<Node<'a, 'i>> {
    let mut out = Vec::new();
    let Some(tree) = root
        .descendants()
        .find(|n| n.has_tag_name((p, "spTree")) && xml::selected(*n))
    else {
        return out;
    };
    let mut stack: Vec<_> = children(tree)
        .filter(Node::is_element)
        .map(|n| (n, false))
        .collect();
    stack.reverse();
    while let Some((node, done)) = stack.pop() {
        if node.has_tag_name((p, "grpSp")) && !done {
            stack.push((node, true));
            let start = stack.len();
            stack.extend(children(node).filter(Node::is_element).map(|n| (n, false)));
            stack[start..].reverse();
            continue;
        }
        if node.tag_name().namespace() != Some(p)
            || !matches!(
                node.tag_name().name(),
                "sp" | "cxnSp" | "pic" | "graphicFrame" | "grpSp"
            )
        {
            continue;
        }
        if let Some(prop) = children(node)
            .flat_map(children)
            .find(|n| n.has_tag_name((p, "cNvPr")))
        {
            out.push(prop);
        }
    }
    out
}

pub(crate) fn read_navigation(
    parts: &Parts,
    pages: &[(SlideId, Vec<ObjectId>)],
) -> Result<SlideNavigation> {
    let book = Opc::open(parts)?;
    let p = book.class.presentation();
    let r = book.class.rel();
    let mut nav = SlideNavigation::default();
    let mut names = BTreeMap::new();
    let paths = slides::paths(&book)?;
    if paths.len() != pages.len() {
        return Err(Error::InvalidSlideIndex);
    }
    let doc = parse(book.xml(book.main)?)?;
    let root = doc.root_element();
    let Some(list) = one(root, p, "sldIdLst")? else {
        return Ok(nav);
    };
    let mut nums = BTreeMap::new();
    let mut rels = BTreeMap::new();
    for (i, n) in children(list)
        .filter(|n| n.has_tag_name((p, "sldId")))
        .enumerate()
    {
        let id = n.attribute((r, "id")).ok_or(Error::InvalidPackage)?;
        let page = pages.get(i).ok_or(Error::InvalidSlideIndex)?.0;
        if nums.insert(number(n, "id")?, i).is_some() || rels.insert(id, page).is_some() {
            return Err(Error::InvalidPackage);
        }
    }
    if let Some(lst) = one(root, p, "custShowLst")? {
        let mut used = BTreeSet::new();
        for item in children(lst).filter(|n| n.has_tag_name((p, "custShow"))) {
            let id = number(item, "id")?;
            if !used.insert(id) {
                return Err(Error::InvalidPackage);
            }
            let name = item.attribute("name").ok_or(Error::InvalidXml)?.to_owned();
            names.insert(id, name.clone());
            let list = required(item, p, "sldLst")?;
            let mut slides = Vec::new();
            for page in children(list).filter(|n| n.has_tag_name((p, "sld"))) {
                let rel = page.attribute((r, "id")).ok_or(Error::InvalidXml)?;
                slides.push(*rels.get(rel).ok_or(Error::InvalidSlideIndex)?);
            }
            nav.shows.push(CustomShow { name, slides });
        }
    }
    if let Some(lst) = section_list(root)? {
        let mut next = None;
        for section in children(lst).filter(|n| n.has_tag_name((P14, "section"))) {
            let name = section
                .attribute("name")
                .ok_or(Error::InvalidXml)?
                .to_owned();
            let list = required(section, P14, "sldIdLst")?;
            let mut first = None;
            for n in children(list).filter(|n| n.has_tag_name((P14, "sldId"))) {
                let i = *nums
                    .get(&number(n, "id")?)
                    .ok_or(Error::InvalidSlideIndex)?;
                if next.is_some_and(|n| n != i) {
                    return Err(Error::InvalidSlideIndex);
                }
                first.get_or_insert(pages[i].0);
                next = Some(i + 1);
            }
            if let Some(first) = first {
                nav.sections.push(SlideSection { name, first });
            }
        }
        if next.is_some_and(|n| n != pages.len()) {
            return Err(Error::InvalidSlideIndex);
        }
    }
    let by_path: BTreeMap<_, _> = paths
        .iter()
        .map(String::as_str)
        .zip(pages.iter().map(|v| v.0))
        .collect();
    for (path, (_, objects)) in paths.iter().zip(pages) {
        if !book.xml(path)?.contains("ppaction://") {
            continue;
        }
        let slide = parse(book.xml(path)?)?;
        let props = properties(slide.root_element(), p);
        if props.len() != objects.len() {
            continue;
        }
        for (prop, &id) in props.into_iter().zip(objects) {
            let Some(link) = one(prop, book.class.drawing(), "hlinkClick")? else {
                continue;
            };
            if let Some(action) = link
                .attribute("action")
                .and_then(|value| super::show::action(value, &names))
            {
                nav.actions.insert(id, action);
            } else if link.attribute("action") == Some(JUMP)
                && let Some(rel) = link.attribute((r, "id"))
                && !slides::broken_link(&book, path, link)?
            {
                let dest = book.related(path, rel, "slide")?;
                if let Some(&target) = by_path.get(dest.as_str()) {
                    nav.links.insert(id, target);
                }
            }
        }
    }
    super::show::read(&book, &names, &mut nav)?;
    Ok(nav)
}

pub(super) fn visibility(out: &mut Parts, path: &str, hidden: bool) -> Result<()> {
    let doc = parse(out.text(path)?)?;
    let mut edits = Edits::default();
    set_attribute(
        doc.root_element(),
        "show",
        if hidden { "0" } else { "1" },
        &mut edits,
    )?;
    out.set(path, edits.apply(doc.input_text())?)
}

pub(super) fn setup(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    edits: &mut Edits,
) -> Result<()> {
    let old = before.slide_setup();
    let new = after.slide_setup();
    let document = parse(book.xml(book.main)?)?;
    let root = document.root_element();
    if old.first_number != new.first_number {
        if !(0..=9999).contains(&new.first_number) {
            return Err(Error::Unrepresentable);
        }
        set_attribute(root, "firstSlideNum", &new.first_number.to_string(), edits)?;
    }
    if old.notes_size != new.notes_size {
        let size = new.notes_size.ok_or(Error::Unrepresentable)?;
        if size.width_emu.max(size.height_emu) > u32::MAX as u64 {
            return Err(Error::Unrepresentable);
        }
        let node = required(root, book.class.presentation(), "notesSz")?;
        set_attribute(node, "cx", &size.width_emu.to_string(), edits)?;
        set_attribute(node, "cy", &size.height_emu.to_string(), edits)?;
    }
    Ok(())
}

pub(super) fn resize(book: &Opc<'_>, size: SlideSize, edits: &mut Edits) -> Result<()> {
    let p = book.class.presentation();
    let doc = parse(book.xml(book.main)?)?;
    let root = doc.root_element();
    let width = size.width_emu;
    let height = size.height_emu;
    if !(914400..=51206400).contains(&width) || !(914400..=51206400).contains(&height) {
        return Err(Error::Unrepresentable);
    }
    if let Some(node) = one(root, p, "sldSz")? {
        set_attribute(node, "cx", &width.to_string(), edits)?;
        set_attribute(node, "cy", &height.to_string(), edits)?;
        if node.attribute("type").is_some() {
            set_attribute(node, "type", "custom", edits)?;
        }
    } else {
        let at = required(root, p, "notesSz")?.range().start;
        edits.replace(
            at..at,
            format!(r#"<p:sldSz xmlns:p="{p}" cx="{width}" cy="{height}"/>"#),
        );
    }
    Ok(())
}

pub(super) fn shows(
    book: &Opc<'_>,
    after: &Model,
    rels: &BTreeMap<SlideId, String>,
    edits: &mut Edits,
) -> Result<()> {
    let p = book.class.presentation();
    let r = book.class.rel();
    let doc = parse(book.xml(book.main)?)?;
    let root = doc.root_element();
    let previous = one(root, p, "custShowLst")?;
    let mut old = BTreeMap::new();
    let mut used = BTreeSet::new();
    if let Some(list) = previous {
        for item in children(list).filter(Node::is_element) {
            if !item.has_tag_name((p, "custShow"))
                || children(item)
                    .filter(Node::is_element)
                    .any(|n| !n.has_tag_name((p, "sldLst")))
            {
                return Err(Error::Unrepresentable);
            }
            let name = item.attribute("name").ok_or(Error::InvalidXml)?;
            let id = number(item, "id")?;
            old.insert(name, id);
            used.insert(id);
        }
    }
    let mut free = (0..=u32::MAX).filter(|i| !used.contains(i));
    let mut text = String::new();
    if !after.custom_shows().is_empty() {
        text.push_str(&format!(r#"<p:custShowLst xmlns:p="{p}" xmlns:r="{r}">"#));
        for show in after.custom_shows() {
            let id = match old.remove(show.name.as_str()) {
                Some(id) => id,
                None => free.next().ok_or(Error::Limit)?,
            };
            text.push_str(&format!(
                r#"<p:custShow name="{}" id="{id}"><p:sldLst>"#,
                escape(&show.name)?
            ));
            for page in &show.slides {
                let rel = rels.get(page).ok_or(Error::InvalidSlideIndex)?;
                text.push_str(&format!(r#"<p:sld r:id="{}"/>"#, escape(rel)?));
            }
            text.push_str("</p:sldLst></p:custShow>");
        }
        text.push_str("</p:custShowLst>");
    }
    if let Some(list) = previous {
        edits.replace(list.range(), text);
    } else if !text.is_empty() {
        if let Some(anchor) = children(root).find(|n| {
            n.tag_name().namespace() == Some(p)
                && matches!(
                    n.tag_name().name(),
                    "photoAlbum"
                        | "custDataLst"
                        | "kinsoku"
                        | "defaultTextStyle"
                        | "modifyVerifier"
                        | "extLst"
                )
        }) {
            let at = anchor.range().start;
            edits.replace(at..at, text);
        } else {
            edits.append(root, text)?;
        }
    }
    Ok(())
}

pub(super) fn sections(
    book: &Opc<'_>,
    after: &Model,
    numbers: &BTreeMap<SlideId, u32>,
    edits: &mut Edits,
) -> Result<()> {
    let p = book.class.presentation();
    let doc = parse(book.xml(book.main)?)?;
    let root = doc.root_element();
    let previous = section_list(root)?;
    let mut old = BTreeMap::new();
    let mut used = BTreeSet::new();
    if let Some(list) = previous {
        for node in children(list).filter(Node::is_element) {
            if !node.has_tag_name((P14, "section"))
                || children(node)
                    .filter(Node::is_element)
                    .any(|n| !n.has_tag_name((P14, "sldIdLst")))
            {
                return Err(Error::Unrepresentable);
            }
            let id = node.attribute("id").ok_or(Error::InvalidXml)?;
            if !used.insert(id.to_ascii_uppercase()) {
                return Err(Error::InvalidPackage);
            }
            if let Some(first) =
                children(required(node, P14, "sldIdLst")?).find(|n| n.has_tag_name((P14, "sldId")))
            {
                old.insert(number(first, "id")?, id);
            }
        }
    }
    if after.slide_sections().is_empty() {
        if let Some(list) = previous {
            let owner = list.parent_element().ok_or(Error::InvalidXml)?;
            if owner.attribute("uri") != Some(SECTIONS)
                || owner.children().filter(Node::is_element).count() != 1
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(owner.range(), String::new());
        }
        return Ok(());
    }
    let mut free = (1..=u32::MAX)
        .map(|i| format!("{{E0C50001-0000-4000-8000-{i:012X}}}"))
        .filter(|id| !used.contains(id));
    let mut text = format!(r#"<p14:sectionLst xmlns:p14="{P14}">"#);
    let mut groups = after.slide_sections().iter().peekable();
    let mut active = false;
    for page in after.slides() {
        let num = numbers.get(page).ok_or(Error::InvalidSlideIndex)?;
        if let Some(section) = groups.next_if(|s| s.first == *page) {
            if active {
                text.push_str("</p14:sldIdLst></p14:section>");
            }
            let id = match old.get(num) {
                Some(id) => escape(id)?,
                None => free.next().ok_or(Error::Limit)?,
            };
            text.push_str(&format!(
                r#"<p14:section name="{}" id="{id}"><p14:sldIdLst>"#,
                escape(&section.name)?
            ));
            active = true;
        }
        if active {
            text.push_str(&format!(r#"<p14:sldId id="{num}"/>"#));
        }
    }
    if !active || groups.next().is_some() {
        return Err(Error::InvalidSlideIndex);
    }
    text.push_str("</p14:sldIdLst></p14:section></p14:sectionLst>");
    if let Some(list) = previous {
        edits.replace(list.range(), text);
    } else {
        let xml = format!(r#"<p:ext xmlns:p="{p}" uri="{SECTIONS}">{text}</p:ext>"#);
        if let Some(list) = one(root, p, "extLst")? {
            edits.append(list, xml)?;
        } else {
            edits.append(root, format!(r#"<p:extLst xmlns:p="{p}">{xml}</p:extLst>"#))?;
        }
    }
    Ok(())
}

#[derive(PartialEq)]
enum Click<'a> {
    Page(SlideId),
    Show(&'a ShowAction),
}

fn click(model: &Model, id: ObjectId) -> Result<Option<Click<'_>>> {
    Ok(match model.slide_link(id)? {
        Some(page) => Some(Click::Page(page)),
        None => model.show_action(id)?.map(Click::Show),
    })
}

pub(super) fn links(
    out: &mut Parts,
    path: &str,
    targets: &BTreeMap<SlideId, String>,
    shows: &BTreeMap<String, u32>,
    before: &Model,
    after: &Model,
    ids: &[ObjectId],
) -> Result<()> {
    let mut desired = Vec::new();
    let mut change = false;
    for id in crate::slides::ordered_objects(after, crate::slides::order::roots(after, ids)?)? {
        let to = click(after, id)?;
        let source = if before.object(id).is_ok() {
            id
        } else {
            after.copy_source(id).unwrap_or(id)
        };
        let old = if before.object(source).is_ok() {
            click(before, source)?
        } else {
            None
        };
        change |= to != old;
        desired.push((old, to));
    }
    if !change {
        return Ok(());
    }
    let book = Opc::open(out)?;
    let (p, a, r) = (
        book.class.presentation(),
        book.class.drawing(),
        book.class.rel(),
    );
    let doc = parse(book.xml(path)?)?;
    let props = properties(doc.root_element(), p);
    if props.len() != desired.len() {
        return Err(Error::Unrepresentable);
    }
    let rels = relationship::path(path);
    let types = parse(book.xml(super::TYPES)?)?;
    let reserved = attach::reserved_parts(&book, out, types.root_element());
    let ids = attach::reserved_ids(out, path, r, &rels, &reserved)?;
    let mut free = (1..=u16::MAX)
        .map(|i| format!("rIdJump{i}"))
        .filter(|id| !ids.contains(id));
    let mut edits = Edits::default();
    let mut new_links = String::new();
    let mut deleted = BTreeSet::new();
    let mut destinations = BTreeMap::new();
    for (prop, (old, to)) in props.into_iter().zip(desired) {
        if old == to {
            continue;
        }
        let previous = one(prop, a, "hlinkClick")?;
        if let Some(link) = previous {
            let current = link.attribute("action").ok_or(Error::Unrepresentable)?;
            if old.is_none() || current != JUMP && !super::show::native(current) {
                return Err(Error::Unrepresentable);
            }
            if slides::broken_link(&book, path, link)? {
                return Err(Error::Unrepresentable);
            }
            let id = link.attribute((r, "id")).unwrap_or("");
            if !id.is_empty() {
                deleted.insert(id.to_owned());
            }
        }
        if let Some(to) = to {
            let (id, action) = match to {
                Click::Show(action) => (String::new(), super::show::encode(action, shows)?),
                Click::Page(page) => {
                    let target = targets.get(&page).ok_or(Error::InvalidSlideIndex)?;
                    let id = match destinations.entry(page) {
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            let id = free.next().ok_or(Error::Limit)?;
                            new_links.push_str(&attach::relationship_xml(
                                book.class, &id, target, "slide",
                            )?);
                            entry.insert(id)
                        }
                        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                    };
                    (id.clone(), JUMP.to_owned())
                }
            };
            if let Some(node) = previous {
                set_attribute(node, "action", &action, &mut edits)?;
                if let Some(link) = node.attribute_node((r, "id")) {
                    edits.replace(link.range_value(), id);
                } else {
                    let prefix = node.lookup_prefix(r).ok_or(Error::Unrepresentable)?;
                    set_attribute(node, &format!("{prefix}:id"), &id, &mut edits)?;
                }
            } else {
                let link = format!(
                    r#"<a:hlinkClick xmlns:a="{a}" xmlns:r="{r}" r:id="{id}" action="{}"/>"#,
                    escape(&action)?
                );
                if let Some(first) = prop.children().find(Node::is_element) {
                    let at = first.range().start;
                    edits.replace(at..at, link);
                } else {
                    edits.append(prop, link)?;
                }
            }
        } else if let Some(node) = previous {
            if node.children().any(|n| n.is_element()) {
                return Err(Error::Unrepresentable);
            }
            edits.replace(node.range(), String::new());
        }
    }
    let page = edits.apply(doc.input_text())?;
    let next = parse(&page)?;
    for attr in next
        .descendants()
        .flat_map(|n| n.attributes())
        .filter(|attr| attr.namespace() == Some(r))
    {
        deleted.remove(attr.value());
    }
    let mut xml = attach::append_relationships(out, &rels, new_links)?;
    if !deleted.is_empty() {
        let links = parse(&xml)?;
        let mut edits = Edits::default();
        for node in links
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((relationship::NS, "Relationship")))
        {
            if node.attribute("Id").is_some_and(|id| deleted.remove(id)) {
                if node.has_children() || node.attributes().len() > 4 {
                    return Err(Error::Unrepresentable);
                }
                edits.replace(node.range(), String::new());
            }
        }
        if !deleted.is_empty() {
            return Err(Error::InvalidPackage);
        }
        xml = edits.apply(&xml)?;
    }
    out.set(path, page)?;
    if out.contains(&rels) {
        out.set(&rels, xml)
    } else {
        out.add(&rels, xml)
    }
}
