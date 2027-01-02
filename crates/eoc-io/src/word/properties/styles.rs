use super::*;
use crate::Parts;
use crate::opc::{Opc, attach_word_xml};
use crate::word::{flow, theme};
use eoc_model::{LineSpacing, NamedStyle, Style, ThemeFont};
use std::collections::BTreeSet;

pub(super) const ORDER: &[&str] = &[
    "name",
    "aliases",
    "basedOn",
    "next",
    "link",
    "autoRedefine",
    "hidden",
    "uiPriority",
    "semiHidden",
    "unhideWhenUsed",
    "qFormat",
    "locked",
    "personal",
    "personalCompose",
    "personalReply",
    "rsid",
    "pPr",
    "rPr",
    "tblPr",
    "trPr",
    "tcPr",
    "tblStylePr",
];

fn value<'a>(node: Node<'a, '_>, w: &str, tag: &str) -> Option<&'a str> {
    direct::child(node, w, tag)?.attribute((w, "val"))
}

fn definition(
    model: &Model,
    node: Node<'_, '_>,
    w: &str,
    key: &str,
    kind: StyleKind,
) -> Result<(NamedStyle, Style)> {
    let mut info = NamedStyle::new(key, kind);
    if let Some(name) = value(node, w, "name").filter(|s| !s.trim().is_empty()) {
        info.name = name.into();
    }
    if kind == StyleKind::Paragraph {
        info.next = value(node, w, "next")
            .filter(|next| !next.trim().is_empty() && *next != key)
            .map(str::to_owned);
    }
    let mut style = Style::default();
    if let Some(parent) = value(node, w, "basedOn").and_then(|s| model.style_by_key(s)) {
        if model.named_style(parent)?.is_none_or(|p| p.kind != kind) {
            return Err(Error::InvalidPackage);
        }
        style.parent = Some(parent);
    }
    if kind == StyleKind::Paragraph
        && let Some(pr) = direct::child(node, w, "pPr")
    {
        info.paragraph = paragraph(node, w);
        info.flow = flow::read_style(pr, w, model.theme())?;
    }
    if let Some(pr) = direct::child(node, w, "rPr") {
        style.format = direct::usual(pr, w)?;
        if let Some(t) = model.theme() {
            info.theme_font =
                match direct::child(pr, w, "rFonts").and_then(|r| r.attribute((w, "asciiTheme"))) {
                    Some("minorAscii") => Some(ThemeFont::Minor),
                    Some("majorAscii") => Some(ThemeFont::Major),
                    _ => None,
                };
            info.theme_color = direct::child(pr, w, "color")
                .filter(|r| {
                    !r.has_attribute((w, "themeShade")) && !r.has_attribute((w, "themeTint"))
                })
                .and_then(|r| r.attribute((w, "themeColor")))
                .and_then(theme::color)
                .filter(|slot| t.colors.contains_key(slot));
            if info.theme_color.is_some() {
                // The style follows the theme instead of the color it had when it was saved.
                style.format.color_rgb = None;
            }
        }
    }
    Ok((info, style))
}

pub(in crate::word) fn read(
    root: Option<Node<'_, '_>>,
    w: &str,
    model: &mut Model,
    budget: &mut usize,
) -> Result<Option<StyleId>> {
    let part = |name| match root {
        Some(root) => {
            unique(root, w, "docDefaults")?.map_or(Ok(None), |node| unique(node, w, name))
        }
        None => Ok(None),
    };
    let mut settings = model.word_settings().clone();
    if let Some(container) = part("pPrDefault")? {
        charge(budget, container.range().len())?;
        if let Some(pr) = unique(container, w, "pPr")? {
            settings.default_paragraph = paragraph(container, w);
            settings.default_flow = flow::read_style(pr, w, model.theme())?;
        }
    } else {
        // Word 16.0.20625 takes its own spacing if this element is missing. An empty one means no spacing.
        settings.default_flow.after = Some(160);
        settings.default_flow.line = Some(LineSpacing::Auto(278));
    }
    if let Some(container) = part("rPrDefault")? {
        charge(budget, container.range().len())?;
        if let Some(pr) = unique(container, w, "rPr")? {
            settings.default_format = direct::usual(pr, w)?;
            if let Some(language) =
                direct::child(pr, w, "lang").and_then(|lang| lang.attribute((w, "eastAsia")))
            {
                settings.default_asian_language = Some(language.to_owned());
            }
        }
    }
    model.set_word_settings(settings)?;
    let Some(root) = root else { return Ok(None) };
    let mut entries = BTreeMap::new();
    let mut default = None;
    for node in xml::children(root).filter(|c| c.has_tag_name((w, "style"))) {
        let kind = match node.attribute((w, "type")) {
            Some("paragraph") | None => StyleKind::Paragraph,
            Some("character") => StyleKind::Character,
            _ => continue,
        };
        let Some(key) = node
            .attribute((w, "styleId"))
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        charge(
            budget,
            size_of::<NamedStyle>() + size_of::<Style>() + node.range().len(),
        )?;
        if entries.insert(key, (kind, node)).is_some() {
            return Err(Error::InvalidPackage);
        }
        if kind == StyleKind::Paragraph
            && matches!(node.attribute((w, "default")), Some("true" | "1" | "on"))
        {
            default = Some(key);
        }
    }
    while let Some((key, _)) = entries.first_key_value() {
        let mut cursor = *key;
        let mut path = Vec::new();
        let mut seen = BTreeSet::new();
        while let Some(&(kind, node)) = entries.get(cursor) {
            if !seen.insert(cursor) {
                return Err(Error::InvalidPackage);
            }
            path.push((cursor, kind, node));
            let Some(parent) = value(node, w, "basedOn") else {
                break;
            };
            cursor = parent;
        }
        for (key, kind, node) in path.into_iter().rev() {
            let (info, style) = definition(model, node, w, key, kind)?;
            model.insert_named_style(info, style)?;
            entries.remove(key);
        }
    }
    if let Some(key) = default {
        let mut settings = model.word_settings().clone();
        settings.normal_style = Some(key.to_owned());
        model.set_word_settings(settings)?;
    }
    Ok(default.and_then(|key| model.style_by_key(key)))
}

fn kind(value: StyleKind) -> &'static str {
    match value {
        StyleKind::Paragraph => "paragraph",
        StyleKind::Character => "character",
    }
}

fn position(node: Node<'_, '_>, w: &str, name: &str) -> Result<usize> {
    let index = ORDER
        .iter()
        .position(|&entry| entry == name)
        .ok_or(Error::Unrepresentable)?;
    Ok(node
        .children()
        .find(|c| {
            c.tag_name().namespace() == Some(w) && ORDER[index + 1..].contains(&c.tag_name().name())
        })
        .map_or(node.range().end, |c| c.range().start))
}

fn patch(
    node: Node<'_, '_>,
    w: &str,
    before: &Model,
    after: &Model,
    id: StyleId,
    edits: &mut Edits,
) -> Result<()> {
    let info = after.named_style(id)?.ok_or(Error::Unrepresentable)?;
    let style = after.style(id)?;
    let empty = NamedStyle::new(&info.key, info.kind);
    let old = before.style_by_key(&info.key);
    let original = old
        .map(|i| before.named_style(i))
        .transpose()?
        .flatten()
        .unwrap_or(&empty);
    let initial = Style::default();
    let prev = old
        .map(|i| before.style(i))
        .transpose()?
        .unwrap_or(&initial);
    let changes = paragraph_changes(original.paragraph, info.paragraph)?;
    let mut run = direct::changes(&prev.format, &style.format)?;
    if original.theme_font != info.theme_font && info.theme_font.is_some() {
        run.retain(|p| p.name != "rFonts");
    }
    if original.theme_color != info.theme_color && info.theme_color.is_some() {
        run.retain(|p| p.name != "color");
    }
    let mut add = String::new();
    let mut set = |tag: &str, content: String| -> Result<()> {
        if let Some(existing) = unique(node, w, tag)? {
            edits.replace(existing.range(), content);
        } else {
            let at = position(node, w, tag)?;
            if at == node.range().end {
                add.push_str(&content);
            } else {
                edits.replace(at..at, content);
            }
        }
        Ok(())
    };
    if old.is_none() || original.name != info.name {
        let prop = Property::set("name", &info.name);
        if let Some(name) = unique(node, w, "name")? {
            let mut change = Edits::default();
            prop.update(name, w, &mut change)?;
            set("name", change.apply_node(name)?)?;
        } else {
            set("name", prop.create(node, w)?)?;
        }
    }
    if prev.parent != style.parent {
        let p = Property {
            name: "basedOn",
            value: style.parent.map(|p| named(after, p)).transpose()?,
            second: None,
        };
        if let Some(base) = unique(node, w, "basedOn")? {
            let mut change = Edits::default();
            p.update(base, w, &mut change)?;
            set("basedOn", change.apply_node(base)?)?;
        } else if p.value.is_some() {
            set("basedOn", p.create(node, w)?)?;
        }
    }
    if original.next != info.next {
        let p = Property {
            name: "next",
            value: info.next.clone(),
            second: None,
        };
        if let Some(next) = unique(node, w, "next")? {
            let mut change = Edits::default();
            p.update(next, w, &mut change)?;
            set("next", change.apply_node(next)?)?;
        } else if p.value.is_some() {
            set("next", p.create(node, w)?)?;
        }
    }
    if !changes.is_empty() || original.flow != info.flow {
        set(
            "pPr",
            render(node, unique(node, w, "pPr")?, w, "pPr", &changes, None)?,
        )?;
    }
    if !run.is_empty()
        || original.theme_color != info.theme_color
        || original.theme_font != info.theme_font
    {
        set(
            "rPr",
            render(node, unique(node, w, "rPr")?, w, "rPr", &run, None)?,
        )?;
    }
    if !add.is_empty() {
        edits.append(node, add)?;
    }
    Ok(())
}

fn binding(
    pr: Node<'_, '_>,
    w: &str,
    tag: &str,
    attrs: Option<String>,
    edits: &mut Edits,
) -> Result<()> {
    let existing = unique(pr, w, tag)?;
    let keys = if tag == "color" {
        &["val", "themeColor", "themeTint", "themeShade"][..]
    } else {
        &[
            "ascii",
            "hAnsi",
            "eastAsia",
            "cs",
            "asciiTheme",
            "hAnsiTheme",
            "eastAsiaTheme",
            "cstheme",
            "csTheme",
        ][..]
    };
    if let Some(node) = existing
        && (!node.children().all(whitespace)
            || node
                .attributes()
                .any(|a| a.namespace() != Some(w) || !keys.contains(&a.name())))
    {
        return Err(Error::Unrepresentable);
    }
    let content = attrs
        .map(|s| format!(r#"<w:{tag} xmlns:w="{w}" {s}/>"#))
        .unwrap_or_default();
    if let Some(node) = existing {
        edits.replace(node.range(), content);
    } else if !content.is_empty() {
        let pos = RUN_ORDER
            .iter()
            .position(|&key| key == tag)
            .ok_or(Error::Unrepresentable)?;
        if let Some(at) = pr.children().find(|c| {
            c.tag_name().namespace() == Some(w)
                && RUN_ORDER[pos + 1..].contains(&c.tag_name().name())
        }) {
            let at = at.range().start;
            edits.replace(at..at, content);
        } else {
            edits.append(pr, content)?;
        }
    }
    Ok(())
}

fn finish(
    node: Node<'_, '_>,
    w: &str,
    before: &Model,
    after: &Model,
    id: StyleId,
    edits: &mut Edits,
) -> Result<()> {
    let info = after.named_style(id)?.ok_or(Error::Unrepresentable)?;
    let format = &after.style(id)?.format;
    let empty = NamedStyle::new(&info.key, info.kind);
    let old = before
        .style_by_key(&info.key)
        .map(|id| before.named_style(id))
        .transpose()?
        .flatten()
        .unwrap_or(&empty);
    if old.flow != info.flow {
        let pr = unique(node, w, "pPr")?.ok_or(Error::Unrepresentable)?;
        flow::write_style(pr, w, &old.flow, &info.flow, edits)?;
    }
    if old.theme_font != info.theme_font && format.font_family.is_none() {
        let pr = unique(node, w, "rPr")?.ok_or(Error::Unrepresentable)?;
        let attrs=info.theme_font.map(|font|{
            let family=match font{ThemeFont::Major=>"major",ThemeFont::Minor=>"minor"};
            format!(r#"w:asciiTheme="{family}Ascii" w:hAnsiTheme="{family}HAnsi" w:eastAsiaTheme="{family}EastAsia" w:cstheme="{family}Bidi""#)
        });
        binding(pr, w, "rFonts", attrs, edits)?;
    }
    if old.theme_color != info.theme_color && format.color_rgb.is_none() {
        let pr = unique(node, w, "rPr")?.ok_or(Error::Unrepresentable)?;
        let attrs = info
            .theme_color
            .map(|slot| format!(r#"w:val="auto" w:themeColor="{}""#, theme::color_name(slot)));
        binding(pr, w, "color", attrs, edits)?;
    }
    Ok(())
}

fn check(source: &str, w: &str, model: &Model) -> Result<()> {
    let doc = xml::parse(source)?;
    let mut actual = Model::default();
    if let Some(theme) = model.theme() {
        actual.set_theme(theme.clone())?;
    }
    let mut budget = MAX_EXPANDED_BYTES;
    read(Some(doc.root_element()), w, &mut actual, &mut budget)?;
    if model.style_ids().count() != actual.style_ids().count() {
        return Err(Error::Unrepresentable);
    }
    for id in model.style_ids() {
        let info = model.named_style(id)?.ok_or(Error::Unrepresentable)?;
        let key = actual
            .style_by_key(&info.key)
            .ok_or(Error::Unrepresentable)?;
        let left = model.style(id)?;
        let right = actual.style(key)?;
        if !flow::same_style(info, actual.named_style(key)?)
            || left.format != right.format
            || left.parent.map(|i| named(model, i)).transpose()?
                != right.parent.map(|i| named(&actual, i)).transpose()?
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

pub(in crate::word) fn write(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    let w = book.class.word();
    let mut added = String::new();
    let mut modified = BTreeMap::new();
    for id in before.style_ids() {
        let key = named(before, id)?;
        if after.style_by_key(&key).is_none() {
            return Err(Error::Unrepresentable);
        }
    }
    for id in after.style_ids() {
        let info = after.named_style(id)?.ok_or(Error::Unrepresentable)?;
        if let Some(prev) = before.style_by_key(&info.key) {
            if before.named_style(prev)? == Some(info) && before.style(prev)? == after.style(id)? {
                continue;
            }
        } else {
            let ty = kind(info.kind);
            let key = xml::escape(&info.key)?;
            added.push_str(&format!(
                r#"<w:style xmlns:w="{w}" w:type="{ty}" w:styleId="{key}"/>"#
            ));
        }
        if added.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        modified.insert(info.key.as_str(), id);
    }
    if modified.is_empty() {
        return Ok(());
    }
    let path = book.single_related(book.main, "styles")?;
    let mut source = if let Some(path) = &path {
        let original = out.text(path)?;
        if added.is_empty() {
            original.to_owned()
        } else {
            let doc = xml::parse(original)?;
            let mut edits = Edits::default();
            edits.append(doc.root_element(), added)?;
            edits.apply(original)?
        }
    } else {
        format!(r#"<w:styles xmlns:w="{w}">{added}</w:styles>"#)
    };
    for pass in [patch, finish] {
        let doc = xml::parse(&source)?;
        let mut edits = Edits::default();
        let mut count = 0;
        for node in xml::children(doc.root_element()).filter(|n| n.has_tag_name((w, "style"))) {
            if let Some(id) = node
                .attribute((w, "styleId"))
                .and_then(|key| modified.get(key))
            {
                if !node
                    .parent_element()
                    .is_some_and(|p| p == doc.root_element())
                {
                    return Err(Error::Unrepresentable);
                }
                pass(node, w, before, after, *id, &mut edits)?;
                count += 1;
            }
        }
        if count != modified.len() {
            return Err(Error::Unrepresentable);
        }
        source = edits.apply(&source)?;
    }
    check(&source, w, after)?;
    if let Some(path) = path {
        out.set(&path, source)?;
    } else {
        attach_word_xml(book, out, "styles", source)?;
    }
    Ok(())
}
