use eoc_model::{Crop, Drawing, Model, Object, ObjectId, Picture, Shape};
use eoc_render::ImageFormat;

use super::outside;
use crate::Result;

pub(super) fn original(model: &Model, id: ObjectId, picture: &Picture) -> Result<bool> {
    if picture.crop != Crop::default() || outside(model, model.slide_geometry(id)?.bounds) {
        return Ok(true);
    }
    let mut item = id;
    loop {
        if model
            .drawing_style(item)?
            .is_some_and(|style| style.clip.is_some())
        {
            return Ok(true);
        }
        let mut parent = None;
        for key in model.dependents(item)? {
            if matches!(
                model.object(key)?,
                Object::Drawing(Drawing {
                    shape: Shape::Group(_),
                    ..
                })
            ) {
                parent = Some(key);
                break;
            }
        }
        let Some(group) = parent else { break };
        item = group;
    }

    Ok(!clean(picture)?)
}

/// True when the file holds one frame and nothing besides its pixels.
pub(super) fn clean(picture: &Picture) -> Result<bool> {
    let data = picture.data.bytes();
    // The raster decoder returns the first animation frame. Inspect the whole container before copying it.
    let clean = match ImageFormat::detect(data)? {
        ImageFormat::Png => png(data),
        ImageFormat::Gif => gif(data),
        ImageFormat::Jpeg => jpeg(data),
        ImageFormat::WebP => webp(data),
        ImageFormat::Bmp => bmp(data),
        ImageFormat::Tiff => {
            if eoc_render::decode_picture(&picture.data)?.page_count != 1 {
                return Ok(false);
            }
            tiff(data)
        }
        ImageFormat::Svg | ImageFormat::Emf | ImageFormat::Wmf => None,
    };
    Ok(clean.is_some())
}

fn png(data: &[u8]) -> Option<()> {
    let mut rest = data.get(8..)?;
    let mut pixels = false;
    let mut header = false;
    loop {
        let len = u32::from_be_bytes(*rest.split_off(..4)?.first_chunk()?) as usize;
        let kind = rest.split_off(..4)?;
        rest.split_off(..len)?;
        rest.split_off(..4)?;
        match (kind, len) {
            (b"IHDR", 13) if !header => header = true,
            _ if !header => return None,
            (b"IDAT", _) => pixels = true,
            (b"IEND", 0) if pixels && rest.is_empty() => return Some(()),
            (b"PLTE", 3..=768) if len.is_multiple_of(3) => {}
            (b"tRNS", 1..=256)
            | (b"bKGD", 1 | 2 | 6)
            | (b"sBIT", 1..=4)
            | (b"pHYs", 9)
            | (b"cHRM", 32)
            | (b"gAMA", 4)
            | (b"sRGB", 1)
            | (b"cICP", 4)
            | (b"mDCV", 24)
            | (b"cLLI", 8) => {}
            _ => return None,
        }
    }
}

fn gif(data: &[u8]) -> Option<()> {
    let mut rest = data.get(13..)?;
    let palette = |flags: u8| {
        if flags & 0x80 != 0 {
            6usize << (flags & 7)
        } else {
            0
        }
    };
    rest.split_off(..palette(data[10]))?;
    if rest.starts_with(b"!\xf9\x04") {
        let control = rest.split_off(..8)?;
        if control[7] != 0 {
            return None;
        }
    }
    let frame = rest.split_off(..10)?;
    if frame[0] != b',' {
        return None;
    }
    rest.split_off(..palette(frame[9]))?;
    rest.split_off_first()?;
    loop {
        let count = *rest.split_off_first()? as usize;
        if count == 0 {
            return (rest == b";").then_some(());
        }
        rest.split_off(..count)?;
    }
}

fn jpeg(data: &[u8]) -> Option<()> {
    let mut rest = data.get(2..)?;
    let mut scan = false;
    let mut pixels = false;
    loop {
        if scan {
            rest = rest.get(rest.iter().position(|&v| v == 0xff)?..)?;
        }
        if *rest.split_off_first()? != 0xff {
            return None;
        }
        while rest.first() == Some(&0xff) {
            rest.split_off_first()?;
        }
        let marker = *rest.split_off_first()?;
        match marker {
            0x00 | 0xd0..=0xd7 if scan => continue,
            0xd9 if pixels && rest.is_empty() => return Some(()),
            _ => {}
        }
        let size = u16::from_be_bytes(*rest.split_off(..2)?.first_chunk()?) as usize;
        let bytes = rest.split_off(..size.checked_sub(2)?)?;
        scan = false;
        match marker {
            0xe0 if bytes.len() == 14
                && bytes.starts_with(b"JFIF\0")
                && bytes.ends_with(&[0, 0]) => {}
            0xee if bytes.len() == 12 && bytes.starts_with(b"Adobe") => {}
            0xc0..=0xc2 | 0xc4 | 0xdb | 0xdd => {}
            0xda => {
                scan = true;
                pixels = true;
            }
            _ => return None,
        }
    }
}

fn webp(data: &[u8]) -> Option<()> {
    if little(data, 4)? != data.len().checked_sub(8)? {
        return None;
    }
    let mut rest = data.get(12..)?;
    let mut extended = false;
    let mut alpha = false;
    loop {
        let kind = rest.split_off(..4)?;
        let size = u32::from_le_bytes(*rest.split_off(..4)?.first_chunk()?) as usize;
        let payload = rest.split_off(..size)?;
        if size % 2 == 1 && *rest.split_off_first()? != 0 {
            return None;
        }
        match kind {
            b"VP8X"
                if !extended
                    && payload.len() == 10
                    && payload[0] & !0x10 == 0
                    && payload[1..4] == [0; 3] =>
            {
                extended = true
            }
            b"ALPH" if extended && !alpha => alpha = true,
            b"VP8 " if rest.is_empty() => return Some(()),
            b"VP8L" if !alpha && rest.is_empty() => return Some(()),
            _ => return None,
        }
    }
}

fn little(data: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?) as usize)
}

fn bmp(data: &[u8]) -> Option<()> {
    let size = little(data, 2)?;
    if size != 0 && size != data.len() || data.get(6..10)? != [0; 4] {
        return None;
    }
    let offset = little(data, 10)?;
    let dib = little(data, 14)?;
    let (w, h, bits, compression, colors) = match dib {
        12 => {
            let field = |at: usize| {
                Some(usize::from(u16::from_le_bytes(
                    *data.get(at..)?.first_chunk()?,
                )))
            };
            (field(18)?, field(20)?, field(24)?, 0, 0)
        }
        40 | 52 | 56 | 108 | 124 => {
            if dib == 124 && data.get(126..138)? != [0; 12] {
                return None;
            }
            let bits = u16::from_le_bytes(*data.get(28..)?.first_chunk()?);
            (
                little(data, 18)?,
                (little(data, 22)? as i32).unsigned_abs() as usize,
                usize::from(bits),
                little(data, 30)?,
                little(data, 46)?,
            )
        }
        _ => return None,
    };
    let count = if colors == 0 && bits <= 8 {
        1 << bits
    } else {
        colors
    };
    let masks = if compression == 3 && dib == 40 { 12 } else { 0 };
    let palette = count.checked_mul(if dib == 12 { 3 } else { 4 })?;
    if offset != (14 + dib + masks).checked_add(palette)? {
        return None;
    }
    let pixels = data.get(offset..)?;
    match compression {
        0 | 3 => {
            let stride = w.checked_mul(bits)?.div_ceil(32).checked_mul(4)?;
            (stride.checked_mul(h)? == pixels.len()).then_some(())
        }
        1 | 2 => rle(pixels, compression == 2),
        _ => None,
    }
}

fn rle(mut pixels: &[u8], packed: bool) -> Option<()> {
    loop {
        match *pixels.split_off(..2)?.first_chunk::<2>()? {
            [0, 0] => {}
            [0, 1] => return pixels.is_empty().then_some(()),
            [0, 2] => {
                pixels.split_off(..2)?;
            }
            [0, n] => {
                let size = if packed { n.div_ceil(2) } else { n } as usize;
                pixels.split_off(..size.next_multiple_of(2))?;
            }
            _ => {}
        }
    }
}

// TIFF 6.0 §§2–4. Include only rendering fields, their numeric values and the image strips or tiles.
fn tiff(data: &[u8]) -> Option<()> {
    let number = |bytes: &[u8]| -> Option<usize> {
        let mut value = [0; 8];
        if data.starts_with(b"II") {
            value[..bytes.len()].copy_from_slice(bytes);
            usize::try_from(u64::from_le_bytes(value)).ok()
        } else {
            value[8 - bytes.len()..].copy_from_slice(bytes);
            usize::try_from(u64::from_be_bytes(value)).ok()
        }
    };
    let (width, count) = match number(data.get(2..4)?)? {
        42 => (4, 2),
        43 => (8, 8),
        _ => return None,
    };
    let at = number(data.get(width..2 * width)?)?;
    let mut directory = data.get(at..)?;
    let n = number(directory.split_off(..count)?)?;
    let size = 4 + 2 * width;
    let entries = directory.split_off(..n.checked_mul(size)?)?;
    if number(directory.split_off(..width)?)? != 0 {
        return None;
    }
    let mut known = vec![0..2 * width, at..data.len() - directory.len()];
    let mut offsets = None;
    let mut lengths = None;
    let mut previous = 0;
    for field in entries.chunks_exact(size) {
        let tag = number(&field[..2])?;
        if tag <= previous {
            return None;
        }
        previous = tag;
        let unit = match number(&field[2..4])? {
            1 => 1,
            3 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 | 16 => 8,
            _ => return None,
        };
        let items = number(&field[4..4 + width])?;
        let bytes = items.checked_mul(unit)?;
        let inline = &field[4 + width..];
        let raw = if bytes <= width {
            if inline[bytes..].iter().any(|&b| b != 0) {
                return None;
            }
            &inline[..bytes]
        } else {
            let start = number(inline)?;
            let block = data.get(start..)?.get(..bytes)?;
            known.push(start..start + bytes);
            block
        };
        match tag {
            259 if items == 1 && matches!(number(raw)?, 1 | 5 | 8 | 32773 | 32946) => {}
            273 | 324 if offsets.is_none() => offsets = Some(raw.chunks_exact(unit)),
            279 | 325 if lengths.is_none() => lengths = Some(raw.chunks_exact(unit)),
            254..=258
            | 262..=266
            | 274
            | 277
            | 278
            | 280..=284
            | 286
            | 287
            | 290..=293
            | 296
            | 297
            | 301
            | 317..=323
            | 332
            | 334
            | 336
            | 338..=342
            | 529..=532 => {}
            _ => return None,
        }
    }

    let (offsets, lengths) = (offsets?, lengths?);
    if offsets.len() != lengths.len() || offsets.len() == 0 {
        return None;
    }
    known.sort_unstable_by_key(|r| r.start);
    let mut blocks = known.into_iter().peekable();
    let mut end = 0;
    let mut checked = |block: std::ops::Range<usize>| {
        if block.end > data.len() || data.get(end..block.start)?.iter().any(|&b| b != 0) {
            return None;
        }
        end = block.end;
        Some(())
    };
    for (position, size) in offsets.zip(lengths) {
        let start = number(position)?;
        while blocks.peek().is_some_and(|b| b.start < start) {
            checked(blocks.next()?)?;
        }
        checked(start..start.checked_add(number(size)?)?)?;
    }
    for block in blocks {
        checked(block)?;
    }
    (end == data.len()).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc_model::{DrawingStyle, Segment, SlideSize, VectorPath};
    use eoc_render::picture_data;

    const GIF: &[u8] =
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";
    const BMP: &[u8] = &[
        66, 77, 36, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0, 0, 12, 0, 0, 0, 2, 0, 1, 0, 1, 0, 1, 0, 0, 0,
        255, 255, 0, 0, 0x80, 0, 0, 0,
    ];

    fn drawing(shape: Shape) -> Drawing {
        Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 100,
            height_emu: 60,
            shape,
        }
    }

    fn sample(bytes: &[u8], crop: Crop) -> Result<(Model, ObjectId, Picture)> {
        let picture = Picture {
            data: picture_data(bytes.into())?,
            crop,
            alt_text: String::new(),
        };
        let mut model = Model::default();
        let page = model.begin_slide()?;
        model.set_slide_size(SlideSize {
            width_emu: 100,
            height_emu: 60,
        })?;
        let id = model.insert_on_slide(page, drawing(Shape::Picture(picture.clone())))?;
        Ok((model, id, picture))
    }

    fn dependency(bytes: &[u8]) -> Result<bool> {
        let (model, id, picture) = sample(bytes, Crop::default())?;
        original(&model, id, &picture)
    }

    #[test]
    fn clipping_and_rotated_world_frames_are_checked_through_nested_groups() -> Result<()> {
        let (model, id, picture) = sample(GIF, Crop::new(1, 0, 0, 0)?)?;
        assert!(original(&model, id, &picture)?);
        let (mut model, id, picture) = sample(GIF, Crop::default())?;
        let clip = DrawingStyle {
            clip: Some(VectorPath {
                segments: vec![
                    Segment::Move([0, 0]),
                    Segment::Line([50, 0]),
                    Segment::Line([0, 60]),
                    Segment::Close,
                ],
                even_odd: false,
            }),
            ..DrawingStyle::default()
        };
        model.set_drawing_style(id, clip.clone())?;
        assert!(original(&model, id, &picture)?);
        model.set_drawing_style(id, DrawingStyle::default())?;
        let slide = model.slides()[0];
        let group = model.insert_on_slide(slide, drawing(Shape::Group(vec![id])))?;
        let outer = model.insert_on_slide(slide, drawing(Shape::Group(vec![group])))?;
        assert!(!original(&model, id, &picture)?);
        model.set_drawing_style(outer, clip)?;
        assert!(original(&model, id, &picture)?);
        model.set_drawing_style(
            outer,
            DrawingStyle {
                angle: 90 * 60_000,
                ..DrawingStyle::default()
            },
        )?;
        assert!(model.slide_geometry(id)?.bounds.top_emu < 0);
        assert!(original(&model, id, &picture)?);
        Ok(())
    }

    #[test]
    fn png_apng_and_text_chunks_are_distinguished_from_pixel_bytes() -> Result<()> {
        let header: &[u8] = &[
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1,
            8, 6, 0, 0, 0, 31, 21, 196, 137,
        ];
        let pixels: &[u8] = &[
            0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 16, 84, 50, 254, 15, 0, 2, 20, 1, 102, 4,
            224, 222, 127,
        ];
        let end: &[u8] = &[0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130];
        let comment: &[u8] = &[
            0, 0, 0, 10, 116, 69, 88, 116, 65, 117, 116, 104, 111, 114, 0, 69, 79, 67, 57, 140, 31,
            165,
        ];
        let animation: &[u8] = &[
            0, 0, 0, 8, 97, 99, 84, 76, 0, 0, 0, 2, 0, 0, 0, 0, 243, 141, 147, 112, 0, 0, 0, 26,
            102, 99, 84, 76, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0,
            100, 0, 0, 95, 150, 172, 42,
        ];
        let second: &[u8] = &[
            0, 0, 0, 26, 102, 99, 84, 76, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 2, 0, 100, 0, 0, 196, 229, 70, 254, 0, 0, 0, 17, 102, 100, 65, 84, 0, 0, 0, 2,
            120, 156, 99, 144, 227, 9, 253, 15, 0, 2, 74, 1, 127, 54, 234, 42, 159,
        ];
        assert!(!dependency(&[header, pixels, end].concat())?);
        assert!(dependency(&[header, pixels, comment, end].concat())?);
        assert!(dependency(
            &[header, animation, pixels, second, end].concat()
        )?);
        assert!(png(&[header, pixels, end, b"EOC"].concat()).is_none());
        Ok(())
    }

    #[test]
    fn gif_reads_frame_boundaries_and_bmp_checks_the_declared_pixel_region() -> Result<()> {
        let header = &GIF[..19];
        let rest = &GIF[19..];
        let frame = &rest[..rest.len() - 1];
        assert!(!dependency(GIF)?);
        assert!(!dependency(
            &[header, b"!\xf9\x04\x01\0\0\x01\0", rest].concat()
        )?);
        assert!(dependency(&[header, frame, rest].concat())?);
        assert!(dependency(&[header, b"!\xfe\x03EOC\0", rest].concat())?);
        assert!(dependency(&[GIF, b"EOC;"].concat())?);
        assert!(!dependency(BMP)?);
        assert!(dependency(&[BMP, b"EOC"].concat())?);
        let mut gap = [&BMP[..32], b"EOC\0", &BMP[32..]].concat();
        gap[2] = 40;
        gap[10] = 36;
        assert!(dependency(&gap)?);
        Ok(())
    }

    fn grayscale(extra: &[u8]) -> Vec<u8> {
        let mut out = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x02\0\0\x01\0\x01\0\0".to_vec();
        out.extend_from_slice(extra);
        out.extend_from_slice(b"\xff\xdb\0\x43\0");
        out.extend_from_slice(&[1; 64]);
        out.extend_from_slice(b"\xff\xc0\0\x0b\x08\0\x08\0\x08\x01\x01\x11\0");
        for table in [0, 16] {
            out.extend_from_slice(&[0xff, 0xc4, 0, 20, table, 1]);
            out.extend_from_slice(&[0; 16]);
        }
        out.extend_from_slice(b"\xff\xda\0\x08\x01\x01\0\0\x3f\0\x3f\xff\xd9");
        out
    }

    #[test]
    fn jpeg_scans_up_to_the_only_eoi_and_rejects_app_metadata_and_comments() -> Result<()> {
        let jpeg = grayscale(&[]);
        assert!(!dependency(&jpeg)?);
        assert!(dependency(&grayscale(b"\xff\xfe\0\x05EOC"))?);
        assert!(dependency(&grayscale(
            b"\xff\xe1\0\x16Exif\0\0II*\0\x08\0\0\0\0\0\0\0\0\0"
        ))?);
        assert!(dependency(&[jpeg.as_slice(), jpeg.as_slice()].concat())?);
        Ok(())
    }

    #[test]
    fn webp_odd_chunk_padding_is_not_a_second_frame_or_a_metadata_block() -> Result<()> {
        let frame: &[u8] = &[
            86, 80, 56, 76, 17, 0, 0, 0, 47, 1, 0, 0, 0, 7, 80, 168, 214, 212, 178, 255, 129, 136,
            232, 127, 0, 0,
        ];
        let container = |body: &[u8]| {
            [
                b"RIFF".as_slice(),
                &((4 + body.len()) as u32).to_le_bytes(),
                b"WEBP",
                body,
            ]
            .concat()
        };
        assert!(!dependency(&container(frame))?);
        let ext: &[u8] = b"VP8X\x0a\0\0\0\x04\0\0\0\x01\0\0\0\0\0";
        assert!(dependency(&container(
            &[ext, frame, b"XMP \x03\0\0\0EOC\0"].concat()
        ))?);
        let animation: &[u8] = b"VP8X\x0a\0\0\0\x02\0\0\0\x01\0\0\0\0\0ANIM\x06\0\0\0\0\0\0\0\0\0";
        let chunk: &[u8] = b"ANMF\x2a\0\0\0\0\0\0\0\0\0\x01\0\0\0\0\0\x64\0\0\0";
        assert!(dependency(&container(
            &[animation, chunk, frame, chunk, frame].concat()
        ))?);
        Ok(())
    }

    fn gray_tiff(pages: u32, author: bool) -> Vec<u8> {
        let mut data = b"II*\0\x08\0\0\0".to_vec();
        for i in 0..pages {
            let n = 9 + u16::from(author);
            let offset = data.len() as u32 + 6 + 12 * u32::from(n);
            let mut tags = vec![
                (256u16, 4u16, 1u32, 2),
                (257, 4, 1, 1),
                (258, 3, 1, 8),
                (259, 3, 1, 1),
                (262, 3, 1, 1),
                (273, 4, 1, offset),
                (277, 3, 1, 1),
                (278, 4, 1, 1),
                (279, 4, 1, 2),
            ];
            if author {
                tags.push((315, 2, 4, u32::from_le_bytes(*b"EOC\0")));
            }
            data.extend_from_slice(&n.to_le_bytes());
            for (tag, kind, count, value) in tags {
                data.extend_from_slice(&tag.to_le_bytes());
                data.extend_from_slice(&kind.to_le_bytes());
                data.extend_from_slice(&count.to_le_bytes());
                data.extend_from_slice(&value.to_le_bytes());
            }
            let next = if i + 1 == pages { 0 } else { offset + 2 };
            data.extend_from_slice(&next.to_le_bytes());
            data.extend_from_slice(&[i as u8, 255]);
        }
        data
    }

    #[test]
    fn tiff_uses_its_real_page_directory_and_counts_unclaimed_bytes() -> Result<()> {
        let single = gray_tiff(1, false);
        assert!(!dependency(&single)?);
        assert!(dependency(&gray_tiff(1, true))?);
        assert!(dependency(&gray_tiff(2, false))?);
        assert!(dependency(&[single.as_slice(), b"EOC"].concat())?);
        Ok(())
    }
}
