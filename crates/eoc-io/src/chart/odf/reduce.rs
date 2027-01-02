//! A pasted chart without the settings that ODF does not hold. Each of them is named.
use eoc_model::{
    Axis, BarShape, Chart, ChartColor, ChartDetail, ChartFill, ChartKind, ChartLine, ChartLoss,
    ChartShape, ChartText, ColorChange, ColorSource, ColorStop, Fill, LabelLook, LineDash, Scalar,
    Series, Theme, TitleLook,
};

use super::kept_view;
use super::look::{placed, symbol};
use super::losses::losses;
use super::plain::{listed_or_several, settle};
use crate::OdfVersion;
use crate::held::mean;

/// What a chart or a series paints.
#[derive(Default)]
struct Paint<'a> {
    shapes: Vec<&'a mut ChartShape>,
    lines: Vec<&'a mut Option<ChartLine>>,
    texts: Vec<&'a mut ChartText>,
}

impl<'a> Paint<'a> {
    fn title(&mut self, title: &'a mut TitleLook) {
        self.shapes.push(&mut title.shape);
        self.texts.push(&mut title.text);
    }

    fn label(&mut self, label: &'a mut LabelLook) {
        self.shapes.push(&mut label.shape);
        self.texts.push(&mut label.text);
    }

    fn axis(&mut self, axis: &'a mut Axis) {
        let look = &mut *axis.look;
        self.lines
            .extend([&mut look.major_grid, &mut look.minor_grid, &mut look.line]);
        self.texts.push(&mut look.text);
        self.title(&mut look.title);
    }

    /// Everything that belongs to no series.
    fn of_chart(chart: &'a mut Chart) -> Self {
        let mut all = Self::default();
        let look = &mut *chart.look;
        all.shapes
            .extend([&mut look.area, &mut look.plot, &mut look.legend.shape]);
        all.texts.extend([&mut look.text, &mut look.legend.text]);
        all.title(&mut look.title);
        for axes in [&mut chart.primary, &mut chart.secondary] {
            all.axis(&mut axes.x);
            all.axis(&mut axes.y);
        }
        if let Some(axis) = &mut look.rows_axis {
            all.axis(axis);
        }
        all
    }

    fn of_series(series: &'a mut Series) -> Self {
        let mut all = Self::default();
        let look = &mut series.look;
        all.shapes.extend([&mut look.shape, &mut look.marker.shape]);
        all.label(&mut look.labels);
        all.lines.push(&mut look.trend_line);
        all.lines
            .extend(look.errors.iter_mut().map(|bars| &mut bars.line));
        for point in look.points.values_mut() {
            all.shapes
                .extend([&mut point.shape, &mut point.marker.shape]);
            if let Some(label) = &mut point.label {
                all.label(&mut label.look);
            }
        }
        all
    }

    fn lines(&mut self) -> impl Iterator<Item = &mut ChartLine> {
        let borders = self.shapes.iter_mut().filter_map(|s| s.line.as_mut());
        let lines = self.lines.iter_mut().filter_map(|line| (**line).as_mut());
        borders.chain(lines)
    }

    fn simplify(mut self, detail: ChartDetail, theme: Option<&Theme>) {
        match detail {
            ChartDetail::Color | ChartDetail::Gradient => {
                let change = |fill: &mut Option<ChartFill>| match fill {
                    Some(ChartFill::Solid(color)) if detail == ChartDetail::Color => {
                        if settle(color, theme).is_none() {
                            *fill = None;
                        }
                    }
                    Some(ChartFill::Linear { stops, .. }) if detail == ChartDetail::Gradient => {
                        *fill = middle(stops, theme).map(ChartFill::Solid);
                    }
                    _ => {}
                };
                self.shapes.iter_mut().for_each(|s| change(&mut s.fill));
                self.lines().for_each(|line| change(&mut line.fill));
            }
            ChartDetail::Dash => {
                for line in self.lines() {
                    line.dash = line.dash.filter(|dash| *dash == LineDash::Solid);
                }
            }
            ChartDetail::TextColor => {
                let plain = |fill: &ChartFill| match fill {
                    ChartFill::Solid(color) => {
                        settle(color, theme).is_some_and(|own| own.changes.is_empty())
                    }
                    _ => false,
                };
                for text in self.texts {
                    if text.color.as_ref().is_none_or(plain) {
                        continue;
                    }
                    text.color = match text.color.take() {
                        Some(ChartFill::Solid(color)) => color.resolve(theme),
                        Some(ChartFill::Linear { stops, .. }) => {
                            middle(&stops, theme).and_then(|color| color.resolve(theme))
                        }
                        _ => None,
                    }
                    .map(|[r, g, b, _]| ChartFill::Solid(ChartColor::rgb([r, g, b])));
                }
            }
            ChartDetail::Font => {
                for text in self.texts {
                    for face in [&mut text.latin, &mut text.east_asian] {
                        let odd = |name: &String| name.contains(['\'', '"', ',']);
                        *face = face.take().filter(|name| !odd(name));
                    }
                }
            }
            _ => {}
        }
    }
}

/// The mean color of a gradient.
fn middle(stops: &[(u32, ChartColor)], theme: Option<&Theme>) -> Option<ChartColor> {
    let stop = |(offset, color): &(u32, ChartColor)| {
        let rgba = color.resolve(theme)?;
        Some(ColorStop {
            offset: *offset,
            rgba,
        })
    };
    let stops = stops.iter().map(stop).collect::<Option<Vec<_>>>()?;
    let [r, g, b, a] = mean(&Fill::Linear { angle: 0, stops })?;
    let color = ChartColor {
        source: ColorSource::Rgb([r, g, b]),
        changes: Vec::new(),
    };
    Some(if a == 255 {
        color
    } else {
        let share = (f64::from(a) / 255. * 100_000.).round() as i32;
        color.with(&[ColorChange::Alpha(share)])
    })
}

fn axes(chart: &mut Chart) -> impl Iterator<Item = &mut Axis> {
    let sides = [&mut chart.primary, &mut chart.secondary].into_iter();
    let flat = sides.flat_map(|axes| [&mut axes.x, &mut axes.y]);
    flat.chain(chart.look.rows_axis.as_mut())
}

fn strip_chart(chart: &mut Chart, detail: ChartDetail, theme: Option<&Theme>) {
    let view = kept_view(chart);
    let look = &mut *chart.look;
    match detail {
        ChartDetail::DataTable => look.table = None,
        ChartDetail::View => look.view = view,
        ChartDetail::RoundedCorners => look.rounded = false,
        ChartDetail::Style => look.style = None,
        ChartDetail::DateSystem => look.dates_1904 = false,
        ChartDetail::VaryColors => look.vary_colors = None,
        ChartDetail::LegendOverlay => look.legend.overlay = false,
        ChartDetail::LegendEntries => look.legend.hidden.clear(),
        ChartDetail::TitleOverlay => {
            look.title.overlay = false;
            axes(chart).for_each(|axis| axis.look.title.overlay = false);
        }
        _ => {}
    }
    for axis in axes(chart) {
        let look = &mut *axis.look;
        let scale = &mut look.scale;
        match detail {
            ChartDetail::DateAxis => scale.dates = None,
            ChartDetail::DisplayUnit => scale.unit = None,
            // Ten is the only base of ODF.
            ChartDetail::LogBase if scale.log_base.is_some() => {
                scale.log_base = Scalar::new(10.).ok();
            }
            ChartDetail::MinorStep => scale.minor = None,
            ChartDetail::CrossBetween => look.between = None,
            ChartDetail::LabelStep => look.label_step = None,
            ChartDetail::TickStep => look.tick_step = None,
            _ => {}
        }
    }
    Paint::of_chart(chart).simplify(detail, theme);
}

fn strip_labels(look: &mut LabelLook) {
    look.position = look.position.filter(|&position| placed(position));
}

fn strip_series(series: &mut Series, detail: ChartDetail, theme: Option<&Theme>) {
    let look = &mut series.look;
    let points = look.points.values_mut();
    match detail {
        ChartDetail::BodyToMaximum => {
            look.solid = look.solid.map(|body| match body {
                BarShape::ConeToMax => BarShape::Cone,
                BarShape::PyramidToMax => BarShape::Pyramid,
                body => body,
            });
        }
        ChartDetail::ErrorBars => look.errors.retain(|bars| !listed_or_several(bars)),
        ChartDetail::OpenErrorBars => look.errors.iter_mut().for_each(|bars| bars.capped = true),
        ChartDetail::SeriesInLabels => {
            series.labels.series = false;
            let labels = points.filter_map(|point| point.label.as_mut());
            labels.for_each(|label| label.shown.series = false);
        }
        ChartDetail::LabelPosition => {
            strip_labels(&mut look.labels);
            let labels = points.filter_map(|point| point.label.as_mut());
            labels.for_each(|label| strip_labels(&mut label.look));
        }
        ChartDetail::Trendline => {
            series.trendline = None;
            look.trend_name = None;
            look.trend_line = None;
        }
        ChartDetail::TrendlineName => look.trend_name = None,
        ChartDetail::InvertNegative => look.invert_negative = false,
        ChartDetail::Color => look.color_index = None,
        ChartDetail::MarkerSymbol | ChartDetail::MarkerColors => {
            let markers = points.map(|point| &mut point.marker);
            for marker in markers.chain([&mut look.marker]) {
                if detail == ChartDetail::MarkerColors {
                    marker.shape = ChartShape::default();
                } else {
                    marker.symbol = marker.symbol.filter(|&own| symbol(own));
                }
            }
        }
        ChartDetail::PivotTable => series.pivot = None,
        ChartDetail::CategoryLevels => {
            series.categories = series.category_levels().first().copied();
        }
        _ => {}
    }
    Paint::of_series(series).simplify(detail, theme);
}

/// Settings of some series that depend on those of others.
fn join(chart: &mut Chart, detail: ChartDetail) {
    let bars = |kind| matches!(kind, ChartKind::Column | ChartKind::Bar);
    match detail {
        ChartDetail::MixedBars => {
            let first = chart.series.iter().map(|s| s.kind).find(|&kind| bars(kind));
            for series in &mut chart.series {
                if let Some(kind) = first.filter(|_| bars(series.kind)) {
                    series.kind = kind;
                }
            }
        }
        ChartDetail::SeriesCategories => {
            let mut first = [None; 2];
            for series in &mut chart.series {
                if series.kind != ChartKind::Scatter {
                    let own = first[usize::from(series.secondary)].get_or_insert(series.categories);
                    series.categories = *own;
                }
            }
        }
        _ => {}
    }
}

/// Whether a line has the one pattern that only lines from a file can keep.
pub(super) fn dashed(chart: &mut Chart) -> bool {
    fn any(mut paint: Paint<'_>) -> bool {
        paint.lines().any(|line| line.dash == Some(LineDash::Dash))
    }
    any(Paint::of_chart(chart))
        || chart
            .series
            .iter_mut()
            .any(|own| any(Paint::of_series(own)))
}

/// The chart as ODF holds it, and every setting that it has lost with its series. `None` if it has
/// no such form.
pub(crate) fn reduce(
    chart: &Chart,
    theme: Option<&Theme>,
    version: OdfVersion,
) -> Option<(Chart, Vec<ChartLoss>)> {
    let mut held = chart.clone();
    let mut lost = Vec::new();
    let mut places: Vec<_> = (0..chart.series.len() as u32).collect();
    while let Some(next) = losses(&held, theme, version).first() {
        let detail = next.detail;
        let named = |place: &u32| ChartLoss {
            series: Some(*place),
            detail,
        };
        if detail == ChartDetail::HiddenSeries {
            // Only the first series of a pie is ever shown.
            let all = std::mem::take(&mut held.series).into_iter().enumerate();
            let (shown, hidden): (Vec<_>, Vec<_>) =
                all.partition(|(at, series)| *at == 0 || series.kind != ChartKind::Pie);
            lost.extend(hidden.iter().map(|(at, _)| named(&places[*at])));
            places = shown.iter().map(|(at, _)| places[*at]).collect();
            held.series = shown.into_iter().map(|(_, series)| series).collect();
            continue;
        }
        let before = held.clone();
        strip_chart(&mut held, detail, theme);
        let settings = |chart: &Chart| {
            let axes = (chart.primary.clone(), chart.secondary.clone());
            (axes, chart.look.clone())
        };
        let whole = settings(&held) != settings(&before);
        lost.extend(whole.then(|| ChartLoss::from(detail)));
        for series in &mut held.series {
            strip_series(series, detail, theme);
        }
        join(&mut held, detail);
        let pairs = held.series.iter().zip(&before.series).zip(&places);
        let changed = pairs.filter(|((new, old), _)| new != old);
        lost.extend(changed.map(|(_, place)| named(place)));
        if held == before {
            return None;
        }
    }
    Some((held, lost))
}
