use super::super::decode_image;
use super::*;

const CLEAR: [u8; 4] = [0; 4];
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255; 4];
const NULL_PEN: u32 = 0x8000_0008;

fn pixel(page: &ImagePage, x: u32, y: u32) -> [u8; 4] {
    page.rgba.as_chunks::<4>().0[(y * page.width + x) as usize]
}

fn put(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn emr(kind: u32, fields: &[u32]) -> Vec<u8> {
    let mut bytes = kind.to_le_bytes().to_vec();
    bytes.extend((8 + 4 * fields.len() as u32).to_le_bytes());
    bytes.extend(fields.iter().flat_map(|n| n.to_le_bytes()));
    bytes
}

fn emf(records: &[Vec<u8>]) -> Vec<u8> {
    let mut out = emr(
        1,
        &[
            0,
            0,
            15,
            11,
            0,
            0,
            422,
            317,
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
    for r in records {
        out.extend(r);
    }
    out.extend(emr(14, &[0, 16, 20]));
    let len = out.len() as u32;
    put(&mut out, 48, len);
    out
}

fn meta(kind: u16, fields: &[u16]) -> Vec<u8> {
    let mut bytes = (3 + fields.len() as u32).to_le_bytes().to_vec();
    bytes.extend(kind.to_le_bytes());
    bytes.extend(fields.iter().flat_map(|n| n.to_le_bytes()));
    bytes
}

fn wmf(records: &[Vec<u8>]) -> Vec<u8> {
    let largest = records
        .iter()
        .map(|r| r.len() as u32 / 2)
        .max()
        .unwrap_or(3);
    let mut out = vec![1, 0, 9, 0, 0, 3, 0, 0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0];
    for r in records {
        out.extend(r);
    }
    out.extend(meta(0, &[]));
    let len = out.len() as u32 / 2;
    put(&mut out, 6, len);
    put(&mut out, 12, largest);
    out
}

fn placed(records: &[Vec<u8>]) -> Vec<u8> {
    let header: [u16; 10] = [0xcdd7, 0x9ac6, 0, 10, 20, 42, 44, 192, 0, 0];
    let checksum = header.iter().fold(0, |a, b| a ^ b);
    let mut bytes: Vec<_> = header.into_iter().flat_map(u16::to_le_bytes).collect();
    bytes.extend(checksum.to_le_bytes());
    bytes.extend(wmf(records));
    bytes
}

#[test]
fn enhanced_bounds_and_colorref_use_inclusive_pixels_and_rgb_order() {
    let mut data = emf(&[
        emr(39, &[1, 0, 0x0080ff, 0]),
        emr(37, &[1]),
        emr(37, &[NULL_PEN]),
        emr(43, &[12, 21, 20, 31]),
        emr(40, &[1]),
        emr(42, &[18, 22, 26, 30]),
        emr(15, &[25, 31, 0xff0000]),
    ]);
    for (i, v) in [10, 20, 25, 31].into_iter().enumerate() {
        put(&mut data, 8 + 4 * i, v);
    }
    let image = decode_image(&data, 0).unwrap();
    assert_eq!(image.format, ImageFormat::Emf);
    let page = image.page;
    assert_eq!((page.width, page.height), (16, 12));
    assert_eq!(pixel(&page, 0, 0), CLEAR);
    assert_eq!(pixel(&page, 3, 2), [255, 128, 0, 255]);
    assert_eq!(pixel(&page, 12, 6), WHITE);
    assert_eq!(pixel(&page, 15, 11), BLUE);
    assert!(
        page.rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[0] == 255 && (1..255).contains(&p[3]))
    );
}

#[test]
fn world_window_viewport_clip_and_restore_apply_in_device_order() {
    let f = f32::to_bits;
    let data = emf(&[
        emr(37, &[NULL_PEN]),
        emr(33, &[]),
        emr(30, &[6, 2, 10, 8]),
        emr(17, &[8]),
        emr(9, &[8, 6]),
        emr(11, &[16, 12]),
        emr(10, &[1, 1]),
        emr(12, &[2, 2]),
        emr(35, &[f(1.0), 0, 0, f(1.0), f(2.0), f(1.0)]),
        emr(43, &[0, 0, 4, 2]),
        emr(34, &[u32::MAX]),
        emr(15, &[0, 0, 255]),
    ]);
    let page = decode(&data, ImageFormat::Emf).unwrap();
    assert_eq!(pixel(&page, 5, 4), CLEAR);
    assert_eq!(pixel(&page, 6, 4), WHITE);
    assert_eq!(pixel(&page, 9, 5), WHITE);
    assert_eq!(pixel(&page, 10, 5), CLEAR);
    assert_eq!(pixel(&page, 7, 6), CLEAR);
    assert_eq!(pixel(&page, 0, 0), RED);
}

#[test]
fn bezier_path_with_short_line_segments_masks_the_next_rectangle() {
    let data = emf(&[
        emr(37, &[NULL_PEN]),
        emr(59, &[]),
        emr(27, &[2, 2]),
        emr(5, &[2, 2, 14, 10, 3, 6, 2, 10, 2, 14, 2]),
        emr(89, &[2, 2, 14, 10, 2, 0x000a_000e, 0x000a_0002]),
        emr(61, &[]),
        emr(60, &[]),
        emr(67, &[5]),
        emr(43, &[0, 0, 16, 12]),
    ]);
    let page = decode(&data, ImageFormat::Emf).unwrap();
    assert_eq!(pixel(&page, 1, 5), CLEAR);
    assert_eq!(pixel(&page, 2, 2), WHITE);
    assert_eq!(pixel(&page, 13, 9), WHITE);
    assert_eq!(pixel(&page, 6, 10), CLEAR);
}

#[test]
fn poly_polygon_obeys_fill_rule_and_extended_pen_strokes_lines() {
    let shape = emr(
        8,
        &[
            1, 1, 15, 11, 2, 8, 4, 4, 1, 1, 15, 1, 15, 11, 1, 11, 4, 4, 12, 4, 12, 8, 4, 8,
        ],
    );
    for (rule, expected) in [(1, CLEAR), (2, WHITE)] {
        let data = emf(&[
            emr(37, &[NULL_PEN]),
            emr(19, &[rule]),
            shape.clone(),
            emr(95, &[1, 0, 0, 0, 0, 0x12200, 2, 0, 0xff00, 0, 0]),
            emr(37, &[1]),
            emr(
                87,
                &[1, 1, 15, 11, 3, 0x0002_0002, 0x0002_000d, 0x000a_000d],
            ),
        ]);
        let page = decode(&data, ImageFormat::Emf).unwrap();
        assert_eq!(pixel(&page, 7, 6), expected);
        assert_eq!(pixel(&page, 6, 2), GREEN);
        assert_eq!(pixel(&page, 13, 5), GREEN);
    }
}

#[test]
fn placeable_origin_inches_and_recycled_handles_control_the_pixels() {
    let data = placed(&[
        meta(0x02fa, &[5, 0, 0, 0, 0]),
        meta(0x012d, &[0]),
        meta(0x02fc, &[0, 255, 0, 0]),
        meta(0x012d, &[1]),
        meta(0x041b, &[40, 26, 24, 14]),
        meta(0x01f0, &[1]),
        meta(0x02fc, &[0, 0, 255, 0]),
        meta(0x041b, &[44, 42, 40, 34]),
        meta(0x012d, &[1]),
        meta(0x0418, &[40, 42, 24, 26]),
    ]);
    let image = decode_image(&data, 0).unwrap();
    assert_eq!(image.format, ImageFormat::Wmf);
    assert_eq!((image.page.width, image.page.height), (16, 12));
    assert_eq!(pixel(&image.page, 1, 1), CLEAR);
    assert_eq!(pixel(&image.page, 4, 4), RED);
    assert_eq!(pixel(&image.page, 12, 6), BLUE);
    assert_eq!(pixel(&image.page, 14, 11), WHITE);
}

#[test]
fn standard_wmf_preserves_point_order_and_reverses_negative_extents() {
    let data = wmf(&[
        meta(0x0103, &[8]),
        meta(0x020b, &[0, 16]),
        meta(0x020c, &[12, (-16i16) as u16]),
        meta(0x020e, &[12, 16]),
        meta(0x02fa, &[0, 2, 0, 255, 0]),
        meta(0x012d, &[0]),
        meta(0x0214, &[2, 2]),
        meta(0x0213, &[2, 14]),
        meta(0x0325, &[3, 3, 5, 3, 9, 7, 9]),
        meta(0x041f, &[0xff00, 0, 5, 14]),
    ]);
    let page = decode(&data, ImageFormat::Wmf).unwrap();
    assert_eq!((page.width, page.height), (16, 12));
    assert_eq!(pixel(&page, 6, 2), RED);
    assert_eq!(pixel(&page, 13, 7), RED);
    assert_eq!(pixel(&page, 2, 5), GREEN);
    assert_eq!(pixel(&page, 4, 8), CLEAR);
}

fn dib(top_down: bool) -> Vec<u8> {
    let height = if top_down { (-2i32) as u32 } else { 2 };
    let info = [40u32, 2, height, (24 << 16) | 1, 0, 16, 0, 0, 0, 0];
    let mut data: Vec<u8> = info.into_iter().flat_map(u32::to_le_bytes).collect();
    data.extend([255, 0, 0, 255, 255, 255, 0, 0]);
    data.extend([0, 0, 255, 0, 255, 0, 0, 0]);
    data
}

fn stretch() -> Vec<u8> {
    let mut r = emr(
        81,
        &[
            0,
            0,
            15,
            11,
            10,
            1,
            0,
            0,
            2,
            2,
            80,
            40,
            120,
            16,
            0,
            0x00cc_0020,
            (-8i32) as u32,
            8,
        ],
    );
    r.extend(dib(false));
    put(&mut r, 4, 136);
    r
}

#[test]
fn dibs_use_row_padding_scan_direction_and_mirrored_destination() {
    let page = decode(&emf(&[stretch()]), ImageFormat::Emf).unwrap();
    assert_eq!(pixel(&page, 3, 2), GREEN);
    assert_eq!(pixel(&page, 8, 2), RED);
    assert_eq!(pixel(&page, 3, 8), WHITE);
    assert_eq!(pixel(&page, 8, 8), BLUE);
    assert_eq!(pixel(&page, 10, 8), CLEAR);
    let mut record = meta(0x0f43, &[0x20, 0xcc, 0, 2, 2, 0, 0, 8, 8, 1, 2]);
    record.extend(dib(true));
    put(&mut record, 0, 42);
    let page = decode(&wmf(&[meta(0x020c, &[12, 16]), record]), ImageFormat::Wmf).unwrap();
    assert_eq!(pixel(&page, 3, 2), BLUE);
    assert_eq!(pixel(&page, 8, 2), WHITE);
    assert_eq!(pixel(&page, 3, 8), RED);
    assert_eq!(pixel(&page, 8, 8), GREEN);
}

#[test]
fn invalid_bitmap_offsets_palette_and_dimensions_do_not_read_outside_a_record() {
    for (at, value) in [
        (48, 76),
        (56, 116),
        (56, 124),
        (60, 8),
        (84, 0),
        (92, 0),
        (112, 1),
    ] {
        let mut r = stretch();
        put(&mut r, at, value);
        assert!(decode(&emf(&[r]), ImageFormat::Emf).is_err());
    }
    let mut r = stretch();
    put(&mut r, 84, u32::MAX / 2);
    assert_eq!(decode(&emf(&[r]), ImageFormat::Emf), Err(ResourceLimit));
}

#[test]
fn invalid_records_and_incomplete_streams_never_return_partial_images() {
    let emf_bytes = emf(&[emr(43, &[0, 0, 5, 5])]);
    let wmf_bytes = placed(&[meta(0x041b, &[32, 28, 22, 12])]);
    for (data, format) in [
        (&emf_bytes, ImageFormat::Emf),
        (&wmf_bytes, ImageFormat::Wmf),
    ] {
        for len in 0..data.len() {
            assert!(decode(&data[..len], format).is_err());
        }
    }
    for (at, value) in [(4, 84), (52, 4), (92, 0), (92, 23), (92, 28), (128, 19)] {
        let mut data = emf_bytes.clone();
        put(&mut data, at, value);
        assert_eq!(decode(&data, ImageFormat::Emf), Err(InvalidData));
    }
    for at in [14, 20, 24, 28, 34, 40, 54] {
        let mut data = wmf_bytes.clone();
        data[at] ^= 1;
        assert!(decode(&data, ImageFormat::Wmf).is_err());
    }
}

#[test]
fn world_transforms_must_be_finite_and_invertible() {
    let frame = |matrix: [f32; 6]| {
        decode(
            &emf(&[emr(35, &matrix.map(f32::to_bits))]),
            ImageFormat::Emf,
        )
    };
    assert_eq!(frame([f32::NAN, 0.0, 0.0, 1.0, 0.0, 0.0]), Err(InvalidData));
    assert_eq!(frame([0.0; 6]), Err(InvalidData));
    assert_eq!(frame([1.0, 2.0, 2.0, 4.0, 1.0, 2.0]), Err(InvalidData));
}

#[test]
fn stack_handles_and_point_counts_are_bounded() {
    for r in [
        emr(34, &[u32::MAX]),
        emr(37, &[1]),
        emr(40, &[3]),
        emr(39, &[4, 0, 0, 0]),
        emr(32, &[1, 0, 1, 1]),
        emr(4, &[0, 0, 0, 0, u32::MAX]),
        emr(59, &[]),
        emr(62, &[0, 0, 0, 0]),
    ] {
        let kind = Record(&r).u32(0).unwrap();
        assert_eq!(
            decode(&emf(&[r]), ImageFormat::Emf),
            Err(InvalidData),
            "{kind}"
        );
    }
    let saves = vec![emr(33, &[]); 257];
    assert_eq!(decode(&emf(&saves), ImageFormat::Emf), Err(ResourceLimit));
    let mut huge = emf(&[]);
    put(&mut huge, 16, 100_000_000);
    assert_eq!(decode(&huge, ImageFormat::Emf), Err(ResourceLimit));
}

#[test]
fn drawing_extensions_and_external_content_fail_closed() {
    for kind in [105, 106, 110, 112, 113, 121] {
        let data = emf(&[emr(43, &[0, 0, 8, 8]), emr(kind, &[0; 8])]);
        assert_eq!(decode_image(&data, 0), Err(ImageError::ExternalContent));
    }
    let data = placed(&[meta(0x0626, &[0x25, 0])]);
    assert_eq!(decode_image(&data, 0), Err(ImageError::ExternalContent));
    for r in [emr(84, &[0; 17]), emr(70, &[4, 0x2b46_4d45]), emr(20, &[7])] {
        assert_eq!(decode_image(&emf(&[r]), 0), Err(Unsupported));
    }
}
