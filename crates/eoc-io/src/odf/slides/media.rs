//! ODF §10.4.8–9 stores typed media in draw:plugin with optional replacement images.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    DiagnosticKind, Location, MediaBookmark, MediaCaption, MediaKind, MediaSource, MediaStart,
    MediaTrack, Model, SlideMedia,
};
use roxmltree::Node;

use super::animation::frames;
use crate::odf::{self, CONTENT, DRAW, INDEX, MANIFEST, OFFICE, TABLE, XLINK, pages::attribute};
use crate::slides::media::assets::{self, Resources, escape};
use crate::xml::{Edits, parse};
use crate::{DocumentApp, Error, Parts, Result};

mod params;
mod save;
#[cfg(test)]
mod tests;

pub(crate) use save::write;
pub(super) use save::{Files, linked};

const XML: &str = "http://www.w3.org/XML/1998/namespace";
const GENERIC: &str = "application/vnd.sun.star.media";

fn hint(href: &str) -> Option<MediaKind> {
    let stem = href.split(['?', '#']).next()?;
    match stem.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "mp3" | "m4a" | "wav" | "aac" | "oga" | "ogg" | "wma" | "flac" => Some(MediaKind::Audio),
        "mp4" | "m4v" | "webm" | "mov" | "avi" | "ogv" | "wmv" => Some(MediaKind::Video),
        _ => None,
    }
}

pub(in crate::odf) fn plugin<'a, 'i>(frame: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    if !frame.has_tag_name((DRAW, "frame"))
        || frame.has_attribute((DRAW, "copy-of"))
        || !frame
            .ancestors()
            .any(|n| n.has_tag_name((OFFICE, "presentation")))
        || frame.ancestors().any(|n| n.has_attribute((XML, "base")))
    {
        return None;
    }
    let mut plugin = None;
    let mut image = false;
    for n in frame.children().filter(Node::is_element) {
        if n.has_tag_name((DRAW, "plugin")) {
            let mime = n.attribute((DRAW, "mime-type"))?;
            if plugin.replace(n).is_some()
                || (assets::kind(mime).is_none() && mime != GENERIC)
                || n.has_attribute((XML, "base"))
                || n.attribute((XLINK, "type")).is_some_and(|v| v != "simple")
                || n.attribute((XLINK, "href"))?.is_empty()
            {
                return None;
            }
        } else if n.has_tag_name((DRAW, "image")) {
            if image {
                return None;
            }
            image = true;
        } else if n.has_tag_name((TABLE, "table"))
            || n.tag_name().namespace() == Some(DRAW)
                && matches!(
                    n.tag_name().name(),
                    "object" | "object-ole" | "text-box" | "applet" | "floating-frame"
                )
        {
            return None;
        }
    }
    plugin
}

pub(in crate::odf) fn poster(frame: Node<'_, '_>) -> bool {
    plugin(frame).is_some() && frame.children().any(|n| n.has_tag_name((DRAW, "image")))
}

pub(super) fn placeholder(frame: Node<'_, '_>) -> bool {
    plugin(frame).is_some()
        && !frame.children().any(|n| n.has_tag_name((DRAW, "image")))
        && super::geometry(frame).is_ok()
}

pub(super) fn entries<'a>(root: Node<'a, '_>) -> BTreeMap<&'a str, Option<&'a str>> {
    let mut result = BTreeMap::new();
    for n in root
        .children()
        .filter(|n| n.has_tag_name((MANIFEST, "file-entry")))
    {
        if let Some(name) = n.attribute((MANIFEST, "full-path")) {
            result
                .entry(name)
                .and_modify(|v| *v = None)
                .or_insert_with(|| n.attribute((MANIFEST, "media-type")));
        }
    }
    result
}

pub(super) type Types<'a> = BTreeMap<&'a str, Option<&'a str>>;

pub(super) fn source(
    href: &str,
    external: bool,
    types: &Types<'_>,
    data: &mut Resources<'_>,
) -> Result<MediaSource> {
    if !external
        && !href.contains(['?', '#'])
        && let Some(path) = odf::image_path(href)?
    {
        if path.split('/').any(|c| {
            ["META-INF", "Scripts", "Basic"]
                .iter()
                .any(|s| c.eq_ignore_ascii_case(s))
        }) {
            return Err(Error::Unsupported);
        }
        if let Some(mime) = types.get(path.as_str()) {
            let mime = mime.ok_or(Error::Unsupported)?;
            if !data.parts.contains(&path) {
                return Ok(MediaSource::Missing(href.into()));
            }
            return data.embedded(path, mime.into());
        }
        if data.parts.contains(&path) {
            return Err(Error::Unsupported);
        }
        if path.starts_with("Media/") {
            return Ok(MediaSource::Missing(href.into()));
        }
    }
    // ODF 1.4 Part 2 §3.7 resolves the first ../ against the folder that holds the package.
    let link = href.strip_prefix("../").unwrap_or(href);
    Ok(MediaSource::from_link(link.into())?)
}

fn decode(plugin: Node<'_, '_>, types: &Types<'_>, data: &mut Resources<'_>) -> Result<SlideMedia> {
    let mime = plugin
        .attribute((DRAW, "mime-type"))
        .ok_or(Error::Unsupported)?;
    let href = plugin
        .attribute((XLINK, "href"))
        .ok_or(Error::Unsupported)?;
    let mut values = params::collect(plugin)?;
    let external = values.remove("EOC.External") == Some("true");
    let source = source(href, external, types, data)?;
    let kind = assets::kind(mime)
        .or_else(|| match &source {
            MediaSource::Embedded { mime, .. } | MediaSource::Part { mime, .. } => {
                assets::kind(mime)
            }
            _ => None,
        })
        .or_else(|| match values.remove("EOC.Kind") {
            Some("video") => Some(MediaKind::Video),
            Some("audio") => Some(MediaKind::Audio),
            _ => hint(href),
        })
        .ok_or(Error::Unsupported)?;
    let mut media = SlideMedia::new(kind, source);
    params::read(&mut media, values, types, data)?;
    media.validate()?;
    Ok(media)
}

pub(crate) fn read(parts: &Parts, model: &mut Model, start: usize, defer: bool) -> Result<()> {
    let source = parts.text(CONTENT)?;
    if !source.contains("plugin") {
        return Ok(());
    }
    let xml = parse(source)?;
    let body = odf::body(xml.root_element(), DocumentApp::Show)?;
    let manifest = parse(parts.text(INDEX)?)?;
    let types = entries(manifest.root_element());
    let mut data = Resources::new(parts);
    data.defer = defer;
    let pages = model.page_objects()?;
    let mut nodes = odf::units(body, DocumentApp::Show).skip(start);
    for index in 0..model.slides().len() {
        let page = nodes.next().ok_or(Error::InvalidSlideIndex)?;
        if !page.descendants().any(|n| n.has_tag_name((DRAW, "plugin"))) {
            continue;
        }
        let slide = model.slides()[index];
        for (frame, id) in frames(parts, page, model, &pages[&slide])? {
            let Some(node) = plugin(frame) else {
                continue;
            };
            match decode(node, &types, &mut data) {
                Ok(media) => {
                    let missing = matches!(media.source, MediaSource::Missing(_));
                    model.record_slide_media(id, media)?;
                    if missing {
                        model.report_slide(
                            slide,
                            DiagnosticKind::BrokenLink,
                            Location::Source {
                                part: CONTENT.into(),
                                bytes: node.range(),
                                object: Some(id),
                            },
                        )?;
                    }
                }
                Err(
                    Error::Unsupported
                    | Error::Unrepresentable
                    | Error::Model(eoc_model::ModelError::InvalidMedia),
                ) => {
                    model.report_slide(
                        slide,
                        DiagnosticKind::UnsupportedObject,
                        Location::Source {
                            part: CONTENT.into(),
                            bytes: node.range(),
                            object: Some(id),
                        },
                    )?;
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}
