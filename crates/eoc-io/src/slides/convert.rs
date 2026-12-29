use eoc_model::{Model, Object};

use super::{required, shape_xml, tree};
use crate::opc::{self, Opc, TYPES, relationship};
use crate::xml::{Edits, children, parse};
use crate::{Conformance, DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result, textbox};

fn path(number: usize) -> String {
    format!("ppt/slides/slide{number}.xml")
}

// Replace all three references to the blank page together.
fn index(blank: &Parts, out: &mut Parts, count: usize) -> Result<String> {
    let book = Opc::open(blank)?;
    let p = book.class.presentation();
    let r = book.class.rel();
    let main = parse(book.xml(book.main)?)?;
    let list = required(main.root_element(), p, "sldIdLst")?;
    let slot = required(list, p, "sldId")?;
    let id = slot.attribute((r, "id")).ok_or(Error::InvalidPackage)?;
    let first = book.related(book.main, id, "slide")?;
    out.remove(&first)?;
    out.remove(&relationship::path(&first))?;
    if count == 1 {
        return Ok(first);
    }
    // Each slide needs one XML part and one relationship part.
    let available = usize::from(u16::MAX)
        .checked_sub(out.entries().len())
        .ok_or(Error::Limit)?;
    if count > available / 2 {
        return Err(Error::Limit);
    }

    let rels = relationship::path(book.main);
    let links = parse(book.xml(&rels)?)?;
    let link = children(links.root_element())
        .find(|n| {
            n.has_tag_name((relationship::NS, "Relationship")) && n.attribute("Id") == Some(id)
        })
        .ok_or(Error::InvalidPackage)?;
    let types = parse(book.xml(TYPES)?)?;
    let declaration = opc::declaration(types.root_element(), &first)?;
    let kind = declaration
        .attribute("ContentType")
        .ok_or(Error::InvalidPackage)?;

    let mut slides = String::new();
    let mut targets = String::new();
    let mut overrides = String::new();
    for number in 1..=count {
        let slide_id = number + 255;
        let target = path(number);
        slides.push_str(&format!(r#"<p:sldId id="{slide_id}" r:id="s{number}"/>"#));
        targets.push_str(&format!(
            r#"<Relationship Id="s{number}" Type="{r}/slide" Target="/{target}"/>"#
        ));
        overrides.push_str(&opc::override_xml(&target, kind)?);
    }
    for (name, old, new) in [
        (book.main, slot, slides),
        (rels.as_str(), link, targets),
        (TYPES, declaration, overrides),
    ] {
        let mut edits = Edits::default();
        edits.replace(old.range(), new);
        out.set(name, edits.apply(book.xml(name)?)?)?;
    }
    Ok(first)
}

pub(crate) fn build(model: &Model, class: Conformance) -> Result<Parts> {
    if model.has_styles() {
        return Err(Error::Unrepresentable);
    }
    let blank = opc::blank(DocumentApp::Show, class)?;
    let mut out = blank.clone();
    let first = index(&blank, &mut out, model.slides().len())?;
    let layout = blank.text(&relationship::path(&first))?;
    let template = blank.text(&first)?;
    let doc = parse(template)?;
    let p = class.presentation();
    let group = tree(&doc, p, "sld")?;
    let name = required(doc.root_element(), p, "cSld")?
        .attribute_node("name")
        .ok_or(Error::InvalidPackage)?
        .range_value();
    let mut remaining = out.entries().try_fold(MAX_EXPANDED_BYTES, |left, part| {
        left.checked_sub(part.size).ok_or(Error::Limit)
    })?;
    let mut decoded = MAX_EXPANDED_BYTES;
    let mut pending = model.order();
    for (index, &slide) in model.slides().iter().enumerate() {
        let number = index + 1;
        let title = format!("Slide {number}");
        remaining = remaining
            .checked_sub(template.len() - name.len() + title.len() + layout.len())
            .ok_or(Error::Limit)?;
        let mut edits = Edits::default();
        edits.replace(name.clone(), title);
        let mut ordinal = 0;
        while let Some((&id, rest)) = pending.split_first() {
            if model.slide_of(id)? != Some(slide) {
                break;
            }
            let (bounds, text) = textbox(model, id)?;
            decoded = decoded
                .checked_sub(size_of::<Object>())
                .and_then(|left| left.checked_sub(text.len()))
                .ok_or(Error::Limit)?;
            if text.len() > remaining {
                return Err(Error::Limit);
            }
            ordinal += 1;
            // The root shape group in the blank slide owns ID 1.
            let shape_id = u32::try_from(ordinal + 1).map_err(|_| Error::Limit)?;
            let shape = shape_xml(class, bounds, text, shape_id, ordinal)?;
            remaining = remaining.checked_sub(shape.len()).ok_or(Error::Limit)?;
            edits.append(group, shape)?;
            pending = rest;
        }
        let target = path(number);
        let xml = edits.apply(template)?;
        parse(&xml)?;
        out.add(&target, xml)?;
        out.add(&relationship::path(&target), layout.into())?;
    }
    if !pending.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
