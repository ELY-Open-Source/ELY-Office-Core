use super::*;
use crate::opc::{picture, relationship};
use eoc_model::PictureFill;

fn text_styles(props: &BoxProperties, tag: &str, class: Conformance) -> Result<String> {
    let supported = BoxProperties {
        paragraph: props.paragraph.clone(),
        levels: props.levels.clone(),
        ..Default::default()
    };
    if supported != *props {
        return Err(Error::Unrepresentable);
    }
    let contents = encode::levels(props, class)?;
    if contents.is_empty() {
        Ok(String::new())
    } else {
        Ok(format!("<p:{tag}>{contents}</p:{tag}>"))
    }
}

pub(super) fn master_styles(layer: &SlideLayer, class: Conformance) -> Result<String> {
    let mut result = String::new();
    for (name, kind) in catalog::style_names() {
        let props = match kind {
            None => Some(&layer.text),
            Some(kind) => layer.placeholders.get(&Placeholder { kind, index: None }),
        };
        if let Some(props) = props {
            result.push_str(&text_styles(props, name, class)?);
        }
    }
    if result.is_empty() {
        Ok(result)
    } else {
        Ok(format!("<p:txStyles>{result}</p:txStyles>"))
    }
}

fn background(
    root: Node<'_, '_>,
    old: Option<&SlidePaint>,
    new: Option<&SlidePaint>,
    class: Conformance,
    edits: &mut Edits,
    mut link: impl FnMut(&PictureFill) -> Result<String>,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let p = class.presentation();
    let common = required(root, p, "cSld")?;
    let mut tag = |v: Option<&SlidePaint>| -> Result<String> {
        match v {
            // What the file holds is only compared, so it needs no link.
            Some(SlidePaint::Fill(Fill::Picture(fill))) => {
                let id = if v == old { String::new() } else { link(fill)? };
                let fill = pictured::write(class, fill, &id);
                Ok(format!("<p:bg><p:bgPr>{fill}</p:bgPr></p:bg>"))
            }
            Some(value) => Ok(format!(
                "<p:bg><p:bgPr>{}</p:bgPr></p:bg>",
                encode::paint(value, class)?
            )),
            None => Ok(String::new()),
        }
    };
    if let Some(bg) = child(common, p, "bg")?
        && child(bg, p, "bgRef")?.is_some()
    {
        if old.is_none() || !decode::safe(bg, class) {
            return Err(Error::Unrepresentable);
        }
        let value = if new.is_some() {
            patch::fragment(class, &tag(new)?)?
        } else {
            String::new()
        };
        edits.replace(bg.range(), value);
        return Ok(());
    }
    patch::children(common, &tag(old)?, &tag(new)?, class, edits)
}

fn body_options(
    node: Node<'_, '_>,
    old: &BoxProperties,
    new: &BoxProperties,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    let tag = |props: &BoxProperties| -> Result<String> {
        let mut result = encode::body_properties(props, class)?;
        let levels = encode::levels(props, class)?;
        if !levels.is_empty() {
            result.push_str(&format!("<a:lstStyle>{levels}</a:lstStyle>"));
        }
        Ok(result)
    };
    patch::children(node, &tag(old)?, &tag(new)?, class, edits)
}

fn placeholder_options(
    shape: Node<'_, '_>,
    old: &BoxProperties,
    new: &BoxProperties,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let p = class.presentation();
    if old.fill != new.fill {
        let tag = |v: &BoxProperties| -> Result<String> {
            Ok(v.fill
                .as_ref()
                .map(|fill| encode::paint(fill, class))
                .transpose()?
                .unwrap_or_default())
        };
        patch::children(
            required(shape, p, "spPr")?,
            &tag(old)?,
            &tag(new)?,
            class,
            edits,
        )?;
    }
    if let Some(body) = child(shape, p, "txBody")? {
        body_options(body, old, new, class, edits)?;
    } else {
        let mut props = new.clone();
        props.fill = None;
        if props != BoxProperties::default() {
            let options = encode::body_properties(&props, class)?;
            let levels = encode::levels(&props, class)?;
            let value =
                format!("<p:txBody>{options}<a:lstStyle>{levels}</a:lstStyle><a:p/></p:txBody>");
            patch::insert(
                shape,
                "txBody",
                class,
                patch::fragment(class, &value)?,
                edits,
            )?;
        }
    }
    Ok(())
}

fn layer(
    book: &Opc<'_>,
    out: &mut Parts,
    path: &str,
    old: &SlideLayer,
    new: &SlideLayer,
    master: bool,
) -> Result<String> {
    let class = book.class;
    let p = class.presentation();
    let input = book.xml(path)?;
    let doc = parse(input)?;
    let root = doc.root_element();
    let mut edits = Edits::default();
    colors::update(root, old, new, class, &mut edits)?;
    background(
        root,
        old.background.as_ref(),
        new.background.as_ref(),
        class,
        &mut edits,
        |fill| picture::attach(book, out, path, &fill.data),
    )?;
    if master {
        patch::children(
            root,
            &master_styles(old, class)?,
            &master_styles(new, class)?,
            class,
            &mut edits,
        )?;
    } else if old.text != new.text {
        return Err(Error::Unrepresentable);
    }
    if new
        .placeholder_text
        .keys()
        .chain(new.placeholder_frames.keys())
        .chain(new.placeholder_hidden.keys())
        .any(|k| k.index.is_none())
        || new.placeholders.keys().any(|k| {
            k.index.is_none()
                && !(master && matches!(k.kind, PlaceholderKind::Title | PlaceholderKind::Body))
        })
    {
        return Err(Error::Unrepresentable);
    }
    let bound = |layer: &SlideLayer| {
        layer
            .placeholders
            .keys()
            .filter(|k| k.index.is_some())
            .copied()
            .collect::<BTreeSet<_>>()
    };
    if bound(old) != bound(new) {
        return Err(Error::Unrepresentable);
    }
    let shapes = required(required(root, p, "cSld")?, p, "spTree")?;
    for shape in xml::children(shapes).filter(|n| n.has_tag_name((p, "sp"))) {
        let Some(key) = placeholder(shape, p, None)? else {
            continue;
        };
        let previous = old.placeholders.get(&key).ok_or(Error::Unrepresentable)?;
        let next = new.placeholders.get(&key).ok_or(Error::Unrepresentable)?;
        frames::property(shape, key, old, new, class, &mut edits)?;
        placeholder_options(shape, previous, next, class, &mut edits)?;
    }
    edits.apply(input)
}

fn definitions(
    book: &Opc<'_>,
    out: &mut Parts,
    old: &SlideDesign,
    new: &SlideDesign,
    changes: &mut BTreeMap<String, String>,
) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let insets = |design: &SlideDesign| design.defaults.text.margins;
    // No part of the file can state other default insets.
    if insets(old) != insets(new) && insets(new) != crate::slides::TEXT_INSETS.map(Some) {
        return Err(Error::Unrepresentable);
    }
    if old.defaults != new.defaults {
        if new.defaults
            != (SlideLayer {
                text: new.defaults.text.clone(),
                ..Default::default()
            })
        {
            return Err(Error::Unrepresentable);
        }
        let input = book.xml(book.main)?;
        let doc = parse(input)?;
        let mut edits = Edits::default();
        let tag = |layer: &SlideLayer| {
            let text = BoxProperties {
                margins: [None; 4],
                ..layer.text.clone()
            };
            text_styles(&text, "defaultTextStyle", book.class)
        };
        patch::children(
            doc.root_element(),
            &tag(&old.defaults)?,
            &tag(&new.defaults)?,
            book.class,
            &mut edits,
        )?;
        changes.insert(book.main.to_owned(), edits.apply(input)?);
    }
    for (path, theme) in &new.themes {
        let Some(prior) = old.themes.get(path) else {
            continue;
        };
        let fonts = colors::theme_fonts(new, path)?;
        if prior == theme && fonts == colors::theme_fonts(old, path)? {
            continue;
        }
        let source = book.xml(path)?;
        let result = if prior != theme {
            if prior.colors.keys().ne(theme.colors.keys())
                || theme.colors.keys().any(|slot| !SLOTS.contains(slot))
            {
                return Err(Error::Unrepresentable);
            }
            let doc = parse(source)?;
            let scheme = Scheme::parse(doc.root_element(), book.class)?;
            scheme.update(&identity(), prior, theme)?
        } else {
            source.to_owned()
        };
        changes.insert(
            path.clone(),
            colors::update_fonts(&result, book.class, fonts)?,
        );
    }
    for (path, master) in &new.masters {
        let Some(prior) = old.masters.get(path) else {
            continue;
        };
        if prior.theme != master.theme
            || (master.theme.is_none() && master.layer.theme_fonts != SlideFonts::default())
        {
            return Err(Error::Unrepresentable);
        }
        if prior.layer != master.layer {
            changes.insert(
                path.clone(),
                layer(book, out, path, &prior.layer, &master.layer, true)?,
            );
        }
    }
    for (path, layout) in &new.layouts {
        let Some(prior) = old.layouts.get(path) else {
            continue;
        };
        if prior.master != layout.master {
            return Err(Error::Unrepresentable);
        }
        if prior.layer != layout.layer {
            changes.insert(
                path.clone(),
                layer(book, out, path, &prior.layer, &layout.layer, false)?,
            );
        }
    }
    Ok(())
}

/// Refuses a kind that would keep PowerPoint from opening the presentation.
pub(super) fn off_paper(kind: PlaceholderKind) -> Result<()> {
    if kind.is_for_paper() {
        eprintln!("stage=slide_placeholder kind={kind:?} code=Unrepresentable");
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn bind(
    shape: Node<'_, '_>,
    key: Option<Placeholder>,
    edit_prompt: bool,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    let p = class.presentation();
    let node = placeholder_node(shape, p)?;
    let Some(key) = key else {
        if edit_prompt {
            return Err(Error::Unrepresentable);
        }
        if let Some(ph) = node {
            if ph.children().next().is_some()
                || ph.attributes().any(|a| {
                    a.namespace().is_some()
                        || !matches!(a.name(), "type" | "idx" | "hasCustomPrompt")
                })
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(ph.range(), String::new());
        }
        return Ok(());
    };
    let name = ROLES
        .iter()
        .find(|(_, role)| *role == key.kind)
        .map(|(s, _)| *s)
        .ok_or(Error::Unrepresentable)?;
    // A file that came with such a box keeps it.
    if node.and_then(|ph| ph.attribute("type")) != Some(name) {
        off_paper(key.kind)?;
    }
    let index = key.index.unwrap_or(u32::MAX).to_string();
    if let Some(ph) = node {
        set_attribute(ph, "type", name, edits)?;
        set_attribute(ph, "idx", &index, edits)?;
    } else {
        let nv = required(required(shape, p, "nvSpPr")?, p, "nvPr")?;
        let custom = if edit_prompt {
            r#" hasCustomPrompt="1""#
        } else {
            ""
        };
        let value = format!(r#"<p:ph xmlns:p="{p}" type="{name}" idx="{index}"{custom}/>"#);
        patch::insert(nv, "ph", class, value, edits)?;
    }
    Ok(())
}

fn textbox(
    decoder: &mut decode::Decoder,
    shape: Node<'_, '_>,
    body: Node<'_, '_>,
    model: &Model,
    id: ObjectId,
    layout: Option<&SlideLayout>,
    edits: &mut Edits,
) -> Result<()> {
    let class = decoder.class;
    let p = class.presentation();
    let a = class.drawing();
    let blank = BoxDesign::default();
    let desired = model.box_design(id)?.unwrap_or(&blank);
    frames::local(decoder, shape, model, id, desired, edits)?;
    let current = placeholder(shape, p, layout)?;
    if current != desired.placeholder {
        if let Some(index) = desired.placeholder.and_then(|ph| ph.index)
            && current.and_then(|ph| ph.index) != Some(index)
            && layout.is_none_or(|layout| {
                !layout
                    .layer
                    .placeholders
                    .keys()
                    .any(|k| k.index == Some(index))
            })
        {
            return Err(Error::Unrepresentable);
        }
        bind(
            shape,
            desired.placeholder,
            desired.edit_prompt,
            class,
            edits,
        )?;
    }
    if desired.edit_prompt && desired.placeholder.is_none() {
        return Err(Error::Unrepresentable);
    }
    if desired.placeholder.is_some()
        && prompt(shape, p)? != desired.edit_prompt
        && let Some(node) = placeholder_node(shape, p)?
    {
        if desired.edit_prompt {
            set_attribute(node, "hasCustomPrompt", "1", edits)?;
        } else if let Some(attr) = xml::unqualified(node, "hasCustomPrompt") {
            edits.replace(attr.range(), String::new());
        }
    }
    let (old, formats) = decoder.body(body)?;
    if text(body, a)? != crate::textbox(model, id)?.1 {
        return Err(Error::Unrepresentable);
    }
    if formats != model.text_formats(id)?
        || old.theme_runs != desired.theme_runs
        || old.soft_breaks != desired.soft_breaks
        || !old.soft_breaks.is_empty() && old.paragraphs != desired.paragraphs
    {
        return replace_body(body, class, model, id, edits);
    }
    if old.properties != desired.properties {
        body_options(body, &old.properties, &desired.properties, class, edits)?;
    }
    if old.paragraphs != desired.paragraphs {
        if body
            .descendants()
            .any(|node| node.has_tag_name((a, "br")) || node.has_tag_name((a, "fld")))
        {
            return Err(Error::Unrepresentable);
        }
        for (index, node) in xml::children(body)
            .filter(|n| n.has_tag_name((a, "p")))
            .enumerate()
        {
            let index = index as u32;
            let tag = |v: &BoxDesign| -> Result<String> {
                Ok(v.paragraphs
                    .get(&index)
                    .map(|p| encode::paragraph("pPr", p, class, 0))
                    .transpose()?
                    .unwrap_or_default())
            };
            if old.paragraphs.get(&index) != desired.paragraphs.get(&index) {
                patch::children(node, &tag(&old)?, &tag(desired)?, class, edits)?;
            }
        }
    }
    Ok(())
}

fn redirect(book: &Opc<'_>, path: &str, layout: &str) -> Result<(String, String)> {
    let rels = relationship::path(path);
    let data = book.xml(&rels)?;
    let doc = parse(data)?;
    let mut nodes = xml::children(doc.root_element()).filter(|n| {
        n.has_tag_name((relationship::NS, "Relationship"))
            && n.attribute("Type")
                .is_some_and(|s| s.strip_prefix(book.class.rel()) == Some("/slideLayout"))
    });
    let node = nodes.next().ok_or(Error::Unrepresentable)?;
    if nodes.next().is_some() || node.attribute("TargetMode") == Some("External") {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    set_attribute(node, "Target", &format!("/{layout}"), &mut edits)?;
    Ok((rels, edits.apply(data)?))
}

pub(super) fn write(
    source: &Opc<'_>,
    out: &mut Parts,
    before: &Model,
    after: &Model,
) -> Result<()> {
    let created = create::prepare(out, before.slide_design(), after.slide_design())?;
    let current = out.clone();
    let book = Opc::open(&current)?;
    if book.class != source.class {
        return Err(Error::Unrepresentable);
    }
    let class = book.class;
    let p = class.presentation();
    let names = paths(&book)?;
    if names.len() != after.slides().len() {
        return Err(Error::InvalidSlideIndex);
    }
    let catalog = catalog::Catalog::load(&book, &names)?;
    let mut changes = BTreeMap::new();
    let mut local = overrides::Updates::default();
    for (key, layout) in &after.slide_design().layouts {
        local.record(&book, created.get(key).unwrap_or(key), &layout.layer)?;
    }
    definitions(
        &book,
        out,
        before.slide_design(),
        after.slide_design(),
        &mut changes,
    )?;
    let pages = after.page_objects()?;
    for (&id, path) in after.slides().iter().zip(&names) {
        let page = after.page_design(id)?;
        let input = book.xml(path)?;
        let doc = parse(input)?;
        let root = doc.root_element();
        let mut edits = Edits::default();
        let old_layout = book.single_related(path, "slideLayout")?;
        let target = page
            .layout
            .as_ref()
            .map(|key| created.get(key).unwrap_or(key));
        if old_layout.as_ref() != target {
            if let Some(layout) = target {
                if !catalog.design.layouts.contains_key(layout) {
                    return Err(Error::Unrepresentable);
                }
                let (rels, data) = redirect(&book, path, layout)?;
                changes.insert(rels, data);
            } else if before.page_design(id).is_ok() {
                return Err(Error::Unrepresentable);
            }
        }
        if page.defaults.is_some()
            || !page.layer.placeholders.is_empty()
            || !page.layer.placeholder_frames.is_empty()
            || !page.layer.placeholder_text.is_empty()
            || !page.layer.placeholder_hidden.is_empty()
            || page.layer.text != BoxProperties::default()
        {
            return Err(Error::Unrepresentable);
        }
        let mut decoder = catalog.page_reader(class, old_layout.as_deref(), root)?;
        local.record(&book, path, &page.layer)?;
        overrides::read(&book, path, &mut decoder)?;
        decoder.media.open(&book, path, root)?;
        let old_layer = colors::layer(root, &mut decoder)?;
        colors::update(root, &old_layer, &page.layer, class, &mut edits)?;
        if !decoder.complete && old_layer.background != page.layer.background {
            return Err(Error::Unrepresentable);
        }
        background(
            root,
            old_layer.background.as_ref(),
            page.layer.background.as_ref(),
            class,
            &mut edits,
            |fill| picture::attach(&book, out, path, &fill.data),
        )?;
        let shapes = slots(tree(&doc, p, "sld")?, p)?;
        let objects = text_ids(after, &pages[&id])?;
        if shapes.len() != objects.len() {
            return Err(Error::Unrepresentable);
        }
        for (object, (shape, body)) in objects.into_iter().zip(shapes) {
            textbox(
                &mut decoder,
                shape,
                body,
                after,
                object,
                after.slide_layout(id)?,
                &mut edits,
            )?;
        }
        let data = edits.apply(input)?;
        if data != input {
            changes.insert(path.clone(), data);
        }
    }
    let additions = local.write(&book, &mut changes)?;
    for (path, value) in changes {
        out.set(&path, value)?;
    }
    overrides::attach(out, additions)
}
