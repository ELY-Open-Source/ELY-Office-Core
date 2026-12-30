use std::ops::Range;

use eoc_doc::{PlacedPicture, WrapContext, WrapRect, place_picture, text_intervals};
use eoc_model::{
    AnchorAlign, Column, Crop, Drawing, EMU_PER_TWIP, HorizontalOrigin, ModelError, Page, Picture,
    PictureData, PictureLayout, Section, Shape, VerticalOrigin, WrapMode, WrapSide,
};

fn picture(x: i64, y: i64, width: u64, height: u64) -> Drawing {
    const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="21600" height="21600"><path d="M0 0H5400V16200H16200V0H21600V21600H0Z"/></svg>"#;
    Drawing {
        left_emu: x,
        top_emu: y,
        width_emu: width,
        height_emu: height,
        shape: Shape::Picture(Picture {
            data: PictureData::new(SVG.into(), 21600, 21600).unwrap(),
            crop: Crop::default(),
            alt_text: String::new(),
        }),
    }
}

fn context(section: &Section) -> WrapContext<'_> {
    WrapContext {
        style: None,
        section,
        physical: 1,
        column: 0,
        paragraph: 70..180,
        line: 90..120,
        character: 30..40,
        baseline: 110,
        cell: None,
    }
}

fn layout(wrap: WrapMode) -> PictureLayout {
    PictureLayout {
        wrap,
        ..PictureLayout::default()
    }
}

fn free(
    x: Range<i64>,
    y: Range<i64>,
    pictures: &[PlacedPicture],
) -> Result<Vec<(i64, i64)>, ModelError> {
    Ok(text_intervals(x, y, pictures)?
        .into_iter()
        .map(|r| (r.start, r.end))
        .collect())
}

#[test]
fn origins_resolve_against_mirrored_margins_columns_and_anchor_text() -> Result<(), ModelError> {
    const T: i64 = EMU_PER_TWIP;
    let section = Section {
        page: Page {
            width: 660,
            height: 800,
            top: 60,
            bottom: 140,
            left: 50,
            right: 90,
            gutter: 20,
            mirror: true,
            ..Page::default()
        },
        columns: vec![
            Column {
                width: 200,
                gap_after: 40,
            },
            Column {
                width: 260,
                gap_after: 0,
            },
        ],
        ..Section::default()
    };
    let mut anchor = WrapContext {
        column: 1,
        paragraph: 130 * T..290 * T,
        line: 152 * T..202 * T,
        baseline: 190 * T,
        character: 340 * T..360 * T,
        ..context(&section)
    };
    let mut drawing = picture(-5 * T, 12 * T, (60 * T) as u64, (40 * T) as u64);
    for (horizontal, left) in [
        (HorizontalOrigin::Page, -5),
        (HorizontalOrigin::Margin, 65),
        (HorizontalOrigin::Column, 305),
        (HorizontalOrigin::Character, 335),
    ] {
        for (vertical, top) in [
            (VerticalOrigin::Page, 12),
            (VerticalOrigin::Margin, 72),
            (VerticalOrigin::Paragraph, 142),
            (VerticalOrigin::Line, 164),
        ] {
            let settings = PictureLayout {
                horizontal,
                vertical,
                locked: true,
                ..layout(WrapMode::Square)
            };
            let placed = place_picture(&drawing, &settings, &anchor, &[])?;
            assert_eq!(placed.bounds.left, left * T);
            assert_eq!(placed.bounds.top, top * T);
        }
    }
    drawing.left_emu = 0;
    drawing.top_emu = 0;
    for (physical, align, x, y) in [
        (1, AnchorAlign::Inside, 70, 60),
        (2, AnchorAlign::Inside, 530, 620),
        (1, AnchorAlign::Outside, 510, 620),
        (2, AnchorAlign::Outside, 90, 60),
        (1, AnchorAlign::Center, 290, 340),
        (2, AnchorAlign::Start, 90, 60),
        (2, AnchorAlign::End, 530, 620),
    ] {
        anchor.physical = physical;
        let settings = PictureLayout {
            horizontal: HorizontalOrigin::Margin,
            vertical: VerticalOrigin::Margin,
            align_x: Some(align),
            align_y: Some(align),
            ..layout(WrapMode::Square)
        };
        let placed = place_picture(&drawing, &settings, &anchor, &[])?;
        assert_eq!((placed.bounds.left, placed.bounds.top), (x * T, y * T));
    }
    Ok(())
}

#[test]
fn inline_reserves_one_advance_and_floating_layers_do_not_reflow_text() -> Result<(), ModelError> {
    let section = Section::default();
    let anchor = context(&section);
    let drawing = picture(0, 0, 40, 20);
    let settings = PictureLayout {
        distances: [1, 2, 3, 4],
        ..PictureLayout::default()
    };
    let inline = place_picture(&drawing, &settings, &anchor, &[])?;
    assert_eq!(
        inline.bounds,
        WrapRect {
            left: 34,
            top: 90,
            right: 74,
            bottom: 110
        }
    );
    assert_eq!((inline.advance, inline.ascent, inline.descent), (46, 21, 3));
    let mut objects = vec![inline];
    for mode in [WrapMode::Behind, WrapMode::InFront] {
        let floating = place_picture(&picture(20, 90, 70, 30), &layout(mode), &anchor, &objects)?;
        assert_eq!(floating.wrap, mode);
        assert_eq!(
            (floating.advance, floating.ascent, floating.descent),
            (0, 0, 0)
        );
        objects.push(floating);
    }
    assert_eq!(free(0..100, 90..120, &objects)?, [(0, 100)]);
    Ok(())
}

#[test]
fn square_sides_distances_and_top_bottom_use_half_open_bounds() -> Result<(), ModelError> {
    let section = Section::default();
    let anchor = context(&section);
    let drawing = picture(20, 30, 40, 30);
    let mut settings = PictureLayout {
        distances: [5, 8, 11, 3],
        ..layout(WrapMode::Square)
    };
    let placed = [place_picture(&drawing, &settings, &anchor, &[])?];
    for band in [24..25, 71..72] {
        assert_eq!(free(0..100, band, &placed)?, [(0, 100)]);
    }
    for band in [25..26, 70..71, 20..80] {
        assert_eq!(free(0..100, band, &placed)?, [(0, 17), (68, 100)]);
    }
    for (side, end, expected) in [
        (WrapSide::Left, 100, (0, 17)),
        (WrapSide::Right, 100, (68, 100)),
        (WrapSide::Largest, 100, (68, 100)),
        (WrapSide::Largest, 80, (0, 17)),
    ] {
        settings.side = side;
        let placed = [place_picture(&drawing, &settings, &anchor, &[])?];
        assert_eq!(free(0..end, 40..50, &placed)?, [expected]);
    }
    settings.side = WrapSide::Both;
    settings.wrap = WrapMode::TopBottom;
    let placed = [place_picture(&drawing, &settings, &anchor, &[])?];
    assert!(free(0..100, 70..71, &placed)?.is_empty());
    assert_eq!(free(68..100, 70..71, &placed)?, [(68, 100)]);
    assert_eq!(free(0..100, 71..72, &placed)?, [(0, 100)]);
    Ok(())
}

#[test]
fn through_leaves_a_channel_but_tight_uses_the_outer_edges_of_the_same_silhouette()
-> Result<(), ModelError> {
    let section = Section::default();
    let anchor = context(&section);
    let drawing = picture(20, 10, 80, 80);
    let mut settings = PictureLayout {
        contour: vec![
            (0, 0),
            (5400, 0),
            (5400, 16200),
            (16200, 16200),
            (16200, 0),
            (21600, 0),
            (21600, 21600),
            (0, 21600),
        ],
        ..layout(WrapMode::Through)
    };
    let through = [place_picture(&drawing, &settings, &anchor, &[])?];
    assert_eq!(
        free(0..120, 10..70, &through)?,
        [(0, 20), (40, 80), (100, 120)]
    );
    assert_eq!(free(0..120, 69..71, &through)?, [(0, 20), (100, 120)]);
    assert_eq!(free(45..75, 30..60, &through)?, [(45, 75)]);
    settings.wrap = WrapMode::Tight;
    let tight = [place_picture(&drawing, &settings, &anchor, &[])?];
    assert_eq!(free(0..120, 10..70, &tight)?, [(0, 20), (100, 120)]);
    assert!(free(45..75, 30..60, &tight)?.is_empty());
    settings.wrap = WrapMode::Through;
    settings.contour.push((0, 0));
    settings.contour.reverse();
    assert_eq!(through, [place_picture(&drawing, &settings, &anchor, &[])?]);
    settings.distances = [1, 2, 3, 4];
    let padded = [place_picture(&drawing, &settings, &anchor, &[])?];
    assert_eq!(
        free(0..120, 30..60, &padded)?,
        [(0, 16), (42, 76), (102, 120)]
    );
    assert_eq!(free(0..120, 69..70, &padded)?, [(0, 16), (102, 120)]);
    assert_eq!(free(0..120, 93..100, &padded)?, [(0, 120)]);
    Ok(())
}

#[test]
fn inner_contour_and_sloped_edges_are_projected_across_the_whole_band() -> Result<(), ModelError> {
    let section = Section::default();
    let anchor = context(&section);
    let mut settings = PictureLayout {
        contour: vec![
            (0, 0),
            (21600, 0),
            (21600, 21600),
            (0, 21600),
            (0, 0),
            (5400, 5400),
            (5400, 16200),
            (16200, 16200),
            (16200, 5400),
            (5400, 5400),
        ],
        ..layout(WrapMode::Through)
    };
    let hole = [place_picture(
        &picture(20, 10, 80, 80),
        &settings,
        &anchor,
        &[],
    )?];
    assert_eq!(
        free(0..120, 30..70, &hole)?,
        [(0, 20), (40, 80), (100, 120)]
    );
    assert_eq!(free(0..120, 29..70, &hole)?, [(0, 20), (100, 120)]);
    let drawing = picture(-3, 0, 10, 7);
    settings.contour = vec![(0, 0), (21600, 21600), (0, 21600)];
    let triangle = [place_picture(&drawing, &settings, &anchor, &[])?];
    assert_eq!(free(-8..12, 1..3, &triangle)?, [(-8, -3), (2, 12)]);
    assert_eq!(free(-8..12, 7..8, &triangle)?, [(-8, 12)]);
    settings.contour = vec![(21600, 0), (0, 21600), (21600, 21600)];
    let mirrored = [place_picture(&drawing, &settings, &anchor, &[])?];
    assert_eq!(free(-8..12, 4..6, &mirrored)?, [(-8, -2), (7, 12)]);
    Ok(())
}

#[test]
fn earlier_floats_move_the_next_picture_down_in_geometric_order() -> Result<(), ModelError> {
    let section = Section::default();
    let anchor = context(&section);
    let settings = layout(WrapMode::Square);
    let mut blocked = settings.clone();
    blocked.allow_overlap = false;
    let bottom = place_picture(&picture(10, 35, 20, 10), &settings, &anchor, &[])?;
    let top = place_picture(&picture(10, 15, 20, 20), &settings, &anchor, &[])?;
    let drawing = picture(10, 12, 20, 10);
    let prior = [bottom, top];
    let moved = place_picture(&drawing, &blocked, &anchor, &prior)?;
    assert_eq!(
        moved.bounds,
        WrapRect {
            left: 10,
            top: 45,
            right: 30,
            bottom: 55
        }
    );
    assert_eq!(
        place_picture(&drawing, &settings, &anchor, &prior)?
            .bounds
            .top,
        12
    );
    assert_eq!(
        place_picture(&picture(30, 12, 10, 10), &blocked, &anchor, &prior)?
            .bounds
            .top,
        12
    );
    assert_eq!(
        place_picture(&picture(10, 46, 20, 10), &settings, &anchor, &[moved])?
            .bounds
            .top,
        55
    );
    let mut floats = Vec::new();
    for (left, width) in [(30, 10), (10, 10), (18, 14), (50, 10)] {
        floats.push(place_picture(
            &picture(left, 0, width, 10),
            &settings,
            &anchor,
            &[],
        )?);
    }
    assert_eq!(
        free(0..100, 0..10, &floats)?,
        [(0, 10), (40, 50), (60, 100)]
    );
    Ok(())
}

#[test]
fn cell_bounds_constrain_placement_and_crop_only_the_text_exclusion() -> Result<(), ModelError> {
    let section = Section::default();
    let mut anchor = context(&section);
    anchor.cell = Some(WrapRect {
        left: 20,
        top: 10,
        right: 100,
        bottom: 80,
    });
    let mut settings = PictureLayout {
        distances: [10; 4],
        allow_overlap: false,
        ..layout(WrapMode::TopBottom)
    };
    let drawing = picture(-20, 200, 30, 20);
    let fitted = place_picture(&drawing, &settings, &anchor, &[])?;
    assert_eq!(
        fitted.bounds,
        WrapRect {
            left: 20,
            top: 60,
            right: 50,
            bottom: 80
        }
    );
    assert_eq!(
        free(0..120, 50..51, std::slice::from_ref(&fitted))?,
        [(0, 20), (100, 120)]
    );
    assert_eq!(
        free(0..120, 80..85, std::slice::from_ref(&fitted))?,
        [(0, 120)]
    );
    assert_eq!(
        place_picture(&drawing, &settings, &anchor, &[fitted]),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(
        place_picture(&picture(0, 0, 81, 20), &settings, &anchor, &[]),
        Err(ModelError::InvalidLocation)
    );
    settings.layout_in_cell = false;
    let outside = place_picture(&drawing, &settings, &anchor, &[])?;
    assert_eq!(
        outside.bounds,
        WrapRect {
            left: -20,
            top: 200,
            right: 10,
            bottom: 220
        }
    );
    assert!(free(0..120, 190..200, &[outside])?.is_empty());
    Ok(())
}

#[test]
fn invalid_origins_contours_and_coordinate_overflow_return_errors() -> Result<(), ModelError> {
    let section = Section::default();
    let anchor = context(&section);
    let drawing = picture(1, 1, 30, 20);
    let mut settings = layout(WrapMode::Through);
    for invalid in [
        WrapContext {
            physical: 0,
            ..anchor.clone()
        },
        WrapContext {
            column: 1,
            ..anchor.clone()
        },
        WrapContext {
            baseline: 130,
            ..anchor.clone()
        },
        WrapContext {
            line: 10..10,
            ..anchor.clone()
        },
    ] {
        assert_eq!(
            place_picture(&drawing, &settings, &invalid, &[]),
            Err(ModelError::InvalidLocation)
        );
    }
    let mut shape = drawing.clone();
    shape.shape = Shape::Ellipse;
    assert_eq!(
        place_picture(&shape, &settings, &anchor, &[]),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(
        place_picture(&picture(0, 0, 0, 1), &settings, &anchor, &[]),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(
        place_picture(&picture(i64::MAX, 0, 1, 1), &settings, &anchor, &[]),
        Err(ModelError::ResourceLimit)
    );
    assert_eq!(
        place_picture(&picture(0, 0, 1, u64::MAX), &settings, &anchor, &[]),
        Err(ModelError::ResourceLimit)
    );
    assert_eq!(
        text_intervals(0..1, 2..2, &[]),
        Err(ModelError::InvalidLocation)
    );
    assert!(text_intervals(0..0, 0..1, &[])?.is_empty());
    settings.contour = vec![(0, 0), (3, 3), (6, 6)];
    assert_eq!(
        place_picture(&drawing, &settings, &anchor, &[]),
        Err(ModelError::InvalidLocation)
    );
    settings.contour = vec![(0, 0), (1, 0), (0, 1), (1, 0)];
    assert_eq!(
        place_picture(&drawing, &settings, &anchor, &[]),
        Err(ModelError::InvalidLocation)
    );
    settings.contour = vec![(0, 0); 65_537];
    assert_eq!(
        place_picture(&drawing, &settings, &anchor, &[]),
        Err(ModelError::ResourceLimit)
    );
    settings.contour = vec![(0, 0), (i32::MAX, i32::MAX), (0, i32::MAX)];
    let extreme = place_picture(
        &picture(0, 0, i64::MAX as u64, i64::MAX as u64),
        &settings,
        &anchor,
        &[],
    )?;
    assert_eq!(
        text_intervals(0..100, 0..i64::MAX, &[extreme]),
        Err(ModelError::ResourceLimit)
    );
    Ok(())
}

fn transform(degrees: i32, flip_x: bool, flip_y: bool) -> eoc_model::DrawingStyle {
    eoc_model::DrawingStyle {
        angle: degrees * 60_000,
        flip_x,
        flip_y,
        ..eoc_model::DrawingStyle::default()
    }
}

#[test]
fn quarter_turns_keep_the_shape_origin_and_reserve_the_visible_box_with_four_distances()
-> Result<(), ModelError> {
    let section = Section::default();
    let drawing = picture(20, 40, 80, 40);
    let mut settings = PictureLayout {
        distances: [3, 5, 7, 11],
        ..layout(WrapMode::Square)
    };
    for angle in [90, -90, 270, 450] {
        let style = transform(angle, false, false);
        let anchor = WrapContext {
            style: Some(&style),
            ..context(&section)
        };
        let item = place_picture(&drawing, &settings, &anchor, &[])?;
        assert_eq!(item.origin, (20, 40));
        assert_eq!(
            item.bounds,
            WrapRect {
                left: 40,
                top: 20,
                right: 80,
                bottom: 100
            }
        );
        let placed = std::slice::from_ref(&item);
        for y in [16..17, 107..108] {
            assert_eq!(free(0..120, y, placed)?, [(0, 120)]);
        }
        for y in [17..18, 106..107, 0..120] {
            assert_eq!(free(0..120, y, placed)?, [(0, 29), (85, 120)]);
        }
        let odd = place_picture(&picture(20, 40, 81, 40), &settings, &anchor, &[])?;
        assert_eq!(odd.origin, (20, 40));
        assert_eq!(
            odd.bounds,
            WrapRect {
                left: 40,
                top: 19,
                right: 81,
                bottom: 101
            }
        );
    }
    let style = transform(90, false, true);
    let anchor = WrapContext {
        style: Some(&style),
        ..context(&section)
    };
    settings.wrap = WrapMode::Inline;
    let inline = place_picture(&picture(0, 0, 80, 40), &settings, &anchor, &[])?;
    assert_eq!(
        inline.bounds,
        WrapRect {
            left: 41,
            top: 30,
            right: 81,
            bottom: 110
        }
    );
    assert_eq!(inline.origin, (21, 50));
    assert_eq!((inline.advance, inline.ascent, inline.descent), (56, 83, 7));
    assert_eq!(free(0..120, 30..110, &[inline])?, [(0, 120)]);
    Ok(())
}

#[test]
fn oblique_wrap_intersects_rotated_edges_instead_of_the_axis_aligned_box() -> Result<(), ModelError>
{
    let section = Section::default();
    let drawing = picture(60, 80, 80, 40);
    // Intersections of the four rotated source edges with y=67 and y=71 about (100,100).
    for (angle, [left, top, right, bottom], a, b) in [
        (30, [55, 62, 145, 138], 70, 90),
        (-30, [55, 62, 145, 138], 110, 130),
        (37, [56, 59, 144, 141], 71, 95),
        (-37, [56, 59, 144, 141], 105, 129),
        (135, [57, 57, 143, 143], 100, 128),
    ] {
        let style = transform(angle, false, false);
        let anchor = WrapContext {
            style: Some(&style),
            ..context(&section)
        };
        let bounds = WrapRect {
            left,
            top,
            right,
            bottom,
        };
        let square = place_picture(&drawing, &layout(WrapMode::Square), &anchor, &[])?;
        assert_eq!(square.origin, (60, 80));
        assert_eq!(square.bounds, bounds);
        assert_eq!(free(0..200, 67..71, &[square])?, [(0, left), (right, 200)]);
        for wrap in [WrapMode::Tight, WrapMode::Through] {
            let item = place_picture(&drawing, &layout(wrap), &anchor, &[])?;
            assert_eq!(item.origin, (60, 80));
            assert_eq!(item.bounds, bounds);
            let placed = std::slice::from_ref(&item);
            assert_eq!(free(0..200, 67..71, placed)?, [(0, a), (b, 200)]);
            assert_eq!(
                free(0..200, top..bottom, placed)?,
                [(0, left), (right, 200)]
            );
            assert_eq!(free(0..200, bottom..bottom + 1, placed)?, [(0, 200)]);
        }
    }
    Ok(())
}

fn notched_picture(wrap: WrapMode) -> PictureLayout {
    PictureLayout {
        contour: vec![
            (0, 0),
            (2700, 0),
            (2700, 16200),
            (13500, 16200),
            (13500, 0),
            (21600, 0),
            (21600, 21600),
            (0, 21600),
        ],
        ..layout(wrap)
    }
}

#[test]
fn reflection_moves_the_open_channel_while_distances_stay_on_the_page_axes()
-> Result<(), ModelError> {
    let section = Section::default();
    let drawing = picture(20, 10, 80, 80);
    for flip_x in [false, true] {
        for flip_y in [false, true] {
            let style = transform(0, flip_x, flip_y);
            let anchor = WrapContext {
                style: Some(&style),
                ..context(&section)
            };
            let mut settings = notched_picture(WrapMode::Through);
            settings.distances = [1, 2, 3, 4];
            let item = place_picture(&drawing, &settings, &anchor, &[])?;
            assert_eq!(item.origin, (20, 10));
            assert_eq!(
                item.bounds,
                WrapRect {
                    left: 20,
                    top: 10,
                    right: 100,
                    bottom: 90
                }
            );
            let open = if flip_y { 82..83 } else { 15..16 };
            let closed = if flip_y { 15..16 } else { 82..83 };
            let gap = if flip_x { (52, 86) } else { (32, 66) };
            let placed = std::slice::from_ref(&item);
            assert_eq!(
                free(0..120, open.clone(), placed)?,
                [(0, 16), gap, (102, 120)]
            );
            assert_eq!(free(0..120, closed, placed)?, [(0, 16), (102, 120)]);
            assert_eq!(free(0..120, 8..9, placed)?, [(0, 120)]);
            assert_eq!(free(0..120, 93..94, placed)?, [(0, 120)]);
            settings.wrap = WrapMode::Tight;
            let tight = place_picture(&drawing, &settings, &anchor, &[])?;
            assert_eq!(free(0..120, open, &[tight])?, [(0, 16), (102, 120)]);
        }
    }
    Ok(())
}

#[test]
fn quarter_turns_apply_both_reflections_in_the_source_coordinate_system() -> Result<(), ModelError>
{
    let section = Section::default();
    let drawing = picture(20, 40, 80, 40);
    for flip_x in [false, true] {
        for flip_y in [false, true] {
            let style = transform(90, flip_x, flip_y);
            let anchor = WrapContext {
                style: Some(&style),
                ..context(&section)
            };
            let open = if flip_x { 80..81 } else { 35..36 };
            let closed = if flip_x { 35..36 } else { 80..81 };
            let cut = if flip_y {
                [(0, 70), (80, 120)]
            } else {
                [(0, 40), (50, 120)]
            };
            for wrap in [WrapMode::Tight, WrapMode::Through] {
                let item = place_picture(&drawing, &notched_picture(wrap), &anchor, &[])?;
                assert_eq!(item.origin, (20, 40));
                assert_eq!(
                    item.bounds,
                    WrapRect {
                        left: 40,
                        top: 20,
                        right: 80,
                        bottom: 100
                    }
                );
                let placed = std::slice::from_ref(&item);
                assert_eq!(free(0..120, open.clone(), placed)?, cut);
                assert_eq!(free(0..120, closed.clone(), placed)?, [(0, 40), (80, 120)]);
            }
        }
    }
    Ok(())
}

#[test]
fn cell_fit_and_collision_move_the_visible_extent_then_recover_the_original_paint_origin()
-> Result<(), ModelError> {
    let section = Section::default();
    let style = transform(90, false, false);
    let mut anchor = WrapContext {
        style: Some(&style),
        cell: Some(WrapRect {
            left: 15,
            top: 20,
            right: 95,
            bottom: 120,
        }),
        ..context(&section)
    };
    let drawing = picture(-20, -20, 80, 40);
    let mut settings = PictureLayout {
        allow_overlap: false,
        distances: [50, 10, 25, 20],
        ..layout(WrapMode::Square)
    };
    let fitted = place_picture(&drawing, &settings, &anchor, &[])?;
    assert_eq!(fitted.origin, (-5, 40));
    assert_eq!(
        fitted.bounds,
        WrapRect {
            left: 15,
            top: 20,
            right: 55,
            bottom: 100
        }
    );
    let blocker = place_picture(
        &picture(20, 20, 8, 12),
        &layout(WrapMode::Square),
        &context(&section),
        &[],
    )?;
    let moved = place_picture(&drawing, &settings, &anchor, std::slice::from_ref(&blocker))?;
    assert_eq!(moved.origin, (-5, 52));
    assert_eq!(
        moved.bounds,
        WrapRect {
            left: 15,
            top: 32,
            right: 55,
            bottom: 112
        }
    );
    let placed = std::slice::from_ref(&moved);
    assert_eq!(free(0..120, 19..20, placed)?, [(0, 120)]);
    assert_eq!(free(0..120, 20..21, placed)?, [(0, 15), (65, 120)]);
    assert_eq!(free(0..120, 119..120, placed)?, [(0, 15), (65, 120)]);
    assert_eq!(free(0..120, 120..121, placed)?, [(0, 120)]);
    assert_eq!(
        place_picture(&drawing, &settings, &anchor, placed),
        Err(ModelError::InvalidLocation)
    );
    settings.allow_overlap = true;
    assert_eq!(
        place_picture(&drawing, &settings, &anchor, &[blocker])?.bounds,
        fitted.bounds
    );
    anchor.cell.as_mut().unwrap().bottom = 99;
    assert_eq!(
        place_picture(&drawing, &settings, &anchor, &[]),
        Err(ModelError::InvalidLocation)
    );
    settings.layout_in_cell = false;
    let outside = place_picture(&drawing, &settings, &anchor, &[])?;
    assert_eq!(outside.origin, (-20, -20));
    assert_eq!(
        outside.bounds,
        WrapRect {
            left: 0,
            top: -40,
            right: 40,
            bottom: 40
        }
    );
    Ok(())
}

#[test]
fn oblique_reflections_preserve_the_projected_gap_across_the_entire_band() -> Result<(), ModelError>
{
    let section = Section::default();
    let drawing = picture(60, 80, 80, 40);
    for (flip_x, flip_y, y, [left, a, b, right]) in [
        (false, false, 109..112, [78, 100, 103, 144]),
        (false, true, 88..91, [56, 72, 100, 122]),
        (true, false, 109..112, [78, 100, 128, 144]),
        (true, true, 88..91, [56, 97, 100, 122]),
    ] {
        let style = transform(37, flip_x, flip_y);
        let anchor = WrapContext {
            style: Some(&style),
            ..context(&section)
        };
        let through = place_picture(&drawing, &notched_picture(WrapMode::Through), &anchor, &[])?;
        let tight = place_picture(&drawing, &notched_picture(WrapMode::Tight), &anchor, &[])?;
        assert_eq!(through.origin, (60, 80));
        assert_eq!(
            through.bounds,
            WrapRect {
                left: 56,
                top: 59,
                right: 144,
                bottom: 141
            }
        );
        assert_eq!(tight.bounds, through.bounds);
        assert_eq!(tight.origin, through.origin);
        assert_eq!(
            free(0..200, y.clone(), &[through])?,
            [(0, left), (a, b), (right, 200)]
        );
        assert_eq!(free(0..200, y, &[tight])?, [(0, left), (right, 200)]);
    }
    Ok(())
}
