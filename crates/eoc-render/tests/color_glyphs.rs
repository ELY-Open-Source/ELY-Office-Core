//! Glyphs with colours of their own, as Word and PowerPoint draw emoji.
#[path = "../../eoc-text/tests/support/tables.rs"]
mod tables;

use eoc_render::color_glyph;
use eoc_text::EmojiColors;
use tables::colored;
use ttf_parser::{Face, GlyphId};

const LATIN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");

#[test]
fn layers_are_painted_over_each_other_in_the_colors_of_the_font() {
    let plain = Face::parse(LATIN, 0).unwrap();
    let glyph = |c| plain.glyph_index(c).unwrap().0;
    let (shown, back, front) = (glyph('a'), glyph('H'), glyph('I'));
    let data = colored(LATIN, shown, [back, front]);
    let face = Face::parse(&data, 0).unwrap();
    let em = 200.;
    let drawn = |colors| color_glyph(&face, GlyphId(shown), em, [0; 3], colors);
    let picture = drawn(EmojiColors::Shaded).unwrap();
    // This font has only the plain layers, so both ways of reading them give the same.
    let flat = drawn(EmojiColors::Flat).unwrap();
    assert_eq!(flat.pixmap, picture.pixmap);
    assert_eq!((flat.left, flat.top), (picture.left, picture.top));
    assert!(drawn(EmojiColors::None).is_none());

    // The picture is as large as the ink of both layers and lies where they do.
    let scale = em / f32::from(face.units_per_em());
    let ink = |glyph| face.glyph_bounding_box(GlyphId(glyph)).unwrap();
    let (low, high) = (ink(back), ink(front));
    let left = f32::from(low.x_min.min(high.x_min)) * scale;
    let top = f32::from(low.y_max.max(high.y_max)) * scale;
    assert!((picture.left as f32 - left).abs() <= 1., "{}", picture.left);
    assert!((picture.top as f32 - top).abs() <= 1., "{}", picture.top);

    let mut seen = [0; 3];
    for pixel in picture.pixmap.pixels() {
        let pixel = pixel.demultiply();
        match [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()] {
            [255, 0, 0, 255] => seen[0] += 1,
            [0, 0, 255, 128] => seen[1] += 1,
            // Half clear blue on opaque red.
            [126..=128, 0, 127..=129, 255] => seen[2] += 1,
            _ => {}
        }
    }
    assert!(seen[0] > 100 && seen[1] + seen[2] > 100, "{seen:?}");
    assert!(color_glyph(&face, GlyphId(back), em, [0; 3], EmojiColors::Shaded).is_none());
    assert!(color_glyph(&plain, GlyphId(shown), em, [0; 3], EmojiColors::Shaded).is_none());
}
