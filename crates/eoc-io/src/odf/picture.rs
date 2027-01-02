mod clip;
mod placement;
mod write;

use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{
    DiagnosticKind, Drawing, Model, Object, Picture, PictureData, PictureLayout, Shape,
};
use eoc_render::{ImageError, ImageFormat, stored_picture};
use roxmltree::Node;

use super::slides::{self, GraphicStyles, PRESENTATION};
use super::{DRAW, INDEX, MANIFEST, OFFICE, SVG, XLINK, image_path};
use crate::xml::parse;
use crate::{Error, Parts, Result};

pub(super) use write::{Changes, Writer};

const XML: &str = "http://www.w3.org/XML/1998/namespace";

pub(super) fn present(model: &Model) -> Result<bool> {
    for &id in model.order() {
        if let Object::Drawing(drawing) = model.object(id)?
            && matches!(drawing.shape, Shape::Picture(_))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) struct Reader<'a, 'i> {
    pub(in crate::odf) parts: &'a Parts,
    graphics: GraphicStyles<'a, 'i>,
    manifest: BTreeMap<String, Option<String>>,
    cache: BTreeMap<String, PictureData>,
    layouts: BTreeMap<usize, PictureLayout>,
}

fn image<'a, 'i>(frame: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    let image = frame
        .children()
        .find(|node| node.has_tag_name((DRAW, "image")))
        .ok_or(Error::Unrepresentable)?;
    if !frame.has_tag_name((DRAW, "frame"))
        || (slides::alternative(frame, image).is_some() && !slides::media::poster(frame))
        || frame.has_attribute((DRAW, "copy-of"))
        || frame.has_attribute((DRAW, "class-names"))
        || frame.has_attribute((PRESENTATION, "class-names"))
        || (frame.has_attribute((PRESENTATION, "style-name"))
            && frame.has_attribute((DRAW, "style-name")))
        || matches!(
            frame.attribute((PRESENTATION, "placeholder")),
            Some("true" | "1")
        )
        || image.has_attribute((DRAW, "filter-name"))
        || image
            .attribute((XLINK, "type"))
            .is_some_and(|ty| ty != "simple")
        || image.ancestors().any(|n| n.has_attribute((XML, "base")))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(image)
}

fn binary<'a, 'i>(image: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let mut values = image
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "binary-data")));
    let value = values.next();
    if let Some(node) = value
        && (image.has_attribute((XLINK, "href"))
            || values.next().is_some()
            || !node.children().all(|child| child.is_text()))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(value)
}

fn path(image: Node<'_, '_>) -> Result<String> {
    let href = image
        .attribute((XLINK, "href"))
        .ok_or(Error::Unrepresentable)?;
    if href.contains(['?', '#']) {
        return Err(Error::Unrepresentable);
    }
    let name = image_path(href)?.ok_or(Error::Unrepresentable)?;
    if name.split('/').any(|part| {
        ["META-INF", "Scripts", "Basic"]
            .iter()
            .any(|dir| part.eq_ignore_ascii_case(dir))
    }) {
        return Err(Error::Unrepresentable);
    }
    Ok(name)
}

fn alt_text(frame: Node<'_, '_>) -> Result<String> {
    for tag in ["desc", "title"] {
        let mut values = frame.children().filter(|n| n.has_tag_name((SVG, tag)));
        if let Some(node) = values.next() {
            if values.next().is_some() || !node.children().all(|child| child.is_text()) {
                return Err(Error::Unrepresentable);
            }
            return Ok(node.children().filter_map(|n| n.text()).collect());
        }
    }
    Ok(String::new())
}

fn check_type(kind: ImageFormat, media: &str) -> Result<()> {
    if media == kind.media_type()
        || matches!(
            (kind, media),
            (ImageFormat::Emf, "image/x-emf")
                | (ImageFormat::Wmf, "image/x-wmf")
                | (ImageFormat::Bmp, "image/x-bmp" | "image/x-ms-bmp")
                | (ImageFormat::Jpeg, "image/jpg")
                | (ImageFormat::Tiff, "image/x-tiff")
        )
    {
        return Ok(());
    }
    Err(Error::Unrepresentable)
}

impl<'a, 'i> Reader<'a, 'i> {
    pub(in crate::odf) fn new(
        parts: &'a Parts,
        root: Node<'a, 'i>,
        styles: Option<Node<'a, 'i>>,
    ) -> Result<Self> {
        let index = parse(parts.text(INDEX)?)?;
        let mut manifest = BTreeMap::new();
        for entry in index
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((MANIFEST, "file-entry")))
        {
            if let Some(name) = entry.attribute((MANIFEST, "full-path")) {
                manifest
                    .entry(name.to_owned())
                    .and_modify(|old| *old = None)
                    .or_insert_with(|| {
                        entry.attribute((MANIFEST, "media-type")).map(str::to_owned)
                    });
            }
        }
        Ok(Self {
            parts,
            graphics: slides::graphic_styles(root, styles),
            manifest,
            cache: BTreeMap::new(),
            layouts: BTreeMap::new(),
        })
    }

    pub(in crate::odf) fn word_layout(&self, frame: Node<'_, '_>) -> Option<&PictureLayout> {
        self.layouts.get(&frame.range().start)
    }

    pub(in crate::odf) fn in_text(&self, frame: Node<'_, '_>) -> bool {
        placement::in_text(frame, &self.graphics)
    }

    pub(in crate::odf) fn protection(&self, frame: Node<'_, '_>) -> Option<DiagnosticKind> {
        slides::protection(frame, &self.graphics)
    }

    pub(in crate::odf) fn read(
        &mut self,
        frame: Node<'_, '_>,
        remaining: &mut usize,
    ) -> Result<Option<Drawing>> {
        match self.drawing(frame, remaining) {
            Ok(value) => Ok(Some(value)),
            Err(
                Error::Unsupported
                | Error::Unrepresentable
                | Error::Image(ImageError::Unsupported | ImageError::ExternalContent),
            ) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn drawing(&mut self, frame: Node<'_, '_>, remaining: &mut usize) -> Result<Drawing> {
        let image = image(frame)?;
        let (left_emu, top_emu, width_emu, height_emu) = slides::geometry(frame)?;
        let crop = clip::read(frame, &self.graphics, width_emu, height_emu)?;
        let alt_text = alt_text(frame)?;
        let mut budget = remaining
            .checked_sub(size_of::<Object>())
            .and_then(|n| n.checked_sub(alt_text.len()))
            .ok_or(Error::Limit)?;
        let data = if let Some(value) = binary(image)? {
            let text: String = value.children().filter_map(|n| n.text()).collect();
            let bytes = crate::external::decode_image_data(&text, budget)?;
            budget = budget.checked_sub(bytes.len()).ok_or(Error::Limit)?;
            stored_picture(Arc::from(bytes))?
        } else {
            let name = path(image)?;
            if let Some(data) = self.cache.get(&name) {
                data.clone()
            } else {
                let media = match self.manifest.get(&name).and_then(Option::as_deref) {
                    Some(media) => media,
                    None if self.parts.absent(&name) => "",
                    None => return Err(Error::InvalidPackage),
                };
                let bytes = self.parts.bytes(&name)?;
                budget = budget.checked_sub(bytes.len()).ok_or(Error::Limit)?;
                if !self.parts.absent(&name) {
                    check_type(ImageFormat::detect(bytes)?, media)?;
                }
                let data = stored_picture(Arc::from(bytes))?;
                *remaining -= bytes.len();
                self.cache.insert(name, data.clone());
                data
            }
        };
        for attr in image.attributes().filter(|attr| attr.name() == "mime-type") {
            if !matches!(attr.namespace(), Some(DRAW | super::LOEXT)) {
                return Err(Error::Unrepresentable);
            }
            if data.bytes() != crate::opc::missing::PICTURE {
                check_type(ImageFormat::detect(data.bytes())?, attr.value())?;
            }
        }
        let mut drawing = Drawing {
            left_emu,
            top_emu,
            width_emu,
            height_emu,
            shape: Shape::Picture(Picture {
                data,
                crop,
                alt_text,
            }),
        };
        if frame.ancestors().any(|n| n.has_tag_name((OFFICE, "text"))) {
            match placement::layout(frame, &self.graphics, &mut drawing) {
                Ok(layout) => {
                    let cost = size_of::<PictureLayout>() + size_of_val(layout.contour.as_slice());
                    budget = budget.checked_sub(cost).ok_or(Error::Limit)?;
                    self.layouts.insert(frame.range().start, layout);
                }
                Err(Error::Unsupported | Error::Unrepresentable) => {}
                Err(error) => return Err(error),
            }
        }
        *remaining = budget;
        Ok(drawing)
    }
}
