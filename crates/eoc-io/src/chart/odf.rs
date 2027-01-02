//! ODF 1.2 Part 1 and ODF 1.3/1.4 Part 3 §§11, 19, 20.
mod cache;
pub(crate) mod local;
mod look;
mod losses;
mod plain;
mod read;
mod reduce;
mod relocate;
mod styles;
#[cfg(test)]
mod tests;
mod write;

pub(crate) use losses::{check, on, rules};
pub(crate) use plain::{listed_or_several, plain};
pub(crate) use read::read_noted;
pub use read::read_odf;
pub(crate) use reduce::reduce;
pub(crate) use relocate::{Moves, relocate};
pub use write::write_odf;

use eoc_model::{
    Axes, CellRange, Chart, ChartDetail, ChartKind, ChartLoss, ModelError, ObjectId, Stacking,
    Trendline, View3d,
};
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

/// Series that change places between a chart and its file. Office stores areas that hide each other
/// from front to back, for each axis on its own, and reads areas of 100 % in the same way.
fn swaps(chart: &Chart) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    for secondary in [false, true] {
        let own = |index: &usize| {
            let item = &chart.series[*index];
            item.kind == ChartKind::Area
                && item.stacking != Stacking::Stacked
                && item.secondary == secondary
        };
        let areas: Vec<_> = (0..chart.series.len()).filter(own).collect();
        let half = areas.len() / 2;
        let back = areas.iter().rev().copied();
        pairs.extend(areas.iter().copied().zip(back).take(half));
    }
    pairs
}

/// From the order of a chart to that of its file, and back.
fn turn(chart: &mut Chart) {
    for (a, b) in swaps(chart) {
        chart.series.swap(a, b);
    }
}

fn lost(object: ObjectId, loss: ChartLoss) -> Error {
    Error::Model(ModelError::chart_loss(object, None, loss))
}

struct Plot {
    horizontal: bool,
    secondary: bool,
    categories: [Option<CellRange>; 2],
}

impl Plot {
    fn from_chart(chart: &Chart, version: OdfVersion) -> std::result::Result<Self, ChartLoss> {
        if chart.series.is_empty() {
            return Err(ChartDetail::NoSeries.into());
        }
        // chart:vertical is a property of the plot area, not of individual series.
        let horizontal = chart.series.iter().any(|s| s.kind == ChartKind::Bar);
        let mut categories = [None; 2];
        let mut secondary = chart.secondary != Axes::default();
        for (place, series) in chart.series.iter().enumerate() {
            let lost = |detail| {
                Err(ChartLoss {
                    series: Some(place as u32),
                    detail,
                })
            };
            let old = version == OdfVersion::V1_2;
            let later = matches!(
                series.trendline,
                Some(Trendline::Polynomial(_) | Trendline::MovingAverage(_))
            );
            let pies = series.kind == ChartKind::Pie && place > 0;
            for (found, detail) in [
                (
                    horizontal && series.kind == ChartKind::Column,
                    ChartDetail::MixedBars,
                ),
                (series.pivot.is_some(), ChartDetail::PivotTable),
                (series.values.is_none(), ChartDetail::LostValues),
                (series.level_count() > 1, ChartDetail::CategoryLevels),
                (pies, ChartDetail::HiddenSeries),
                (old && series.labels.series, ChartDetail::SeriesInLabels),
                (old && later, ChartDetail::Trendline),
            ] {
                if found {
                    return lost(detail);
                }
            }
            secondary |= series.secondary;
            if series.kind != ChartKind::Scatter {
                let slot = &mut categories[usize::from(series.secondary)];
                if slot.is_some_and(|previous| previous != series.categories) {
                    return lost(ChartDetail::SeriesCategories);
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
