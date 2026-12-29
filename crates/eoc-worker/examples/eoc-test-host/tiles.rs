use std::num::NonZeroU64;

use eoc::model::{Drawing, Model, Object, Shape};
use eoc::render::{
    CpuTile, DEFAULT_TILE_TWIPS, DevicePoint, DeviceRect, DisplayList, Draw, EMU_PER_TWIP,
    RenderError, TWIPS_PER_LOGICAL_PX, Target, Viewport,
};
use eoc::{Layout, Session};

use super::{Case, Failure, Outcome, check, invalid};

fn paint(frame: &DisplayList, area: DeviceRect) -> Result<CpuTile, Failure> {
    let stride = area.width as usize * 4;
    let size = stride * area.height as usize;
    let tile = frame.paint(area, size)?;
    check(
        tile.key() == frame.key()
            && tile.area() == area
            && tile.stride() == stride
            && tile.pixels().len() == size,
        "paint",
        "metadata",
    )?;
    Ok(tile)
}

fn ink(tile: &CpuTile) -> bool {
    tile.pixels().as_chunks::<4>().0.iter().any(|p| p[3] != 0)
}

fn mismatches(whole: &CpuTile, tile: &CpuTile) -> usize {
    let x = tile.area().x as usize * 4;
    whole
        .pixels()
        .chunks_exact(whole.stride())
        .zip(tile.pixels().chunks_exact(tile.stride()))
        .map(|(screen, row)| {
            screen
                .iter()
                .skip(x)
                .zip(row)
                .filter(|(a, b)| a != b)
                .count()
        })
        .sum()
}

pub fn cpu_tiles(case: &Case) -> Outcome {
    let [left, top, width, height]: [u16; 4] =
        serde_json::from_value(case.before["ellipse_twips"].clone()).map_err(|_| invalid())?;
    let twips: u32 =
        serde_json::from_value(case.before["tile_twips"].clone()).map_err(|_| invalid())?;
    let [columns, rows]: [u32; 2] =
        serde_json::from_value(case.input["tiles"].clone()).map_err(|_| invalid())?;
    let percentages: [u32; 4] =
        serde_json::from_value(case.input["system_percent"].clone()).map_err(|_| invalid())?;
    let expected: [u32; 4] =
        serde_json::from_value(case.observe["tile_px"].clone()).map_err(|_| invalid())?;
    let moved: u16 = serde_json::from_value(case.failure["input"]["move_x_twips"].clone())
        .map_err(|_| invalid())?;
    let mut scales = percentages;
    scales.sort_unstable();
    if [columns, rows] != [2, 1]
        || twips != DEFAULT_TILE_TWIPS as u32
        || scales != [100, 125, 150, 200]
        || width == 0
        || height == 0
        || u32::from(top) + u32::from(height) > twips
        || u32::from(left) >= twips
        || u32::from(moved) < twips
        || u32::from(moved) + u32::from(width) > columns * twips
        || !case.observe["ink_per_tile"].is_boolean()
        || !case.observe["hits_both_sides"].is_boolean()
        || !case.observe["mismatched_bytes"].is_u64()
        || case.failure["reject"] != "StaleFrame"
        || case.failure["keep"] != "new_revision"
    {
        return Err(invalid());
    }
    let mut ellipse = Drawing {
        left_emu: i64::from(left) * EMU_PER_TWIP,
        top_emu: i64::from(top) * EMU_PER_TWIP,
        width_emu: u64::from(width) * EMU_PER_TWIP as u64,
        height_emu: u64::from(height) * EMU_PER_TWIP as u64,
        shape: Shape::Ellipse,
    };
    let mut model = Model::default();
    let object = model.insert(Object::Drawing(ellipse.clone()))?;
    let draws = [Draw::Drawing {
        id: object,
        angle: 0,
        rgba: [31, 120, 203, 255],
    }];
    let unit = u64::from(twips) * EMU_PER_TWIP as u64;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(unit * u64::from(columns)).ok_or_else(invalid)?,
        content_height_emu: NonZeroU64::new(unit * u64::from(rows)).ok_or_else(invalid)?,
    };
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let mut view = session.attach_view(id, layout)?;
    let mut previous = None;
    let mut differences = 0;
    for (percent, expected_side) in percentages.into_iter().zip(expected) {
        let side = twips * percent / (TWIPS_PER_LOGICAL_PX as u32 * 100);
        let screen = DeviceRect {
            x: 0,
            y: 0,
            width: columns * side,
            height: rows * side,
        };
        let viewport = Viewport::new(screen.width, screen.height, 1.0, f64::from(percent) / 100.)?;
        let frame = session.frame(&mut view, viewport, &draws)?;
        let whole = paint(&frame, screen)?;
        let y = (f64::from(top) + f64::from(height) / 2.) * f64::from(side) / f64::from(twips);
        for column in 0..columns {
            let area = viewport
                .tile_area(column, 0)
                .ok_or(RenderError::InvalidTile)?;
            check(
                area.x == column * side
                    && area.y == 0
                    && area.height == side
                    && area.width == side
                    && area.width == expected_side,
                "paint",
                "tile_px",
            )?;
            let tile = paint(&frame, area)?;
            session.check_frame(&view, tile.key())?;
            check(
                case.observe["ink_per_tile"] == ink(&tile),
                "paint",
                "ink_per_tile",
            )?;
            differences += mismatches(&whole, &tile);
            let x = f64::from(side) + f64::from(column) - 0.5;
            let hit = session.hit_test(&view, &frame, DevicePoint { x, y })?;
            check(
                case.observe["hits_both_sides"] == (hit == Some(Target::Drawing(object))),
                "hit",
                "hits_both_sides",
            )?;
            if column == 0 {
                previous = Some(tile);
            }
        }
    }
    check(
        case.observe["mismatched_bytes"] == differences,
        "paint",
        "mismatched_bytes",
    )?;

    let old = previous.ok_or_else(invalid)?;
    ellipse.left_emu = i64::from(moved) * EMU_PER_TWIP;
    let updated = Object::Drawing(ellipse);
    let doc = session.document(id)?;
    let changed = doc.edit(old.key().version, |tx| tx.replace(object, updated.clone()))?;
    let viewport = old.key().viewport;
    let frame = session.frame(&mut view, viewport, &draws)?;
    let left_tile = paint(&frame, old.area())?;
    session.check_frame(&view, left_tile.key())?;
    match session.check_frame(&view, old.key()) {
        Err(RenderError::StaleFrame) => {}
        Err(error) => return Err(error.into()),
        Ok(()) => return Err(Failure::assertion("paint", "accepted_stale_frame")),
    }
    let right_tile = paint(
        &frame,
        viewport.tile_area(1, 0).ok_or(RenderError::InvalidTile)?,
    )?;
    session.check_frame(&view, right_tile.key())?;
    let current = doc.snapshot()?;
    check(
        changed.version() != old.key().version
            && changed.version() == right_tile.key().version
            && current.version() == changed.version()
            && current.model().object(object)? == &updated
            && !ink(&left_tile)
            && ink(&right_tile),
        "paint",
        "new_revision",
    )
}

#[cfg(test)]
mod tests {
    use super::super::{ACTIVE, catalog};
    use super::*;
    use serde_json::json;

    fn sample() -> Result<Case<'static>, Failure> {
        catalog(ACTIVE, &[])
            .ok_or_else(invalid)?
            .into_iter()
            .find(|row| row.id == "sdk.cpu_tiles")
            .ok_or_else(invalid)
    }

    #[test]
    fn rejects_invalid_geometry_scale_and_move() -> Outcome {
        for (field, value) in [
            ("ellipse_twips", json!([0, 1, 2])),
            ("tiles", json!([u32::MAX, 1])),
            ("system_percent", json!([100, 125, 150, u32::MAX])),
            ("input", json!({"move_x_twips": 2880})),
            ("reject", json!("InvalidTile")),
            ("keep", json!(null)),
        ] {
            let mut row = sample()?;
            let section = match field {
                "ellipse_twips" => &mut row.before,
                "tiles" | "system_percent" => &mut row.input,
                _ => &mut row.failure,
            };
            section[field] = value;
            assert!(matches!(
                cpu_tiles(&row),
                Err(Failure {
                    stage: "manifest",
                    ..
                })
            ));
        }
        Ok(())
    }

    #[test]
    fn measures_tile_size_ink_hits_and_byte_differences() -> Outcome {
        for (field, value) in [
            ("tile_px", json!([257, 320, 384, 512])),
            ("ink_per_tile", json!(false)),
            ("hits_both_sides", json!(false)),
            ("mismatched_bytes", json!(1)),
        ] {
            let mut row = sample()?;
            row.observe[field] = value;
            assert!(matches!(cpu_tiles(&row), Err(Failure {code, ..}) if code == field));
        }
        Ok(())
    }
}
