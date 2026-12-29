use std::io::Cursor;

use ::image::ExtendedColorType;
use ::image::codecs::{jpeg::JpegEncoder, webp::WebPEncoder};
use tiff::encoder::{Compression, TiffEncoder, colortype};
use tiff::tags::{ExtraSamples, Tag};

use super::{ImageError, decode};

fn gray(pixels: &[u8]) -> Vec<u8> {
    pixels.iter().flat_map(|&v| [v, v, v, 255]).collect()
}

fn oriented(orientation: u16) -> Vec<u8> {
    let mut data = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut data).unwrap();
    let mut image = encoder.new_image::<colortype::Gray8>(3, 2).unwrap();
    image
        .encoder()
        .write_tag(Tag::Orientation, orientation)
        .unwrap();
    image.write_data(&[1, 2, 3, 4, 5, 6]).unwrap();
    data.into_inner()
}

#[test]
fn all_orientations_map_non_square_pages() {
    let expected = [
        [1, 2, 3, 4, 5, 6],
        [3, 2, 1, 6, 5, 4],
        [6, 5, 4, 3, 2, 1],
        [4, 5, 6, 1, 2, 3],
        [1, 4, 2, 5, 3, 6],
        [4, 1, 5, 2, 6, 3],
        [6, 3, 5, 2, 4, 1],
        [3, 6, 2, 5, 1, 4],
    ];
    for (orientation, pixels) in (1..=8).zip(expected) {
        let (image, count) = decode(&oriented(orientation), 0).unwrap();
        assert_eq!(count, 1);
        assert_eq!(
            (image.width, image.height),
            if orientation < 5 { (3, 2) } else { (2, 3) }
        );
        assert_eq!(image.rgba, gray(&pixels));
    }
    for invalid in [0, 9] {
        assert!(matches!(
            decode(&oriented(invalid), 0),
            Err(ImageError::InvalidData)
        ));
    }
}

#[test]
fn compressed_pages_keep_their_own_size_depth_and_color() {
    for compression in [
        Compression::Uncompressed,
        Compression::Lzw,
        Compression::Deflate(Default::default()),
        Compression::Packbits,
    ] {
        let mut data = Cursor::new(Vec::new());
        let mut encoder = TiffEncoder::new(&mut data)
            .unwrap()
            .with_compression(compression);
        encoder
            .write_image::<colortype::RGB16>(1, 2, &[65535, 32768, 0, 0, 257, 65535])
            .unwrap();
        encoder
            .write_image::<colortype::CMYK8>(2, 1, &[0, 255, 255, 0, 255, 0, 0, 127])
            .unwrap();
        encoder
            .write_image::<colortype::Gray8>(1, 1, &[123])
            .unwrap();
        let data = data.into_inner();
        for (page, width, height, rgba) in [
            (0, 1, 2, vec![255, 128, 0, 255, 0, 1, 255, 255]),
            (1, 2, 1, vec![255, 0, 0, 255, 0, 128, 128, 255]),
            (2, 1, 1, gray(&[123])),
        ] {
            let (image, count) = decode(&data, page).unwrap();
            assert_eq!((count, image.width, image.height), (3, width, height));
            assert_eq!(image.rgba, rgba);
        }
        assert!(matches!(decode(&data, 3), Err(ImageError::InvalidPage)));
    }
}

#[test]
fn big_tiff_converts_only_associated_alpha_to_straight_color() {
    let mut data = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new_big(&mut data).unwrap();
    for alpha in [
        ExtraSamples::AssociatedAlpha,
        ExtraSamples::UnassociatedAlpha,
    ] {
        let mut image = encoder.new_image::<colortype::RGB8>(2, 1).unwrap();
        image.extra_samples(&[alpha]).unwrap();
        image.write_data(&[64, 32, 128, 128, 1, 2, 3, 0]).unwrap();
    }
    let data = data.into_inner();
    assert_eq!(
        decode(&data, 0).unwrap().0.rgba,
        [128, 64, 255, 128, 0, 0, 0, 0]
    );
    assert_eq!(
        decode(&data, 1).unwrap().0.rgba,
        [64, 32, 128, 128, 1, 2, 3, 0]
    );
}

#[test]
fn white_is_zero_inverts_luminance_only() {
    let mut data = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut data).unwrap();
    let mut image = encoder.new_image::<colortype::Gray8>(2, 1).unwrap();
    image
        .extra_samples(&[ExtraSamples::UnassociatedAlpha])
        .unwrap();
    image
        .encoder()
        .write_tag(Tag::PhotometricInterpretation, 0u16)
        .unwrap();
    image.write_data(&[0, 7, 234, 10]).unwrap();
    assert_eq!(
        decode(data.get_ref(), 0).unwrap().0.rgba,
        [255, 255, 255, 7, 21, 21, 21, 10]
    );
}

fn indexed(map: &[u16]) -> Vec<u8> {
    let mut data = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut data).unwrap();
    encoder
        .write_image::<colortype::Gray8>(1, 1, &[11])
        .unwrap();
    let mut dir = encoder.image_directory().unwrap();
    let strip = dir
        .write_data(&[0u8, 0b00011011, 0, 0b01101111][..])
        .unwrap();
    dir.write_tag(Tag::ImageWidth, 3u32).unwrap();
    dir.write_tag(Tag::ImageLength, 2u32).unwrap();
    dir.write_tag(Tag::BitsPerSample, 2u16).unwrap();
    dir.write_tag(Tag::Compression, 32773u16).unwrap();
    dir.write_tag(Tag::PhotometricInterpretation, 3u16).unwrap();
    dir.write_tag(Tag::StripOffsets, strip as u32).unwrap();
    dir.write_tag(Tag::StripByteCounts, 4u32).unwrap();
    dir.write_tag(Tag::ColorMap, map).unwrap();
    dir.finish().unwrap();
    data.into_inner()
}

#[test]
fn packbits_palette_uses_three_color_tables_and_skips_row_padding() {
    let colors = [65535, 0, 0, 257, 0, 65535, 0, 32768, 0, 0, 65535, 0];
    let data = indexed(&colors);
    let original = data.clone();
    let (image, count) = decode(&data, 1).unwrap();
    assert_eq!(count, 2);
    assert_eq!(
        image.rgba,
        [
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 0, 255, 0, 255, 0, 0, 255, 255, 1, 128,
            0, 255,
        ]
    );
    assert_eq!(data, original);
    assert_eq!(decode(&data, 0).unwrap().0.rgba, gray(&[11]));
    assert!(matches!(
        decode(&indexed(&colors[..11]), 1),
        Err(ImageError::InvalidData)
    ));
}

#[test]
fn planar_strips_keep_all_color_channels() {
    let mut data = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut data).unwrap();
    let mut dir = encoder.image_directory().unwrap();
    let offset = dir.write_data(&[1u8, 4, 2, 5, 3, 6][..]).unwrap() as u32;
    dir.write_tag(Tag::ImageWidth, 2u32).unwrap();
    dir.write_tag(Tag::ImageLength, 1u32).unwrap();
    dir.write_tag(Tag::BitsPerSample, &[8u16; 3][..]).unwrap();
    dir.write_tag(Tag::PhotometricInterpretation, 2u16).unwrap();
    dir.write_tag(Tag::SamplesPerPixel, 3u16).unwrap();
    dir.write_tag(Tag::PlanarConfiguration, 2u16).unwrap();
    dir.write_tag(Tag::StripOffsets, &[offset, offset + 2, offset + 4][..])
        .unwrap();
    dir.write_tag(Tag::StripByteCounts, &[2u32; 3][..]).unwrap();
    dir.finish().unwrap();
    assert_eq!(
        decode(data.get_ref(), 0).unwrap().0.rgba,
        [1, 2, 3, 255, 4, 5, 6, 255]
    );
}

fn bilevel(width: u32, compression: u16, fill_order: u16, payload: &[u8]) -> Vec<u8> {
    let tags = [
        (256u16, 4u16, width),
        (257, 4, 2),
        (258, 3, 1),
        (259, 3, u32::from(compression)),
        (262, 3, 1),
        (266, 3, u32::from(fill_order)),
        (273, 4, 122),
        (278, 4, 2),
        (279, 4, payload.len() as u32),
    ];
    let mut data = b"MM\0*\0\0\0\x08\0\x09".to_vec();
    for (id, ty, value) in tags {
        data.extend(id.to_be_bytes());
        data.extend(ty.to_be_bytes());
        data.extend(1u32.to_be_bytes());
        let field = if ty == 3 { value << 16 } else { value };
        data.extend(field.to_be_bytes());
    }
    data.extend(0u32.to_be_bytes());
    assert_eq!(data.len(), 122);
    data.extend(payload);
    data
}

#[test]
fn big_endian_bilevel_rows_honor_fill_order_before_fax_decompression() {
    let expected = gray(&[
        0, 255, 255, 255, 255, 255, 255, 0, 255, 0, 0, 255, 255, 0, 0, 255,
    ]);
    let group4 = [35u8, 149, 20, 225, 40, 0, 128, 8];
    for (compression, bytes) in [(1, &[126, 153][..]), (4, group4.as_slice())] {
        let reversed: Vec<_> = bytes.iter().map(|v| v.reverse_bits()).collect();
        for (order, payload) in [(1, bytes), (2, reversed.as_slice())] {
            let data = bilevel(8, compression, order, payload);
            assert_eq!(decode(&data, 0).unwrap().0.rgba, expected);
        }
    }
}

#[test]
fn invalid_directory_chains_and_truncated_payloads_are_rejected() {
    let bytes = bilevel(8, 1, 1, &[126, 153]);
    for end in 0..bytes.len() {
        assert_eq!(decode(&bytes[..end], 0), Err(ImageError::InvalidData));
    }
    for next in [8u32, 121, u32::MAX] {
        let mut invalid = bytes.clone();
        invalid[118..122].copy_from_slice(&next.to_be_bytes());
        assert_eq!(decode(&invalid, 0), Err(ImageError::InvalidData));
    }
    let mut short = bytes;
    short[114..118].copy_from_slice(&1u32.to_be_bytes());
    assert_eq!(decode(&short, 0), Err(ImageError::InvalidData));
    assert_eq!(
        decode(&bilevel(8, 32773, 1, &[0]), 0),
        Err(ImageError::InvalidData)
    );
}

#[test]
fn size_and_codec_failures_have_distinct_errors() {
    assert_eq!(
        decode(&bilevel(0, 1, 1, &[0]), 0),
        Err(ImageError::InvalidData)
    );
    assert_eq!(
        decode(&bilevel(u32::MAX, 1, 1, &[0]), 0),
        Err(ImageError::ResourceLimit)
    );
    assert_eq!(
        decode(&bilevel(8, 50000, 1, &[0]), 0),
        Err(ImageError::Unsupported)
    );
}

fn embedded(compression: u16, photo: u16, payload: &[u8]) -> Vec<u8> {
    let mut data = Cursor::new(Vec::new());
    let mut encoder = TiffEncoder::new(&mut data).unwrap();
    let mut dir = encoder.image_directory().unwrap();
    let offset = dir.write_data(payload).unwrap() as u32;
    dir.write_tag(Tag::ImageWidth, 2u32).unwrap();
    dir.write_tag(Tag::ImageLength, 2u32).unwrap();
    dir.write_tag(Tag::BitsPerSample, &[8u16; 3][..]).unwrap();
    dir.write_tag(Tag::Compression, compression).unwrap();
    dir.write_tag(Tag::PhotometricInterpretation, photo)
        .unwrap();
    dir.write_tag(Tag::SamplesPerPixel, 3u16).unwrap();
    dir.write_tag(Tag::StripOffsets, offset).unwrap();
    dir.write_tag(Tag::StripByteCounts, payload.len() as u32)
        .unwrap();
    dir.finish().unwrap();
    data.into_inner()
}

#[test]
fn jpeg_ycbcr_and_lossless_webp_validate_inner_dimensions() {
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 100)
        .encode(&[255, 0, 0].repeat(4), 2, 2, ExtendedColorType::Rgb8)
        .unwrap();
    let image = decode(&embedded(7, 6, &jpeg), 0).unwrap().0;
    for pixel in image.rgba.as_chunks::<4>().0 {
        assert!(pixel[0] >= 250 && pixel[1] <= 5 && pixel[2] <= 5 && pixel[3] == 255);
    }
    for width in [2, 3] {
        let mut webp = Vec::new();
        WebPEncoder::new_lossless(&mut webp)
            .encode(
                &[50, 100, 150].repeat(width * 2),
                width as u32,
                2,
                ExtendedColorType::Rgb8,
            )
            .unwrap();
        let result = decode(&embedded(50001, 2, &webp), 0);
        if width == 2 {
            assert_eq!(result.unwrap().0.rgba, [50, 100, 150, 255].repeat(4));
        } else {
            assert_eq!(result, Err(ImageError::InvalidData));
        }
    }
}
