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
