use eoc_model::Model;

use super::required;
use crate::opc::{self, Opc, TYPES, relationship};
use crate::xml::{Edits, children, parse};
use crate::{Conformance, DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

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
    let pages = crate::conversion::presentation::pages(model)?;
    let blank = opc::blank(DocumentApp::Show, class)?;
    let mut out = blank.clone();
    let first = index(&blank, &mut out, model.slides().len())?;
    let layout = blank.text(&relationship::path(&first))?;
    let template = blank.text(&first)?;
    let doc = parse(template)?;
    let name = required(doc.root_element(), class.presentation(), "cSld")?
        .attribute_node("name")
        .ok_or(Error::InvalidPackage)?
        .range_value();
    let mut remaining = out.entries().try_fold(MAX_EXPANDED_BYTES, |left, part| {
        left.checked_sub(part.size).ok_or(Error::Limit)
    })?;
    for number in 1..=model.slides().len() {
        let mut page = template.to_owned();
        page.replace_range(name.clone(), &format!("Slide {number}"));
        remaining = remaining
            .checked_sub(page.len() + layout.len())
            .ok_or(Error::Limit)?;
        let target = path(number);
        out.add(&target, page)?;
        out.add(&relationship::path(&target), layout.into())?;
    }
    let source = out.clone();
    let book = Opc::open(&source)?;
    let before = Model::default();
    for (index, &page) in model.slides().iter().enumerate() {
        if pages[&page].is_empty() {
            continue;
        }
        let target = path(index + 1);
        super::write_added(&book, &mut out, &before, model, None, page, &target)
            .inspect_err(|code| eprintln!("stage=pptx_convert_page page={index} code={code:?}"))?;
        let length = out
            .text(&target)?
            .len()
            .saturating_sub(source.text(&target)?.len());
        remaining = remaining.checked_sub(length).ok_or(Error::Limit)?;
    }
    opc::pages::converted(&mut out, model)?;
    if crate::conversion::presentation::styled(model)? {
        super::write_design(&book, &mut out, &before, model)
    } else {
        super::art::attributes::write(&mut out, &before, model)
    }
    .inspect_err(|code| eprintln!("stage=pptx_convert_design code={code:?}"))?;
    opc::pages::guides::write(&mut out, &before, model)?;
    super::media::write(&mut out, &before, model)?;
    super::transition::write(&mut out, &before, model)?;
    super::media::sound::write(&mut out, &before, model)?;
    super::animation::write(&mut out, &before, model)?;
    super::review::converted(&mut out, model)?;
    Ok(out)
}

#[cfg(test)]
mod tests;
