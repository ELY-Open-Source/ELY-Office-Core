use eoc_model::ParagraphFlow;

use super::*;
use properties::{align_name, attributes, text_attributes};
use text::FO;

fn text_xml(format: &Format) -> Result<String> {
    if format == &Format::default() {
        return Ok(String::new());
    }
    let mut result = format!(r#"<style:text-properties xmlns:style="{STYLE}" xmlns:fo="{FO}""#);
    result.push_str(&properties::text_xml_attributes(&text_attributes(format)?)?);
    result.push_str("/>");
    Ok(result)
}

fn flow_value(meta: &NamedStyle) -> Result<flow::Value> {
    if meta.flow.numbering.is_some() || meta.theme_color.is_some() || meta.theme_font.is_some() {
        return Err(Error::Unrepresentable);
    }
    flow::Value::text(
        &meta.flow,
        meta.paragraph.alignment.map(align_name).transpose()?,
    )
}

fn flatten(model: &Model, meta: &NamedStyle, style: &Style) -> Result<(NamedStyle, Style)> {
    let mut info = meta.clone();
    let mut projected = style.clone();
    // The conversion lists the paragraphs that lose them.
    info.flow.borders = None;
    info.flow.shading = None;
    info.flow.frame = None;
    info.next = info.next.filter(|key| model.style_by_key(key).is_some());
    if let Some(slot) = info.theme_color.take() {
        projected.format.color_rgb = Some(
            *model
                .theme()
                .and_then(|t| t.colors.get(&slot))
                .ok_or(Error::Unrepresentable)?,
        );
    }
    if let Some(slot) = info.theme_font.take() {
        projected.format.font_family = Some(
            model
                .theme()
                .ok_or(Error::Unrepresentable)?
                .font(slot)
                .to_owned(),
        );
    }
    Ok((info, projected))
}

fn create(meta: &NamedStyle, style: &Style, [parent, next]: [Option<&str>; 2]) -> Result<String> {
    if meta.key.contains(text::whitespace) {
        return Err(Error::Unrepresentable);
    }
    let mut xml = format!(
        r#"<style:style xmlns:style="{STYLE}" style:name="{}" style:family="{}""#,
        xml::escape(&meta.key)?,
        family(meta.kind)
    );
    if meta.name != meta.key {
        xml.push_str(&format!(
            r#" style:display-name="{}""#,
            xml::escape(&meta.name)?
        ));
    }
    if let Some(parent) = parent {
        xml.push_str(&format!(
            r#" style:parent-style-name="{}""#,
            xml::escape(parent)?
        ));
    }
    if let Some(next) = next {
        xml.push_str(&format!(
            r#" style:next-style-name="{}""#,
            xml::escape(next)?
        ));
    }
    if let Some(level) = meta.paragraph.heading_level {
        xml.push_str(&format!(r#" style:default-outline-level="{level}""#));
    }
    xml.push('>');
    let flow = flow_value(meta)?;
    if flow != flow::Value::default() {
        xml.push_str(&flow.xml());
    }
    xml.push_str(&text_xml(&style.format)?);
    xml.push_str("</style:style>");
    Ok(xml)
}

fn edit_format(props: Node<'_, '_>, old: &Format, new: &Format, edits: &mut Edits) -> Result<()> {
    let mut left = text_attributes(old)?;
    if old.language != new.language {
        properties::language::source(props, &mut left);
    }
    let right = text_attributes(new)?;
    let keys: BTreeSet<_> = left.keys().chain(right.keys()).collect();
    for (ns, prefix) in properties::TEXT_NAMESPACES {
        let mut changes = Vec::new();
        if ns == TEXT && old.hidden != new.hidden {
            if old.hidden.is_none() && props.has_attribute((TEXT, "display")) {
                return Err(Error::Unrepresentable);
            }
            if properties::hidden_condition(props) {
                changes.push(("condition", None));
            }
        }
        for &key in &keys {
            let (name, local) = key.split_once(':').ok_or(Error::Unrepresentable)?;
            if name == prefix && left.get(key) != right.get(key) {
                if let Some(base) = local
                    .strip_suffix("-asian")
                    .or_else(|| local.strip_suffix("-complex"))
                    && let Some(value) = props.attribute((ns, local))
                    && props.attribute((FO, base)) != Some(value)
                {
                    return Err(Error::Unrepresentable);
                }
                changes.push((local, right.get(key).map(String::as_str)));
            }
        }
        if ns == STYLE && old.font_family != new.font_family {
            for key in ["font-name", "font-name-asian", "font-name-complex"] {
                if let Some(value) = props.attribute((STYLE, key)) {
                    if Some(value) != props.attribute((STYLE, "font-name")) {
                        return Err(Error::Unrepresentable);
                    }
                    changes.push((key, None));
                }
            }
        }
        attributes(props, ns, prefix, &changes, edits)?;
    }
    Ok(())
}

fn update(
    original: Source<'_, '_>,
    old: (&NamedStyle, &Style),
    new: (&NamedStyle, &Style),
    [parent, next]: [Option<&str>; 2],
    edits: &mut Edits,
) -> Result<()> {
    let (previous, style) = old;
    let (meta, current) = new;
    if previous == meta && style == current {
        return Ok(());
    }
    let node = original.node;
    let mut changes = Vec::new();
    if previous.name != meta.name {
        changes.push((
            "display-name",
            (meta.name != original.raw).then_some(meta.name.as_str()),
        ));
    }
    if style.parent != current.parent {
        changes.push(("parent-style-name", parent));
    }
    if previous.next != meta.next {
        changes.push(("next-style-name", next));
    }
    let outline = meta.paragraph.heading_level.map(|level| level.to_string());
    if previous.paragraph.heading_level != meta.paragraph.heading_level {
        changes.push(("default-outline-level", outline.as_deref()));
    }
    attributes(node, STYLE, "style", &changes, edits)?;
    flow::check_version(node.document().root_element(), &previous.flow, &meta.flow)?;
    let old_flow = flow_value(previous)?;
    let new_flow = flow_value(meta)?;
    let format = child(node, STYLE, "text-properties")?;
    let mut additions = String::new();
    if old_flow != new_flow {
        if let Some(props) = child(node, STYLE, "paragraph-properties")? {
            if flow::read_text(props).is_err() {
                return Err(Error::Unrepresentable);
            }
            new_flow.patch(&old_flow, props, edits)?;
        } else {
            additions.push_str(&new_flow.xml());
        }
    }
    if style.format != current.format {
        if let Some(props) = format {
            edit_format(props, &style.format, &current.format, edits)?;
        } else {
            additions.push_str(&text_xml(&current.format)?);
        }
    }
    if !additions.is_empty() {
        if let Some(next) =
            format.or_else(|| node.children().find(|n| n.has_tag_name((STYLE, "map"))))
        {
            let at = next.range().start;
            edits.replace(at..at, additions);
        } else {
            edits.append(node, additions)?;
        }
    }
    Ok(())
}

fn declarations(
    sheet: Node<'_, '_>,
    catalog: &Catalog<'_, '_>,
    before: &Model,
    after: &Model,
    content: &str,
) -> Result<Option<String>> {
    let mut edits = Edits::default();
    let mut additions = String::new();
    let mut dirty = false;
    for id in before.style_ids() {
        if after.style(id).is_ok() {
            continue;
        }
        let name = before.named_style(id)?.ok_or(Error::Unrepresentable)?;
        let source = catalog
            .common
            .get(&name.key)
            .ok_or(Error::Unrepresentable)?;
        let body = xml::parse(content)?;
        if sheet.descendants().chain(body.descendants()).any(|n| {
            n.attributes().any(|a| {
                (a.name().ends_with("style-name") && a.value() == source.raw)
                    || (a.name() == "class-names"
                        && a.value().split_whitespace().any(|v| v == source.raw))
            })
        }) {
            return Err(Error::Unrepresentable);
        }
        edits.replace(source.node.range(), String::new());
        dirty = true;
    }
    for id in after.style_ids() {
        let meta = after.named_style(id)?.ok_or(Error::Unrepresentable)?;
        let style = after.style(id)?;
        let parent = style
            .parent
            .map(|p| raw_name(catalog, after, p, meta.kind))
            .transpose()?;
        let next = meta
            .next
            .as_deref()
            .and_then(|key| after.style_by_key(key))
            .map(|p| raw_name(catalog, after, p, meta.kind))
            .transpose()?;
        if let Some(source) = catalog.common.get(&meta.key) {
            let previous = before.named_style(id)?.ok_or(Error::Unrepresentable)?;
            let old = before.style(id)?;
            if meta != previous || style != old {
                update(
                    *source,
                    (previous, old),
                    (meta, style),
                    [parent, next],
                    &mut edits,
                )?;
                dirty = true;
            }
        } else {
            let (meta, style) = flatten(after, meta, style)?;
            flow::check_version(sheet, &ParagraphFlow::default(), &meta.flow)?;
            let style = create(&meta, &style, [parent, next])?;
            if additions.len() + style.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
            additions.push_str(&style);
        }
    }
    if !additions.is_empty() {
        if let Some(styles) = child(sheet, OFFICE, "styles")? {
            edits.append(styles, additions)?;
        } else {
            let xml =
                format!(r#"<office:styles xmlns:office="{OFFICE}">{additions}</office:styles>"#);
            if let Some(next) = sheet.children().find(|n| {
                n.has_tag_name((OFFICE, "automatic-styles"))
                    || n.has_tag_name((OFFICE, "master-styles"))
            }) {
                let at = next.range().start;
                edits.replace(at..at, xml);
            } else {
                edits.append(sheet, xml)?;
            }
        }
        dirty = true;
    }
    if dirty {
        Ok(Some(edits.apply(sheet.document().input_text())?))
    } else {
        Ok(None)
    }
}

pub(in crate::odf::word) fn write(
    before: &Model,
    after: &Model,
    out: &mut Parts,
    ids: &[(usize, ObjectId)],
) -> Result<()> {
    if !before.has_styles() && !after.has_styles() {
        return Ok(());
    }
    let original = out.clone();
    let document = xml::parse(original.text(CONTENT)?)?;
    let root = document.root_element();
    let version = root
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?;
    let blank =
        format!(r#"<office:document-styles xmlns:office="{OFFICE}" office:version="{version}"/>"#);
    let sheet = if original.contains(STYLES) {
        odf::styles(&original, version)?
    } else {
        xml::parse(&blank)?
    };
    let sheet = sheet.root_element();
    let catalog = Catalog::new(root, Some(sheet))?;
    let content = references::patch(root, sheet, &catalog, before, after, ids)?;
    let changed = declarations(sheet, &catalog, before, after, &content)?;
    if let Some(styles) = changed {
        crate::odf::add_styles(out, styles)?;
    }
    if content != original.text(CONTENT)? {
        out.set(CONTENT, content)?;
    }
    Ok(())
}

pub(in crate::odf::word) fn verify(
    out: &Parts,
    model: &Model,
    ids: &[(usize, ObjectId)],
) -> Result<()> {
    if !model.has_styles() {
        return Ok(());
    }
    let doc = xml::parse(out.text(CONTENT)?)?;
    let root = doc.root_element();
    let sheet = odf::styles(
        out,
        root.attribute((OFFICE, "version"))
            .ok_or(Error::InvalidPackage)?,
    )?;
    let catalog = Catalog::new(root, Some(sheet.root_element()))?;
    if catalog.common.len() != model.style_ids().count() {
        return Err(Error::Unrepresentable);
    }
    for (key, &source) in &catalog.common {
        let id = model.style_by_key(key).ok_or(Error::Unrepresentable)?;
        let (name, format) = catalog.metadata(key, source)?;
        let style = model.style(id)?;
        let parent = catalog
            .parent(source)?
            .map(|name| model.style_by_key(name).ok_or(Error::Unrepresentable))
            .transpose()?;
        let (expected, projected) = flatten(
            model,
            model.named_style(id)?.ok_or(Error::Unrepresentable)?,
            style,
        )?;
        if expected != name || projected.format != format || style.parent != parent {
            return Err(Error::Unrepresentable);
        }
    }
    let mut targets = ids.iter().copied().peekable();
    let mut remaining = MAX_EXPANDED_BYTES;
    for (index, p) in units(odf::body(root, DocumentApp::Doc)?).enumerate() {
        let Some((_, id)) = targets.next_if(|(i, _)| *i == index) else {
            continue;
        };
        let style = catalog
            .reference(p, StyleKind::Paragraph)
            .and_then(|key| model.style_by_key(key));
        if style != model.object_style(id)?
            || catalog.characters(p, paragraph(model, id)?, model, &mut remaining)?
                != model.paragraph_properties(id)?.characters
        {
            return Err(Error::Unrepresentable);
        }
    }
    if targets.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}
