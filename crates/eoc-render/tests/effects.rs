//! Profiles of effects, read from pictures of PowerPoint 16.0.20625.
use std::num::NonZeroU64;

use eoc_model::{
    Document, Drawing, DrawingStyle, Effects, Fill, Glow, InnerShadow, Model, Reflection, Shape,
};
use eoc_render::{DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout, Viewport};

const WIDTH: u32 = 440;
const HEIGHT: u32 = 760;
const GREEN: [u8; 4] = [0, 176, 80, 255];
const HALF: [u8; 4] = [0, 176, 80, 128];
const BLUE: [u8; 4] = [0, 0, 255, 255];
/// 10 pt at four pixels for each point, the size of the pictures.
const LONG: u64 = 40 * PX as u64;
/// Left, top, right and bottom of the body.
const BODY: [u32; 4] = [60, 60, 380, 460];

/// The colors of a slide with one rectangle on white paper.
fn paint(rgba: [u8; 4], effects: Effects) -> impl Fn(u32, u32) -> [u8; 3] {
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    let [left, top, right, bottom] = BODY.map(i64::from);
    let drawing = Drawing {
        left_emu: left * PX,
        top_emu: top * PX,
        width_emu: ((right - left) * PX) as u64,
        height_emu: ((bottom - top) * PX) as u64,
        shape: Shape::Rectangle,
    };
    let id = model.insert_on_slide(page, drawing).unwrap();
    let style = DrawingStyle {
        fill: Some(Fill::Solid(rgba)),
        effects,
        ..DrawingStyle::default()
    };
    model.set_drawing_style(id, style).unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let side = |pixels: u32| NonZeroU64::new(u64::from(pixels) * PX as u64).unwrap();
    let layout = Layout {
        content_width_emu: side(WIDTH),
        content_height_emu: side(HEIGHT),
    };
    let view = Viewport::new(WIDTH, HEIGHT, 1., 1.).unwrap();
    let draw = Draw::Drawing {
        id,
        angle: 0,
        rgba: [255; 4],
    };
    let list = DisplayList::new(&snapshot, 0, layout, view, &[draw]).unwrap();
    let whole = DeviceRect {
        x: 0,
        y: 0,
        width: WIDTH,
        height: HEIGHT,
    };
    let tile = list.paint(whole, 1 << 24).unwrap();
    move |x, y| {
        let at = y as usize * tile.stride() + x as usize * 4;
        let [r, g, b, a] = tile.pixels()[at..at + 4].try_into().unwrap();
        [r, g, b].map(|channel: u8| channel + (255 - a))
    }
}

fn near(drawn: impl Iterator<Item = [u8; 3]>, wanted: &[[u8; 3]]) {
    for (step, (drawn, wanted)) in drawn.zip(wanted).enumerate() {
        let close = (drawn.iter().zip(wanted)).all(|(a, b)| a.abs_diff(*b) <= 4);
        assert!(close, "{step}: {drawn:?} {wanted:?}");
    }
}

#[test]
fn a_soft_edge_fades_a_clear_body_by_its_form() {
    let at = paint(
        HALF,
        Effects {
            soft_edge_emu: LONG,
            ..Effects::default()
        },
    );
    let wanted = [
        [254, 255, 254],
        [251, 254, 252],
        [246, 252, 249],
        [235, 249, 241],
        [218, 243, 229],
        [197, 237, 215],
        [174, 230, 199],
        [155, 224, 186],
        [141, 219, 176],
        [133, 217, 171],
        [129, 215, 168],
        [128, 215, 167],
        [127, 215, 167],
    ];
    near((0..13).map(|step| at(BODY[0] + 3 + 6 * step, 260)), &wanted);
}

#[test]
fn a_glow_is_as_wide_as_in_powerpoint_around_sharp_clear_and_softened_bodies() {
    let glow = Some(Glow {
        radius_emu: LONG,
        rgba: BLUE,
    });
    let only = Effects {
        glow,
        ..Effects::default()
    };
    let outside = [
        [3, 3, 255],
        [26, 26, 255],
        [90, 90, 255],
        [179, 179, 255],
        [236, 236, 255],
        [253, 253, 255],
        [255, 255, 255],
    ];
    for rgba in [GREEN, HALF] {
        let at = paint(rgba, only);
        near((0..7).map(|step| at(BODY[0] - 4 - 6 * step, 260)), &outside);
    }
    let at = paint([0, 176, 80, 0], only);
    assert_eq!(at(BODY[0] - 3, 260), [255; 3]);

    let soft = Effects {
        soft_edge_emu: LONG,
        ..only
    };
    let at = paint(HALF, soft);
    let wanted = [
        [229, 229, 255],
        [165, 165, 255],
        [76, 76, 255],
        [19, 19, 255],
        [2, 2, 255],
        [0, 1, 254],
        [0, 3, 252],
        [0, 6, 249],
        [0, 14, 241],
        [0, 25, 229],
        [0, 40, 215],
        [0, 56, 199],
        [0, 69, 186],
        [0, 78, 176],
    ];
    near(
        (0..14).map(|step| at(BODY[0] - 27 + 6 * step, 260)),
        &wanted,
    );
}

#[test]
fn an_inner_shadow_lies_on_a_clear_fill_and_makes_it_denser() {
    // 15 pt at 45 degrees with a blur of 10 pt.
    let side = (60. * std::f64::consts::FRAC_1_SQRT_2 * PX as f64) as i64;
    let at = paint(
        HALF,
        Effects {
            inner_shadow: Some(InnerShadow {
                offset_emu: [side, side],
                blur_emu: LONG,
                rgba: [0, 0, 0, 255],
            }),
            ..Effects::default()
        },
    );
    let wanted = [
        [63, 107, 83],
        [64, 108, 84],
        [64, 109, 84],
        [65, 110, 86],
        [68, 115, 89],
        [72, 121, 94],
        [77, 130, 101],
        [83, 140, 109],
        [88, 148, 115],
    ];
    near((0..9).map(|step| at(200, BODY[3] - 4 - 6 * step)), &wanted);
    assert_eq!(at(200, BODY[3]), [255; 3]);
}

#[test]
fn a_reflection_starts_at_the_lower_edge_and_fades_over_the_height() {
    let at = paint(
        GREEN,
        Effects {
            reflection: Some(Reflection {
                distance_emu: 0,
                blur_emu: 0,
                places: [0, 55_500],
                strengths: [50_000, 300],
            }),
            ..Effects::default()
        },
    );
    let wanted = [
        [134, 218, 172],
        [146, 221, 180],
        [156, 224, 187],
        [168, 228, 195],
        [179, 231, 203],
        [191, 235, 211],
        [202, 239, 219],
        [213, 242, 226],
        [225, 246, 234],
        [237, 249, 243],
        [249, 253, 251],
        [255, 255, 255],
    ];
    near(
        (0..12).map(|step| at(200, BODY[3] + 10 + 20 * step)),
        &wanted,
    );
    assert_eq!(at(200, BODY[3] - 1), [0, 176, 80]);
}
