//! ECMA-376 Part 1 §21.2 and Part 4, dml-chart.xsd.
use eoc_model::{Axes, Chart, ChartKind};

use crate::{Conformance, Error, Result};

mod merge;
mod order;
mod read;
mod write;

#[cfg(test)]
mod tests;

pub(crate) use merge::{Target, patch};
pub(crate) use read::Notes;
pub use read::read_ooxml;
pub(crate) use read::{CHARTEX, Names, Styles, read_bound, read_extended};
pub(crate) use write::patch_extended;
pub use write::write_ooxml;

const STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/chart";
const TRANSITIONAL: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";

/// Built-in display units of a value axis, ECMA-376 Part 1 §21.2.3.4.
const UNITS: [(&str, f64); 9] = [
    ("hundreds", 1e2),
    ("thousands", 1e3),
    ("tenThousands", 1e4),
    ("hundredThousands", 1e5),
    ("millions", 1e6),
    ("tenMillions", 1e7),
    ("hundredMillions", 1e8),
    ("billions", 1e9),
    ("trillions", 1e12),
];

pub(crate) fn namespace(class: Conformance) -> &'static str {
    match class {
        Conformance::Strict => STRICT,
        Conformance::Transitional => TRANSITIONAL,
    }
}

// Axes use physical x/y order, even for horizontal bars.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plane {
    Category,
    Horizontal,
    Scatter,
}

impl Plane {
    fn for_kind(kind: ChartKind) -> Option<Self> {
        match kind {
            ChartKind::Column
            | ChartKind::Line
            | ChartKind::Area
            | ChartKind::Radar
            | ChartKind::FilledRadar => Some(Self::Category),
            ChartKind::Bar => Some(Self::Horizontal),
            ChartKind::Scatter => Some(Self::Scatter),
            ChartKind::Pie | ChartKind::Doughnut => None,
        }
    }

    fn axis_names(self) -> [&'static str; 2] {
        match self {
            Self::Category => ["catAx", "valAx"],
            Self::Horizontal => ["valAx", "catAx"],
            Self::Scatter => ["valAx", "valAx"],
        }
    }
}

fn planes(chart: &Chart, invalid: Error) -> Result<[Option<Plane>; 2]> {
    if chart.series.is_empty() {
        return Err(invalid);
    }
    let mut planes = [None; 2];
    for series in &chart.series {
        if let Some(plane) = Plane::for_kind(series.kind) {
            let slot = &mut planes[usize::from(series.secondary)];
            if slot.is_some_and(|old| old != plane) {
                return Err(invalid);
            }
            *slot = Some(plane);
        }
    }
    for (plane, axes) in planes.iter().zip([&chart.primary, &chart.secondary]) {
        if plane.is_none() && *axes != Axes::default() {
            return Err(invalid);
        }
    }
    Ok(planes)
}

fn valid_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}
