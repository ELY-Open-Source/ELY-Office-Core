use super::{
    GridView, Result,
    axis::{Axis, Window},
};
use eoc_model::{GridPanes, WorksheetGrid};
use eoc_render::{DevicePoint, DeviceRect, MAX_EMU, Point, Rect, RenderError, Viewport};
use std::ops::Range;

struct Segment {
    clip: Range<u32>,
    origin: u32,
    pixels: u32,
    scroll: f64,
    window: Window,
}

pub(super) struct Pane {
    pub(super) rows: Window,
    pub(super) columns: Window,
    pub(super) clip: DeviceRect,
    origin: DevicePoint,
    viewport: Viewport,
    rtl: bool,
}

#[derive(Clone, Copy)]
enum Divider {
    None,
    Freeze(u32),
    Split(u64),
}

fn edge(pixel: f64, extent: u32, mirror: bool) -> u32 {
    let quantized = if mirror {
        (pixel + 0.5).floor()
    } else {
        (pixel - 0.5).ceil()
    };
    quantized.clamp(0., f64::from(extent)) as u32
}

struct Dimension<'a> {
    axis: &'a Axis,
    pixels: u32,
    scale: f64,
    mirror: bool,
    scroll: f64,
    leading: f64,
}

impl Dimension<'_> {
    fn segments(self, divider: Divider) -> Result<Vec<Segment>> {
        let total = f64::from(self.pixels);
        let logical = total / self.scale;
        let mut parts = Vec::with_capacity(2);
        let mut add = |clip: Range<u32>, independent: bool, scroll: f64, domain, range| {
            if !clip.is_empty() {
                let (origin, pixels) = if independent {
                    (clip.start, clip.end - clip.start)
                } else {
                    (0, self.pixels)
                };
                parts.push(Segment {
                    clip,
                    origin,
                    pixels,
                    scroll,
                    window: self.axis.window(range, domain),
                });
            }
        };
        let panes = |distance: f64| {
            let divider = edge(distance * self.scale, self.pixels, false);
            if self.mirror {
                (self.pixels - divider..self.pixels, 0..self.pixels - divider)
            } else {
                (0..divider, divider..self.pixels)
            }
        };
        match divider {
            Divider::None | Divider::Freeze(0) | Divider::Split(0) => {
                add(
                    0..self.pixels,
                    false,
                    self.scroll,
                    0..u32::MAX,
                    self.scroll..self.scroll + logical,
                );
            }
            Divider::Freeze(count) => {
                let distance = self.axis.edge(count) as f64;
                if distance + self.scroll > MAX_EMU as f64 {
                    return Err(RenderError::InvalidGeometry);
                }
                let (fixed, moving) = panes(distance);
                add(fixed, false, 0., 0..count, 0.0..distance.min(logical));
                add(
                    moving,
                    false,
                    self.scroll,
                    count..u32::MAX,
                    distance + self.scroll..logical + self.scroll,
                );
            }
            Divider::Split(value) => {
                if value > MAX_EMU {
                    return Err(RenderError::InvalidGeometry);
                }
                let (leading, trailing) = panes(value as f64);
                for (clip, first) in [(leading, self.leading), (trailing, self.scroll)] {
                    let end = first + f64::from(clip.end - clip.start) / self.scale;
                    add(clip, true, first, 0..u32::MAX, first..end);
                }
            }
        }
        Ok(parts)
    }
}

pub(super) fn build(
    view: &GridView,
    grid: &WorksheetGrid,
    rows: &Axis,
    columns: &Axis,
) -> Result<Vec<Pane>> {
    let (x, y) = match grid.panes() {
        GridPanes::Normal => (Divider::None, Divider::None),
        GridPanes::Frozen { rows, columns } => (Divider::Freeze(columns), Divider::Freeze(rows)),
        GridPanes::Split { x_emu, y_emu } => (Divider::Split(x_emu), Divider::Split(y_emu)),
    };
    let base = Viewport::new(view.width, view.height, view.zoom, view.system_scale)?;
    base.with_scroll(view.scroll)?;
    base.with_scroll(view.leading_scroll)?;
    let x = Dimension {
        axis: columns,
        pixels: view.width,
        scale: view.scale(),
        mirror: grid.rtl,
        scroll: view.scroll.x,
        leading: view.leading_scroll.x,
    }
    .segments(x)?;
    let y = Dimension {
        axis: rows,
        pixels: view.height,
        scale: view.scale(),
        mirror: false,
        scroll: view.scroll.y,
        leading: view.leading_scroll.y,
    }
    .segments(y)?;
    let mut panes = Vec::with_capacity(4);
    for vertical in &y {
        for horizontal in &x {
            let viewport = Viewport::new(
                horizontal.pixels,
                vertical.pixels,
                view.zoom,
                view.system_scale,
            )?
            .with_scroll(Point {
                x: horizontal.scroll,
                y: vertical.scroll,
            })?
            .with_rtl(grid.rtl);
            panes.push(Pane {
                rows: vertical.window.clone(),
                columns: horizontal.window.clone(),
                clip: DeviceRect {
                    x: horizontal.clip.start,
                    y: vertical.clip.start,
                    width: horizontal.clip.end - horizontal.clip.start,
                    height: vertical.clip.end - vertical.clip.start,
                },
                viewport,
                rtl: grid.rtl,
                origin: DevicePoint {
                    x: f64::from(horizontal.origin),
                    y: f64::from(vertical.origin),
                },
            });
        }
    }
    Ok(panes)
}

pub(super) fn intersect(left: DeviceRect, right: DeviceRect) -> Option<DeviceRect> {
    let x = left.x.max(right.x);
    let y = left.y.max(right.y);
    let end = (left.x + left.width).min(right.x + right.width);
    let bottom = (left.y + left.height).min(right.y + right.height);
    (x < end && y < bottom).then(|| DeviceRect {
        x,
        y,
        width: end - x,
        height: bottom - y,
    })
}

impl Pane {
    pub(super) fn sample(&self, point: DevicePoint) -> Result<Option<Point>> {
        let left = f64::from(self.clip.x);
        let right = left + f64::from(self.clip.width);
        let x = if self.rtl {
            (point.x > left || point.x == 0. && left == 0.) && point.x <= right
        } else {
            (left..right).contains(&point.x)
        };
        let top = f64::from(self.clip.y);
        if !x || !(top..top + f64::from(self.clip.height)).contains(&point.y) {
            return Ok(None);
        }
        let mut doc = self.viewport.unproject(DevicePoint {
            x: point.x - self.origin.x,
            y: point.y - self.origin.y,
        })?;
        if self.rtl && point.x == 0. {
            doc.x = doc.x.next_down();
        }
        Ok(Some(doc))
    }

    pub(super) fn project(&self, bounds: Rect) -> Result<(DevicePoint, DevicePoint)> {
        let points = self
            .viewport
            .project_rect(bounds)?
            .ok_or(RenderError::InvalidGeometry)?;
        let corner = |point: DevicePoint| DevicePoint {
            x: point.x + self.origin.x,
            y: point.y + self.origin.y,
        };
        let mut a = corner(points[0]);
        let mut b = corner(points[2]);
        if self.rtl {
            std::mem::swap(&mut a.x, &mut b.x);
        }
        Ok((a, b))
    }

    pub(super) fn crop(&self, min: DevicePoint, max: DevicePoint) -> Option<DeviceRect> {
        let x = edge(min.x, self.clip.x + self.clip.width, self.rtl).max(self.clip.x);
        let y = edge(min.y, self.clip.y + self.clip.height, false).max(self.clip.y);
        let right = edge(max.x, self.clip.x + self.clip.width, self.rtl);
        let bottom = edge(max.y, self.clip.y + self.clip.height, false);
        (x < right && y < bottom).then(|| DeviceRect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        })
    }
}
