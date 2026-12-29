//! ECMA-376 Part 1 §21.2 and Part 4, dml-chart.xsd.
use eoc_model::{Axes, Chart, ChartKind};

use crate::{Conformance, Error, Result};

mod read;
mod write;

#[cfg(test)]
mod tests;

pub(super) use read::read_bound;
pub use read::read_ooxml;
pub use write::write_ooxml;

const STRICT: &str = "http://purl.oclc.org/ooxml/drawingml/chart";
const TRANSITIONAL: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";

pub(super) fn namespace(class: Conformance) -> &'static str {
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
            ChartKind::Column | ChartKind::Line | ChartKind::Area => Some(Self::Category),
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
    let mut pie = false;
    for series in &chart.series {
        if series.kind == ChartKind::Pie && std::mem::replace(&mut pie, true) {
            return Err(invalid);
        }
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
