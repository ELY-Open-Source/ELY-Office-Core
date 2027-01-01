//! PresentationML §19.5 and MS-PPTX §§2.2.4, 2.3.3.12–18, 2.13.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    DiagnosticKind, Impact, Location, MediaBookmark, MediaCaption, MediaKind, MediaSource,
    MediaTrack, Model, ObjectId, SlideMedia,
};
use roxmltree::Node;

use super::animation::{
    common::{check, flag, number},
    shapes,
};
use super::{art, child, paths, required};
use crate::opc::{
    Opc, TYPES, attach, declaration,
    picture::{measure, percentage, set_attribute},
    relationship,
};
use crate::xml::{self, Edits, parse};
use crate::{Conformance, Error, Parts, Result};

pub(crate) mod assets;
mod metadata;
mod save;
#[cfg(test)]
pub(crate) mod tests;
mod timing;

use assets::{Resources, escape};
pub(super) use save::detach_copy;
pub(crate) use save::{sound, write};

const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";
const P17: &str = "http://schemas.microsoft.com/office/powerpoint/2017/3/main";
const EXT: &str = "urn:elyoffice:media:1";
const VIDEO: &str = "{DAA4B4D4-6D71-4841-9C94-3DE7FCFB9230}";
const TRACKS: &str = "{3AFAAA56-56D3-431D-BCD4-E75A35582382}";
const MS_MEDIA: &str = "http://schemas.microsoft.com/office/2007/relationships/media";
const MS_TRACK: &str = "http://schemas.microsoft.com/office/2017/04/relationships/track";

fn attr<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    xml::unqualified(node, name).map(|a| a.value())
}

fn base<'a, 'i>(shape: Node<'a, 'i>, class: Conformance) -> Result<Node<'a, 'i>> {
    let p = class.presentation();
    required(required(shape, p, art::names(shape).0)?, p, "nvPr")
}

fn ext<'a, 'i>(list: Node<'a, 'i>, class: Conformance, uri: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut nodes = xml::children(list).filter(|n| {
        n.has_tag_name((class.presentation(), "ext"))
            && attr(*n, "uri").is_some_and(|s| s.eq_ignore_ascii_case(uri))
    });
    let found = nodes.next();
    check(nodes.next().is_none())?;
    Ok(found)
}

fn media_node<'a, 'i>(nv: Node<'a, 'i>, class: Conformance) -> Result<Option<Node<'a, 'i>>> {
    let Some(list) = child(nv, class.presentation(), "extLst")? else {
        return Ok(None);
    };
    ext(list, class, VIDEO)?
        .map(|n| required(n, P14, "media"))
        .transpose()
}

fn legacy<'a, 'i>(nv: Node<'a, 'i>, class: Conformance) -> Result<Option<Node<'a, 'i>>> {
    let mut nodes = xml::children(nv).filter(|n| {
        n.tag_name().namespace() == Some(class.drawing())
            && matches!(
                n.tag_name().name(),
                "videoFile" | "audioFile" | "wavAudioFile" | "quickTimeFile"
            )
    });
    let node = nodes.next();
    check(nodes.next().is_none())?;
    Ok(node)
}

pub(crate) fn poster(shape: Node<'_, '_>, class: Conformance) -> bool {
    if !shape.has_tag_name((class.presentation(), "pic")) {
        return false;
    }
    let Ok(nv) = base(shape, class) else {
        return false;
    };
    let (Ok(file), Ok(media)) = (legacy(nv, class), media_node(nv, class)) else {
        return false;
    };
    if file.is_none() && media.is_none() {
        return false;
    }
    let r = class.rel();
    !shape.descendants().any(|n| {
        if n.has_tag_name((class.drawing(), "audioCd")) {
            return true;
        }
        if n.parent_element()
            .is_some_and(|parent| parent.has_tag_name((class.presentation(), "blipFill")))
            && n.has_tag_name((class.drawing(), "blip"))
        {
            return false;
        }
        (n.has_attribute((r, "embed")) || n.has_attribute((r, "link")))
            && Some(n) != file
            && Some(n) != media
            && !(n.has_tag_name((P17, "track")) && n.ancestors().any(|a| Some(a) == media))
    })
}

fn has_media(shape: Node<'_, '_>, class: Conformance) -> bool {
    base(shape, class).is_ok_and(|nv| {
        nv.descendants().any(|n| {
            n.has_tag_name((P14, "media"))
                || (n.tag_name().namespace() == Some(class.drawing())
                    && matches!(
                        n.tag_name().name(),
                        "videoFile" | "audioFile" | "wavAudioFile" | "quickTimeFile"
                    ))
        })
    })
}

pub(super) fn track(shape: Node<'_, '_>, node: Node<'_, '_>, class: Conformance) -> bool {
    if !node.has_tag_name((P17, "track")) {
        return false;
    }
    let Some(list) = node
        .parent_element()
        .filter(|n| n.has_tag_name((P17, "trackLst")))
    else {
        return false;
    };
    let Some(info) = list
        .parent_element()
        .filter(|n| n.has_tag_name((P17, "tracksInfo")))
    else {
        return false;
    };
    let Some(container) = info.parent_element().filter(|n| {
        n.has_tag_name((class.presentation(), "ext")) && attr(*n, "uri") == Some(TRACKS)
    }) else {
        return false;
    };
    let Some(owner) = container
        .parent_element()
        .filter(|n| n.has_tag_name((P14, "extLst")))
        .and_then(|n| n.parent_element())
    else {
        return false;
    };
    base(shape, class)
        .and_then(|n| media_node(n, class))
        .is_ok_and(|node| node == Some(owner))
}

pub(super) fn action(shape: Node<'_, '_>, node: Node<'_, '_>, class: Conformance) -> bool {
    node.has_tag_name((class.drawing(), "hlinkClick"))
        && attr(node, "action") == Some("ppaction://media")
        && has_media(shape, class)
        && art::property(shape, class.presentation())
            .is_ok_and(|props| props == node.parent_element())
}

struct Reader<'a, 'i> {
    book: &'a Opc<'i>,
    types: Node<'a, 'i>,
    files: Resources<'i>,
}

impl Reader<'_, '_> {
    fn target(&mut self, from: &str, key: &str, role: &str) -> Result<MediaSource> {
        let Some(rel) = self.book.links.get(from).and_then(|m| m.get(key)) else {
            return Ok(MediaSource::Missing(key.into()));
        };
        check(rel.kind == role || rel.matches(self.book.class, role))?;
        if rel.external {
            return Ok(MediaSource::from_link(rel.target.clone())?);
        }
        let name = relationship::resolve(from, &rel.target)?;
        if !self.files.parts.contains(&name) {
            return Ok(MediaSource::Missing(key.into()));
        }
        let mime = attr(declaration(self.types, &name)?, "ContentType")
            .ok_or(Error::Unsupported)?
            .to_owned();
        if role == MS_TRACK {
            return Ok(MediaSource::Embedded {
                mime,
                bytes: self.files.load(&name)?,
            });
        }
        self.files.embedded(name, mime)
    }

    fn decode(
        &mut self,
        path: &str,
        shape: Node<'_, '_>,
        spid: u32,
        time: &timing::Timeline<'_, '_>,
    ) -> Result<SlideMedia> {
        let class = self.book.class;
        let r = class.rel();
        let nv = base(shape, class)?;
        let file = legacy(nv, class)?;
        let node = media_node(nv, class)?;
        let kind = file.map(|n| match n.tag_name().name() {
            "audioFile" | "wavAudioFile" => MediaKind::Audio,
            _ => MediaKind::Video,
        });
        let source = if let Some(media) = node {
            let key = media
                .attribute((r, "link"))
                .or_else(|| media.attribute((r, "embed")))
                .ok_or(Error::Unsupported)?;
            self.target(path, key, MS_MEDIA)?
        } else {
            let n = file.ok_or(Error::Unsupported)?;
            let key = n
                .attribute((r, "link"))
                .or_else(|| n.attribute((r, "embed")))
                .ok_or(Error::Unsupported)?;
            self.target(
                path,
                key,
                if kind == Some(MediaKind::Audio) {
                    "audio"
                } else {
                    "video"
                },
            )?
        };
        let kind = kind
            .or_else(|| match &source {
                MediaSource::Embedded { mime, .. } | MediaSource::Part { mime, .. } => {
                    assets::kind(mime)
                }
                _ => None,
            })
            .or_else(|| time.kind(spid))
            .ok_or(Error::Unsupported)?;
        let mut media = SlideMedia::new(kind, source);
        if let Some(node) = node {
            metadata::read(self, path, node, &mut media)?;
        }
        time.read(spid, &mut media)?;
        media.validate()?;
        Ok(media)
    }
}

fn shape_nodes<'a, 'i>(
    root: Node<'a, 'i>,
    class: Conformance,
) -> Result<BTreeMap<u32, Node<'a, 'i>>> {
    let p = class.presentation();
    let mut nodes = BTreeMap::new();
    for shape in art::order(super::tree(root.document(), p, "sld")?, p)? {
        if let Some(id) = art::property(shape, p)?.and_then(|n| attr(n, "id")) {
            check(nodes.insert(number(id)?, shape).is_none())?;
        }
    }
    Ok(nodes)
}

pub(crate) fn read(book: &Opc<'_>, model: &mut Model, start: usize, defer: bool) -> Result<()> {
    let names = paths(book)?;
    let active = names
        .get(start..)
        .and_then(|p| p.get(..model.slides().len()))
        .ok_or(Error::InvalidSlideIndex)?;
    let pages = model.page_objects()?;
    let types = parse(book.parts.text(TYPES)?)?;
    let mut reader = Reader {
        book,
        types: types.root_element(),
        files: Resources::new(book.parts),
    };
    reader.files.defer = defer;
    for (index, path) in active.iter().enumerate() {
        let slide = model.slides()[index];
        let source = book.xml(path)?;
        if ![
            "videoFile",
            "audioFile",
            "wavAudioFile",
            "quickTimeFile",
            "media",
        ]
        .iter()
        .any(|s| source.contains(s))
        {
            continue;
        }
        let doc = parse(source)?;
        let root = doc.root_element();
        let candidates = art::order(
            super::tree(&doc, book.class.presentation(), "sld")?,
            book.class.presentation(),
        )?;
        if !candidates.iter().any(|&shape| has_media(shape, book.class)) {
            continue;
        }
        let bindings = match shapes(book, path, root, model, &pages[&slide]) {
            Ok(v) => v,
            Err(Error::Unsupported | Error::Unrepresentable) => {
                super::animation::common::report(model, slide, path, root)?;
                continue;
            }
            Err(err) => return Err(err),
        };
        let time = timing::Timeline::new(root, book.class)?;
        for shape in candidates {
            if !has_media(shape, book.class) {
                continue;
            }
            let pair = art::property(shape, book.class.presentation())?
                .and_then(|n| attr(n, "id"))
                .and_then(|s| s.trim().parse::<u32>().ok())
                .and_then(|spid| bindings.get_key_value(&spid));
            let Some((&spid, &id)) = pair else {
                super::animation::common::report(model, slide, path, shape)?;
                continue;
            };
            let location = Location::Source {
                part: path.as_str().into(),
                bytes: shape.range(),
                object: Some(id),
            };
            let result = reader.decode(path, shape, spid, &time).and_then(|media| {
                let missing = matches!(media.source, MediaSource::Missing(_));
                model.record_slide_media(id, media)?;
                Ok(missing)
            });
            match result {
                Ok(true) => model.report_slide(slide, DiagnosticKind::BrokenLink, location)?,
                Ok(false) => {}
                Err(
                    Error::Unrepresentable
                    | Error::Unsupported
                    | Error::Model(eoc_model::ModelError::InvalidMedia),
                ) => {
                    // A picture still shows its poster. Any other shape may leave a gap.
                    if shape.has_tag_name((book.class.presentation(), "pic")) {
                        model.report_off_slide(slide, location, Impact::NotOnSlide)?;
                    } else {
                        model.report_slide(slide, DiagnosticKind::UnsupportedObject, location)?;
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}
