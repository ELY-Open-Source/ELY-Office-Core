//! PresentationML §19.5, MS-PPT §2.8.23 and MS-PPTX §2.2.2.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    AnimationBranch as Branch, AnimationBuild as Build, AnimationDirection as Direction,
    AnimationEffect as Effect, AnimationEnd as End, AnimationNext as Next,
    AnimationRestart as Restart, AnimationStart as Start, Model, MotionGuide, MotionOrigin,
    ObjectId, SlideAnimation as EffectNode, SlideId,
};
use roxmltree::Node;

use super::{art, child, order, paths, pictures, required, tree};
use crate::opc::{
    Opc,
    picture::{measure, percentage},
};
use crate::xml::{Edits, escape, parse};
use crate::{Conformance, Error, Parts, Result};

mod builds;
pub(crate) mod calls;
pub(crate) mod common;
mod decode;
mod encode;
mod save;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod tree;

pub(super) use save::{fallback, sync};
pub(crate) use save::{prepare, write};

const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

pub(crate) fn shapes(
    book: &Opc<'_>,
    path: &str,
    root: Node<'_, '_>,
    model: &Model,
    ids: &[ObjectId],
) -> Result<BTreeMap<u32, ObjectId>> {
    let p = book.class.presentation();
    let slide = tree(root.document(), p, "sld")?;
    let reader = pictures::Page {
        book,
        path,
        source: None,
        slide,
        before: model,
        after: model,
        ids: &[],
        target: &[],
    };
    let mut ids = art::complete(model, order::roots(model, ids)?)?.into_iter();
    let mut result = BTreeMap::new();
    let mut assigned = BTreeSet::new();
    for node in art::order(slide, p)? {
        let spid = art::property(node, p)?
            .and_then(|n| n.attribute("id"))
            .map(|s| s.trim().parse::<u32>().map_err(|_| Error::Unrepresentable))
            .transpose()?;
        if let Some(key) = spid
            && !assigned.insert(key)
        {
            return Err(Error::Unrepresentable);
        }
        if reader.slot(node)?.is_some() {
            let id = ids.next().ok_or(Error::Unrepresentable)?;
            if let Some(key) = spid {
                result.insert(key, id);
            }
        }
    }
    if ids.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(result)
}

pub(super) fn timing<'a, 'i>(root: Node<'a, 'i>, p: &str) -> Result<Option<Node<'a, 'i>>> {
    for wrapper in root
        .children()
        .filter(|n| n.has_tag_name((MC, "AlternateContent")))
    {
        if let Some(choice) = wrapper.children().find(|n| {
            n.has_tag_name((MC, "Choice"))
                && n.attribute("Requires")
                    .is_some_and(|v| n.lookup_namespace_uri(Some(v.trim())) == Some(P14))
        }) && let Some(node) = child(choice, p, "timing")?
        {
            return Ok(Some(node));
        }
    }
    child(root, p, "timing")
}

pub(crate) fn read(parts: &Parts, model: &mut Model, start: usize) -> Result<()> {
    let book = Opc::open(parts)?;
    let p = book.class.presentation();
    let names = paths(&book)?;
    let active = names
        .get(start..)
        .and_then(|rest| rest.get(..model.slides().len()))
        .ok_or(Error::InvalidSlideIndex)?;
    let pages = model.page_objects()?;
    for (index, path) in active.iter().enumerate() {
        let page = model.slides()[index];
        let source = book.xml(path)?;
        if !source.contains("timing") {
            continue;
        }
        let doc = parse(source)?;
        let root = doc.root_element();
        let Some(node) = timing(root, p)? else {
            continue;
        };
        let shapes = match shapes(&book, path, root, model, &pages[&page]) {
            Ok(value) => value,
            Err(Error::Unsupported | Error::Unrepresentable) => {
                common::report(model, page, path, node)?;
                continue;
            }
            Err(e) => return Err(e),
        };
        let parsed = decode::scan(node, book.class, &shapes, model, page)?;
        for issue in parsed.unsupported {
            common::report(model, page, path, issue)?;
        }
        if !parsed.effects.is_empty() {
            model.set_slide_animations(
                page,
                parsed.effects.into_iter().map(|(_, value)| value).collect(),
            )?;
        }
        for item in calls::begun(node, p) {
            if let Some(&id) = shapes.get(&item.spid) {
                model.record_media_start(id, item.start)?;
            }
        }
    }
    Ok(())
}
