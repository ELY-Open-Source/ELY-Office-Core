//! ODF 1.4 Part 3 §15.2.7 lets SMIL audio and stop-audio nodes override presentation:sound (§10.9.3).
use eoc_model::{MediaSource, SlideId, TransitionSound};

use super::*;
use crate::odf::pages::{Names, attribute};
use crate::odf::slides::media::{Files, Types, entries, linked, source};
use crate::odf::{INDEX, XLINK};
use crate::slides::media::assets::Resources;
use crate::xml::{Edits, escape};

pub(in crate::odf::slides) fn event(page: Node<'_, '_>, node: Node<'_, '_>) -> bool {
    (node.has_tag_name((ANIM, "audio"))
        || node.has_tag_name((ANIM, "command"))
            && node.attribute((ANIM, "command")) == Some("stop-audio"))
        && page_entry(page, node)
}

fn load(
    href: &str,
    looped: bool,
    types: &Types<'_>,
    data: &mut Resources<'_>,
) -> Result<TransitionSound> {
    let sound = TransitionSound::Play {
        name: odf::image_path(href)?
            .as_deref()
            .unwrap_or(href)
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .to_owned(),
        source: source(href, false, types, data)?,
        looped,
    };
    sound.validate()?;
    Ok(sound)
}

fn style_sound<'a, 'i>(
    catalog: &Catalog<'a, 'i>,
    page: Node<'a, 'i>,
) -> Result<Option<Node<'a, 'i>>> {
    for properties in catalog.properties(page)? {
        if let Some(node) = one(properties, PRESENTATION, "sound")? {
            return Ok(Some(node));
        }
    }
    Ok(None)
}

fn decode<'a, 'i>(
    catalog: &Catalog<'a, 'i>,
    page: Node<'a, 'i>,
    types: &Types<'_>,
    data: &mut Resources<'_>,
) -> Result<Option<TransitionSound>> {
    let mut nodes = page.descendants().filter(|n| event(page, *n));
    if let Some(node) = nodes.next() {
        if nodes.next().is_some() {
            return Err(Error::Unsupported);
        }
        if node.has_tag_name((ANIM, "command")) {
            return Ok(Some(TransitionSound::Stop));
        }
        let looped = match node.attribute((SMIL, "repeatCount")) {
            None | Some("1") => false,
            Some("indefinite") => true,
            Some(_) => return Err(Error::Unsupported),
        };
        let href = node.attribute((XLINK, "href")).ok_or(Error::Unsupported)?;
        return load(href, looped, types, data).map(Some);
    }
    style_sound(catalog, page)?
        .map(|node| {
            let href = node.attribute((XLINK, "href")).ok_or(Error::Unsupported)?;
            load(href, false, types, data)
        })
        .transpose()
}

pub(crate) fn read(parts: &Parts, model: &mut Model, start: usize) -> Result<()> {
    let text = parts.text(CONTENT)?;
    let common = parts.text(STYLES)?;
    if !["audio", ":sound"]
        .iter()
        .any(|key| text.contains(key) || common.contains(key))
    {
        return Ok(());
    }
    let data = parse(text)?;
    let common = parse(common)?;
    let root = data.root_element();
    let body = odf::body(root, DocumentApp::Show)?;
    let catalog = Catalog::new(root, common.root_element(), body)?;
    let manifest = parse(parts.text(INDEX)?)?;
    let types = entries(manifest.root_element());
    let mut resources = Resources::new(parts);
    let mut pages = units(body, DocumentApp::Show).skip(start);
    for index in 0..model.slides().len() {
        let id = model.slides()[index];
        let page = pages.next().ok_or(Error::InvalidSlideIndex)?;
        let kind = match decode(&catalog, page, &types, &mut resources) {
            Ok(sound) => {
                let missing = matches!(
                    &sound,
                    Some(TransitionSound::Play {
                        source: MediaSource::Missing(_),
                        ..
                    })
                );
                model.record_slide_sound(id, sound)?;
                if !missing {
                    continue;
                }
                DiagnosticKind::BrokenLink
            }
            Err(
                Error::Unsupported
                | Error::Unrepresentable
                | Error::Model(eoc_model::ModelError::InvalidMedia),
            ) => DiagnosticKind::UnsupportedObject,
            Err(code) => return Err(code),
        };
        model.report_slide(
            id,
            kind,
            Location::Source {
                part: CONTENT.into(),
                bytes: page.range(),
                object: None,
            },
        )?;
    }
    Ok(())
}

/// ODF has no separate label, so an unnamed sound takes the name of its file.
pub(crate) fn same(expected: Option<&TransitionSound>, actual: Option<&TransitionSound>) -> bool {
    match (expected, actual) {
        (
            Some(TransitionSound::Play {
                name,
                source,
                looped,
            }),
            Some(TransitionSound::Play {
                source: saved,
                looped: repeat,
                ..
            }),
        ) if name.is_empty() => source == saved && looped == repeat,
        _ => expected == actual,
    }
}

fn encode(sound: &TransitionSound, files: &mut Files, out: &mut Parts) -> Result<String> {
    let TransitionSound::Play {
        name,
        source,
        looped,
    } = sound
    else {
        return Ok(format!(
            r#"<anim:command xmlns:anim="{ANIM}" anim:command="stop-audio"/>"#
        ));
    };
    let href = match source {
        MediaSource::Embedded { mime, bytes } => files.store_named(out, mime, bytes, name)?,
        source => linked(source)?,
    };
    let repeat = if *looped {
        format!(r#" xmlns:smil="{SMIL}" smil:repeatCount="indefinite""#)
    } else {
        String::new()
    };
    Ok(format!(
        r#"<anim:audio xmlns:anim="{ANIM}" xmlns:xlink="{XLINK}" xlink:href="{}"{repeat}/>"#,
        escape(&href)?
    ))
}

fn place(page: Node<'_, '_>, value: String, edits: &mut Edits) -> Result<()> {
    let mut old = page.descendants().filter(|n| event(page, *n));
    if let Some(node) = old.next() {
        if old.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        edits.replace(node.range(), value);
    } else if value.is_empty() {
    } else if let Some(filter) = page.descendants().find(|n| page_filter(page, *n)) {
        if filter.parent_element() == Some(page) {
            let raw = &page.document().input_text()[filter.range()];
            edits.replace(filter.range(), patch::in_root(&format!("{raw}{value}")));
        } else {
            edits.replace(filter.range().end..filter.range().end, value);
        }
    } else {
        patch::before_timing(page, value, edits)?;
    }
    Ok(())
}

fn silent_style(catalog: &Catalog<'_, '_>, old: &str, name: &str) -> Result<String> {
    let fragment = patch::clone_style(catalog, old, name, &Default::default())?;
    // The fragment keeps the prefixes of its document, so removal works on its own text.
    let style = catalog.styles.get(old).ok_or(Error::Unrepresentable)?;
    let sound = one(*style, STYLE, "drawing-page-properties")?
        .map(|n| one(n, PRESENTATION, "sound"))
        .transpose()?
        .flatten()
        .ok_or(Error::Unrepresentable)?;
    let raw = &sound.document().input_text()[sound.range()];
    let (head, tail) = fragment.split_once(raw).ok_or(Error::Unrepresentable)?;
    Ok(format!("{head}{tail}"))
}

fn original<'a>(
    before: &'a Model,
    after: &Model,
    slide: SlideId,
) -> Result<Option<&'a TransitionSound>> {
    if before.slide_settings(slide).is_ok() {
        return Ok(before.slide_sound(slide)?);
    }
    match after.slide_source(slide) {
        Some(old) if before.slide_settings(old).is_ok() => Ok(before.slide_sound(old)?),
        _ => Ok(None),
    }
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let mut changed = BTreeSet::new();
    for &slide in after.slides() {
        if original(before, after, slide)? != after.slide_sound(slide)? {
            changed.insert(slide);
        }
    }
    if changed.is_empty() {
        return Ok(());
    }
    let mut staged = out.clone();
    let data = parse(out.text(CONTENT)?)?;
    let common = parse(out.text(STYLES)?)?;
    let root = data.root_element();
    let body = odf::body(root, DocumentApp::Show)?;
    let catalog = Catalog::new(root, common.root_element(), body)?;
    let manifest = parse(out.text(INDEX)?)?;
    let types = entries(manifest.root_element());
    let mut files = Files::new(out, root, &types);
    let mut names = Names::default();
    names.reserve(root);
    names.reserve(common.root_element());
    let mut edits = Edits::default();
    let mut styles = String::new();
    for (slide, page) in after.slides().iter().zip(units(body, DocumentApp::Show)) {
        if !changed.contains(slide) {
            continue;
        }
        let value = after
            .slide_sound(*slide)?
            .map(|sound| encode(sound, &mut files, &mut staged))
            .transpose()?
            .unwrap_or_default();
        place(page, value, &mut edits)?;
        if style_sound(&catalog, page)?.is_some() {
            let old = page.attribute((DRAW, "style-name")).unwrap_or("");
            let name = names.fresh("dp")?;
            styles.push_str(&silent_style(&catalog, old, &name)?);
            attribute(page, DRAW, "style-name", &name, &mut edits)?;
        }
    }
    if !styles.is_empty() {
        let list = one(root, OFFICE, "automatic-styles")?.ok_or(Error::Unrepresentable)?;
        edits.append(list, styles)?;
    }
    staged.set(CONTENT, edits.apply(data.input_text())?)?;
    files.declare(&manifest, &mut staged)?;
    let data = parse(staged.text(CONTENT)?)?;
    let root = data.root_element();
    let body = odf::body(root, DocumentApp::Show)?;
    let catalog = Catalog::new(root, common.root_element(), body)?;
    let manifest = parse(staged.text(INDEX)?)?;
    let types = entries(manifest.root_element());
    let mut resources = Resources::new(&staged);
    for (slide, page) in after.slides().iter().zip(units(body, DocumentApp::Show)) {
        if changed.contains(slide) {
            let sound = decode(&catalog, page, &types, &mut resources)?;
            if !same(after.slide_sound(*slide)?, sound.as_ref()) {
                return Err(Error::Unrepresentable);
            }
        }
    }
    drop(catalog);
    drop(data);
    drop(types);
    drop(manifest);
    drop(resources);
    *out = staged;
    Ok(())
}
