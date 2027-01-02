//! The same chart in the terms of ODF, which has no theme colors.
use std::collections::BTreeMap;

use eoc_model::{
    AxisLook, BarShape, Chart, ChartColor, ChartFill, ChartKind, ChartLine, ChartShape, ChartText,
    ColorChange, ColorSource, Crossing, DataLabels, ErrorAmount, ErrorBars, ErrorSides,
    ErrorSource, LabelLook, LineDash, PointLook, Theme,
};

use super::kept_view;
use super::look::upright;

/// Slices beyond this number keep the colors of the application.
const POINTS: u32 = 4096;

struct Plain<'a>(Option<&'a Theme>);

impl Plain<'_> {
    fn color(&self, color: &mut ChartColor) {
        let Some([r, g, b, _]) = color.resolve(self.0) else {
            return;
        };
        let mut alpha = 1.;
        for change in &color.changes {
            match change {
                ColorChange::Alpha(n) => alpha = f64::from(*n) / 100_000.,
                ColorChange::AlphaModulate(n) => alpha *= f64::from(*n) / 100_000.,
                _ => {}
            }
        }
        let alpha = (alpha.clamp(0., 1.) * 100_000.).round() as i32;
        color.source = ColorSource::Rgb([r, g, b]);
        color.changes.clear();
        if alpha < 100_000 {
            color.changes.push(ColorChange::Alpha(alpha));
        }
    }

    fn fill(&self, fill: &mut Option<ChartFill>) {
        match fill {
            Some(ChartFill::Solid(color)) => self.color(color),
            Some(ChartFill::Linear { stops, .. }) => {
                stops.iter_mut().for_each(|(_, color)| self.color(color));
            }
            _ => {}
        }
    }

    fn line(&self, line: &mut Option<ChartLine>) {
        if let Some(own) = line {
            self.fill(&mut own.fill);
            own.dash = own.dash.filter(|dash| *dash != LineDash::Solid);
            if *own == ChartLine::default() {
                *line = None;
            }
        }
    }

    fn shape(&self, shape: &mut ChartShape) {
        self.fill(&mut shape.fill);
        self.line(&mut shape.line);
    }

    fn text(&self, text: &mut ChartText) {
        self.fill(&mut text.color);
        for face in [&mut text.latin, &mut text.east_asian] {
            // The theme of the model holds the Latin families only.
            *face = match (face.as_deref(), self.0) {
                (Some("+mj-lt"), Some(theme)) => Some(theme.major.clone()),
                (Some("+mn-lt"), Some(theme)) => Some(theme.minor.clone()),
                (Some(name), _) if name.starts_with('+') => None,
                _ => continue,
            };
        }
        text.angle = text.angle.map(upright);
    }

    fn label(&self, look: &mut LabelLook) {
        self.shape(&mut look.shape);
        self.text(&mut look.text);
    }

    /// `numeric` says whether the crossed axis has values and not categories.
    fn axis(&self, look: &mut AxisLook, titled: bool, secondary: bool, numeric: bool) {
        look.crossing = match look.crossing {
            Crossing::Maximum if secondary => Crossing::Automatic,
            Crossing::At(value) if value.get() == 0. => Crossing::Origin,
            other => other,
        };
        if look.crossing == Crossing::Origin {
            look.crossing = match (secondary, numeric) {
                (false, _) => Crossing::Automatic,
                (true, false) => Crossing::Minimum,
                (true, true) => Crossing::Origin,
            };
        }
        // Only several levels need it, and those have no form in ODF.
        look.flat_levels = false;
        for grid in [&mut look.major_grid, &mut look.minor_grid] {
            if grid.is_some() {
                self.line(grid);
                grid.get_or_insert_default();
            }
        }
        self.line(&mut look.line);
        self.text(&mut look.text);
        if titled {
            self.shape(&mut look.title.shape);
            self.text(&mut look.title.text);
        } else {
            look.title = Default::default();
        }
    }
}

/// A color in the terms of ODF. None when it belongs to a theme that is not known.
pub(super) fn settle(color: &ChartColor, theme: Option<&Theme>) -> Option<ChartColor> {
    let mut own = color.clone();
    Plain(theme).color(&mut own);
    matches!(own.source, ColorSource::Rgb(_)).then_some(own)
}

fn lines(kind: ChartKind) -> bool {
    matches!(
        kind,
        ChartKind::Line | ChartKind::Scatter | ChartKind::Radar
    )
}

fn round(kind: ChartKind) -> bool {
    matches!(kind, ChartKind::Pie | ChartKind::Doughnut)
}

/// With a theme every automatic color becomes the one that the chart shows now.
fn paint(chart: &mut Chart) {
    let circular = chart.series.iter().all(|s| round(s.kind));
    let single = chart.series.len() == 1;
    let varied = chart.look.vary_colors.unwrap_or(circular) && (circular || single);
    let colors = chart.color_indices();
    for (series, index) in chart.series.iter_mut().zip(colors) {
        let line = lines(series.kind);
        let set = |shape: &mut ChartShape, index: u32| {
            let color = ChartFill::Solid(ChartColor::automatic(index as usize));
            let slot = if line {
                &mut shape.line.get_or_insert_default().fill
            } else {
                &mut shape.fill
            };
            slot.get_or_insert(color);
        };
        let own = &series.look.shape;
        let stated = if line {
            own.line.as_ref().is_some_and(|line| line.fill.is_some())
        } else {
            own.fill.is_some()
        };
        if stated {
            continue;
        }
        if varied {
            let count = u32::try_from(series.point_count()).unwrap_or(u32::MAX);
            for point in 0..count.min(POINTS) {
                set(
                    &mut series.look.points.entry(point).or_default().shape,
                    point,
                );
            }
        } else {
            set(&mut series.look.shape, index);
        }
    }
    chart.look.vary_colors = None;
    // A built-in style only chooses the automatic colors.
    chart.look.style = None;
}

/// Error bars that ODF has no words for.
pub(crate) fn listed_or_several(bars: &ErrorBars) -> bool {
    let shown = match bars.sides {
        ErrorSides::Both => [true, true],
        ErrorSides::Plus => [true, false],
        ErrorSides::Minus => [false, true],
    };
    match &bars.amount {
        ErrorAmount::Deviations(count) => count.get() != 1.,
        ErrorAmount::Own { .. } => {
            let sources = bars.sources().into_iter().zip(shown);
            let mut sources = sources.filter_map(|(source, shown)| source.filter(|_| shown));
            let first = sources.next();
            let listed =
                |source: &ErrorSource| matches!(source, ErrorSource::List(_) | ErrorSource::Lost);
            first.is_none_or(listed) || sources.any(listed)
        }
        _ => false,
    }
}

pub(crate) fn plain(chart: &Chart, theme: Option<&Theme>) -> Chart {
    let mut chart = chart.clone();
    let to = Plain(theme);
    if theme.is_some() {
        paint(&mut chart);
    }
    let view = kept_view(&chart);
    let look = &mut *chart.look;
    // The texts of ODF charts take their language from the document defaults.
    look.language = None;
    look.title.automatic &= chart.title.is_empty();
    if chart.title.is_empty() && !look.title.automatic {
        look.title = Default::default();
    }
    if chart.legend.is_none() {
        look.legend = Default::default();
    }
    for shape in [
        &mut look.area,
        &mut look.plot,
        &mut look.title.shape,
        &mut look.legend.shape,
    ] {
        to.shape(shape);
    }
    for text in [&mut look.text, &mut look.title.text, &mut look.legend.text] {
        to.text(text);
    }
    look.rounded &= look.area.line.is_some();
    look.table = None;
    look.view = view;
    look.rows_axis = look
        .rows_axis
        .take()
        .filter(|_| look.view.is_some_and(|view| view.rows));
    if let Some(axis) = &mut look.rows_axis {
        axis.look.crossing = Crossing::Automatic;
        to.axis(&mut axis.look, !axis.title.is_empty(), false, false);
    }
    let scatter = chart.series.iter().any(|s| s.kind == ChartKind::Scatter);
    let sideways = chart.series.iter().any(|s| s.kind == ChartKind::Bar);
    for (axes, secondary) in [(&mut chart.primary, false), (&mut chart.secondary, true)] {
        // Physical x crosses the values unless the bars lie.
        let titled = [&axes.x, &axes.y].map(|axis| !axis.title.is_empty());
        to.axis(&mut axes.x.look, titled[0], secondary, scatter || !sideways);
        to.axis(&mut axes.y.look, titled[1], secondary, scatter || sideways);
    }
    for series in &mut chart.series {
        let marked = lines(series.kind) || series.kind == ChartKind::Area;
        let shown = series.labels;
        let look = &mut series.look;
        look.color_index = None;
        to.shape(&mut look.shape);
        to.shape(&mut look.marker.shape);
        to.label(&mut look.labels);
        to.line(&mut look.trend_line);
        look.explosion = look.explosion.filter(|&distance| distance != 0);
        look.solid = look.solid.map(|body| match body {
            BarShape::ConeToMax => BarShape::Cone,
            BarShape::PyramidToMax => BarShape::Pyramid,
            body => body,
        });
        // An indicator shows one standard deviation or amounts from cells, and closes its ends.
        look.errors.retain(|bars| !listed_or_several(bars));
        for bars in &mut look.errors {
            bars.capped = true;
            if let ErrorAmount::Own { plus, minus } = &mut bars.amount {
                if bars.sides == ErrorSides::Minus || plus.is_none() {
                    *plus = None;
                    bars.sides = ErrorSides::Minus;
                }
                if bars.sides == ErrorSides::Plus || minus.is_none() {
                    *minus = None;
                    bars.sides = ErrorSides::Plus;
                }
            }
            to.line(&mut bars.line);
        }
        if !marked {
            look.marker = Default::default();
        }
        // A fill would make a filled web of it.
        if series.kind == ChartKind::Radar {
            look.shape.fill = None;
        }
        if series.trendline.is_none() {
            look.trend_name = None;
            look.trend_line = None;
        }
        let moved = look.explosion.is_some();
        for point in look.points.values_mut() {
            to.shape(&mut point.shape);
            to.shape(&mut point.marker.shape);
            if !marked {
                point.marker = Default::default();
            }
            point.explosion = point.explosion.filter(|&n| moved || n != 0);
            if let Some(label) = &mut point.label {
                to.label(&mut label.look);
                if label.deleted {
                    label.shown = DataLabels::default();
                }
                label.deleted = label.shown == DataLabels::default() && label.text.is_none();
                if label.deleted {
                    label.look = LabelLook::default();
                }
                let same = label.shown == shown && label.look == LabelLook::default();
                if same && label.text.is_none() {
                    point.label = None;
                }
            }
        }
        let points: BTreeMap<_, _> = std::mem::take(&mut look.points)
            .into_iter()
            .filter(|(_, point)| *point != PointLook::default())
            .collect();
        look.points = points;
    }
    chart
}
