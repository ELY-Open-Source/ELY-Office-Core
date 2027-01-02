//! Pies with depth: a lying disc before an eye. Measured in Excel 16.0.20625.

use super::{
    Builder, ChartHit, ChartKind, ChartPoint, Result,
    depth::{Depth, Space, middle},
    fit::{self, Slice},
    ink,
    series::{Share, exploded, shares},
};
use eoc_model::View3d;
use std::f64::consts::{PI, TAU};
use std::mem::size_of;

/// The thickness of a disc over its diameter when its height is 100 percent.
const THICK: f64 = 0.12;
/// The arc of one flat face of the wall.
const STEP: f64 = TAU / 180.;

/// Sides that stand in for the rim where a label meets it.
const RIM: u32 = 180;

/// A slice of the disc in pixels.
#[derive(Clone, Copy, Debug)]
struct Piece {
    share: Share,
    /// Where its sides meet, half way up.
    tip: Space,
    radius: f64,
    half: f64,
    ends: [f64; 2],
}

impl Piece {
    fn angle(&self) -> f64 {
        self.ends[0].midpoint(self.ends[1])
    }

    fn at(&self, radius: f64, angle: f64, level: f64) -> Space {
        let (sin, cos) = angle.sin_cos();
        let [x, y, z] = self.tip;
        [x + radius * sin, y + level, z - radius * cos]
    }

    /// How far the slice stands from the front, in radians. Pieces at the back are drawn first.
    fn behind(&self) -> f64 {
        let away = (self.angle() - PI).rem_euclid(TAU);
        away.min(TAU - away) - 0.5 * (self.ends[1] - self.ends[0])
    }

    fn slice(&self, depth: Depth) -> Slice {
        let angle = self.angle();
        let seen = |radius, angle, level| depth.project(self.at(radius, angle, level));
        let (top, radius) = (self.half, self.radius);
        let front = angle.cos() < 0.;
        let low = if front { -top } else { top };
        let tip = seen(0., 0., top);
        let middle = seen(0., 0., low);
        let side = seen(radius, 0.5 * PI, top);
        let end = seen(radius, if front { PI } else { 0. }, low);
        Slice {
            fraction: self.share.fraction,
            tip,
            arc: seen(radius, angle, top),
            ends: fit::sides(angle, self.share.fraction).map(|side| seen(radius, side, top)),
            center: seen(0.5 * radius, angle, top),
            outside: [middle, seen(radius, angle, low)],
            angle,
            radii: [(side.x - tip.x).abs(), (end.y - middle.y).abs()],
            rim: (0..RIM)
                .map(|i| seen(radius, f64::from(i) / f64::from(RIM) * TAU, top))
                .collect(),
        }
    }
}

impl Builder<'_> {
    pub(super) fn disc(&mut self, view: &View3d, series: usize, shrunk: bool) -> Result<()> {
        let source = &self.chart.series[series];
        let row = &self.data.series[series];
        let shares = shares(row)?;
        if shares.is_empty() {
            return Ok(());
        }
        let furthest = (0..row.values.len()).map(|point| exploded(source, point));
        let apart = 1. + furthest.fold(0., f64::max);
        let mut room = self.plot;
        if shrunk {
            let less = |free: f64| 0.5 * (0.125 * free + 2.68 * ink::PX_PER_PT).min(0.5 * free);
            let (x, y) = (less(room.right - room.left), less(room.bottom - room.top));
            (room.left, room.right) = (room.left + x, room.right - x);
            (room.top, room.bottom) = (room.top + y, room.bottom - y);
        }
        let high = f64::from(view.height.unwrap_or(100)) / 100.;
        let thick = THICK * high / apart;
        let (diameter, depth) = Depth::disc(view, thick, room);
        self.depth = Some(depth);
        let radius = 0.5 * diameter / apart;
        let first = f64::from(view.rotation).to_radians();
        let center = room.center();
        let mut pieces = Vec::with_capacity(shares.len());
        for share in shares {
            let ends = share.ends.map(|end| end + first);
            let (sin, cos) = ends[0].midpoint(ends[1]).sin_cos();
            let away = radius * exploded(source, share.point);
            let piece = Piece {
                share,
                tip: [center.x + away * sin, -center.y, -away * cos],
                radius,
                half: 0.5 * thick * diameter,
                ends,
            };
            let at = depth.project(piece.at(0.6 * radius, piece.angle(), piece.half));
            self.reserve(size_of::<ChartPoint>() + size_of::<Piece>())?;
            let ink = self.point_ink(series, Some(share.point));
            self.points.push(ChartPoint {
                series,
                point: share.point,
                kind: ChartKind::Pie,
                position: at,
                anchor: at,
                rgba: ink.plain().unwrap_or([0; 4]),
            });
            pieces.push((piece, self.points[self.points.len() - 1]));
        }
        let mut order = pieces.clone();
        order.sort_by(|(a, _), (b, _)| b.behind().total_cmp(&a.behind()));
        for (piece, point) in &order {
            self.piece(piece, *point, apart > 1.)?;
        }
        for (piece, point) in pieces {
            let hit = ChartHit {
                series,
                point: Some(point.point),
            };
            self.data_label(point, hit, piece.share.value, Some(piece.slice(depth)))?;
        }
        Ok(())
    }

    fn piece(&mut self, piece: &Piece, point: ChartPoint, apart: bool) -> Result<()> {
        let depth = self.depth.ok_or_else(super::invalid)?;
        let (ink, pen) = self.bar_look(point);
        let (radius, top) = (piece.radius, piece.half);
        let mut faces = Vec::new();
        // Slices that touch each other hide the faces between them.
        if apart && piece.share.fraction < 1. {
            for (end, side) in piece.ends.into_iter().zip([-1., 1.]) {
                let face = vec![
                    piece.at(0., end, top),
                    piece.at(radius, end, top),
                    piece.at(radius, end, -top),
                    piece.at(0., end, -top),
                ];
                faces.push((face, [side * end.cos(), 0., side * end.sin()]));
            }
        }
        for (face, normal) in &faces {
            if depth.faces(*normal, face[0]) {
                // Excel lights the sides of a slice from behind.
                self.face(point, face, normal.map(|v| -v), &ink)?;
                if let Some(pen) = &pen {
                    self.edges(point, face, pen)?;
                }
            }
        }
        let [start, end] = piece.ends;
        let count = ((end - start) / STEP).ceil().max(1.) as usize;
        let angle = |i: usize| start + (end - start) * i as f64 / count as f64;
        let wall = |from: usize, to: usize| -> Vec<Space> {
            let upper = (from..=to).map(|i| piece.at(radius, angle(i), top));
            let lower = (from..=to).rev().map(|i| piece.at(radius, angle(i), -top));
            upper.chain(lower).collect()
        };
        let shown: Vec<Option<Space>> = (0..count)
            .map(|i| {
                let (sin, cos) = angle(i).midpoint(angle(i + 1)).sin_cos();
                let normal = [sin, 0., -cos];
                depth
                    .faces(normal, middle(&wall(i, i + 1)))
                    .then_some(normal)
            })
            .collect();
        let solid = ink.plain().is_some_and(|[.., a]| a == 255);
        let mut run = None;
        for i in 0..=count {
            let normal = shown.get(i).copied().flatten();
            if let Some(normal) = normal {
                run.get_or_insert(i);
                // Each face reaches below the next one, which leaves no seam.
                let more = solid && shown.get(i + 1).is_some_and(Option::is_some);
                self.face(point, &wall(i, i + 1 + usize::from(more)), normal, &ink)?;
            } else if let (Some(from), Some(pen)) = (run.take(), &pen) {
                self.edges(point, &wall(from, i), pen)?;
            }
        }
        for (level, normal) in [(top, [0., 1., 0.]), (-top, [0., -1., 0.])] {
            let arc = (0..=count).map(|i| piece.at(radius, angle(i), level));
            let tip = (piece.share.fraction < 1.).then(|| piece.at(0., 0., level));
            let face: Vec<Space> = arc.chain(tip).collect();
            if depth.faces(normal, face[0]) {
                self.face(point, &face, normal, &ink)?;
                if let Some(pen) = &pen {
                    self.edges(point, &face, pen)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Point, Rect, fit::Rim};
    use super::*;

    /// A disc in a chart of 428.4 by 254 points, with labels that are so wide and 14 points high.
    struct Seen {
        elevation: i8,
        rotation: u16,
        shares: &'static [f64],
        wide: f64,
        /// Labels take space around the disc.
        shrunk: bool,
    }

    const FOUR: Seen = Seen {
        elevation: 30,
        rotation: 0,
        shares: &[0.4, 0.25, 0.2, 0.15],
        wide: 15.1,
        shrunk: true,
    };
    const FIVE: Seen = Seen {
        shares: &[0.2; 5],
        wide: 19.8,
        ..FOUR
    };

    /// The largest distance from Excel's labels, whose middles are to the right and down from the
    /// middle of the chart.
    fn furthest(
        seen: &Seen,
        theirs: &[[f64; 2]],
        place: impl Fn(&Slice, [f64; 2]) -> Point,
    ) -> f64 {
        let pt = ink::PX_PER_PT;
        let size = [406.4, 232.].map(|free| {
            let taken = if seen.shrunk {
                0.875 * free - 2.68
            } else {
                free
            };
            0.5 * taken * pt
        });
        let room = Rect {
            left: -size[0],
            top: -size[1],
            right: size[0],
            bottom: size[1],
        };
        let view = View3d {
            elevation: seen.elevation,
            ..View3d::default()
        };
        let (diameter, depth) = Depth::disc(&view, THICK, room);
        let mut start = f64::from(seen.rotation).to_radians();
        let mut furthest = 0_f64;
        assert_eq!(seen.shares.len(), theirs.len());
        for (&share, [x, y]) in seen.shares.iter().zip(theirs) {
            let ends = [start, start + share * TAU];
            start = ends[1];
            let piece = Piece {
                share: Share {
                    point: 0,
                    value: share,
                    fraction: share,
                    ends,
                },
                tip: [0.; 3],
                radius: 0.5 * diameter,
                half: 0.5 * THICK * diameter,
                ends,
            };
            let at = place(&piece.slice(depth), [0.5 * seen.wide * pt, 7. * pt]);
            furthest = furthest.max((at.x / pt - x).hypot(at.y / pt - y));
        }
        furthest
    }

    // All places are those of Excel 16.0.20625 for letters of nine points.
    #[test]
    fn labels_with_a_stated_place_stand_on_a_disc_where_excel_puts_them() {
        let whole = Seen {
            shrunk: false,
            ..FOUR
        };
        let middles = [[86.6, -51.7], [-14.5, 8.1], [-92.7, -39.], [-38.4, -74.4]];
        assert!(furthest(&whole, &middles, |slice, _| slice.center) < 4.5);
        let inside = [
            [156.6, -61.8],
            [-30.7, 54.4],
            [-172.8, -39.],
            [-62.9, -96.5],
        ];
        let place = |slice: &Slice, half| slice.beside(half, Rim::Inside);
        assert!(furthest(&whole, &inside, place) < 4.5);
        let outside = [
            [162.1, -56.8],
            [-38.2, 106.5],
            [-173.5, 0.4],
            [-73.8, -99.5],
        ];
        let place = |slice: &Slice, half| slice.beside(half, Rim::Outside);
        assert!(furthest(&FOUR, &outside, place) < 4.5);
    }

    #[test]
    fn labels_that_excel_places_itself_end_at_the_rim_as_it_is_drawn() {
        let four = [[125.7, -57.7], [-27.4, 48.], [-149.6, -33.7], [-51.4, -84.]];
        let turned = [
            [139.3, -44.2],
            [76.3, 39.],
            [-118., 22.5],
            [-117.2, -61.5],
            [17., -87.],
        ];
        let high = [
            [82.9, -21.],
            [45.4, 60.],
            [-67.9, 40.5],
            [-76.2, -39.],
            [13.9, -84.],
        ];
        let from_above = Seen {
            elevation: 60,
            rotation: 45,
            wide: 39.,
            ..FIVE
        };
        let place = |slice: &Slice, half| slice.inside(half, 1.).0;
        for (seen, theirs) in [
            (&FOUR, &four[..]),
            (
                &Seen {
                    rotation: 45,
                    ..FIVE
                },
                &turned,
            ),
            (&from_above, &high),
        ] {
            let off = furthest(seen, theirs, place);
            assert!(off < 3., "{} {}: {off:.1}", seen.elevation, seen.rotation);
        }
    }

    /// Not yet Excel's places: at this low angle some labels are still up to six points away.
    #[test]
    fn labels_on_a_nearly_flat_disc_are_no_further_from_excel_than_at_present() {
        let low = Seen {
            elevation: 15,
            ..FIVE
        };
        let theirs = [
            [52.3, -59.2],
            [151.3, -28.5],
            [-0.2, -4.5],
            [-151.7, -28.5],
            [-52.7, -59.2],
        ];
        let off = furthest(&low, &theirs, |slice, half| slice.inside(half, 1.).0);
        assert!(off < 6.5, "{off:.1}");
    }
}
