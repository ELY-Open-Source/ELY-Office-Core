//! Anchors and chart ranges of worksheet drawings after rows, columns or cells move.
use eoc_model::{
    Capability, CellRange, Chart, DiagnosticKind, DrawingAnchor, DrawingFollow, ExtendedChart,
    Model, ModelError, SheetGraphic,
};

use super::{Axis, Change, Resize, Result, Tables, error, first, pending, single, table};
use crate::grid::{Axis as Tracks, DEFAULT_COLUMN_WIDTH, DEFAULT_ROW_HEIGHT};

/// A track and the distance from its leading edge.
#[derive(Clone, Copy, PartialEq)]
struct Place {
    index: u32,
    offset: u64,
}

struct Edit {
    at: u32,
    count: u32,
    length: u32,
    insert: bool,
    old: Tracks,
    new: Tracks,
}

fn coordinate(tracks: &Tracks, place: Place) -> u64 {
    let start = tracks.edge(place.index);
    start + place.offset.min(tracks.edge(place.index + 1) - start)
}

impl Edit {
    // An end exactly on the edge stays before the inserted tracks.
    fn shift(&self, place: Place, end: bool) -> Place {
        let (at, count) = (self.at, self.count);
        if self.insert {
            let behind = place.index > at || place.index == at && (!end || place.offset > 0);
            let index = if behind {
                place.index.saturating_add(count).min(self.length - 1)
            } else {
                place.index
            };
            return Place { index, ..place };
        }
        if place.index >= at + count {
            Place {
                index: place.index - count,
                ..place
            }
        } else if place.index >= at {
            Place {
                index: at,
                offset: 0,
            }
        } else {
            place
        }
    }

    fn find(&self, coordinate: u64) -> Place {
        let index = self.new.at(coordinate).min(self.length - 1);
        Place {
            index,
            offset: coordinate.saturating_sub(self.new.edge(index)),
        }
    }

    fn apply(&self, [from, to]: [Place; 2], follow: DrawingFollow) -> [Place; 2] {
        let old = [from, to].map(|place| coordinate(&self.old, place));
        let [start, mut end] = [self.shift(from, false), self.shift(to, true)];
        match follow {
            DrawingFollow::Resize => {}
            DrawingFollow::Fixed => return old.map(|v| self.find(v)),
            DrawingFollow::Move => {
                let span = |a: Place, b: Place| (b.index.checked_sub(a.index), b.offset);
                if start.offset != from.offset || span(start, end) != span(from, to) {
                    end = self.find(coordinate(&self.new, start) + old[1].saturating_sub(old[0]));
                }
            }
        }
        if (end.index, end.offset) < (start.index, start.offset) {
            end = start;
        }
        [start, end]
    }
}

impl Change<'_> {
    // Moving a part of a range leaves the range as it is.
    fn shown_range(self, range: CellRange) -> Result<CellRange> {
        match self.reference(range) {
            Err(ModelError::InvalidRange(_)) if matches!(self, Self::Transfer { .. }) => Ok(range),
            Ok(None) => Err(ModelError::InvalidRange(range)),
            Ok(Some(range)) => Ok(range),
            Err(error) => Err(error),
        }
    }

    fn shown_chart(self, chart: &mut Chart) -> Result<()> {
        for series in &mut chart.series {
            series.values = self.shown_range(series.values)?;
            if let Some(range) = &mut series.categories {
                *range = self.shown_range(*range)?;
            }
            if let Some(at) = &mut series.name_cell {
                *at = first(self.shown_range(single(*at))?);
            }
            if let Some(pivot) = &mut series.pivot
                && let Some(range) = &mut pivot.name_cells
            {
                *range = self.shown_range(*range)?;
            }
        }
        chart.validate()
    }

    fn shown_extended(self, chart: &mut ExtendedChart) -> Result<()> {
        for series in &mut chart.series {
            for range in [&mut series.values, &mut series.categories]
                .into_iter()
                .flatten()
            {
                *range = self.shown_range(*range)?;
            }
            if let Some(at) = &mut series.name_cell {
                *at = first(self.shown_range(single(*at))?);
            }
        }
        let axes = chart.axes.iter_mut().filter_map(|axis| axis.title.as_mut());
        for at in (chart.title.iter_mut().chain(axes)).filter_map(|title| title.cell.as_mut()) {
            *at = first(self.shown_range(single(*at))?);
        }
        chart.validate()
    }

    pub(super) fn drawings(self, model: &Model, plans: &mut Tables) -> Result<()> {
        if !self.changes_targets() {
            return Ok(());
        }
        for &id in model.order() {
            if model.sheet(id).is_none() {
                continue;
            }
            let source = table(model, id)?;
            if source.drawings().is_empty() {
                continue;
            }
            let mut drawings = source.drawings().to_vec();
            for drawing in &mut drawings {
                match &mut drawing.graphic {
                    SheetGraphic::Chart(chart) => self.shown_chart(chart)?,
                    SheetGraphic::Extended(chart) => self.shown_extended(chart)?,
                    SheetGraphic::Shapes { .. } | SheetGraphic::Unsupported => {}
                }
                if drawing.untracked {
                    return Err(ModelError::Restricted {
                        object: Some(id),
                        level: Capability::Preserve,
                        reason: DiagnosticKind::UnsupportedObject,
                    });
                }
                for range in &mut drawing.references {
                    *range = self.shown_range(*range)?;
                }
            }
            if let Self::Structure {
                sheet,
                axis,
                at,
                count,
                length,
                op,
            } = self
                && sheet == id
            {
                let rows = axis == Axis::Rows;
                let tracks = |table: &eoc_model::Table| {
                    let grid = table.grid().cloned().unwrap_or_default();
                    let (axis, size) = if rows {
                        (grid.rows, DEFAULT_ROW_HEIGHT)
                    } else {
                        (grid.columns, DEFAULT_COLUMN_WIDTH)
                    };
                    Tracks::new(length, &axis, size).map_err(|_| ModelError::InvalidLocation)
                };
                let edit = Edit {
                    at,
                    count,
                    length,
                    insert: op == Resize::Insert,
                    old: tracks(source)?,
                    new: tracks(pending(model, plans, id)?)?,
                };
                for drawing in &mut drawings {
                    let points = match &mut drawing.anchor {
                        DrawingAnchor::Cells(points) => &mut points[..],
                        DrawingAnchor::Cell { from, .. } => std::slice::from_mut(from),
                        DrawingAnchor::Sheet { .. } => continue,
                    };
                    let side = usize::from(rows);
                    let place = |i: usize| Place {
                        index: if rows {
                            points[i].row
                        } else {
                            points[i].column
                        },
                        offset: points[i].offset[side],
                    };
                    let moved = edit.apply([place(0), place(points.len() - 1)], drawing.follow);
                    for (point, place) in points.iter_mut().zip(moved) {
                        if rows {
                            point.row = place.index;
                        } else {
                            point.column = place.index;
                        }
                        point.offset[side] = place.offset;
                    }
                }
            }
            if plans.get(&id).unwrap_or(source).drawings() != drawings {
                pending(model, plans, id)?
                    .set_drawings(drawings)
                    .map_err(error)?;
            }
        }
        Ok(())
    }
}
