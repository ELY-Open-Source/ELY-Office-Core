//! Anchors and chart ranges of worksheet drawings after rows, columns or cells move.
use std::collections::BTreeMap;

use eoc_model::{
    Capability, CellAddress, CellRange, Chart, ChartColor, ChartFill, Control, ControlKind,
    DiagnosticKind, DrawingAnchor, DrawingFollow, ErrorAmount, ErrorSource, ExtendedChart,
    ExtendedKind, LOST_REFERENCE, Model, ModelError, ObjectId, PointLook, Series, SheetDrawing,
    SheetGraphic,
};

use super::{Axis, Change, Resize, Result, Tables, contains, error, first, pending, single, table};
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

    /// None when all cells are gone, which leaves a reference error as in Excel.
    fn kept_range(self, range: CellRange) -> Result<Option<CellRange>> {
        let pushed_out = matches!(
            self,
            Self::Structure {
                op: Resize::Insert,
                ..
            }
        );
        match self.reference(range) {
            Ok(None) if !pushed_out => Ok(None),
            _ => self.shown_range(range).map(Some),
        }
    }

    /// Formats that somebody chose for single points go with their cells if the workbook says so.
    /// Automatic colors, and all formats in other files, stay at their places. Measured in Excel.
    pub(super) fn points(self, series: &mut Series, old: Option<CellRange>, follow: bool) {
        if series.look.points.is_empty() || series.pivot.is_some() {
            return;
        }
        let (Some(old), Some(new)) = (old, series.values) else {
            series.look.points.clear();
            return;
        };
        let upright = |range: CellRange| range.column_count == 1;
        let count = new.row_count.max(new.column_count);
        let place = |point: u32| {
            let (row, column) = if upright(old) {
                (old.first_row + point, old.first_column)
            } else {
                (old.first_row, old.first_column + point)
            };
            let table = old.table;
            let at = self.place(CellAddress { table, row, column })?;
            (at.table == new.table && contains(new, at.row, at.column)).then(|| {
                if upright(new) {
                    at.row - new.first_row
                } else {
                    at.column - new.first_column
                }
            })
        };
        let automatic = |point: u32, look: &PointLook| {
            let color = ChartColor::automatic(point as usize);
            look.shape.fill == Some(ChartFill::Solid(color))
        };
        let points = std::mem::take(&mut series.look.points).into_iter();
        let (chosen, mut kept): (BTreeMap<_, _>, BTreeMap<_, _>) =
            points.partition(|(point, look)| follow && !automatic(*point, look));
        kept.retain(|&point, _| point < count);
        let moved = chosen.into_iter();
        kept.extend(moved.filter_map(|(point, look)| Some((place(point)?, look))));
        series.look.points = kept;
    }

    fn shown_chart(self, chart: &mut Chart, follow: bool) -> Result<()> {
        for series in &mut chart.series {
            // A report names and orders the series of its chart itself.
            if let Some(pivot) = &mut series.pivot {
                let ranges = [
                    &mut series.values,
                    &mut series.categories,
                    &mut pivot.name_cells,
                ];
                for range in ranges.into_iter().flatten() {
                    *range = self.shown_range(*range)?;
                }
                continue;
            }
            let old = series.values;
            for range in [&mut series.values, &mut series.categories] {
                *range = range.map(|own| self.kept_range(own)).transpose()?.flatten();
            }
            self.points(series, old, follow);
            if let Some(at) = series.name_cell {
                series.name_cell = self.kept_range(single(at))?.map(first);
                if series.name_cell.is_none() {
                    series.name = LOST_REFERENCE.into();
                }
            }
            for bars in &mut series.look.errors {
                let ErrorAmount::Own { plus, minus } = &mut bars.amount else {
                    continue;
                };
                for source in [plus, minus].into_iter().flatten() {
                    if let ErrorSource::Cells(range) = source {
                        *source = self
                            .kept_range(*range)?
                            .map_or(ErrorSource::Lost, ErrorSource::Cells);
                    }
                }
            }
        }
        // With no name left Excel numbers all series instead of showing the error.
        let nameless = |series: &Series| {
            series.name_cell.is_none() && (series.name.is_empty() || series.name == LOST_REFERENCE)
        };
        if chart.series.iter().all(nameless) {
            for series in &mut chart.series {
                series.name.clear();
            }
        }
        chart.validate()
    }

    /// A newer chart drops a series without values, as in Excel. False when none would be left, which
    /// empties the chart there, or when the file has more in the chart than the model.
    fn shown_extended(self, chart: &mut ExtendedChart, partial: bool) -> Result<bool> {
        let mut gone = vec![false; chart.series.len()];
        for (gone, series) in gone.iter_mut().zip(&mut chart.series) {
            let named = series.name_cells.is_some();
            let valued = series.values.is_some();
            let ranges = [
                &mut series.values,
                &mut series.categories,
                &mut series.name_cells,
            ];
            for range in ranges {
                *range = range.map(|own| self.kept_range(own)).transpose()?.flatten();
            }
            if named && series.name_cells.is_none() {
                series.name.clear();
            }
            *gone = valued && series.values.is_none();
        }
        if gone.contains(&true) {
            let lost = gone.clone();
            for (gone, series) in gone.iter_mut().zip(&chart.series) {
                if let ExtendedKind::ParetoLine { owner } = series.kind {
                    *gone |= lost.get(owner as usize).copied().unwrap_or(true);
                }
            }
            if partial || !gone.contains(&false) {
                return Ok(false);
            }
            for series in &mut chart.series {
                if let ExtendedKind::ParetoLine { owner } = &mut series.kind {
                    let before = gone.iter().take(*owner as usize);
                    *owner -= before.filter(|gone| **gone).count() as u32;
                }
            }
            let mut gone = gone.iter();
            chart.series.retain(|_| gone.next() != Some(&true));
        }
        let axes = chart.axes.iter_mut().filter_map(|axis| axis.title.as_mut());
        for at in (chart.title.iter_mut().chain(axes)).filter_map(|title| title.cell.as_mut()) {
            *at = first(self.shown_range(single(*at))?);
        }
        Ok(chart.validate().is_ok())
    }

    /// `place` is the worksheet with the drawing and its number there.
    fn shown_cells(
        self,
        drawing: &mut SheetDrawing,
        place: Option<(ObjectId, usize)>,
        follow: bool,
    ) -> Result<()> {
        if let Self::Rows { .. } = self {
            return match &mut drawing.graphic {
                SheetGraphic::Chart(chart) => self.shown_chart(chart, follow),
                _ => Ok(()),
            };
        }
        let owner = place.map(|(sheet, _)| sheet);
        match &mut drawing.graphic {
            SheetGraphic::Chart(chart) => self.shown_chart(chart, follow)?,
            SheetGraphic::Extended(chart) => {
                if !self.shown_extended(chart, drawing.partial)? {
                    return Err(match place {
                        Some((sheet, drawing)) => ModelError::ChartInUse { sheet, drawing },
                        None => ModelError::InvalidChart,
                    });
                }
            }
            SheetGraphic::Control(control) => {
                if let Some(id) = owner {
                    self.check_control(control, id)?;
                }
                self.shown_control(control)?;
            }
            _ => {}
        }
        if drawing.untracked {
            return Err(ModelError::Restricted {
                object: owner,
                level: Capability::Preserve,
                reason: DiagnosticKind::UnsupportedObject,
            });
        }
        for range in &mut drawing.references {
            *range = range.map(|own| self.kept_range(own)).transpose()?.flatten();
        }
        Ok(())
    }

    // An object that cannot follow would end up beside other cells, so the edit is refused.
    fn check_control(self, control: &Control, id: ObjectId) -> Result<()> {
        let moves = matches!(self, Self::Structure { sheet, .. } if sheet == id);
        match control.kind {
            ControlKind::Unknown { bound } if bound || moves => Err(ModelError::Restricted {
                object: Some(id),
                level: Capability::Preserve,
                reason: DiagnosticKind::UnsupportedObject,
            }),
            _ => Ok(()),
        }
    }

    // A control whose cell is deleted loses the link, as Excel shows #REF! there.
    fn shown_control(self, control: &mut Control) -> Result<()> {
        let follow = |range| match self.reference(range) {
            Err(ModelError::InvalidRange(_)) if matches!(self, Self::Transfer { .. }) => {
                Ok(Some(range))
            }
            other => other,
        };
        if let Some(link) = control.link {
            control.link = follow(single(link))?.map(first);
            control.broken_link = control.link.is_none();
        }
        if let Some(items) = control.items_mut()
            && let Some(range) = *items
        {
            *items = follow(range)?;
        }
        Ok(())
    }

    /// Charts on tabs of their own, each with the part of its tab.
    pub(super) fn tabs(self, model: &Model) -> Result<Vec<(String, Vec<SheetDrawing>)>> {
        let mut changed = Vec::new();
        let follow = model.chart_points_follow();
        if !self.changes_drawings(follow) {
            return Ok(changed);
        }
        for tab in model.other_tabs() {
            let mut drawings = tab.drawings.clone();
            for drawing in &mut drawings {
                self.shown_cells(drawing, None, follow)?;
            }
            if drawings != tab.drawings {
                changed.push((tab.part.clone(), drawings));
            }
        }
        Ok(changed)
    }

    /// Sorted rows take the formats of their points along.
    fn changes_drawings(self, follow: bool) -> bool {
        self.changes_targets() || follow && matches!(self, Self::Rows { .. })
    }

    pub(super) fn drawings(self, model: &Model, plans: &mut Tables) -> Result<()> {
        let follow = model.chart_points_follow();
        if !self.changes_drawings(follow) {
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
            for (index, drawing) in drawings.iter_mut().enumerate() {
                self.shown_cells(drawing, Some((id, index)), follow)?;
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
