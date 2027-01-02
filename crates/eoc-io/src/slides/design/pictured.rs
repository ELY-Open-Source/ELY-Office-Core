//! Pictures as fills of shapes and backgrounds, ECMA-376 Part 1 §20.1.8.14.
use std::sync::Mutex;

use eoc_model::{EMU_PER_PT, PictureCover, PictureData, PictureFill, PictureTiles};
use eoc_render::picture_density;

use super::cast::ANCHORS;
use super::style::insets;
use super::*;
use crate::opc::picture;

const MIRRORS: [(&str, [bool; 2]); 4] = [
    ("none", [false, false]),
    ("x", [true, false]),
    ("y", [false, true]),
    ("xy", [true, true]),
];

/// The pictures that the fills of one part name, each read only once for all parts.
#[derive(Clone, Default)]
pub(in crate::slides) struct Media {
    named: Arc<BTreeMap<String, PictureData>>,
    read: Arc<Mutex<BTreeMap<String, PictureData>>>,
}

impl Media {
    /// Goes on with the part at `path`. A picture that cannot be read is left out.
    pub fn open(&mut self, book: &Opc<'_>, path: &str, root: Node<'_, '_>) -> Result<()> {
        let (a, r) = (book.class.drawing(), book.class.rel());
        let mut named = BTreeMap::new();
        let mut read = self.read.lock().map_err(|_| Error::InvalidPackage)?;
        for blip in root.descendants().filter(|n| n.has_tag_name((a, "blip"))) {
            let fills = blip
                .parent()
                .is_some_and(|fill| fill.has_tag_name((a, "blipFill")));
            let Some(id) = blip.attribute((r, "embed")).filter(|_| fills) else {
                continue;
            };
            let Ok(part) = book.related(path, id, "image") else {
                continue;
            };
            let data = match read.get(&part) {
                Some(data) => data.clone(),
                None => match picture::read(book, path, id) {
                    Ok(data) => data,
                    Err(Error::Limit) => return Err(Error::Limit),
                    Err(_) => continue,
                },
            };
            read.insert(part, data.clone());
            named.insert(id.to_owned(), data);
        }
        drop(read);
        self.named = Arc::new(named);
        Ok(())
    }
}

/// None for a fill that is not drawn as the file states it.
pub(super) fn read(
    fill: Node<'_, '_>,
    class: Conformance,
    media: &Media,
) -> Result<Option<PictureFill>> {
    let (a, r) = (class.drawing(), class.rel());
    let Some(blip) = child(fill, a, "blip")? else {
        return Ok(None);
    };
    let id = blip.attribute((r, "embed")).unwrap_or_default();
    let Some(data) = media.named.get(id) else {
        return Ok(None);
    };
    let mut alpha = 255;
    for change in xml::children(blip).filter(Node::is_element) {
        match change.tag_name().name() {
            "extLst" => {}
            "alphaModFix" => {
                let amount = change.attribute("amt").map_or(Ok(100_000), percentage);
                let Ok(amount @ 0..=100_000) = amount else {
                    return Ok(None);
                };
                alpha = ((u64::from(amount) * 255 + 50_000) / 100_000) as u8;
            }
            _ => return Ok(None),
        }
    }
    let crop = child(fill, a, "srcRect")?.map_or(Some([0; 4]), insets);
    let cover = if let Some(stretch) = child(fill, a, "stretch")? {
        let area = child(stretch, a, "fillRect")?.map_or(Some([0; 4]), insets);
        area.map(PictureCover::Stretched)
    } else {
        tiles(child(fill, a, "tile")?, data)?.map(PictureCover::Tiled)
    };
    let (Some(crop), Some(cover)) = (crop, cover) else {
        return Ok(None);
    };
    let open = |insets: [i32; 4]| {
        (0..2).all(|axis| insets[axis].saturating_add(insets[axis + 2]) < 100_000)
    };
    if !open(crop) || matches!(cover, PictureCover::Stretched(insets) if !open(insets)) {
        return Ok(None);
    }
    Ok(Some(PictureFill {
        data: data.clone(),
        crop,
        alpha,
        upright: boolean(fill, "rotWithShape")? == Some(false),
        cover,
    }))
}

/// The size of a whole picture.
fn natural(data: &PictureData) -> [f64; 2] {
    let density = picture_density(data.bytes());
    let size = [data.width_px(), data.height_px()];
    [0, 1].map(|axis| f64::from(size[axis]) * (72 * EMU_PER_PT) as f64 / density[axis])
}

/// Without markup PowerPoint sets tiles in their own size.
fn tiles(tile: Option<Node<'_, '_>>, data: &PictureData) -> Result<Option<PictureTiles>> {
    let state = |name, default| {
        tile.and_then(|tile| tile.attribute(name))
            .unwrap_or(default)
    };
    let anchor = ANCHORS
        .iter()
        .find(|(name, _)| *name == state("algn", "tl"));
    let mirror = MIRRORS
        .iter()
        .find(|(name, _)| *name == state("flip", "none"));
    let scales = ["sx", "sy"].map(|name| percentage(state(name, "100%")));
    let (Some((_, anchor)), Some((_, mirrored)), [Ok(wide), Ok(high)]) = (anchor, mirror, scales)
    else {
        return Ok(None);
    };
    let natural = natural(data);
    let size = [0, 1].map(|axis| {
        let scale = f64::from([wide, high][axis]) / 100_000.;
        (natural[axis] * scale).round() as u64
    });
    if size.contains(&0) {
        return Ok(None);
    }
    let offset = |name| -> Result<i64> {
        let value = tile.map(|tile| numeric(tile, name)).transpose()?;
        Ok(value.flatten().unwrap_or(0))
    };
    Ok(Some(PictureTiles {
        size_emu: size,
        offset_emu: [offset("tx")?, offset("ty")?],
        anchor: *anchor,
        mirrored: *mirrored,
    }))
}

/// What a member shows of a picture that covers its whole group. None for a turned member.
pub(super) fn part(
    whole: &PictureFill,
    member: Node<'_, '_>,
    group: Node<'_, '_>,
    class: Conformance,
) -> Result<Option<PictureFill>> {
    let a = class.drawing();
    let props = required(member, class.presentation(), "spPr")?;
    let (Some(own), Some(frame)) = (child(props, a, "xfrm")?, child(group, a, "xfrm")?) else {
        return Ok(None);
    };
    let turned = numeric::<i32>(own, "rot")?.is_some_and(|angle| angle != 0)
        || boolean(own, "flipH")? == Some(true)
        || boolean(own, "flipV")? == Some(true);
    let (Some(from), Some(extent), Some(size)) = (
        child(frame, a, "chOff")?,
        child(frame, a, "chExt")?,
        child(frame, a, "ext")?,
    ) else {
        return Ok(None);
    };
    let Some((left, top, width, height)) = super::super::bounds(member, class)? else {
        return Ok(None);
    };
    if turned || width == 0 || height == 0 {
        return Ok(None);
    }
    let mut insets = [0; 4];
    let mut offsets = [0; 2];
    for (axis, (start, length, [at, along])) in
        [(left, width, ["x", "cx"]), (top, height, ["y", "cy"])]
            .into_iter()
            .enumerate()
    {
        let low: i64 = numeric(from, at)?.ok_or(Error::InvalidXml)?;
        let inner: u64 = numeric(extent, along)?.ok_or(Error::InvalidXml)?;
        let before = (start - low) as f64;
        match whole.cover {
            PictureCover::Stretched(stated) => {
                let [first, last] = PictureFill::span(stated, axis);
                let length = length as f64;
                let begin = first * inner as f64 - before;
                let end = before + length - (1. - last) * inner as f64;
                let share = |part: f64| (part / length * 100_000.).round() as i32;
                [insets[axis], insets[axis + 2]] = [share(begin), share(end)];
            }
            PictureCover::Tiled(tiles) => {
                // Tiles in a stretched group are not measured.
                if numeric::<u64>(size, along)? != Some(inner) {
                    return Ok(None);
                }
                let free = inner as i64 - tiles.size_emu[axis] as i64;
                offsets[axis] = free * i64::from(tiles.anchor[axis]) / 2 + tiles.offset_emu[axis]
                    - (start - low);
            }
        }
    }
    let cover = match whole.cover {
        PictureCover::Stretched(_) => PictureCover::Stretched(insets),
        PictureCover::Tiled(tiles) => PictureCover::Tiled(PictureTiles {
            offset_emu: offsets,
            anchor: [0; 2],
            ..tiles
        }),
    };
    Ok(Some(PictureFill {
        cover,
        ..whole.clone()
    }))
}

fn sides(class: Conformance, insets: [i32; 4]) -> String {
    let named = ["l", "t", "r", "b"].into_iter().zip(insets);
    named
        .filter(|(_, inset)| *inset != 0)
        .map(|(name, inset)| {
            let sign = if inset < 0 { "-" } else { "" };
            let share = picture::measure(class, inset.unsigned_abs());
            format!(r#" {name}="{sign}{share}""#)
        })
        .collect()
}

/// The caller binds `a`. `link` is the relation to the picture.
pub(in crate::slides) fn write(class: Conformance, fill: &PictureFill, link: &str) -> String {
    let r = class.rel();
    let turn = if fill.upright { 0 } else { 1 };
    let alpha = if fill.alpha == 255 {
        String::new()
    } else {
        let amount = (u32::from(fill.alpha) * 100_000 + 127) / 255;
        let amount = picture::measure(class, amount);
        format!(r#"<a:alphaModFix amt="{amount}"/>"#)
    };
    let crop = sides(class, fill.crop);
    let crop = if crop.is_empty() {
        crop
    } else {
        format!("<a:srcRect{crop}/>")
    };
    let cover = match fill.cover {
        PictureCover::Stretched(insets) => {
            format!(
                "<a:stretch><a:fillRect{}/></a:stretch>",
                sides(class, insets)
            )
        }
        PictureCover::Tiled(tiles) => {
            let natural = natural(&fill.data);
            let [wide, high] = [0, 1].map(|axis| {
                let share = tiles.size_emu[axis] as f64 / natural[axis] * 100_000.;
                picture::measure(class, share.round() as u32)
            });
            let [x, y] = tiles.offset_emu;
            let anchor = ANCHORS.iter().find(|(_, anchor)| *anchor == tiles.anchor);
            let flip = MIRRORS.iter().find(|(_, flip)| *flip == tiles.mirrored);
            let [anchor, flip] = [
                anchor.map_or("tl", |(name, _)| name),
                flip.map_or("none", |(name, _)| name),
            ];
            format!(
                r#"<a:tile tx="{x}" ty="{y}" sx="{wide}" sy="{high}" flip="{flip}" algn="{anchor}"/>"#
            )
        }
    };
    format!(
        r#"<a:blipFill rotWithShape="{turn}"><a:blip xmlns:r="{r}" r:embed="{link}">{alpha}</a:blip>{crop}{cover}</a:blipFill>"#
    )
}
