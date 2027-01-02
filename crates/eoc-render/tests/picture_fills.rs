//! Picture fills, read from picture files and from the window of PowerPoint 16.0.20625.
use std::num::NonZeroU64;

use eoc_model::{
    Document, Drawing, DrawingStyle, EMU_PER_PT, Fill, Model, PictureCover,
    PictureCover::Stretched, PictureFill, PictureTiles, Shape,
};
use eoc_render::{DeviceRect, DisplayList, Draw, Layout, Medium, Viewport, picture_data};
use eoc_text::Fonts;

/// 60 by 40 pixels: red grows across, green down, and blue lies along the upper and left edge.
fn picture() -> Vec<u8> {
    let mut bytes = b"BM\0\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0".to_vec();
    bytes.extend(60u32.to_le_bytes());
    bytes.extend(40u32.to_le_bytes());
    bytes.extend([1, 0, 24, 0]);
    bytes.extend([0; 24]);
    for y in (0..40u32).rev() {
        for x in 0..60u32 {
            let blue = if x < 4 || y < 4 { 255 } else { 0 };
            bytes.extend([blue, (255 * y / 39) as u8, (255 * x / 59) as u8]);
        }
    }
    let size = bytes.len() as u32;
    bytes[2..6].copy_from_slice(&size.to_le_bytes());
    bytes
}

fn tiles(
    size_emu: [u64; 2],
    offset_emu: [i64; 2],
    anchor: [u8; 2],
    mirrored: [bool; 2],
) -> PictureCover {
    PictureCover::Tiled(PictureTiles {
        size_emu,
        offset_emu,
        anchor,
        mirrored,
    })
}

struct Case {
    name: &'static str,
    ellipse: bool,
    turn: i32,
    upright: bool,
    crop: [i32; 4],
    cover: PictureCover,
    row: u32,
    /// Every 79th pixel from 530 on. In a turned shape those that lie away from edges.
    wanted: &'static [(usize, [u8; 3])],
    /// The same in the window, with two pixels for each point, in half the row.
    shown: &'static [(usize, [u8; 3])],
}

/// One row of a slide of 480 by 360 points with a shape of 240 by 160 at 120 and 80.
fn row(case: &Case, medium: Medium) -> Vec<[u8; 3]> {
    let file = medium == Medium::PictureFile;
    let (pixels, line) = if file {
        (4, case.row)
    } else {
        (2, case.row / 2)
    };
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let drawing = Drawing {
        left_emu: 120 * EMU_PER_PT,
        top_emu: 80 * EMU_PER_PT,
        width_emu: 240 * EMU_PER_PT as u64,
        height_emu: 160 * EMU_PER_PT as u64,
        shape: if case.ellipse {
            Shape::Ellipse
        } else {
            Shape::Rectangle
        },
    };
    let id = model.insert_on_slide(page, drawing).unwrap();
    let fill = PictureFill {
        data: picture_data(picture().into()).unwrap(),
        crop: case.crop,
        alpha: 255,
        upright: case.upright,
        cover: case.cover,
    };
    let style = DrawingStyle {
        fill: Some(Fill::Picture(fill.into())),
        angle: case.turn * 60_000,
        ..DrawingStyle::default()
    };
    model.set_drawing_style(id, style).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let side = |points: i64| NonZeroU64::new((points * EMU_PER_PT) as u64).unwrap();
    let layout = Layout {
        content_width_emu: side(480),
        content_height_emu: side(360),
    };
    let view = Viewport::new(480 * pixels, 360 * pixels, 0.75 * f64::from(pixels), 1.).unwrap();
    let draw = Draw::Drawing {
        id,
        angle: 0,
        rgba: [255; 4],
    };
    let mut fonts = Fonts::default();
    let list =
        DisplayList::drawn_for(medium, &snapshot, 0, layout, view, &[draw], &mut fonts).unwrap();
    let area = DeviceRect {
        x: 0,
        y: line,
        width: 480 * pixels,
        height: 1,
    };
    let tile = list.paint(area, 1 << 24).unwrap();
    let pixels = tile.pixels().as_chunks::<4>().0;
    let on_white = |&[r, g, b, a]: &[u8; 4]| [r, g, b].map(|channel| channel + (255 - a));
    pixels.iter().map(on_white).collect()
}

#[test]
fn stretched_and_tiled_pictures_lie_as_in_powerpoint() {
    let cases = [
        Case {
            name: "an ellipse",
            ellipse: true,
            turn: 0,
            upright: false,
            crop: [0; 4],
            cover: Stretched([0; 4]),
            row: 640,
            shown: &[
                (265, [11, 127, 255]),
                (304, [32, 127, 0]),
                (343, [53, 127, 0]),
                (382, [74, 127, 0]),
                (421, [96, 127, 0]),
                (460, [116, 127, 0]),
                (499, [138, 127, 0]),
                (538, [158, 127, 0]),
                (577, [180, 127, 0]),
                (616, [201, 127, 0]),
                (655, [222, 127, 0]),
                (694, [243, 127, 0]),
            ],
            wanted: &[
                (530, [11, 127, 255]),
                (609, [32, 127, 0]),
                (688, [54, 127, 0]),
                (767, [75, 127, 0]),
                (846, [97, 127, 0]),
                (925, [118, 127, 0]),
                (1004, [139, 127, 0]),
                (1083, [160, 127, 0]),
                (1162, [182, 127, 0]),
                (1241, [203, 127, 0]),
                (1320, [224, 127, 0]),
                (1399, [246, 127, 0]),
            ],
        },
        Case {
            name: "upright in a turned shape",
            ellipse: false,
            turn: 30,
            upright: true,
            crop: [0; 4],
            cover: Stretched([0; 4]),
            row: 650,
            shown: &[
                (265, [31, 129, 0]),
                (304, [48, 129, 0]),
                (343, [65, 129, 0]),
                (382, [83, 129, 0]),
                (421, [101, 129, 0]),
                (460, [118, 129, 0]),
                (499, [136, 129, 0]),
                (538, [153, 129, 0]),
                (577, [171, 129, 0]),
                (616, [189, 129, 0]),
                (655, [206, 129, 0]),
                (694, [223, 129, 0]),
            ],
            wanted: &[
                (530, [31, 130, 0]),
                (609, [48, 130, 0]),
                (688, [66, 130, 0]),
                (767, [84, 130, 0]),
                (846, [101, 130, 0]),
                (925, [120, 130, 0]),
                (1004, [137, 130, 0]),
                (1083, [155, 130, 0]),
                (1162, [172, 130, 0]),
                (1241, [191, 130, 0]),
                (1320, [208, 130, 0]),
                (1399, [226, 130, 0]),
            ],
        },
        Case {
            name: "a picture with a clear margin",
            ellipse: false,
            turn: 0,
            upright: false,
            crop: [0; 4],
            cover: Stretched([10_000, 20_000, 30_000, -15_000]),
            row: 800,
            shown: &[
                (265, [255, 255, 255]),
                (304, [12, 148, 255]),
                (343, [47, 148, 0]),
                (382, [83, 148, 0]),
                (421, [117, 148, 0]),
                (460, [153, 148, 0]),
                (499, [188, 148, 0]),
                (538, [223, 148, 0]),
                (577, [255, 255, 255]),
                (616, [255, 255, 255]),
                (655, [255, 255, 255]),
                (694, [255, 255, 255]),
            ],
            wanted: &[
                (530, [255, 255, 255]),
                (609, [12, 148, 240]),
                (688, [48, 148, 0]),
                (767, [84, 148, 0]),
                (846, [119, 148, 0]),
                (925, [155, 148, 0]),
                (1004, [191, 148, 0]),
                (1083, [226, 148, 0]),
                (1162, [255, 255, 255]),
                (1241, [255, 255, 255]),
                (1320, [255, 255, 255]),
                (1399, [255, 255, 255]),
            ],
        },
        Case {
            name: "tiles",
            ellipse: true,
            turn: 0,
            upright: false,
            crop: [0; 4],
            cover: tiles([571_500, 381_000], [0; 2], [0; 2], [false; 2]),
            row: 500,
            shown: &[
                (265, [71, 129, 0]),
                (304, [183, 129, 0]),
                (343, [36, 129, 0]),
                (382, [148, 129, 0]),
                (421, [0, 129, 255]),
                (460, [114, 129, 0]),
                (499, [226, 129, 0]),
                (538, [80, 129, 0]),
                (577, [192, 129, 0]),
                (616, [45, 129, 0]),
                (655, [157, 129, 0]),
                (694, [10, 129, 255]),
            ],
            wanted: &[
                (530, [70, 128, 0]),
                (609, [184, 128, 0]),
                (688, [38, 128, 0]),
                (767, [152, 128, 0]),
                (846, [7, 128, 255]),
                (925, [121, 128, 0]),
                (1004, [234, 128, 0]),
                (1083, [89, 128, 0]),
                (1162, [203, 128, 0]),
                (1241, [57, 128, 0]),
                (1320, [171, 128, 0]),
                (1399, [255, 255, 255]),
            ],
        },
        Case {
            name: "moved tiles",
            ellipse: false,
            turn: 0,
            upright: false,
            crop: [0; 4],
            cover: tiles([571_500, 381_000], [254_000, -127_000], [0; 2], [false; 2]),
            row: 700,
            shown: &[
                (265, [215, 129, 0]),
                (304, [68, 129, 0]),
                (343, [180, 129, 0]),
                (382, [33, 129, 0]),
                (421, [145, 129, 0]),
                (460, [31, 129, 224]),
                (499, [111, 129, 0]),
                (538, [223, 129, 0]),
                (577, [76, 129, 0]),
                (616, [189, 129, 0]),
                (655, [42, 129, 0]),
                (694, [154, 129, 0]),
            ],
            wanted: &[
                (530, [214, 128, 0]),
                (609, [69, 128, 0]),
                (688, [182, 128, 0]),
                (767, [37, 128, 0]),
                (846, [151, 128, 0]),
                (925, [5, 128, 255]),
                (1004, [119, 128, 0]),
                (1083, [233, 128, 0]),
                (1162, [87, 128, 0]),
                (1241, [201, 128, 0]),
                (1320, [56, 128, 0]),
                (1399, [169, 128, 0]),
            ],
        },
        Case {
            name: "stretched tiles",
            ellipse: false,
            turn: 0,
            upright: false,
            crop: [0; 4],
            cover: tiles([285_750, 571_500], [0; 2], [0; 2], [false; 2]),
            row: 420,
            shown: &[
                (265, [144, 143, 0]),
                (304, [110, 143, 0]),
                (343, [75, 143, 0]),
                (382, [40, 143, 0]),
                (421, [5, 143, 255]),
                (460, [231, 143, 0]),
                (499, [196, 143, 0]),
                (538, [161, 143, 0]),
                (577, [127, 143, 0]),
                (616, [92, 143, 0]),
                (655, [58, 143, 0]),
                (694, [23, 143, 0]),
            ],
            wanted: &[
                (530, [143, 142, 0]),
                (609, [111, 142, 0]),
                (688, [79, 142, 0]),
                (767, [48, 142, 0]),
                (846, [16, 142, 43]),
                (925, [244, 142, 0]),
                (1004, [212, 142, 0]),
                (1083, [180, 142, 0]),
                (1162, [148, 142, 0]),
                (1241, [117, 142, 0]),
                (1320, [85, 142, 0]),
                (1399, [53, 142, 0]),
            ],
        },
        Case {
            name: "mirrored tiles",
            ellipse: false,
            turn: 0,
            upright: false,
            crop: [0; 4],
            cover: tiles([571_500, 381_000], [0; 2], [0; 2], [true; 2]),
            row: 610,
            shown: &[
                (265, [71, 107, 0]),
                (304, [183, 107, 0]),
                (343, [218, 107, 0]),
                (382, [105, 107, 0]),
                (421, [2, 107, 255]),
                (460, [114, 107, 0]),
                (499, [226, 107, 0]),
                (538, [174, 107, 0]),
                (577, [62, 107, 0]),
                (616, [45, 107, 0]),
                (655, [157, 107, 0]),
                (694, [244, 107, 0]),
            ],
            wanted: &[
                (530, [70, 106, 0]),
                (609, [184, 106, 0]),
                (688, [216, 106, 0]),
                (767, [102, 106, 0]),
                (846, [7, 106, 255]),
                (925, [121, 106, 0]),
                (1004, [234, 106, 0]),
                (1083, [165, 106, 0]),
                (1162, [51, 106, 0]),
                (1241, [57, 106, 0]),
                (1320, [171, 106, 0]),
                (1399, [229, 106, 0]),
            ],
        },
        Case {
            name: "centered tiles",
            ellipse: false,
            turn: 0,
            upright: false,
            crop: [0; 4],
            cover: tiles([571_500, 381_000], [0; 2], [1; 2], [false; 2]),
            row: 555,
            shown: &[
                (265, [27, 203, 0]),
                (304, [140, 203, 0]),
                (343, [255, 203, 0]),
                (382, [105, 203, 0]),
                (421, [218, 203, 0]),
                (460, [71, 203, 0]),
                (499, [183, 203, 0]),
                (538, [36, 203, 0]),
                (577, [148, 203, 0]),
                (616, [0, 203, 255]),
                (655, [114, 203, 0]),
                (694, [226, 203, 0]),
            ],
            wanted: &[
                (530, [27, 204, 0]),
                (609, [141, 204, 0]),
                (688, [255, 204, 0]),
                (767, [109, 204, 0]),
                (846, [223, 204, 0]),
                (925, [77, 204, 0]),
                (1004, [191, 204, 0]),
                (1083, [46, 204, 0]),
                (1162, [159, 204, 0]),
                (1241, [14, 204, 171]),
                (1320, [128, 204, 0]),
                (1399, [242, 204, 0]),
            ],
        },
        Case {
            name: "turned tiles",
            ellipse: false,
            turn: 30,
            upright: false,
            crop: [0; 4],
            cover: tiles([571_500, 381_000], [0; 2], [0; 2], [false; 2]),
            row: 609,
            shown: &[
                (265, [131, 56, 0]),
                (304, [229, 233, 0]),
                (343, [67, 148, 0]),
                (382, [164, 63, 0]),
                (460, [99, 154, 0]),
                (499, [196, 69, 0]),
                (577, [131, 161, 0]),
                (616, [230, 76, 0]),
                (694, [165, 168, 0]),
            ],
            wanted: &[
                (530, [131, 58, 0]),
                (609, [230, 233, 0]),
                (688, [69, 147, 0]),
                (767, [167, 61, 0]),
                (846, [7, 237, 255]),
                (925, [105, 151, 0]),
                (1004, [204, 65, 0]),
                (1083, [43, 240, 0]),
                (1162, [141, 154, 0]),
                (1241, [240, 68, 0]),
                (1320, [79, 243, 0]),
                (1399, [178, 157, 0]),
            ],
        },
        Case {
            name: "upright tiles in a turned shape",
            ellipse: false,
            turn: 30,
            upright: true,
            crop: [0; 4],
            cover: tiles([571_500, 381_000], [0; 2], [0; 2], [false; 2]),
            row: 650,
            shown: &[
                (265, [208, 101, 0]),
                (304, [62, 101, 0]),
                (343, [174, 101, 0]),
                (382, [27, 101, 0]),
                (421, [140, 101, 0]),
                (499, [105, 101, 0]),
                (538, [218, 101, 0]),
                (577, [71, 101, 0]),
                (616, [183, 101, 0]),
                (655, [35, 101, 0]),
                (694, [148, 101, 0]),
            ],
            wanted: &[
                (530, [208, 100, 0]),
                (609, [62, 100, 0]),
                (688, [176, 100, 0]),
                (767, [31, 100, 0]),
                (846, [144, 100, 0]),
                (1004, [113, 100, 0]),
                (1083, [227, 100, 0]),
                (1162, [81, 100, 0]),
                (1241, [195, 100, 0]),
                (1320, [49, 100, 0]),
                (1399, [163, 100, 0]),
            ],
        },
        Case {
            name: "cut tiles",
            ellipse: false,
            turn: 0,
            upright: false,
            crop: [25_000, 0, 0, 20_000],
            cover: tiles([571_500, 381_000], [0; 2], [0; 2], [false; 2]),
            row: 777,
            shown: &[
                (265, [117, 166, 0]),
                (304, [202, 166, 0]),
                (343, [91, 166, 0]),
                (382, [176, 166, 0]),
                (421, [51, 166, 0]),
                (460, [150, 166, 0]),
                (499, [234, 166, 0]),
                (538, [124, 166, 0]),
                (577, [208, 166, 0]),
                (616, [98, 166, 0]),
                (655, [182, 166, 0]),
                (694, [72, 166, 0]),
            ],
            wanted: &[
                (530, [117, 167, 0]),
                (609, [202, 167, 0]),
                (688, [93, 167, 0]),
                (767, [178, 167, 0]),
                (846, [69, 167, 0]),
                (925, [154, 167, 0]),
                (1004, [240, 167, 0]),
                (1083, [130, 167, 0]),
                (1162, [216, 167, 0]),
                (1241, [107, 167, 0]),
                (1320, [192, 167, 0]),
                (1399, [83, 167, 0]),
            ],
        },
    ];
    for case in cases {
        for (medium, wanted) in [
            (Medium::PictureFile, case.wanted),
            (Medium::Window, case.shown),
        ] {
            let drawn = row(&case, medium);
            for &(x, wanted) in wanted {
                let close = drawn[x].iter().zip(wanted).all(|(a, b)| a.abs_diff(b) <= 4);
                let name = case.name;
                assert!(close, "{name} {medium:?} {x}: {:?} {wanted:?}", drawn[x]);
            }
        }
    }
}
