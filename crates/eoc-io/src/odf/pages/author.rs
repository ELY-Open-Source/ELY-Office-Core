use eoc_model::{
    CustomShow, Model, ModelError, ObjectId, ShowAction, SlideId, SlideNavigation, SlideSize,
};

use super::*;
use crate::odf::{STYLE, picture, slides};
use crate::xml::escape;

mod copy;
mod guides;
mod layout;
mod navigation;
mod show;
#[cfg(test)]
mod tests;

pub(crate) use layout::write_layout;
pub(crate) use navigation::read_navigation;

const FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";

fn unique<'a, 'i>(parent: Node<'a, 'i>, ns: &str, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut nodes = parent.children().filter(|n| n.has_tag_name((ns, name)));
    let first = nodes.next();
    if nodes.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(first)
}

pub(in crate::odf) fn attribute(
    node: Node<'_, '_>,
    ns: &str,
    key: &str,
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(attr) = node.attribute_node((ns, key)) {
        if attr.value() != value {
            edits.replace(attr.range_value(), escape(value)?);
        }
        return Ok(());
    }
    let range = node.range();
    let at = range.start
        + node.document().input_text()[range]
            .find([' ', '\t', '\r', '\n', '/', '>'])
            .ok_or(Error::InvalidXml)?;
    let (prefix, declaration) = if let Some(prefix) = node.lookup_prefix(ns) {
        (prefix.to_owned(), String::new())
    } else {
        let prefix = (0..=u16::MAX)
            .map(|n| format!("eoc-{key}{n}"))
            .find(|p| node.lookup_namespace_uri(Some(p)).is_none())
            .ok_or(Error::Limit)?;
        let declaration = format!(r#" xmlns:{prefix}="{ns}""#);
        (prefix, declaration)
    };
    edits.replace(
        at..at,
        format!(r#"{declaration} {prefix}:{key}="{}""#, escape(value)?),
    );
    Ok(())
}

#[derive(Default)]
pub(in crate::odf) struct Names {
    reserved: BTreeSet<String>,
    next: usize,
}

impl Names {
    pub(in crate::odf) fn reserve(&mut self, root: Node<'_, '_>) {
        for node in root.descendants().filter(Node::is_element) {
            for attr in node
                .attributes()
                .filter(|a| matches!(a.name(), "id" | "name"))
            {
                self.reserved.insert(attr.value().to_owned());
            }
        }
    }

    pub(in crate::odf) fn fresh(&mut self, prefix: &str) -> Result<String> {
        loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            let name = format!("{prefix}{}", self.next);
            if self.reserved.insert(name.clone()) {
                return Ok(name);
            }
        }
    }
}

pub(crate) fn read_properties(
    parts: &Parts,
    model: &mut Model,
    start: usize,
    total: usize,
) -> Result<()> {
    let content = parse(parts.text(CONTENT)?)?;
    let root = content.root_element();
    let presentation = body(root, DocumentApp::Show)?;
    let pages = units(presentation, DocumentApp::Show).collect::<Vec<_>>();
    let end = start
        .checked_add(model.slides().len())
        .ok_or(Error::Limit)?;
    if pages.len() != total || end > total {
        return Err(Error::InvalidSlideIndex);
    }
    let styles = parse(parts.text(STYLES)?)?;
    let style_root = styles.root_element();
    let visibility = layout::Visibility::new(root, style_root)?;
    guides::read(parts, model, total)?;
    if let Some(size) = layout::size(&pages, style_root)? {
        model.set_slide_size(size)?;
    }
    if !model.slides().is_empty() {
        model.set_slide_setup(eoc_model::SlideSetup {
            first_number: layout::first_number(&pages, style_root)?,
            ..model.slide_setup()
        })?;
    }
    for (index, &page) in pages[start..end].iter().enumerate() {
        if visibility.hidden(page)? {
            model.set_slide_hidden(model.slides()[index], true)?;
        }
    }
    Ok(())
}

#[derive(Clone, PartialEq)]
enum Click {
    Page(SlideId),
    Show(ShowAction),
}

fn click(model: &Model, id: ObjectId) -> std::result::Result<Option<Click>, ModelError> {
    Ok(match model.slide_link(id)? {
        Some(page) => Some(Click::Page(page)),
        None => model.show_action(id)?.cloned().map(Click::Show),
    })
}

fn change_links(before: &Model, after: &Model) -> Result<BTreeMap<ObjectId, Option<Click>>> {
    let mut changed = BTreeMap::new();
    for &id in after.order() {
        let link = click(after, id)?;
        let old = match click(before, id) {
            Ok(target) => target,
            Err(ModelError::MissingObject(_)) => after
                .copy_source(id)
                .and_then(|source| click(before, source).ok())
                .flatten(),
            Err(error) => return Err(error.into()),
        };
        if link != old {
            changed.insert(id, link);
        }
    }
    Ok(changed)
}

pub(crate) fn write_properties(
    source: &Parts,
    parts: &mut Parts,
    before: &Model,
    after: &Model,
) -> Result<()> {
    write_pages(source, parts, before, after)?;
    show::write(parts, before, after)
}

fn write_pages(source: &Parts, parts: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    require(after.slide_sections().is_empty())?;
    let reordered = before.slides() != after.slides();
    let shows = before.custom_shows() != after.custom_shows();
    let guides = guides::changed(before, after)?;
    let objects = slides::objects::changed(before, after)?;
    let links = change_links(before, after)?;
    let mut hidden = false;
    if !reordered {
        for &id in after.slides() {
            hidden |= before.slide_hidden(id)? != after.slide_hidden(id)?;
        }
    }
    if !reordered && !shows && links.is_empty() && !hidden && !objects && !guides {
        return Ok(());
    }
    let mut out = parts.clone();
    let mut names = Names::default();
    let mut ids = before.slides().to_vec();
    if reordered {
        copy::extend(source, &mut out, before, after, &mut ids, &mut names)?;
    }
    if objects {
        slides::objects::finish(&mut out, before, after, &ids, &mut names)?;
    }
    let indices: BTreeMap<_, _> = ids.iter().copied().zip(0..).collect();
    let order = after
        .slides()
        .iter()
        .map(|id| indices.get(id).copied().ok_or(Error::InvalidSlideIndex))
        .collect::<Result<Vec<_>>>()?;
    let content = parse(out.text(CONTENT)?)?;
    let root = content.root_element();
    let presentation = body(root, DocumentApp::Show)?;
    let pages = units(presentation, DocumentApp::Show).collect::<Vec<_>>();
    require(pages.len() == ids.len())?;
    let styles = parse(out.text(STYLES)?)?;
    let style_root = styles.root_element();
    names.reserve(root);
    names.reserve(style_root);
    let mut edits = Edits::default();
    let mut visibility = layout::Visibility::new(root, style_root)?;
    let mut page_names = BTreeMap::new();
    let mut referenced = BTreeSet::new();
    for show in after.custom_shows() {
        referenced.extend(show.slides.iter().copied());
    }
    for &id in after.order() {
        referenced.extend(after.slide_link(id)?);
    }
    for &index in &order {
        let page = pages[index];
        let id = ids[index];
        let hidden = after.slide_hidden(id)?;
        if hidden != visibility.hidden(page)? {
            visibility.write(page, hidden, &mut names, &mut edits)?;
        }
        if let Some(name) = page.attribute((DRAW, "name")).filter(|s| !s.is_empty()) {
            page_names.insert(id, name.to_owned());
        } else if referenced.contains(&id) {
            let name = names.fresh("Slide ")?;
            attribute(page, DRAW, "name", &name, &mut edits)?;
            page_names.insert(id, name);
        }
    }
    visibility.finish(root, &mut edits)?;
    if shows {
        navigation::shows(presentation, after.custom_shows(), &page_names, &mut edits)?;
    }
    if !links.is_empty() {
        let mut reader = picture::Reader::new(&out, root, Some(style_root))?;
        let objects = after.page_objects()?;
        for &index in &order {
            let id = ids[index];
            let roots = crate::slides::order::roots(after, &objects[&id])?;
            let ids = crate::slides::ordered_objects(after, roots)?;
            navigation::links(
                pages[index],
                &ids,
                &links,
                &page_names,
                &mut reader,
                &mut edits,
            )?;
        }
    }
    let edited = edits.apply(out.text(CONTENT)?)?;
    out.set(CONTENT, edited)?;
    if reordered {
        reorder(&mut out, &order)?;
    }
    if guides {
        guides::write(&mut out, before, after)?;
    }
    require(inspect(&out)?.0 == inspect(parts)?.0)?;
    *parts = out;
    Ok(())
}
