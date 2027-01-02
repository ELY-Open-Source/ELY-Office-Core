//! ODF 1.2 Part 1 and ODF 1.3/1.4 Part 3 §§11, 19, 20.
mod cache;
pub(crate) mod local;
mod look;
mod plain;
mod read;
mod styles;
#[cfg(test)]
mod tests;
mod write;

pub(crate) use plain::{listed_or_several, plain};
pub(crate) use read::read_noted;
pub use read::read_odf;
pub use write::write_odf;

use eoc_model::{Axes, CellRange, Chart, ChartKind, Trendline, View3d};
use roxmltree::Node;

use crate::{Error, OdfVersion, Result};

const CHART: &str = "urn:oasis:names:tc:opendocument:xmlns:chart:1.0";

fn single<'a, 'i>(parent: Node<'a, 'i>, ns: &str, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut nodes = parent.children().filter(|n| n.has_tag_name((ns, name)));
    let first = nodes.next();
    if nodes.next().is_some() {
        return Err(Error::Unsupported);
    }
    Ok(first)
}

fn required<'a, 'i>(parent: Node<'a, 'i>, ns: &str, name: &str) -> Result<Node<'a, 'i>> {
    single(parent, ns, name)?.ok_or(Error::InvalidXml)
}

/// ODF says that a chart has depth, and holds no angles. This is Excel's view of a new chart.
fn usual_view(rows: bool) -> View3d {
    View3d {
        elevation: 15,
        rotation: 20,
        right_angled: true,
        rows,
        ..View3d::default()
    }
}

/// The same for a pie, whose first slice starts at the rotation.
fn usual_disc(rotation: u16) -> View3d {
    View3d {
        elevation: 30,
        rotation: rotation % 360,
        ..View3d::default()
    }
}

/// What ODF keeps of a view.
fn kept_view(chart: &Chart) -> Option<View3d> {
    let view = chart.look.view?;
    let disc = chart.series.iter().all(|s| s.kind == ChartKind::Pie);
    Some(if disc {
        usual_disc(view.rotation)
    } else {
        usual_view(view.rows)
    })
}

struct Plot {
    horizontal: bool,
    secondary: bool,
    categories: [Option<CellRange>; 2],
}

impl Plot {
    fn from_chart(chart: &Chart, version: OdfVersion, invalid: Error) -> Result<Self> {
        if chart.series.is_empty() {
            return Err(invalid);
        }
        // chart:vertical is a property of the plot area, not of individual series.
        let horizontal = chart.series.iter().any(|s| s.kind == ChartKind::Bar);
        let mut categories = [None; 2];
        let mut secondary = chart.secondary != Axes::default();
        for series in &chart.series {
            if (horizontal && series.kind == ChartKind::Column)
                || series.pivot.is_some()
                || series.level_count() > 1
                || (series.kind == ChartKind::Pie && chart.series.len() > 1)
                || (version == OdfVersion::V1_2
                    && (series.labels.series
                        || matches!(
                            series.trendline,
                            Some(Trendline::Polynomial(_) | Trendline::MovingAverage(_))
                        )))
            {
                return Err(invalid);
            }
            secondary |= series.secondary;
            if series.kind != ChartKind::Scatter {
                let slot = &mut categories[usize::from(series.secondary)];
                if slot.is_some_and(|previous| previous != series.categories) {
                    return Err(invalid);
                }
                *slot = Some(series.categories);
            }
        }
        Ok(Self {
            horizontal,
            secondary,
            categories: categories.map(Option::flatten),
        })
    }
}
