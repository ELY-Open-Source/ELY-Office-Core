use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Model, SlideGuide};
use roxmltree::Node;

use super::super::{Opc, picture::set_attribute};
use crate::{
    Error, Parts, Result, slides,
    xml::{Edits, children, parse},
};

const P15: &str = "http://schemas.microsoft.com/office/powerpoint/2012/main";
const PRESENTATION: &str = "{EFAFB233-063F-42B5-8137-9DF3F51BA10A}";
const LAYOUT: &str = "{DCECCB84-F9BA-43D5-87BE-67443E8EF086}";
const MASTER: &str = "{27BBF7A9-308A-43DC-89C8-2F10F3537804}";

fn list<'a, 'i>(root: Node<'a, 'i>, p: &str, uri: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut matches = children(root)
        .filter(|n| n.has_tag_name((p, "extLst")))
        .flat_map(children)
        .filter(|n| {
            n.has_tag_name((p, "ext"))
                && n.attribute("uri")
                    .is_some_and(|s| s.eq_ignore_ascii_case(uri))
        })
        .flat_map(children)
        .filter(|n| n.has_tag_name((P15, "sldGuideLst")));
    let one = matches.next();
    if matches.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(one)
}

fn position(master: i32) -> i64 {
    (i64::from(master) * 3175 + i64::from(master.signum())) / 2
}

fn decode(node: Node<'_, '_>) -> Result<(u32, SlideGuide)> {
    let id = node
        .attribute("id")
        .ok_or(Error::InvalidXml)?
        .parse()
        .map_err(|_| Error::InvalidXml)?;
    let at = position(
        node.attribute("pos")
            .unwrap_or("0")
            .parse()
            .map_err(|_| Error::InvalidXml)?,
    );
    let guide = match node.attribute("orient") {
        Some("horz") => SlideGuide::Horizontal(at),
        Some("vert") | None => SlideGuide::Vertical(at),
        _ => return Err(Error::InvalidXml),
    };
    Ok((id, guide))
}

fn encode(guide: SlideGuide) -> Result<(&'static str, i32)> {
    let (direction, at) = match guide {
        SlideGuide::Horizontal(v) => ("horz", v),
        SlideGuide::Vertical(v) => ("vert", v),
    };
    let value = (i128::from(at) * 2 + i128::from(at.signum()) * 1587) / 3175;
    let master = i32::try_from(value).map_err(|_| Error::Unrepresentable)?;
    if position(master) != at {
        return Err(Error::Unrepresentable);
    }
    Ok((direction, master))
}

fn read(book: &Opc<'_>, path: &str, uri: &str) -> Result<Vec<SlideGuide>> {
    let doc = parse(book.xml(path)?)?;
    let mut ids = BTreeSet::new();
    let mut result = Vec::new();
    if let Some(list) = list(doc.root_element(), book.class.presentation(), uri)? {
        for node in children(list).filter(|n| n.has_tag_name((P15, "guide"))) {
            let (id, guide) = decode(node)?;
            if !ids.insert(id) {
                return Err(Error::InvalidPackage);
            }
            result.push(guide);
        }
    }
    Ok(result)
}

fn parent_paths(book: &Opc<'_>, path: &str) -> Result<[Option<String>; 2]> {
    let layout = book.single_related(path, "slideLayout")?;
    let master = layout
        .as_deref()
        .map(|path| book.single_related(path, "slideMaster"))
        .transpose()?
        .flatten();
    Ok([master, layout])
}

pub(super) fn load(book: &Opc<'_>, model: &mut Model, paths: &[String]) -> Result<()> {
    let global = read(book, book.main, PRESENTATION)?;
    let mut cache = BTreeMap::new();
    let mut total = 0usize;
    for (i, path) in paths.iter().enumerate() {
        let mut guides = Vec::new();
        for (path, uri) in parent_paths(book, path)?.into_iter().zip([MASTER, LAYOUT]) {
            let Some(path) = path else { continue };
            let values = match cache.entry(path) {
                std::collections::btree_map::Entry::Vacant(e) => {
                    let values = read(book, e.key(), uri)?;
                    e.insert(values)
                }
                std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            };
            guides.extend_from_slice(values);
        }
        guides.extend_from_slice(&global);
        total = total.checked_add(guides.len()).ok_or(Error::Limit)?;
        if total > 1_000_000 {
            return Err(Error::Limit);
        }
        if !guides.is_empty() {
            model.set_slide_guides(model.slides()[i], guides)?;
        }
    }
    Ok(())
}

/// Guides that a page takes from its master and layout, before those of the presentation.
pub(crate) fn inherited(parts: &Parts, layout: &str) -> Result<Vec<SlideGuide>> {
    let book = Opc::open(parts)?;
    let mut guides = match book.single_related(layout, "slideMaster")? {
        Some(master) => read(&book, &master, MASTER)?,
        None => Vec::new(),
    };
    guides.extend(read(&book, layout, LAYOUT)?);
    Ok(guides)
}

fn update(book: &Opc<'_>, path: &str, uri: &str, target: &[SlideGuide]) -> Result<String> {
    let doc = parse(book.xml(path)?)?;
    let root = doc.root_element();
    let p = book.class.presentation();
    let drawing = book.class.drawing();
    let existing = list(root, p, uri)?;
    let mut ids = BTreeSet::new();
    let mut edits = Edits::default();
    let mut old = Vec::new();
    if let Some(list) = existing {
        for node in children(list).filter(|n| n.has_tag_name((P15, "guide"))) {
            let (id, guide) = decode(node)?;
            if !ids.insert(id) {
                return Err(Error::InvalidPackage);
            }
            old.push((node, guide));
        }
    }
    let mut left = 0;
    let mut right = target.len();
    let mut end = old.len();
    while left < right && left < end && old[left].1 == target[left] {
        left += 1;
    }
    while right > left && end > left && old[end - 1].1 == target[right - 1] {
        end -= 1;
        right -= 1;
    }
    for (i, &(node, prior)) in old[left..end].iter().enumerate() {
        let Some(&next) = target[left..right].get(i) else {
            edits.replace(node.range(), String::new());
            continue;
        };
        if prior != next {
            let (dir, at) = encode(next)?;
            set_attribute(node, "pos", &at.to_string(), &mut edits)?;
            if node.attribute("orient").unwrap_or("vert") != dir {
                set_attribute(node, "orient", dir, &mut edits)?;
            }
        }
    }
    let mut add = String::new();
    let mut next = 1u32;
    for &guide in target.iter().take(right).skip(end) {
        let (dir, at) = encode(guide)?;
        while ids.contains(&next) {
            next = next.checked_add(1).ok_or(Error::Limit)?;
        }
        ids.insert(next);
        add.push_str(&format!(r#"<p15:guide xmlns:p15="{P15}" id="{next}" orient="{dir}" pos="{at}" userDrawn="1"><p15:clr><a:schemeClr xmlns:a="{drawing}" val="accent1"/></p15:clr></p15:guide>"#));
    }
    if !add.is_empty() {
        if let Some(list) = existing {
            let anchor = old
                .get(end)
                .map(|v| v.0)
                .or_else(|| children(list).find(|n| n.has_tag_name((P15, "extLst"))));
            if let Some(node) = anchor {
                let at = node.range().start;
                edits.replace(at..at, add);
            } else {
                edits.append(list, add)?;
            }
        } else {
            let ext = format!(
                r#"<p:ext xmlns:p="{p}" uri="{uri}"><p15:sldGuideLst xmlns:p15="{P15}">{add}</p15:sldGuideLst></p:ext>"#
            );
            if let Some(list) = children(root).find(|n| n.has_tag_name((p, "extLst"))) {
                edits.append(list, ext)?;
            } else {
                edits.append(root, format!(r#"<p:extLst xmlns:p="{p}">{ext}</p:extLst>"#))?;
            }
        }
    }
    edits.apply(doc.input_text())
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    if before.slides() == after.slides()
        && after.slides().iter().all(|&id| {
            before.slide_guides(id) == after.slide_guides(id)
                && before.page_design(id) == after.page_design(id)
        })
    {
        return Ok(());
    }
    let book = Opc::open(out)?;
    let paths = slides::paths(&book)?;
    if paths.len() != after.slides().len() {
        return Err(Error::InvalidSlideIndex);
    }
    let mut known = BTreeMap::new();
    let mut plan = BTreeMap::new();
    for (&page, path) in after.slides().iter().zip(&paths) {
        let mut guides = after.slide_guides(page)?;
        let [master, layout] = parent_paths(&book, path)?;
        for (parent, uri) in [
            (master, MASTER),
            (layout, LAYOUT),
            (Some(book.main.into()), PRESENTATION),
        ] {
            let Some(part) = parent else { continue };
            if !known.contains_key(&part) {
                known.insert(part.clone(), read(&book, &part, uri)?);
            }
            let length = if uri == PRESENTATION {
                guides.len()
            } else {
                known[&part].len().min(guides.len())
            };
            let (here, tail) = guides.split_at(length);
            if let Some((_, expected)) = plan.get(&part) {
                if here != *expected {
                    return Err(Error::Unrepresentable);
                }
            } else {
                plan.insert(part, (uri, here));
            }
            guides = tail;
        }
    }
    let mut changes = Vec::new();
    for (path, (uri, target)) in plan {
        if target != known[&path] {
            changes.push((path.clone(), update(&book, &path, uri, target)?));
        }
    }
    for (part, text) in changes {
        out.set(&part, text)?;
    }
    Ok(())
}
