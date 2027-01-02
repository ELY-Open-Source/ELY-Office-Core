//! Every setting of a chart that ODF does not hold, by the names of the conversion.
use std::collections::BTreeSet;

use eoc_model::{
    BarShape, CellRange, Chart, ChartDetail, ChartLoss, ChartRules, FormatLoss, ModelError,
    ObjectId, Theme,
};

use super::look::{Stop, styles};
use super::{Plot, kept_view, listed_or_several, lost, plain};
use crate::{OdfVersion, Result};

/// The writer leaves the first group out in silence, and stops at the first of the others.
pub(crate) fn losses(chart: &Chart, theme: Option<&Theme>, version: OdfVersion) -> Vec<ChartLoss> {
    let mut found = Vec::new();
    let look = &chart.look;
    let untitled = look.title.automatic && chart.title.is_empty() && chart.series.len() != 1;
    for (lost, detail) in [
        (look.table.is_some(), ChartDetail::DataTable),
        (look.view != kept_view(chart), ChartDetail::View),
        (untitled, ChartDetail::AutomaticTitle),
    ] {
        if lost {
            found.push(detail.into());
        }
    }
    for (place, series) in chart.series.iter().enumerate() {
        let highest = |body| matches!(body, BarShape::ConeToMax | BarShape::PyramidToMax);
        let errors = &series.look.errors;
        let open = |bars| !listed_or_several(bars);
        for (lost, detail) in [
            (
                series.look.solid.is_some_and(highest),
                ChartDetail::BodyToMaximum,
            ),
            (errors.iter().any(listed_or_several), ChartDetail::ErrorBars),
            (
                errors.iter().any(|bars| !bars.capped && open(bars)),
                ChartDetail::OpenErrorBars,
            ),
        ] {
            if lost {
                found.push(ChartLoss {
                    series: Some(place as u32),
                    detail,
                });
            }
        }
    }
    let chart = plain(chart, theme);
    match Plot::from_chart(&chart, version) {
        Err(loss) => found.push(loss),
        Ok(plot) => {
            let ranges = |range: Option<CellRange>| range.map(|range| range.table);
            let tables: BTreeSet<ObjectId> = chart
                .series
                .iter()
                .flat_map(|s| {
                    let errors = s.look.errors.iter().flat_map(|bars| bars.ranges());
                    let cells = [s.values, s.categories];
                    cells.into_iter().chain(errors.map(Some)).filter_map(ranges)
                })
                .collect();
            let sheets: Vec<_> = tables.into_iter().map(|id| (id, "S")).collect();
            if let Err(Stop::Lost(loss)) = styles(&chart, &plot, version, &sheets) {
                found.push(loss);
            }
        }
    }
    found
}

/// Refuses a chart with a setting that ODF does not hold and that it did not have before.
pub(crate) fn check(
    object: ObjectId,
    before: Option<&Chart>,
    after: &Chart,
    theme: Option<&Theme>,
    version: OdfVersion,
) -> Result<()> {
    let old = before.map_or_else(Vec::new, |chart| losses(chart, theme, version));
    let mut new = losses(after, theme, version).into_iter();
    match new.find(|loss| !old.contains(loss)) {
        Some(loss) => Err(lost(object, loss)),
        None => Ok(()),
    }
}

/// The same for edits of a document that is stored in this version.
pub(crate) fn rules(version: OdfVersion) -> ChartRules {
    ChartRules::Settings(match version {
        OdfVersion::V1_2 => |chart, theme| losses(chart, theme, OdfVersion::V1_2),
        OdfVersion::V1_3 => |chart, theme| losses(chart, theme, OdfVersion::V1_3),
        OdfVersion::V1_4 => |chart, theme| losses(chart, theme, OdfVersion::V1_4),
        OdfVersion::V1_4Extended => |chart, theme| losses(chart, theme, OdfVersion::V1_4Extended),
    })
}

/// Names the object of the document instead of the one in a file of the chart alone.
pub(crate) fn on(error: crate::Error, object: ObjectId) -> crate::Error {
    match error {
        crate::Error::Model(ModelError::FormatLoss {
            loss: FormatLoss::Chart(detail),
            place,
        }) => lost(
            object,
            ChartLoss {
                series: place.series,
                detail,
            },
        ),
        other => other,
    }
}
