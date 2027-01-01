use ::image::codecs::jpeg::JpegEncoder;
use ::image::{ExtendedColorType, ImageEncoder};

use super::{ImageError, ImageFormat, ImagePage, decode, dimensions};

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const CLEAR: [u8; 4] = [0; 4];

fn check(page: ImagePage, width: u32, height: u32, expected: &[[u8; 4]]) {
    assert_eq!((page.width, page.height), (width, height));
    assert_eq!(page.rgba, expected.as_flattened());
}

fn invalid(bytes: &[u8], format: ImageFormat) {
    assert!(matches!(
        decode(bytes, format),
        Err(ImageError::InvalidData)
    ));
}

/// The header must give the size of the decoded picture.
fn sized(bytes: &[u8], format: ImageFormat) {
    let page = decode(bytes, format).unwrap();
    let size = dimensions(bytes, format).unwrap();
    assert_eq!(size, (page.width, page.height));
}

fn indexed_png(rows: [u8; 2]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 3, 2);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(png::BitDepth::Two);
    encoder.set_palette(vec![255, 0, 0, 0, 0, 255]);
    encoder.set_trns(vec![85]);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&rows).unwrap();
    writer.finish().unwrap();
    bytes
}

#[test]
fn indexed_png_checks_used_indices_and_keeps_straight_alpha() {
    let png = indexed_png([0x47, 0x13]);
    let red = [255, 0, 0, 85];
    check(
        decode(&png, ImageFormat::Png).unwrap(),
        3,
        2,
        &[BLUE, red, BLUE, red, BLUE, red],
    );
    invalid(&indexed_png([0x87, 0x13]), ImageFormat::Png);
    invalid(&png[..png.len() - 5], ImageFormat::Png);
    sized(&png, ImageFormat::Png);
    // Pixels are not looked at, but a file cut short is noticed at every length.
    let wrong_index = indexed_png([0x87, 0x13]);
    assert_eq!(dimensions(&wrong_index, ImageFormat::Png).unwrap(), (3, 2));
    for end in 0..png.len() {
        assert!(dimensions(&png[..end], ImageFormat::Png).is_err(), "{end}");
    }
}

#[test]
fn apng_uses_first_animation_frame_instead_of_poster() {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 3, 2);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_animated(2, 0).unwrap();
    encoder.set_sep_def_img(true).unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[255; 24]).unwrap();
    writer.set_frame_dimension(1, 2).unwrap();
    writer.set_frame_position(1, 0).unwrap();
    writer.write_image_data([RED, BLUE].as_flattened()).unwrap();
    writer.write_image_data([BLUE, RED].as_flattened()).unwrap();
    writer.finish().unwrap();
    check(
        decode(&bytes, ImageFormat::Png).unwrap(),
        3,
        2,
        &[CLEAR, RED, CLEAR, CLEAR, BLUE, CLEAR],
    );
}

#[test]
fn png_grayscale_alpha_16_expands_to_rgba8() {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
    encoder.set_color(png::ColorType::GrayscaleAlpha);
    encoder.set_depth(png::BitDepth::Sixteen);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&[4, 4, 1, 1, 99, 99, 170, 170])
        .unwrap();
    writer.finish().unwrap();
    check(
        decode(&bytes, ImageFormat::Png).unwrap(),
        2,
        1,
        &[[4, 4, 4, 1], [99, 99, 99, 170]],
    );
}

fn jpeg(orientation: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 100);
    let mut exif = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
    exif.extend_from_slice(&[orientation, 0, 0, 0, 0, 0, 0, 0]);
    encoder.set_exif_metadata(exif).unwrap();
    encoder
        .encode(&[15, 65, 105, 145, 195, 235], 3, 2, ExtendedColorType::L8)
        .unwrap();
    bytes
}

#[test]
fn jpeg_exif_orients_each_corner_and_swaps_dimensions_only_on_quarter_turns() {
    for (tag, expected) in [
        (1, [15, 65, 105, 145, 195, 235]),
        (2, [105, 65, 15, 235, 195, 145]),
        (3, [235, 195, 145, 105, 65, 15]),
        (4, [145, 195, 235, 15, 65, 105]),
        (5, [15, 145, 65, 195, 105, 235]),
        (6, [145, 15, 195, 65, 235, 105]),
        (7, [235, 105, 195, 65, 145, 15]),
        (8, [105, 235, 65, 195, 15, 145]),
    ] {
        sized(&jpeg(tag), ImageFormat::Jpeg);
        let page = decode(&jpeg(tag), ImageFormat::Jpeg).unwrap();
        let dimensions = if tag < 5 { (3, 2) } else { (2, 3) };
        assert_eq!((page.width, page.height), dimensions);
        assert_eq!(page.rgba.len(), 24);
        for (&[r, g, b, a], gray) in page.rgba.as_chunks::<4>().0.iter().zip(expected) {
            assert!(r.abs_diff(gray) <= 3);
            assert_eq!((g, b, a), (r, r, 255));
        }
    }
    let bytes = jpeg(1);
    invalid(&bytes[..bytes.len() - 2], ImageFormat::Jpeg);
    assert!(matches!(
        dimensions(&bytes[..bytes.len() - 2], ImageFormat::Jpeg),
        Err(ImageError::InvalidData)
    ));
}

const GIF: &[u8] = &[
    71, 73, 70, 56, 57, 97, 3, 0, 2, 0, 128, 0, 0, 0, 0, 0, 0, 0, 255, 33, 249, 4, 1, 0, 0, 0, 0,
    44, 1, 0, 1, 0, 2, 0, 1, 0, 128, 0, 0, 0, 255, 64, 0, 2, 2, 12, 10, 0, 44, 0, 0, 0, 0, 2, 0, 1,
    0, 0, 2, 2, 76, 10, 0, 59,
];

#[test]
fn gif_uses_first_frame_local_palette_offsets_and_transparency() {
    let orange = [255, 64, 0, 255];
    check(
        decode(GIF, ImageFormat::Gif).unwrap(),
        3,
        2,
        &[CLEAR, CLEAR, CLEAR, CLEAR, orange, CLEAR],
    );
    for (offset, value) in [(28, 2), (45, 20), (25, 2)] {
        let mut bytes = GIF.to_vec();
        bytes[offset] = value;
        invalid(&bytes, ImageFormat::Gif);
    }
    invalid(&GIF[..47], ImageFormat::Gif);
}

const WEBP: &[u8] = &[
    82, 73, 70, 70, 148, 0, 0, 0, 87, 69, 66, 80, 86, 80, 56, 88, 10, 0, 0, 0, 18, 0, 0, 0, 1, 0,
    0, 0, 0, 0, 65, 78, 73, 77, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 65, 78, 77, 70, 54, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 1, 0, 0, 0, 0, 0, 100, 0, 0, 2, 86, 80, 56, 76, 29, 0, 0, 0, 47, 1, 0, 0, 16, 15, 240,
    49, 211, 15, 22, 158, 194, 94, 65, 218, 6, 140, 242, 118, 71, 121, 232, 5, 21, 136, 232, 127,
    0, 0, 65, 78, 77, 70, 42, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 100, 0, 0, 0, 86, 80,
    56, 76, 17, 0, 0, 0, 47, 1, 0, 0, 0, 7, 80, 168, 214, 212, 178, 255, 129, 136, 232, 127, 0, 0,
];

#[test]
fn webp_first_frame_preserves_alpha_and_checks_container_lengths() {
    check(
        decode(WEBP, ImageFormat::WebP).unwrap(),
        2,
        1,
        &[[133, 99, 20, 130], [8, 9, 10, 255]],
    );
    let mut bytes = WEBP.to_vec();
    bytes[72..76].fill(255);
    invalid(&bytes, ImageFormat::WebP);
    invalid(&WEBP[..WEBP.len() - 1], ImageFormat::WebP);
}

#[test]
fn wrong_codec_and_oversized_canvas_fail_before_any_pixels_are_returned() {
    invalid(GIF, ImageFormat::Png);
    invalid(WEBP, ImageFormat::Bmp);
    let mut bytes = GIF.to_vec();
    bytes[6..10].fill(255);
    assert!(matches!(
        decode(&bytes, ImageFormat::Gif),
        Err(ImageError::ResourceLimit)
    ));
}

fn bmp(width: i32, height: i32, depth: u16, compression: u32, rows: &[u8]) -> Vec<u8> {
    let palette_size = if depth <= 8 { 2u32 } else { 0 };
    let offset = 54 + palette_size * 4;
    let file_size = offset + rows.len() as u32;
    let mut bytes = vec![0; 54];
    bytes[..2].copy_from_slice(b"BM");
    bytes[2..6].copy_from_slice(&file_size.to_le_bytes());
    bytes[10..14].copy_from_slice(&offset.to_le_bytes());
    bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
    bytes[18..22].copy_from_slice(&width.to_le_bytes());
    bytes[22..26].copy_from_slice(&height.to_le_bytes());
    bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
    bytes[28..30].copy_from_slice(&depth.to_le_bytes());
    bytes[30..34].copy_from_slice(&compression.to_le_bytes());
    bytes[34..38].copy_from_slice(&(rows.len() as u32).to_le_bytes());
    bytes[46..50].copy_from_slice(&palette_size.to_le_bytes());
    if palette_size > 0 {
        bytes.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
    }
    bytes.extend_from_slice(rows);
    bytes
}

#[test]
fn bmp_packed_rows_ignore_tail_bits_and_padding_in_both_directions() {
    for (bits, rows) in [
        (1, [0xbf, 255, 255, 255, 0x5f, 255, 255, 255]),
        (2, [0x47, 255, 255, 255, 0x13, 255, 255, 255]),
        (4, [0x10, 0x1f, 255, 255, 0x01, 0x0f, 255, 255]),
        (8, [1, 0, 1, 255, 0, 1, 0, 255]),
    ] {
        let top_down = bmp(3, -2, bits, 0, &rows);
        let bottom_up = bmp(3, 2, bits, 0, &rows);
        check(
            decode(&top_down, ImageFormat::Bmp).unwrap(),
            3,
            2,
            &[BLUE, RED, BLUE, RED, BLUE, RED],
        );
        check(
            decode(&bottom_up, ImageFormat::Bmp).unwrap(),
            3,
            2,
            &[RED, BLUE, RED, BLUE, RED, BLUE],
        );
    }
}

#[test]
fn bmp_core_header_uses_three_bytes_per_palette_entry() {
    let bytes = [
        66, 77, 36, 0, 0, 0, 0, 0, 0, 0, 32, 0, 0, 0, 12, 0, 0, 0, 2, 0, 1, 0, 1, 0, 1, 0, 0, 0,
        255, 255, 0, 0, 0x80, 0, 0, 0,
    ];
    check(
        decode(&bytes, ImageFormat::Bmp).unwrap(),
        2,
        1,
        &[BLUE, RED],
    );
}

#[test]
fn bmp_rejects_invalid_palette_indices_overlap_and_missing_final_padding() {
    for (bits, invalid_index) in [(2, 0x80), (4, 0x20), (8, 2)] {
        invalid(
            &bmp(1, 1, bits, 0, &[invalid_index, 0, 0, 0]),
            ImageFormat::Bmp,
        );
    }
    let bytes = bmp(1, 1, 1, 0, &[0x80, 0, 0, 0]);
    for (pos, value) in [(10, 61), (46, 3), (46, 1), (34, 3), (2, 65)] {
        let mut corrupt = bytes.clone();
        corrupt[pos] = value;
        invalid(&corrupt, ImageFormat::Bmp);
    }
    invalid(&bmp(1, -1, 8, 0, &[0, 0, 0]), ImageFormat::Bmp);
    invalid(&bmp(1, 1, 24, 0, &[0, 0, 255]), ImageFormat::Bmp);
    invalid(&bmp(1, i32::MIN, 1, 0, &[]), ImageFormat::Bmp);
    assert!(matches!(
        decode(&bmp(65_535, 65_535, 8, 0, &[]), ImageFormat::Bmp),
        Err(ImageError::ResourceLimit)
    ));
}

#[test]
fn bmp_true_color_reads_bgr_and_ignores_reserved_byte() {
    for bits in [24, 32] {
        let bytes = bmp(1, 2, bits, 0, &[255, 0, 0, 1, 0, 0, 255, 0]);
        check(
            decode(&bytes, ImageFormat::Bmp).unwrap(),
            1,
            2,
            &[RED, BLUE],
        );
    }
}

#[test]
fn bmp_rle_decodes_runs_word_aligned_literals_and_delta() {
    let rle4 = bmp(3, 2, 4, 2, &[3, 0x10, 0, 0, 0, 3, 0x01, 0x0f, 0, 1]);
    check(
        decode(&rle4, ImageFormat::Bmp).unwrap(),
        3,
        2,
        &[RED, BLUE, RED, BLUE, RED, BLUE],
    );
    let rle8 = bmp(3, 2, 8, 1, &[3, 1, 0, 0, 0, 3, 0, 1, 0, 255, 0, 1]);
    check(
        decode(&rle8, ImageFormat::Bmp).unwrap(),
        3,
        2,
        &[RED, BLUE, RED, BLUE, BLUE, BLUE],
    );
    let delta = bmp(3, 2, 8, 1, &[0, 2, 1, 1, 1, 1, 0, 1]);
    check(
        decode(&delta, ImageFormat::Bmp).unwrap(),
        3,
        2,
        &[RED, BLUE, RED, RED, RED, RED],
    );
}

#[test]
fn bmp_rle_rejects_bad_indices_overruns_truncation_and_top_down_storage() {
    for rows in [
        &[3, 2, 0, 1][..],
        &[4, 1, 0, 1],
        &[0, 3, 0, 2, 0, 0, 0, 1],
        &[0, 2, 0, 1, 0, 1],
        &[0, 3, 1, 0, 1],
        &[3, 1],
    ] {
        invalid(&bmp(3, 1, 8, 1, rows), ImageFormat::Bmp);
    }
    invalid(&bmp(3, 1, 4, 2, &[3, 0x12, 0, 1]), ImageFormat::Bmp);
    invalid(&bmp(3, -1, 8, 1, &[3, 1, 0, 1]), ImageFormat::Bmp);
}
