//! Static cell fonts, fills, borders and alignment. One record is shared by every cell that uses it.
use std::ops::Range;
use std::sync::Arc;

use super::{Table, TableError, WorksheetGrid};
use crate::Format;

type Rgb = [u8; 3];

/// ECMA-376-1 §18.18.55 without `none` and `solid`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum FillPattern {
    DarkGray,
    MediumGray,
    LightGray,
    Gray125,
    Gray0625,
    DarkHorizontal,
    DarkVertical,
    DarkDown,
    DarkUp,
    DarkGrid,
    DarkTrellis,
    LightHorizontal,
    LightVertical,
    LightDown,
    LightUp,
    LightGrid,
    LightTrellis,
}

/// The offset is in 1/100000 of the gradient.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct GradientStop<C = Rgb> {
    pub offset: u32,
    pub rgb: C,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum CellFill<C = Rgb> {
    Solid(C),
    Pattern {
        pattern: FillPattern,
        ink: C,
        paper: C,
    },
    /// Clockwise angle in 1/60000 degree. Zero runs from left to right.
    Linear {
        angle: i32,
        stops: Vec<GradientStop<C>>,
    },
    /// Left, top, right and bottom of the inner rectangle, in 1/100000 of the cell.
    Path {
        inner: [u32; 4],
        stops: Vec<GradientStop<C>>,
    },
}

impl<C: Copy> CellFill<C> {
    /// The same fill in other colors.
    pub fn map<D>(&self, color: impl Fn(C) -> D) -> CellFill<D> {
        let recolored = |stops: &[GradientStop<C>]| {
            let stops = stops.iter().map(|stop| GradientStop {
                offset: stop.offset,
                rgb: color(stop.rgb),
            });
            stops.collect()
        };
        match self {
            Self::Solid(own) => CellFill::Solid(color(*own)),
            Self::Pattern {
                pattern,
                ink,
                paper,
            } => CellFill::Pattern {
                pattern: *pattern,
                ink: color(*ink),
                paper: color(*paper),
            },
            Self::Linear { angle, stops } => CellFill::Linear {
                angle: *angle,
                stops: recolored(stops),
            },
            Self::Path { inner, stops } => CellFill::Path {
                inner: *inner,
                stops: recolored(stops),
            },
        }
    }
}

/// Declared from the weakest to the strongest style of equal width, after CSS 2.2 §17.6.2.1.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum LineStyle {
    Inset,
    Groove,
    Outset,
    Ridge,
    Hair,
    Dotted,
    DashDotDot,
    DashDot,
    SlantDashDot,
    Dashed,
    Solid,
    Double,
}

/// The width covers the whole line, including the gap of a double line.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct BorderLine<C = Rgb> {
    pub width_emu: u32,
    pub style: LineStyle,
    pub rgb: C,
}

impl<C> BorderLine<C> {
    pub fn map<D>(self, color: impl FnOnce(C) -> D) -> BorderLine<D> {
        BorderLine {
            width_emu: self.width_emu,
            style: self.style,
            rgb: color(self.rgb),
        }
    }
}

impl BorderLine {
    /// The wider line wins, then the stronger style, then the line of the left or upper cell.
    pub fn resolve(first: Option<Self>, second: Option<Self>) -> Option<Self> {
        match (first, second) {
            (Some(a), Some(b)) if (b.width_emu, b.style) > (a.width_emu, a.style) => Some(b),
            (Some(a), _) => Some(a),
            (None, b) => b,
        }
    }
}

/// Left and right follow the column order, so both mirror in a right-to-left worksheet.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CellBorders {
    pub left: Option<BorderLine>,
    pub top: Option<BorderLine>,
    pub right: Option<BorderLine>,
    pub bottom: Option<BorderLine>,
    /// From the top left to the bottom right.
    pub down: Option<BorderLine>,
    /// From the bottom left to the top right.
    pub up: Option<BorderLine>,
}

impl CellBorders {
    /// The lines that both cells have.
    pub(super) fn shared(&self, other: &Self) -> Self {
        let both = |a: Option<BorderLine>, b: Option<BorderLine>| a.filter(|_| a == b);
        Self {
            left: both(self.left, other.left),
            top: both(self.top, other.top),
            right: both(self.right, other.right),
            bottom: both(self.bottom, other.bottom),
            down: both(self.down, other.down),
            up: both(self.up, other.up),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum CellHorizontal {
    /// Follows the type of the value.
    #[default]
    General,
    Left,
    Center,
    Right,
    Fill,
    Justify,
    CenterAcross,
    Distributed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum CellVertical {
    Top,
    Center,
    #[default]
    Bottom,
    Justify,
    Distributed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CellAlignment {
    pub horizontal: CellHorizontal,
    pub vertical: CellVertical,
    pub indent_emu: u32,
    /// Counterclockwise degrees from -179 to 180. Quarter turns use the cell direction.
    pub rotation: i16,
    /// Upright characters below each other.
    pub stacked: bool,
    pub shrink: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct CellLook {
    /// What differs from the default text of the workbook. The grid keeps the weight.
    pub font: Format,
    pub fill: Option<CellFill>,
    pub borders: CellBorders,
    pub alignment: CellAlignment,
    /// Shows TRUE and FALSE as a check box. Other values keep their text.
    pub check_box: bool,
}

impl CellLook {
    /// Fills and borders print in cells without a value. Alignment alone does not.
    pub fn is_visible(&self) -> bool {
        self.fill.is_some() || self.borders != CellBorders::default()
    }

    pub(super) fn validate(&self) -> Result<(), TableError> {
        let stops = match &self.fill {
            Some(CellFill::Linear { stops, .. }) => Some(stops),
            Some(CellFill::Path { inner, stops }) => {
                if inner.iter().any(|&edge| edge > 100_000)
                    || inner[0] > inner[2]
                    || inner[1] > inner[3]
                {
                    return Err(TableError::InvalidLayout);
                }
                Some(stops)
            }
            _ => None,
        };
        if stops.is_some_and(|stops| {
            stops.is_empty()
                || stops.iter().any(|stop| stop.offset > 100_000)
                || !stops.is_sorted_by_key(|stop| stop.offset)
        }) {
            return Err(TableError::InvalidLayout);
        }
        let b = &self.borders;
        let lines = [b.left, b.top, b.right, b.bottom, b.down, b.up];
        if lines
            .into_iter()
            .flatten()
            .any(|line| line.width_emu == 0 || line.width_emu > 12_700 * 72)
            || !(-179..=180).contains(&self.alignment.rotation)
            || matches!(self.alignment.rotation, -90 | 90)
            || self.alignment.stacked && self.alignment.rotation != 0
            || self.font.bold.is_some()
            || self
                .font
                .font_family
                .as_ref()
                .is_some_and(|name| name.trim().is_empty())
        {
            return Err(TableError::InvalidLayout);
        }
        Ok(())
    }
}

/// Rows, columns and the shared look of one part of a range.
pub type LookPart<'a> = (Range<u32>, Range<u32>, Option<&'a CellLook>);
pub(super) type Patch = (Range<u32>, Range<u32>, Option<Arc<CellLook>>);

fn patch(rows: Range<u32>, columns: Range<u32>, look: CellLook) -> Patch {
    let look = (look != CellLook::default()).then(|| Arc::new(look));
    (rows, columns, look)
}

// The first track, the ones between and the last one, without empty or repeated parts.
fn parts(span: Range<u32>) -> impl Iterator<Item = Range<u32>> {
    let last = span.end - 1;
    let first = (span.start < last).then(|| span.start..span.start + 1);
    let middle = (span.start + 1 < last).then(|| span.start + 1..last);
    first
        .into_iter()
        .chain(middle)
        .chain(std::iter::once(last..span.end))
}

impl Table {
    /// The grid with merged outlines kept on the anchor (ODF) or on the outer cells (SpreadsheetML).
    /// The second value lists the anchors whose outline changes along one side.
    pub fn with_anchor_borders(
        &self,
        anchored: bool,
    ) -> Result<(WorksheetGrid, Vec<(u32, u32)>), TableError> {
        let mut grid = self.grid().cloned().unwrap_or_default();
        let mut uneven = Vec::new();
        if grid.anchor_borders == anchored {
            return Ok((grid, uneven));
        }
        grid.anchor_borders = anchored;
        let mut patches = Vec::new();
        for ((r, c), cell) in self.merged_cells() {
            let (rows, columns) = (r..r + cell.row_span, c..c + cell.column_span);
            let anchor = grid.look(r, c).cloned().unwrap_or_default();
            if !anchored {
                if !grid
                    .looks_in(rows.clone(), columns.clone())
                    .iter()
                    .any(|(_, _, look)| {
                        look.is_some_and(|look| look.borders != CellBorders::default())
                    })
                {
                    continue;
                }
                for y in parts(rows.clone()) {
                    for x in parts(columns.clone()) {
                        let mut borders = CellBorders {
                            left: anchor.borders.left.filter(|_| x.start == columns.start),
                            top: anchor.borders.top.filter(|_| y.start == rows.start),
                            right: anchor.borders.right.filter(|_| x.end == columns.end),
                            bottom: anchor.borders.bottom.filter(|_| y.end == rows.end),
                            ..CellBorders::default()
                        };
                        if y.start == rows.start && x.start == columns.start {
                            borders.down = anchor.borders.down;
                            borders.up = anchor.borders.up;
                        }
                        for (rows, columns, look) in grid.looks_in(y.clone(), x) {
                            let mut look = look.cloned().unwrap_or_default();
                            if look.borders != borders {
                                look.borders = borders;
                                patches.push(patch(rows, columns, look));
                            }
                        }
                    }
                }
                continue;
            }
            let mut even = true;
            let mut side = |rows, columns, line: fn(&CellBorders) -> Option<BorderLine>| {
                let pieces = grid.looks_in(rows, columns);
                let mut lines = pieces
                    .iter()
                    .map(|(_, _, look)| look.and_then(|look| line(&look.borders)));
                let first = lines.next().flatten();
                even &= lines.all(|line| line == first);
                first
            };
            let borders = CellBorders {
                left: side(rows.clone(), c..c + 1, |b| b.left),
                top: side(r..r + 1, columns.clone(), |b| b.top),
                right: side(rows.clone(), columns.end - 1..columns.end, |b| b.right),
                bottom: side(rows.end - 1..rows.end, columns, |b| b.bottom),
                ..anchor.borders
            };
            if !even {
                uneven.push((r, c));
            }
            if borders != anchor.borders {
                patches.push(patch(r..r + 1, c..c + 1, CellLook { borders, ..anchor }));
            }
        }
        grid.patch_looks(patches)?;
        Ok((grid, uneven))
    }
}
