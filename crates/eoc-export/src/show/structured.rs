use super::{Error, LIMIT, Line, Result, charge, checkpoint, layout};
use eoc_model::{Fill, Object, ObjectId, SlideRect, SlideSize, Snapshot, TextFormat};
use eoc_render::{EMU_PER_LOGICAL_PX, ImagePage, chart};
use eoc_text::{FontIssue, Fonts, LineBox, TextStyle};
use std::sync::Arc;

mod cells;
mod image;

pub(crate) struct Structured(pub(crate) Content);

pub(crate) enum Content {
    Table(Grid),
    Chart(Box<Plot>),
}

pub(crate) struct Plot {
    pub layout: chart::ChartLayout,
    pub size: [u32; 2],
}

pub(crate) struct Grid {
    pub size: [i64; 2],
    /// How far it reaches over the left and upper side of its frame.
    pub outside: [i64; 2],
    /// What lies behind all cells, and its size from the corner of the frame.
    pub ground: Option<(Fill, [u64; 2])>,
    pub bands: Vec<Band>,
    pub labels: Vec<Caption>,
}

pub(crate) struct Band {
    pub rect: [i64; 4],
    pub color: [u8; 4],
}

pub(crate) struct Caption {
    /// Row and column of the owning cell.
    pub cell: (u32, u32),
    pub line: Line,
    /// Runs of the text. A color of theirs goes before that of the line.
    pub formats: Arc<[TextFormat]>,
    pub angle: i32,
}

impl Structured {
    pub(super) fn new(
        snapshot: &Snapshot,
        id: ObjectId,
        slide: SlideSize,
        fonts: &mut Fonts,
        issues: &mut Vec<FontIssue>,
        remaining: &mut usize,
    ) -> Result<Self> {
        let model = snapshot.model();
        let bounds = model.slide_frame(id)?.ok_or(Error::UnsupportedObject(id))?;
        bounds.validate()?;
        charge(remaining, size_of::<Self>())?;
        Ok(Self(match model.object(id)? {
            Object::Table(table) => {
                let place = (bounds, slide);
                Content::Table(cells::layout(
                    snapshot, id, table, place, fonts, issues, remaining,
                )?)
            }
            Object::Chart(_) => {
                let unit = EMU_PER_LOGICAL_PX as u64;
                let pixels = |n: u64| {
                    u32::try_from(((n + unit / 2) / unit).max(1)).map_err(|_| Error::Limit)
                };
                let width = pixels(bounds.width_emu)?;
                let height = pixels(bounds.height_emu)?;
                let layout =
                    chart::layout(snapshot, id, fonts, &TextStyle::default(), width, height)?;
                charge(remaining, size_of::<Plot>() + layout.layout_bytes())?;
                for label in layout.labels() {
                    for (line, _, _) in label.lines() {
                        layout::charge_line(line, remaining)?;
                    }
                }
                Content::Chart(Box::new(Plot {
                    layout,
                    size: [width, height],
                }))
            }
            _ => return Err(Error::UnsupportedObject(id)),
        }))
    }

    /// What is drawn for an object with this frame. Its text may make a table higher, and half of
    /// its outer lines lies outside.
    pub(super) fn area(&self, frame: SlideRect) -> SlideRect {
        match &self.0 {
            Content::Table(grid) => SlideRect {
                left_emu: frame.left_emu - grid.outside[0],
                top_emu: frame.top_emu - grid.outside[1],
                width_emu: grid.size[0] as u64,
                height_emu: grid.size[1] as u64,
            },
            Content::Chart(_) => frame,
        }
    }

    pub(super) fn chart(&self) -> Option<&chart::ChartLayout> {
        match &self.0 {
            Content::Chart(plot) => Some(&plot.layout),
            Content::Table(_) => None,
        }
    }

    pub(super) fn visit_lines(&self, visit: &mut dyn FnMut(&LineBox, i64, i64)) {
        match &self.0 {
            Content::Table(grid) => {
                for label in &grid.labels {
                    visit(&label.line.line, label.line.x, label.line.baseline);
                }
            }
            Content::Chart(plot) => {
                for label in plot.layout.labels() {
                    for (line, origin, _) in label.lines() {
                        visit(line, origin.x.round() as i64, origin.y.round() as i64);
                    }
                }
            }
        }
    }

    pub(super) fn image(
        &self,
        fonts: &Fonts,
        width: u32,
        height: u32,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ImagePage> {
        checkpoint(cancelled)?;
        if width == 0 || height == 0 {
            return Err(Error::InvalidResolution);
        }
        if u64::from(width) * u64::from(height) > (LIMIT / 4) as u64 {
            return Err(Error::Limit);
        }
        let image = match &self.0 {
            Content::Chart(data) => data
                .layout
                .paint_until(width, height, || checkpoint(cancelled))?,
            Content::Table(data) => data.image(fonts, width, height, cancelled)?,
        };
        checkpoint(cancelled)?;
        Ok(image)
    }
}
