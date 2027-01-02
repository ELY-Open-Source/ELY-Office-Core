//! Text that an input method is still composing, drawn where it would be committed.

use std::ops::Range;

use super::row::{self, Quad};
use super::screen::{
    Seat, Shown, box_rows, cell_rows, columns, corner, grid, place_on_page, scale, shown, upright,
};
use super::{Cause, Desk, Result};
use crate::model::{
    Affinity, EMU_PER_LOGICAL_PX, Model, ModelError, Segment, Snapshot, VectorPath,
};
use crate::render::simd::Kernels;
use crate::render::{DevicePoint, GlyphCanvas, RenderError};
use crate::text::{Position, boundary};
use crate::{EditTarget, Session};

/// Steps of one device pixel in the corners of an underline.
const STEPS: f64 = 1024.;

/// The composed text inside a preview of the document.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Composed {
    pub target: EditTarget,
    pub bytes: Range<usize>,
    pub caret: usize,
}

/// Where the composed text is in the window.
#[derive(Default)]
pub(super) struct Placed {
    pub caret: Option<Quad>,
    pub start: Option<Quad>,
    pub text: Vec<Quad>,
}

/// Refuses a caret inside a character of the composed text.
pub(super) fn check_caret(preedit: &str, caret: usize) -> Result<()> {
    boundary(preedit, Position::Utf8(caret)).ok_or(ModelError::InvalidLocation)?;
    Ok(())
}

/// What a view shows: the document, or a preview of it with the text being composed.
pub(super) fn seen(
    session: &Session<'_>,
    seat: &Seat,
    snapshot: Snapshot,
) -> Result<(Snapshot, Option<Composed>)> {
    let Some(preedit) = seat.view.preedit().filter(|text| !text.is_empty()) else {
        return Ok((snapshot, None));
    };
    let ranges = session.text_ranges(&seat.view)?;
    let [range] = ranges[..] else {
        return Err(ModelError::InvalidLocation.into());
    };
    let (target, bytes) = (range.target, range.bytes());
    let start = bytes.start;
    let preview = snapshot.preview_edit(|tx| tx.replace_utf8(target, &[(bytes, preedit)]))?;
    let composed = Composed {
        target,
        bytes: start..start + preedit.len(),
        caret: start + seat.caret,
    };
    Ok((preview, Some(composed)))
}

/// The color of the composed text, as far as its format names one.
fn color(model: &Model, composed: &Composed) -> Result<[u8; 3]> {
    let at = composed.bytes.start;
    let shown = match composed.target {
        EditTarget::Object(id) if model.slide_of(id)?.is_some() => {
            let content = model.presented_box(id)?;
            let paragraph = content
                .paragraphs
                .iter()
                .rev()
                .find(|p| p.bytes.start <= at);
            paragraph.and_then(|p| {
                let runs = p.formats.iter();
                let mut runs = runs.filter(|run| run.bytes.contains(&(at - p.bytes.start)));
                runs.find_map(|run| run.format.color_rgb)
                    .or(p.format.color_rgb)
            })
        }
        target => {
            let runs = model.layout_formats(target)?;
            let mut runs = runs.iter().filter(|run| run.bytes.contains(&at));
            runs.find_map(|run| run.format.color_rgb)
        }
    };
    Ok(shown.unwrap_or_default())
}

/// A line near the lower edge of a quad, on whole pixels when the text is level.
fn underline(quad: &Quad) -> Quad {
    let [a, b, c, d] = *quad;
    let height = (d.x - a.x).hypot(d.y - a.y);
    let thick = (height / 16.).round().max(1.);
    let from = (height - height / 8.).max(0.);
    let along = |top: DevicePoint, bottom: DevicePoint, at: f64| DevicePoint {
        x: top.x + (bottom.x - top.x) * at / height,
        y: top.y + (bottom.y - top.y) * at / height,
    };
    if a.y == b.y && a.x == d.x {
        let y = (a.y + from).round();
        return upright([a.x.round(), y], [b.x.round(), y + thick]);
    }
    [
        along(a, d, from),
        along(b, c, from),
        along(b, c, from + thick),
        along(a, d, from + thick),
    ]
}

/// Fills a quad over premultiplied pixels of the window.
fn fill(pixels: &mut [u8], window: [u32; 2], quad: &Quad, rgb: [u8; 3]) -> Result<()> {
    let side = |pick: fn(&DevicePoint) -> f64, limit: u32| {
        let low = quad.iter().map(pick).fold(f64::INFINITY, f64::min);
        let high = quad.iter().map(pick).fold(f64::NEG_INFINITY, f64::max);
        let limit = f64::from(limit);
        [
            low.floor().clamp(0., limit) as u32,
            high.ceil().clamp(0., limit) as u32,
        ]
    };
    let ([left, right], [top, bottom]) = (side(|p| p.x, window[0]), side(|p| p.y, window[1]));
    if left >= right || top >= bottom {
        return Ok(());
    }
    let (width, height) = (right - left, bottom - top);
    let mut canvas = GlyphCanvas::new(width, height, GlyphCanvas::MAX_BYTES)?;
    let at = |p: DevicePoint| {
        [
            ((p.x - f64::from(left)) * STEPS).round() as i64,
            ((p.y - f64::from(top)) * STEPS).round() as i64,
        ]
    };
    let [a, b, c, d] = quad.map(at);
    let path = VectorPath {
        segments: vec![
            Segment::Move(a),
            Segment::Line(b),
            Segment::Line(c),
            Segment::Line(d),
            Segment::Close,
        ],
        even_odd: false,
    };
    let [r, g, b] = rgb;
    canvas.path(&path, Some([r, g, b, 255]), None, [0.; 2], 1. / STEPS)?;
    let kernels = Kernels::active();
    let row = width as usize * 4;
    for (y, ink) in canvas.premultiplied_rgba().chunks_exact(row).enumerate() {
        let start = ((top as usize + y) * window[0] as usize + left as usize) * 4;
        kernels.blend(&mut pixels[start..start + row], ink);
    }
    Ok(())
}

impl Desk {
    pub(super) fn placed(
        &mut self,
        preview: &Snapshot,
        number: u64,
        composed: &Composed,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Placed> {
        let model = preview.model();
        let text = composed.target.text(model)?;
        let viewport = self.seat(number)?.1;
        let columns = columns(preview.model(), &mut self.fonts, viewport)?;
        let (seat, _) = self.seat(number)?;
        let rows = match (shown(model, seat), composed.target) {
            (Some(Shown::Sheet(sheet)), EditTarget::Cell(cell)) if cell.table == sheet => {
                let grid = grid(model, seat, viewport, columns, sheet)?;
                let layout = grid.layout(preview, sheet)?;
                let index = layout.visible().iter().position(|c| c.address == cell);
                match index {
                    Some(index) => cell_rows(&layout, index, text, &mut self.fonts)?,
                    None => Vec::new(),
                }
            }
            (Some(Shown::Slide(slide)), EditTarget::Object(id))
                if model.slide_of(id)? == Some(slide) =>
            {
                let size = model.slide_size().ok_or(RenderError::InvalidGeometry)?;
                let at = corner(viewport, size.width_emu as i64, 0);
                box_rows(model, id, &mut self.fonts, at, scale(viewport))?
            }
            (None, target) => {
                return self.placed_on_pages(preview, number, target, composed, cancelled);
            }
            _ => Vec::new(),
        };
        let width = EMU_PER_LOGICAL_PX as f64;
        Ok(Placed {
            caret: row::caret(&rows, text, composed.caret, width),
            start: row::caret(&rows, text, composed.bytes.start, width),
            text: row::selected(&rows, text, &composed.bytes),
        })
    }

    fn placed_on_pages(
        &mut self,
        preview: &Snapshot,
        number: u64,
        target: EditTarget,
        composed: &Composed,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Placed> {
        let (_, viewport) = self.seat(number)?;
        let visible = self.visible_pages(preview, viewport, cancelled)?;
        let scale = scale(viewport);
        let mut placed = Placed::default();
        for (byte, affinity, caret) in [
            // After the last composed letter the caret stays on that letter's line.
            (composed.caret, Affinity::Before, true),
            (composed.bytes.start, Affinity::After, false),
        ] {
            let affinity = if byte == composed.bytes.start {
                Affinity::After
            } else {
                affinity
            };
            let anchor = preview.anchor_utf8(target, byte, affinity)?;
            let stop = match self.pages.locate(preview, &anchor) {
                // The composed text lies behind the pages the window needs.
                Err(crate::doc::PaginationError::IncompleteLayout) => None,
                stop => stop?,
            };
            let Some(stop) = stop else { continue };
            let Some(&(_, at)) = visible.iter().find(|(physical, _)| *physical == stop.page) else {
                continue;
            };
            let line = &self.pages.page(preview, stop.page)?.lines[stop.line].line;
            let start = place_on_page(at, scale, stop.x, stop.y);
            let end = place_on_page(
                at,
                scale,
                stop.x + EMU_PER_LOGICAL_PX,
                stop.y + line.thickness,
            );
            let quad = Some(upright(start, end));
            if caret {
                placed.caret = quad;
            } else {
                placed.start = quad;
            }
        }
        for (physical, at) in visible {
            let bytes = composed.bytes.clone();
            for area in self.pages.selected(preview, physical, target, bytes)? {
                placed.text.push(upright(
                    place_on_page(at, scale, area.left, area.top),
                    place_on_page(at, scale, area.right, area.bottom),
                ));
            }
        }
        Ok(placed)
    }

    /// Underlines the composed text in a finished picture.
    pub(super) fn mark_composed(
        &mut self,
        preview: &Snapshot,
        number: u64,
        composed: &Composed,
        pixels: &mut [u8],
        cancelled: &dyn Fn() -> bool,
    ) -> Result<()> {
        let rgb = color(preview.model(), composed)?;
        let (width, height) = self.window(number)?;
        for quad in self.placed(preview, number, composed, cancelled)?.text {
            fill(pixels, [width, height], &underline(&quad), rgb)?;
        }
        Ok(())
    }

    /// What this view shows of the current document.
    pub(super) fn seen_by(
        &self,
        session: &Session<'_>,
        number: u64,
        snapshot: Snapshot,
    ) -> Result<(Snapshot, Option<Composed>)> {
        let seat = self.views.get(&number).ok_or(Cause::MissingView)?;
        seen(session, seat, snapshot)
    }
}
