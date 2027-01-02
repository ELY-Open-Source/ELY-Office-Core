use super::{ImageError, ImageFormat, ImagePage, MAX_PIXEL_BYTES, pixel_bytes, raster};
use eoc_text::Fonts;
use resvg::usvg;
use roxmltree::{Document, ParsingOptions};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use tiny_skia::{Pixmap, Transform};

mod fonts;
#[cfg(test)]
mod tests;

const SVG_NS: &str = "http://www.w3.org/2000/svg";
const MAX_DEPTH: i32 = 64;

fn local(value: &str) -> bool {
    value
        .strip_prefix('#')
        .is_some_and(|id| !id.is_empty() && !id.contains(char::is_whitespace))
}

fn check_css(value: &str) -> Result<(), ImageError> {
    let css = value.to_ascii_lowercase();
    if ["@import", "@font-face", "javascript:", "expression(", "\\"]
        .iter()
        .any(|s| css.contains(s))
    {
        return Err(ImageError::ExternalContent);
    }
    let mut rest = css.as_str();
    while let Some((_, after)) = rest.split_once("url") {
        rest = after.trim_start();
        let Some(argument) = rest.strip_prefix('(') else {
            continue;
        };
        let (link, tail) = argument.split_once(')').ok_or(ImageError::InvalidData)?;
        if !local(link.trim().trim_matches(['\'', '"'])) {
            return Err(ImageError::ExternalContent);
        }
        rest = tail;
    }
    Ok(())
}

// The DOM parser recurses once per open element, so the limit applies to the text before it runs.
fn check_depth(xml: &str) -> Result<(), ImageError> {
    let mut depth = 0;
    let mut rest = xml;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        let literal = [("<!--", "-->"), ("<![CDATA[", "]]>"), ("<?", "?>")]
            .into_iter()
            .find(|(open, _)| rest.starts_with(open));
        let end = if let Some((_, close)) = literal {
            rest.find(close).map(|at| at + close.len())
        } else {
            let mut quote = None;
            rest.find(|c| {
                match quote {
                    Some(open) if c == open => quote = None,
                    None if matches!(c, '"' | '\'') => quote = Some(c),
                    _ => {}
                }
                quote.is_none() && c == '>'
            })
            .map(|at| at + 1)
        };
        let Some(end) = end else {
            return Err(ImageError::InvalidData);
        };
        let tag = &rest[..end];
        if tag.starts_with("</") {
            depth -= 1;
        } else if literal.is_none() && !tag.starts_with("<!") && !tag.ends_with("/>") {
            depth += 1;
        }
        if depth > MAX_DEPTH {
            return Err(ImageError::ResourceLimit);
        }
        rest = &rest[end..];
    }
    Ok(())
}

fn validate(doc: &Document<'_>) -> Result<(), ImageError> {
    if !doc.root_element().has_tag_name((SVG_NS, "svg")) {
        return Err(ImageError::InvalidData);
    }
    for node in doc.descendants() {
        if node
            .pi()
            .is_some_and(|pi| pi.target.eq_ignore_ascii_case("xml-stylesheet"))
        {
            return Err(ImageError::ExternalContent);
        }
        if !node.is_element() {
            continue;
        }
        if node.ancestors().take(66).count() > 65 {
            return Err(ImageError::ResourceLimit);
        }
        let name = node.tag_name().name().to_ascii_lowercase();
        match name.as_str() {
            "script" | "foreignobject" | "handler" | "iframe" => {
                return Err(ImageError::ExternalContent);
            }
            "animate" | "animatetransform" | "animatecolor" | "animatemotion" | "set" => {
                return Err(ImageError::Unsupported);
            }
            "style" => {
                let css = node
                    .children()
                    .filter(|n| n.is_text())
                    .filter_map(|n| n.text())
                    .collect::<String>();
                check_css(&css)?;
            }
            _ => {}
        }
        for attr in node.attributes() {
            let key = attr.name().to_ascii_lowercase();
            let value = attr.value().trim();
            if key.starts_with("on") || key == "src" || (key == "base" && !value.is_empty()) {
                return Err(ImageError::ExternalContent);
            }
            if key == "href" {
                if local(value) {
                    continue;
                }
                if matches!(name.as_str(), "image" | "feimage") && value.starts_with("data:image/")
                {
                    let (media, blob) = value
                        .split_once(";base64,")
                        .ok_or(ImageError::InvalidData)?;
                    if !matches!(
                        media,
                        "data:image/png" | "data:image/jpeg" | "data:image/gif" | "data:image/webp"
                    ) {
                        return Err(ImageError::ExternalContent);
                    }
                    if blob.is_empty()
                        || !blob.bytes().all(|b| {
                            b.is_ascii_alphanumeric()
                                || matches!(b, b'+' | b'/' | b'=')
                                || b.is_ascii_whitespace()
                        })
                    {
                        return Err(ImageError::InvalidData);
                    }
                    continue;
                }
                return Err(ImageError::ExternalContent);
            }
            if matches!(
                key.as_str(),
                "style"
                    | "fill"
                    | "stroke"
                    | "filter"
                    | "mask"
                    | "clip-path"
                    | "cursor"
                    | "marker"
                    | "marker-start"
                    | "marker-mid"
                    | "marker-end"
            ) {
                check_css(value)?;
            }
        }
    }
    Ok(())
}

fn parse(bytes: &[u8], fonts: Option<&Fonts>) -> Result<usvg::Tree, ImageError> {
    if bytes.len() > 16 * 1024 * 1024 {
        return Err(ImageError::ResourceLimit);
    }
    let xml = std::str::from_utf8(bytes).map_err(|_| ImageError::InvalidData)?;
    check_depth(xml)?;
    let doc = Document::parse_with_options(
        xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 200_000,
            ..Default::default()
        },
    )
    .map_err(|e| match e {
        roxmltree::Error::DtdDetected => ImageError::ExternalContent,
        roxmltree::Error::NodesLimitReached => ImageError::ResourceLimit,
        _ => ImageError::InvalidData,
    })?;
    validate(&doc)?;
    let failure = OnceLock::new();
    let budget = AtomicUsize::new(MAX_PIXEL_BYTES);
    let font_resolver = fonts.map(|f| fonts::Resolver::new(f, &failure));
    let mut resolvers = usvg::Resolvers::default();
    if let Some(ref resolver) = font_resolver {
        resolvers.font = resolver;
    }
    resolvers.image_href.resolve_string = Box::new(|_, _, _| {
        failure.get_or_init(|| ImageError::ExternalContent);
        None
    });
    resolvers.image_href.resolve_data = Box::new(|mime, data, _, _| {
        let validate_raster = || {
            let format = ImageFormat::detect(&data)?;
            if format.media_type() != mime
                || !matches!(
                    format,
                    ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
                )
            {
                return Err(ImageError::InvalidData);
            }
            let page = raster::decode(&data, format)?;
            budget
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |available| {
                    available.checked_sub(page.rgba.len())
                })
                .map_err(|_| ImageError::ResourceLimit)?;
            Ok(match format {
                ImageFormat::Png => usvg::ImageKind::PNG(data),
                ImageFormat::Jpeg => usvg::ImageKind::JPEG(data),
                ImageFormat::Gif => usvg::ImageKind::GIF(data),
                ImageFormat::WebP => usvg::ImageKind::WEBP(data),
                _ => return Err(ImageError::InvalidData),
            })
        };
        match validate_raster() {
            Ok(image) => Some(image),
            Err(error) => {
                failure.get_or_init(|| error);
                None
            }
        }
    });
    let options = usvg::Options {
        max_depth: 64,
        ..Default::default()
    };
    let result = usvg::Tree::from_xmltree(&doc, &options, &resolvers);
    if let Some(&error) = failure.get() {
        return Err(error);
    }
    result.map_err(|e| match e {
        usvg::Error::ElementsLimitReached => ImageError::ResourceLimit,
        _ => ImageError::InvalidData,
    })
}

fn size(tree: &usvg::Tree) -> Result<(u32, u32), ImageError> {
    let size = tree.size().to_int_size();
    pixel_bytes(size.width(), size.height())?;
    Ok((size.width(), size.height()))
}

/// Beyond this a single-precision coordinate no longer tells a quarter of a pixel, which tiny-skia
/// needs. It then writes outside of the picture, which ends the process and not only the drawing.
const FARTHEST: f32 = 4_194_304.;

fn check_extent(group: &usvg::Group, scale: f32) -> Result<(), ImageError> {
    for node in group.children() {
        if let usvg::Node::Group(group) = node {
            check_extent(group, scale)?;
        }
        let mut result = Ok(());
        node.subroots(|root| {
            if result.is_ok() {
                result = check_extent(root, scale);
            }
        });
        result?;
        let bounds = node.abs_stroke_bounding_box();
        if bounds.is_some_and(|b| {
            [b.left(), b.top(), b.right(), b.bottom()]
                .into_iter()
                .any(|v| (v * scale).abs() > FARTHEST)
        }) {
            return Err(ImageError::Unsupported);
        }
    }
    Ok(())
}

fn render(
    tree: &usvg::Tree,
    transform: Transform,
    canvas: &mut tiny_skia::PixmapMut<'_>,
) -> Result<(), ImageError> {
    check_extent(tree.root(), transform.sx.max(transform.sy).max(1.))?;
    resvg::render(tree, transform, canvas);
    Ok(())
}

pub(super) fn dimensions(bytes: &[u8]) -> Result<(u32, u32), ImageError> {
    size(&parse(bytes, None)?)
}

pub(super) fn decode(bytes: &[u8], fonts: &Fonts) -> Result<ImagePage, ImageError> {
    let tree = parse(bytes, Some(fonts))?;
    let (width, height) = size(&tree)?;
    super::claim_pixels(width, height)?;
    let mut pixmap = Pixmap::new(width, height).ok_or(ImageError::ResourceLimit)?;
    let scale = Transform::from_scale(
        width as f32 / tree.size().width(),
        height as f32 / tree.size().height(),
    );
    render(&tree, scale, &mut pixmap.as_mut())?;
    Ok(ImagePage {
        width,
        height,
        rgba: pixmap.take_demultiplied(),
    })
}

pub(crate) fn paint(
    canvas: &mut Pixmap,
    picture: &eoc_model::Picture,
    fonts: &Fonts,
) -> Result<(), ImageError> {
    let tree = parse(picture.data.bytes(), Some(fonts))?;
    if size(&tree)? != (picture.data.width_px(), picture.data.height_px()) {
        return Err(ImageError::DimensionMismatch);
    }
    let crop = picture.crop;
    let total = eoc_model::Crop::SCALE;
    let sx = canvas.width() as f32 / (total - crop.left() - crop.right()) as f32;
    let sy = canvas.height() as f32 / (total - crop.top() - crop.bottom()) as f32;
    let transform = Transform::from_row(
        sx * total as f32 / tree.size().width(),
        0.,
        0.,
        sy * total as f32 / tree.size().height(),
        -(crop.left() as f32) * sx,
        -(crop.top() as f32) * sy,
    );
    render(&tree, transform, &mut canvas.as_mut())
}
