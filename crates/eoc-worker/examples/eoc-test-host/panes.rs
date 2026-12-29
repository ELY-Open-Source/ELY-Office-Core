use std::num::NonZeroU64;

use eoc::model::{Model, Object, Table};
use eoc::render::{
    DEFAULT_TILE_TWIPS, DevicePoint, Draw, EMU_PER_LOGICAL_PX, Grid, MAX_EMU, Overlay, Point,
    RenderError, TWIPS_PER_LOGICAL_PX, Target, Viewport,
};
use eoc::{Layout, Session};
use serde_json::Value;

use super::{Case, Failure, Outcome, check, invalid};

fn pair(value: &Value) -> Result<[u32; 2], Failure> {
    serde_json::from_value(value.clone()).map_err(|_| invalid())
}

fn extent(count: u32, step: u64) -> Result<NonZeroU64, Failure> {
    step.checked_mul(u64::from(count))
        .filter(|&value| value <= MAX_EMU)
        .and_then(NonZeroU64::new)
        .ok_or_else(invalid)
}

pub fn frozen_rtl(case: &Case) -> Outcome {
    for (object, fields) in [
        (&case.before, 5),
        (&case.input, 2),
        (&case.observe, 3),
        (&case.failure, 3),
        (&case.failure["input"], 1),
    ] {
        if object.as_object().is_none_or(|map| map.len() != fields) {
            return Err(invalid());
        }
    }
    let [width, height] = pair(&case.before["viewport_px"])?;
    let [rows, columns] = pair(&case.before["size"])?;
    let [cw, ch] = pair(&case.before["cell_px"])?.map(|n| u64::from(n) * EMU_PER_LOGICAL_PX as u64);
    let rtl = case.before["rtl"].as_bool().ok_or_else(invalid)?;
    let [fx, fy] = pair(&case.before["frozen_cells"])?;
    let scroll = pair(&case.input["scroll_cells"])?;
    let arriving = pair(&case.failure["input"]["arriving_tile_scroll"])?;
    let [x, y] = pair(&case.input["click_px"])?;
    let expected_hit = pair(&case.observe["hit_row_column"])?;
    let expected_rect: [u32; 4] =
        serde_json::from_value(case.observe["selection_px"].clone()).map_err(|_| invalid())?;
    let expected_ink = case.observe["ink_at_click"].as_bool().ok_or_else(invalid)?;
    if !(1..=1_048_576).contains(&rows)
        || !(1..=16_384).contains(&columns)
        || !(1..columns).contains(&fx)
        || !(1..rows).contains(&fy)
        || x >= width
        || y >= height
        || scroll == arriving
        || [scroll, arriving]
            .iter()
            .any(|[dx, dy]| *dx >= columns - fx || *dy >= rows - fy)
        || case.failure["reject"] != "StaleFrame"
        || case.failure["keep"] != "current_selection"
    {
        return Err(invalid());
    }

    let layout = Layout {
        content_width_emu: extent(columns, cw)?,
        content_height_emu: extent(rows, ch)?,
    };
    let mut model = Model::default();
    let id = model.insert(Object::Table(Table::new(rows, columns)?))?;
    let mut session = Session::default();
    let document = session.add_document(model, None)?;
    let mut view = session.attach_view(document, layout)?;
    session.select(&mut view, Some(id))?;
    let bound = session.bind_view(&view)?;
    let Object::Table(table) = bound.snapshot().model().object(id)? else {
        return Err(Failure::assertion("bind", "table"));
    };
    let grid = Grid::new(table, &vec![ch; rows as usize], &vec![cw; columns as usize])?;
    let offset = |[dx, dy]: [u32; 2]| Point {
        x: (u64::from(dx) * cw) as f64,
        y: (u64::from(dy) * ch) as f64,
    };
    let frozen = Viewport::new(width, height, 1.0, 1.0)?
        .with_rtl(rtl)
        .with_frozen(offset([fx, fy]))?;
    let viewport = frozen.with_scroll(offset(scroll))?;
    let click = DevicePoint {
        x: x.into(),
        y: y.into(),
    };
    let (row, column) = grid
        .hit(viewport.unproject(click)?)
        .ok_or_else(|| Failure::assertion("hit", "outside_grid"))?;
    check([row, column] == expected_hit, "hit", "row_column")?;
    let bounds = grid
        .bounds(row, column)?
        .ok_or_else(|| Failure::assertion("selection", "hidden"))?;
    let draws = [Draw::Overlay {
        id,
        role: Overlay::Selection,
        bounds,
        rgba: [0, 0, 255, 255],
    }];
    let side = (DEFAULT_TILE_TWIPS / TWIPS_PER_LOGICAL_PX) as u32;
    let area = viewport
        .tile_area(x / side, y / side)
        .ok_or_else(|| Failure::assertion("paint", "tile"))?;
    let Some(local_x) = x.checked_sub(area.x).filter(|&n| n < area.width) else {
        return Err(Failure::assertion("paint", "column"));
    };
    let Some(local_y) = y.checked_sub(area.y).filter(|&n| n < area.height) else {
        return Err(Failure::assertion("paint", "row"));
    };
    let bytes = area.width as usize * area.height as usize * 4;
    let old = session
        .frame(&mut view, frozen.with_scroll(offset(arriving))?, &draws)?
        .paint(area, bytes)?;
    session.check_frame(&view, old.key())?;
    let frame = session.frame(&mut view, viewport, &draws)?;
    let [command] = frame.commands() else {
        return Err(Failure::assertion("selection", "command_count"));
    };
    let rect = command
        .device_bounds(viewport)
        .ok_or_else(|| Failure::assertion("selection", "outside_view"))?;
    check(
        [rect.x, rect.y, rect.width, rect.height] == expected_rect,
        "selection",
        "bounds",
    )?;
    let tile = frame.paint(area, bytes)?;
    session.check_frame(&view, tile.key())?;
    let index = local_y as usize * area.width as usize + local_x as usize;
    let pixel = tile
        .pixels()
        .as_chunks::<4>()
        .0
        .get(index)
        .ok_or_else(|| Failure::assertion("paint", "pixel"))?;
    check((pixel[3] != 0) == expected_ink, "paint", "ink_at_click")?;
    let target = Some(Target::Overlay(id, Overlay::Selection));
    check(
        session.hit_test(&view, &frame, click)? == target,
        "hit",
        "overlay",
    )?;
    check(
        old.key().version == tile.key().version && old.key().viewport != tile.key().viewport,
        "stale",
        "viewport",
    )?;
    match session.check_frame(&view, old.key()) {
        Err(RenderError::StaleFrame) => {}
        Err(error) => return Err(error.into()),
        Ok(()) => return Err(Failure::assertion("stale", "accepted")),
    }
    check(
        view.selection() == Some(id)
            && session.hit_test(&view, &frame, click)? == target
            && grid.hit(tile.key().viewport.unproject(click)?) == Some((row, column)),
        "stale",
        "current_selection",
    )?;
    eprintln!(
        "case={} stage=stale row={row} column={column} current={} rejected={}",
        case.id,
        tile.key().generation(),
        old.key().generation()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{ACTIVE, catalog};

    fn sample() -> Case<'static> {
        catalog(ACTIVE, &[])
            .unwrap()
            .into_iter()
            .find(|case| case.id == "sdk.frozen_rtl")
            .unwrap()
    }

    #[test]
    fn changed_click_requires_a_different_cell_and_rectangle() {
        let mut case = sample();
        frozen_rtl(&case).unwrap();
        case.input["click_px"] = json!([200, 36]);
        assert_eq!(frozen_rtl(&case).unwrap_err().stage, "hit");
        case.observe["hit_row_column"] = json!([2, 4]);
        assert_eq!(frozen_rtl(&case).unwrap_err().stage, "selection");
        case.observe["selection_px"] = json!([160, 24, 80, 24]);
        frozen_rtl(&case).unwrap();
        case.observe["ink_at_click"] = json!(false);
        assert_eq!(frozen_rtl(&case).unwrap_err().stage, "paint");
    }

    #[test]
    fn invalid_dimensions_and_stale_conditions_fail_before_rendering() {
        for (field, value) in [
            ("size", json!([u32::MAX, u32::MAX])),
            ("size", json!([6, -1])),
            ("cell_px", json!([0, 24])),
            ("frozen_cells", json!([8, 1])),
            ("viewport_px", json!([280, 36])),
            ("rtl", json!(1)),
        ] {
            let mut case = sample();
            case.before[field] = value;
            assert_eq!(frozen_rtl(&case).unwrap_err().stage, "manifest");
        }
        for scroll in [json!([2, 1]), json!([0]), json!([8, 0]), Value::Null] {
            let mut case = sample();
            case.failure["input"]["arriving_tile_scroll"] = scroll;
            assert_eq!(frozen_rtl(&case).unwrap_err().stage, "manifest");
        }
        for field in ["reject", "keep"] {
            let mut case = sample();
            case.failure[field] = Value::Null;
            assert_eq!(frozen_rtl(&case).unwrap_err().stage, "manifest");
        }
    }
}
