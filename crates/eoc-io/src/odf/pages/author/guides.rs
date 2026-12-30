use super::*;
use crate::odf::{MANIFEST, optional_entry};
use eoc_model::SlideGuide;

const PATH: &str = "settings.xml";
const CONFIG: &str = "urn:oasis:names:tc:opendocument:xmlns:config:1.0";
const OOO: &str = "http://openoffice.org/2004/office";
const ITEM: &str = "SnapLinesDrawing";
const EMU: i64 = 360;

const PATHS: [(&str, &str, Option<&str>); 5] = [
    (OFFICE, "settings", None),
    (CONFIG, "config-item-set", Some("ooo:view-settings")),
    (CONFIG, "config-item-map-indexed", Some("Views")),
    (CONFIG, "config-item-map-entry", None),
    (CONFIG, "config-item", Some(ITEM)),
];

fn locate<'a, 'i>(root: Node<'a, 'i>, writing: bool) -> Result<(Node<'a, 'i>, usize)> {
    if !root.has_tag_name((OFFICE, "document-settings")) {
        return Err(Error::InvalidPackage);
    }
    let mut node = root;
    for (level, (ns, tag, key)) in PATHS.into_iter().enumerate() {
        let mut children = node.children().filter(|n| {
            if !n.has_tag_name((ns, tag)) {
                return false;
            }
            let Some(name) = key else {
                return true;
            };
            let Some(value) = n.attribute((CONFIG, "name")) else {
                return false;
            };
            if level == 1 {
                return value.split_once(':').is_some_and(|(prefix, local)| {
                    local == "view-settings" && n.lookup_namespace_uri(Some(prefix)) == Some(OOO)
                });
            }
            value == name
        });
        let Some(child) = children.next() else {
            if level == 1
                && writing
                && node
                    .children()
                    .any(|n| n.attribute((CONFIG, "name")) == key)
            {
                return Err(Error::Unrepresentable);
            }
            return Ok((node, level));
        };
        if writing && children.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        node = child;
    }
    Ok((node, PATHS.len()))
}

enum Marker<'a> {
    Line(SlideGuide, &'a str),
    Point(&'a str),
}

fn number(raw: &mut &str) -> Result<i32> {
    let sign = usize::from(raw.starts_with(['+', '-']));
    let length = sign
        + raw.as_bytes()[sign..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
    let (value, tail) = raw.split_at(length);
    *raw = tail;
    value.parse().map_err(|_| Error::Unrepresentable)
}

// Ordinary slides share the view. Coordinates are signed hundredths of a millimetre.
fn markers<'a>(item: Node<'a, '_>) -> Result<Vec<Marker<'a>>> {
    require(item.attribute((CONFIG, "type")) == Some("string"))?;
    require(item.children().all(|n| n.is_text()) && item.children().count() <= 1)?;
    let mut text = item.text().unwrap_or("");
    let mut result = Vec::new();
    while !text.is_empty() {
        require(result.len() < usize::from(u16::MAX))?;
        let rest = text;
        let code = rest.as_bytes()[0];
        require(matches!(code, b'H' | b'V' | b'P'))?;
        text = &rest[1..];
        let position = i64::from(number(&mut text)?) * EMU;
        if code == b'P' {
            text = text.strip_prefix(',').ok_or(Error::Unrepresentable)?;
            number(&mut text)?;
            result.push(Marker::Point(&rest[..rest.len() - text.len()]));
        } else {
            let line = if code == b'H' {
                SlideGuide::Horizontal(position)
            } else {
                SlideGuide::Vertical(position)
            };
            result.push(Marker::Line(line, &rest[..rest.len() - text.len()]));
        }
    }
    Ok(result)
}

fn lines(markers: &[Marker<'_>]) -> Vec<SlideGuide> {
    markers
        .iter()
        .filter_map(|marker| match marker {
            Marker::Line(guide, _) => Some(*guide),
            Marker::Point(_) => None,
        })
        .collect()
}

pub(super) fn read(parts: &Parts, model: &mut Model, total: usize) -> Result<()> {
    if !parts.contains(PATH) {
        return Ok(());
    }
    let tree = parse(parts.text(PATH)?)?;
    let (node, depth) = locate(tree.root_element(), false)?;
    if depth != PATHS.len() {
        return Ok(());
    }
    let markers = match markers(node) {
        Err(Error::Unrepresentable) => return Ok(()),
        result => result?,
    };
    let guides = lines(&markers);
    if guides.is_empty() {
        return Ok(());
    }
    if std::mem::size_of_val(guides.as_slice()).saturating_mul(total) > crate::MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    for index in 0..model.slides().len() {
        model.set_slide_guides(model.slides()[index], guides.clone())?;
    }
    Ok(())
}

fn shared(model: &Model) -> Result<&[SlideGuide]> {
    let Some((&first, rest)) = model.slides().split_first() else {
        return Ok(&[]);
    };
    let guides = model.slide_guides(first)?;
    for &slide in rest {
        require(model.slide_guides(slide)? == guides)?;
    }
    Ok(guides)
}

pub(super) fn changed(before: &Model, after: &Model) -> Result<bool> {
    Ok(shared(before)? != shared(after)?)
}

fn append(value: &mut String, guide: SlideGuide) -> Result<()> {
    let (tag, position) = match guide {
        SlideGuide::Horizontal(y) => ('H', y),
        SlideGuide::Vertical(x) => ('V', x),
    };
    require(position % EMU == 0)?;
    let number = i32::try_from(position / EMU).map_err(|_| Error::Unrepresentable)?;
    value.push(tag);
    value.push_str(&number.to_string());
    Ok(())
}

fn encode(existing: &[Marker<'_>], target: &[SlideGuide]) -> Result<String> {
    let points = existing
        .iter()
        .filter(|marker| matches!(marker, Marker::Point(_)))
        .count();
    require(target.len() + points <= usize::from(u16::MAX))?;
    let mut pending = target.iter().copied();
    let mut value = String::new();
    for marker in existing {
        match marker {
            Marker::Point(raw) => value.push_str(raw),
            Marker::Line(old, raw) => {
                if let Some(current) = pending.next() {
                    if current == *old {
                        value.push_str(raw);
                    } else {
                        append(&mut value, current)?;
                    }
                }
            }
        }
    }
    for line in pending {
        append(&mut value, line)?;
    }
    Ok(value)
}

fn wrap(mut text: String, depth: usize) -> String {
    for &(ns, tag, name) in PATHS[depth..].iter().rev() {
        let prefix = if ns == OFFICE { "office" } else { "config" };
        let name = name
            .map(|key| format!(r#" config:name="{key}""#))
            .unwrap_or_default();
        let attrs = match tag {
            "config-item-set" => format!(r#" xmlns:ooo="{OOO}""#),
            "config-item" => r#" config:type="string""#.to_owned(),
            _ => String::new(),
        };
        text = format!(
            r#"<{prefix}:{tag} xmlns:{prefix}="{ns}"{name}{attrs}>{text}</{prefix}:{tag}>"#
        );
    }
    text
}

pub(super) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let first = shared(before)?;
    let target = shared(after)?;
    let fresh = !out.contains(PATH);
    let index = out.text(INDEX)?;
    let manifest = parse(index)?;
    let entry = optional_entry(manifest.root_element(), PATH)?;
    if fresh != entry.is_none()
        || entry.is_some_and(|n| n.attribute((MANIFEST, "media-type")) != Some("text/xml"))
    {
        return Err(Error::InvalidPackage);
    }
    let version = parse(out.text(CONTENT)?)?;
    let version = version
        .root_element()
        .attribute((OFFICE, "version"))
        .ok_or(Error::InvalidPackage)?;
    let blank = format!(
        r#"<office:document-settings xmlns:office="{OFFICE}" office:version="{version}"/>"#
    );
    let source = if fresh { &blank } else { out.text(PATH)? };
    let doc = parse(source)?;
    let (node, depth) = locate(doc.root_element(), true)?;
    let existing = if depth == PATHS.len() {
        markers(node)?
    } else {
        Vec::new()
    };
    require(first == lines(&existing))?;
    let text = encode(&existing, target)?;
    let mut edits = Edits::default();
    if depth == PATHS.len() {
        edits.set_inner(node, text)?;
    } else {
        edits.append(node, wrap(text, depth))?;
    }
    let xml = edits.apply(source)?;
    let saved = parse(&xml)?;
    let (item, depth) = locate(saved.root_element(), true)?;
    require(depth == PATHS.len() && lines(&markers(item)?) == target)?;
    if fresh {
        let mut patch = Edits::default();
        patch.append(manifest.root_element(),format!(
            r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{PATH}" manifest:media-type="text/xml"/>"#
        ))?;
        out.set(INDEX, patch.apply(index)?)?;
        out.add(PATH, xml)
    } else {
        out.set(PATH, xml)
    }
}
