use std::io::Cursor;

use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, RgbaImage};

use super::rng::Rng;
use super::run::Case;

fn canvas(rng: &mut Rng) -> RgbaImage {
    let (width, height) = (1 + rng.below(12) as u32, 1 + rng.below(12) as u32);
    let colors: Vec<[u8; 4]> = (0..4)
        .map(|_| [rng.next() as u8, rng.next() as u8, rng.next() as u8, 255])
        .collect();
    let mut image = RgbaImage::new(width, height);
    for pixel in image.pixels_mut() {
        pixel.0 = colors[rng.below(colors.len())];
    }
    image
}

fn encode(rng: &mut Rng, format: ImageFormat, opaque: bool) -> Vec<u8> {
    let mut image = DynamicImage::ImageRgba8(canvas(rng));
    if opaque {
        image = DynamicImage::ImageRgb8(image.into_rgb8());
    }
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}

pub fn png(rng: &mut Rng) -> Vec<u8> {
    encode(rng, ImageFormat::Png, false)
}

pub fn raster(rng: &mut Rng, format: ImageFormat) -> Case {
    Case::valid(encode(rng, format, format == ImageFormat::Jpeg), Vec::new())
}

pub fn tiff(rng: &mut Rng) -> Case {
    let mut out = Cursor::new(Vec::new());
    let mut encoder = tiff::encoder::TiffEncoder::new(&mut out).unwrap();
    for _ in 0..1 + rng.below(3) {
        let image = canvas(rng);
        encoder
            .write_image::<tiff::encoder::colortype::RGBA8>(
                image.width(),
                image.height(),
                image.as_raw(),
            )
            .unwrap();
    }
    Case::valid(out.into_inner(), Vec::new())
}

pub fn svg(rng: &mut Rng) -> Case {
    let mut body = String::new();
    for _ in 0..1 + rng.below(6) {
        let (x, y, w, h) = (
            rng.below(80),
            rng.below(80),
            1 + rng.below(40),
            1 + rng.below(40),
        );
        let fill = format!("#{:06x}", rng.below(1 << 24));
        body.push_str(&match rng.below(4) {
            0 => format!(r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fill}"/>"#),
            1 => format!(r#"<circle cx="{x}" cy="{y}" r="{w}" fill="{fill}" stroke="black"/>"#),
            2 => format!(r#"<path d="M{x} {y} l{w} 0 q{w} {h} 0 {h} z" fill="{fill}"/>"#),
            _ => format!(
                r#"<g transform="translate({x} {y}) rotate({w})"><rect width="{w}" height="{h}" fill="{fill}"/></g>"#
            ),
        });
    }
    let text = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100" viewBox="0 0 100 100">{body}</svg>"#
    );
    Case::valid(text.into_bytes(), Vec::new())
}

fn put(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn enhanced(kind: u32, fields: &[u32]) -> Vec<u8> {
    let mut bytes = kind.to_le_bytes().to_vec();
    bytes.extend((8 + 4 * fields.len() as u32).to_le_bytes());
    bytes.extend(fields.iter().flat_map(|n| n.to_le_bytes()));
    bytes
}

// [MS-EMF] 2.3.4.2 fixes the header fields. Handle 0 is reserved, so created objects start at 1.
pub fn emf(rng: &mut Rng) -> Case {
    let mut records = vec![
        enhanced(39, &[1, 0, rng.below(1 << 24) as u32, 0]),
        enhanced(37, &[1]),
    ];
    for _ in 0..rng.below(8) {
        let mut at = || rng.below(16) as u32;
        let (x, y, right, bottom) = (at(), at(), 16 + at(), 16 + at());
        records.push(match rng.below(5) {
            0 => enhanced(43, &[x, y, right, bottom]),
            1 => enhanced(42, &[x, y, right, bottom]),
            2 => enhanced(27, &[x, y]),
            3 => enhanced(54, &[right, bottom]),
            _ => enhanced(15, &[x, y, rng.below(1 << 24) as u32]),
        });
    }
    records.push(enhanced(40, &[1]));
    let mut out = enhanced(
        1,
        &[
            0,
            0,
            31,
            31,
            0,
            0,
            846,
            846,
            0x464d_4520,
            0x10000,
            0,
            records.len() as u32 + 2,
            4,
            0,
            0,
            0,
            1920,
            1080,
            508,
            286,
        ],
    );
    out.extend(records.concat());
    out.extend(enhanced(14, &[0, 16, 20]));
    let len = out.len() as u32;
    put(&mut out, 48, len);
    Case::valid(out, Vec::new())
}

fn windows(kind: u16, fields: &[u16]) -> Vec<u8> {
    let mut bytes = (3 + fields.len() as u32).to_le_bytes().to_vec();
    bytes.extend(kind.to_le_bytes());
    bytes.extend(fields.iter().flat_map(|n| n.to_le_bytes()));
    bytes
}

// [MS-WMF] 2.3.2.3. The placeable checksum covers the ten words before it.
pub fn wmf(rng: &mut Rng) -> Case {
    let color = rng.below(1 << 24) as u32;
    let mut records = vec![
        windows(0x020b, &[0, 0]),
        windows(0x020c, &[32, 32]),
        windows(0x02fc, &[0, color as u16, (color >> 16) as u16, 0]),
        windows(0x012d, &[0]),
    ];
    for _ in 0..rng.below(8) {
        let mut at = || rng.below(16) as u16;
        let (x, y, right, bottom) = (at(), at(), 16 + at(), 16 + at());
        records.push(match rng.below(4) {
            0 => windows(0x041b, &[bottom, right, y, x]),
            1 => windows(0x0418, &[bottom, right, y, x]),
            2 => windows(0x0214, &[y, x]),
            _ => windows(0x0213, &[bottom, right]),
        });
    }
    let largest = records.iter().map(|r| r.len() as u32 / 2).max().unwrap();
    let mut out = vec![1, 0, 9, 0, 0, 3, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0];
    out.extend(records.concat());
    out.extend(windows(0, &[]));
    let words = out.len() as u32 / 2;
    put(&mut out, 6, words);
    put(&mut out, 12, largest);
    if rng.one_in(2) {
        let header: [u16; 10] = [0xcdd7, 0x9ac6, 0, 0, 0, 32, 32, 96, 0, 0];
        let checksum = header.iter().fold(0, |a, b| a ^ b);
        let mut placed: Vec<_> = header.into_iter().flat_map(u16::to_le_bytes).collect();
        placed.extend(checksum.to_le_bytes());
        placed.extend(out);
        out = placed;
    }
    Case::valid(out, Vec::new())
}

pub fn grayscale_png(rng: &mut Rng) -> Case {
    let (width, height) = (1 + rng.below(20) as u32, 1 + rng.below(20) as u32);
    let pixels = rng.bytes((width * height) as usize);
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&pixels, width, height, ExtendedColorType::L8)
        .unwrap();
    Case::valid(out, Vec::new())
}
