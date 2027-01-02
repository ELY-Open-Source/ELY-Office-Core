use std::collections::BTreeMap;

use eoc_model::{
    AxisLook, BarShape, Blanks, Chart, ChartColor, ChartDetail, ChartFill, ChartKind, ChartLine,
    ChartLoss, ChartMarker, ChartNumberFormat, ChartShape, ChartText, ColorChange, ColorSource,
    Crossing, DataLabels, ErrorAmount, ErrorBars, ErrorSides, ErrorSource, LabelLook, LineDash,
    MarkerSymbol, ObjectId, PointLook, Series, Stacking, TickLabels, TickMark, TitleLook,
    Trendline,
};

use super::{
    Kind, Look, POSITIONS, PROPERTIES, SEPARATOR, SYMBOLS, VALUE_FORMAT, label_format, prefix,
    stacking,
};
use crate::chart::odf::write::{error_key, logical};
use crate::chart::odf::{Plot, kept_view, lost};
use crate::chart::odf_reference;
use crate::odf::paragraph;
use crate::xml::escape;
use crate::{Error, OdfVersion};

/// Why a chart has no form in ODF.
#[derive(Debug)]
pub(in crate::chart::odf) enum Stop {
    Lost(ChartLoss),
    Failed(Error),
}

type Result<T> = std::result::Result<T, Stop>;

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

impl From<ChartDetail> for Stop {
    fn from(detail: ChartDetail) -> Self {
        Self::Lost(detail.into())
    }
}

impl Stop {
    fn in_series(self, place: usize) -> Self {
        match self {
            Self::Lost(loss) => Self::Lost(ChartLoss {
                series: Some(place as u32),
                ..loss
            }),
            failed => failed,
        }
    }

    pub fn on(self, object: ObjectId) -> Error {
        match self {
            Self::Lost(loss) => lost(object, loss),
            Self::Failed(error) => error,
        }
    }
}

/// The standard has no words for a setting.
fn refuse(condition: bool, detail: ChartDetail) -> Result<()> {
    if condition {
        Err(detail.into())
    } else {
        Ok(())
    }
}

fn put(look: &mut Look, kind: Kind, name: &'static str, value: impl Into<String>) {
    look.insert((kind, name), value.into());
}

fn chart(look: &mut Look, name: &'static str, value: impl ToString) {
    put(look, Kind::Chart, name, value.to_string());
}

fn ink(look: &mut Look, names: [&'static str; 2], color: &ChartColor) -> Result<()> {
    let ColorSource::Rgb([r, g, b]) = color.source else {
        return Err(ChartDetail::Color.into());
    };
    put(
        look,
        Kind::Graphic,
        names[0],
        format!("#{r:02x}{g:02x}{b:02x}"),
    );
    match color.changes[..] {
        [] => Ok(()),
        [ColorChange::Alpha(n)] => {
            put(
                look,
                Kind::Graphic,
                names[1],
                format!("{}%", f64::from(n) / 1000.),
            );
            Ok(())
        }
        _ => Err(ChartDetail::Color.into()),
    }
}

fn line(look: &mut Look, line: Option<&ChartLine>) -> Result<()> {
    let Some(line) = line else {
        return Ok(());
    };
    if let Some(width) = line.width_emu {
        let width = format!("{:.7}cm", f64::from(width) / 360_000.);
        put(look, Kind::Graphic, "stroke-width", width);
    }
    match &line.fill {
        None => {}
        Some(ChartFill::None) => put(look, Kind::Graphic, "stroke", "none"),
        Some(ChartFill::Solid(color)) => {
            put(look, Kind::Graphic, "stroke", "solid");
            ink(look, ["stroke-color", "stroke-opacity"], color)?;
        }
        Some(ChartFill::Linear { .. }) => return Err(ChartDetail::Gradient.into()),
    }
    match line.dash {
        None => {}
        // Only a line that already has a pattern can keep it.
        Some(LineDash::Dash) => put(look, Kind::Graphic, "stroke", "dash"),
        Some(_) => return Err(ChartDetail::Dash.into()),
    }
    Ok(())
}

fn shape(look: &mut Look, shape: &ChartShape) -> Result<()> {
    match &shape.fill {
        None => {}
        Some(ChartFill::None) => put(look, Kind::Graphic, "fill", "none"),
        Some(ChartFill::Solid(color)) => {
            put(look, Kind::Graphic, "fill", "solid");
            ink(look, ["fill-color", "opacity"], color)?;
        }
        Some(ChartFill::Linear { .. }) => return Err(ChartDetail::Gradient.into()),
    }
    line(look, shape.line.as_ref())
}

fn text(look: &mut Look, text: &ChartText) -> Result<()> {
    let mut both = |names: [&'static str; 2], value: String| {
        for name in names {
            put(look, Kind::Text, name, value.clone());
        }
    };
    if let Some(size) = text.size_hundredths_pt {
        both(
            ["font-size", "font-size-asian"],
            format!("{}pt", f64::from(size) / 100.),
        );
    }
    if let Some(bold) = text.bold {
        let weight = if bold { "bold" } else { "normal" };
        both(["font-weight", "font-weight-asian"], weight.into());
    }
    if let Some(italic) = text.italic {
        let style = if italic { "italic" } else { "normal" };
        both(["font-style", "font-style-asian"], style.into());
    }
    match &text.color {
        None => {}
        Some(ChartFill::Solid(ChartColor {
            source: ColorSource::Rgb([r, g, b]),
            changes,
        })) if changes.is_empty() => {
            put(look, Kind::Text, "color", format!("#{r:02x}{g:02x}{b:02x}"));
        }
        Some(_) => return Err(ChartDetail::TextColor.into()),
    }
    for (name, face) in [
        ("font-family", &text.latin),
        ("font-family-asian", &text.east_asian),
    ] {
        if let Some(face) = face {
            refuse(
                face.starts_with('+') || face.contains(['\'', '"', ',']),
                ChartDetail::Font,
            )?;
            put(look, Kind::Text, name, face.clone());
        }
    }
    if let Some(angle) = text.angle {
        chart(look, "rotation-angle", -f64::from(angle) / 60_000.);
    }
    Ok(())
}

fn title(source: &TitleLook) -> Result<Look> {
    refuse(source.overlay, ChartDetail::TitleOverlay)?;
    let mut look = Look::new();
    shape(&mut look, &source.shape)?;
    text(&mut look, &source.text)?;
    Ok(look)
}

fn number_format(look: &mut Look, name: &'static str, format: Option<&ChartNumberFormat>) {
    if let Some(format) = format {
        put(look, Kind::Style, name, format.code.clone());
        chart(look, "link-data-style-to-source", format.linked);
    }
}

fn marker(look: &mut Look, marker: &ChartMarker) -> Result<()> {
    refuse(
        marker.shape != ChartShape::default(),
        ChartDetail::MarkerColors,
    )?;
    match marker.symbol {
        None => {}
        Some(MarkerSymbol::None) => chart(look, "symbol-type", "none"),
        Some(symbol) => {
            let known = SYMBOLS.iter().find(|(known, _)| *known == symbol);
            chart(look, "symbol-type", "named-symbol");
            chart(
                look,
                "symbol-name",
                known.ok_or(ChartDetail::MarkerSymbol)?.1,
            );
        }
    }
    if let Some(size) = marker.size {
        chart(look, "symbol-width", format!("{size}pt"));
        chart(look, "symbol-height", format!("{size}pt"));
    }
    Ok(())
}

fn labels(
    look: &mut Look,
    shown: DataLabels,
    source: &LabelLook,
    version: OdfVersion,
) -> Result<()> {
    let number = match (shown.value, shown.percent) {
        (true, true) => "value-and-percentage",
        (true, false) => "value",
        (false, true) => "percentage",
        (false, false) => "none",
    };
    chart(look, "data-label-number", number);
    chart(look, "data-label-text", shown.category);
    if version == OdfVersion::V1_2 {
        refuse(shown.series, ChartDetail::SeriesInLabels)?;
    } else {
        chart(look, "data-label-series", shown.series);
    }
    if source.legend_key {
        chart(look, "data-label-symbol", true);
    }
    if let Some(position) = source.position {
        let known = POSITIONS.iter().find(|(known, _)| *known == position);
        chart(
            look,
            "label-position",
            known.ok_or(ChartDetail::LabelPosition)?.1,
        );
    }
    if let Some(separator) = &source.separator {
        chart(look, SEPARATOR, separator);
    }
    number_format(look, label_format(shown), source.number_format.as_ref());
    text(look, &source.text)
}

fn axis(source: &AxisLook, secondary: bool) -> Result<Look> {
    let mut look = Look::new();
    let scale = &source.scale;
    let log = scale.log_base.is_some_and(|base| base.get() != 10.);
    for (stated, detail) in [
        (scale.dates.is_some(), ChartDetail::DateAxis),
        (scale.unit.is_some(), ChartDetail::DisplayUnit),
        (log, ChartDetail::LogBase),
        (source.between.is_some(), ChartDetail::CrossBetween),
        (source.label_step.is_some(), ChartDetail::LabelStep),
        (source.tick_step.is_some(), ChartDetail::TickStep),
    ] {
        refuse(stated, detail)?;
    }
    for (name, value) in [
        ("minimum", scale.minimum),
        ("maximum", scale.maximum),
        ("interval-major", scale.major),
    ] {
        if let Some(value) = value {
            chart(&mut look, name, value.get());
        }
    }
    if let Some(minor) = scale.minor {
        let major = scale.major.ok_or(ChartDetail::MinorStep)?;
        let parts = (major.get() / minor.get()).round();
        refuse(
            !(1. ..=1e6).contains(&parts) || major.get() / parts != minor.get(),
            ChartDetail::MinorStep,
        )?;
        chart(&mut look, "interval-minor-divisor", parts);
    }
    if scale.log_base.is_some() {
        chart(&mut look, "logarithmic", true);
    }
    for (tick, inner, outer) in [
        (
            source.major_tick,
            "tick-marks-major-inner",
            "tick-marks-major-outer",
        ),
        (
            source.minor_tick,
            "tick-marks-minor-inner",
            "tick-marks-minor-outer",
        ),
    ] {
        chart(
            &mut look,
            inner,
            matches!(tick, TickMark::Inside | TickMark::Cross),
        );
        chart(
            &mut look,
            outer,
            matches!(tick, TickMark::Outside | TickMark::Cross),
        );
    }
    chart(
        &mut look,
        "display-label",
        source.labels != TickLabels::None,
    );
    match source.labels {
        TickLabels::Low => chart(&mut look, "axis-label-position", "outside-start"),
        TickLabels::High => chart(&mut look, "axis-label-position", "outside-end"),
        TickLabels::NextToAxis | TickLabels::None => {}
    }
    match source.crossing {
        Crossing::Automatic if secondary => chart(&mut look, "axis-position", "end"),
        Crossing::Automatic => {}
        Crossing::Origin => chart(&mut look, "axis-position", 0),
        Crossing::Minimum => chart(&mut look, "axis-position", "start"),
        Crossing::Maximum => chart(&mut look, "axis-position", "end"),
        Crossing::At(value) => chart(&mut look, "axis-position", value.get()),
    }
    number_format(&mut look, VALUE_FORMAT, source.number_format.as_ref());
    line(&mut look, source.line.as_ref())?;
    text(&mut look, &source.text)?;
    Ok(look)
}

fn trend(kind: Trendline, series: &Series, version: OdfVersion) -> Result<Look> {
    let mut look = Look::new();
    let name = match kind {
        Trendline::Linear => "linear",
        Trendline::Exponential => "exponential",
        Trendline::Logarithmic => "logarithmic",
        Trendline::Power => "power",
        Trendline::Polynomial(degree) => {
            chart(&mut look, "regression-max-degree", degree);
            "polynomial"
        }
        Trendline::MovingAverage(period) => {
            chart(&mut look, "regression-period", period);
            "moving-average"
        }
    };
    chart(&mut look, "regression-type", name);
    if let Some(name) = &series.look.trend_name {
        refuse(version == OdfVersion::V1_2, ChartDetail::TrendlineName)?;
        chart(&mut look, "regression-name", name);
    }
    line(&mut look, series.look.trend_line.as_ref())?;
    Ok(look)
}

fn error_bars(source: &ErrorBars, sheets: &[(ObjectId, &str)]) -> Result<Look> {
    // An indicator has no setting for the lines at its ends.
    refuse(!source.capped, ChartDetail::OpenErrorBars)?;
    let mut look = Look::new();
    let category = match &source.amount {
        ErrorAmount::Fixed(value) => {
            chart(&mut look, "error-upper-limit", value.get());
            chart(&mut look, "error-lower-limit", value.get());
            "constant"
        }
        ErrorAmount::Percent(value) => {
            chart(&mut look, "error-percentage", value.get());
            "percentage"
        }
        ErrorAmount::Deviations(count) => {
            refuse(count.get() != 1., ChartDetail::ErrorBars)?;
            "standard-deviation"
        }
        ErrorAmount::Standard => "standard-error",
        ErrorAmount::Own { .. } => {
            let names = ["error-upper-range", "error-lower-range"];
            for (name, amounts) in names.into_iter().zip(source.sources()) {
                match amounts {
                    None => {}
                    Some(ErrorSource::Cells(range)) => {
                        chart(&mut look, name, odf_reference(*range, sheets)?);
                    }
                    Some(ErrorSource::List(_) | ErrorSource::Lost) => {
                        return Err(ChartDetail::ErrorBars.into());
                    }
                }
            }
            "cell-range"
        }
    };
    chart(&mut look, "error-category", category);
    chart(
        &mut look,
        "error-upper-indicator",
        source.sides != ErrorSides::Minus,
    );
    chart(
        &mut look,
        "error-lower-indicator",
        source.sides != ErrorSides::Plus,
    );
    line(&mut look, source.line.as_ref())?;
    Ok(look)
}

fn plot_area(source: &Chart, plot: &Plot) -> Result<Look> {
    let mut look = Look::new();
    let settings = &source.look;
    chart(&mut look, "vertical", plot.horizontal);
    match stacking(source) {
        Stacking::None => {}
        Stacking::Stacked => chart(&mut look, "stacked", true),
        Stacking::Percent => chart(&mut look, "percentage", true),
    }
    let blanks = match settings.blanks {
        Blanks::Gap => "leave-gap",
        Blanks::Zero => "use-zero",
        Blanks::Span => "ignore",
    };
    chart(&mut look, "treat-empty-cells", blanks);
    chart(&mut look, "include-hidden-cells", settings.plot_hidden);
    let bars = |s: &Series| matches!(s.kind, ChartKind::Column | ChartKind::Bar);
    if source.series.iter().any(|s| bars(s) && s.secondary) {
        let stored = settings.gap_width.iter().any(Option::is_some);
        chart(&mut look, "group-bars-per-axis", stored);
    }
    let disc = settings.view.filter(|_| {
        let mut kinds = source.series.iter().map(|s| s.kind);
        kinds.all(|kind| kind == ChartKind::Pie)
    });
    let first = disc.map_or(settings.first_angle, |view| view.rotation);
    if !first.is_multiple_of(360) {
        let offset = (450 - i32::from(first)).rem_euclid(360);
        chart(&mut look, "angle-offset", offset);
    }
    if let Some(size) = settings.hole_size {
        chart(&mut look, "hole-size", format!("{size}%"));
    }
    if source.series.iter().any(|s| s.look.connected) {
        chart(&mut look, "lines", true);
    }
    if let Some(view) = settings.view {
        refuse(Some(view) != kept_view(source), ChartDetail::View)?;
        chart(&mut look, "three-dimensional", true);
        chart(&mut look, "deep", view.rows);
        chart(&mut look, "right-angled-axes", disc.is_none());
    }
    Ok(look)
}

fn point(
    all: &mut BTreeMap<String, Look>,
    key: String,
    source: &PointLook,
    version: OdfVersion,
) -> Result<()> {
    let mut look = Look::new();
    shape(&mut look, &source.shape)?;
    marker(&mut look, &source.marker)?;
    if let Some(distance) = source.explosion {
        chart(&mut look, "pie-offset", distance);
    }
    if let Some(label) = &source.label {
        labels(&mut look, label.shown, &label.look, version)?;
        let mut area = Look::new();
        shape(&mut area, &label.look.shape)?;
        if !area.is_empty() {
            all.insert(format!("D{key}"), area);
        }
    }
    all.insert(key, look);
    Ok(())
}

/// The styles of a chart by name. The names say which element each one belongs to.
pub(in crate::chart::odf) fn styles(
    source: &Chart,
    plot: &Plot,
    version: OdfVersion,
    sheets: &[(ObjectId, &str)],
) -> Result<BTreeMap<String, Look>> {
    let settings = &source.look;
    let legend = &settings.legend;
    for (stated, detail) in [
        (settings.rounded, ChartDetail::RoundedCorners),
        (settings.style.is_some(), ChartDetail::Style),
        (settings.dates_1904, ChartDetail::DateSystem),
        (settings.vary_colors.is_some(), ChartDetail::VaryColors),
        (legend.overlay, ChartDetail::LegendOverlay),
        (!legend.hidden.is_empty(), ChartDetail::LegendEntries),
        (settings.table.is_some(), ChartDetail::DataTable),
    ] {
        refuse(stated, detail)?;
    }
    let mut all = BTreeMap::new();
    let mut extra = |name: String, look: Look| {
        if !look.is_empty() {
            all.insert(name, look);
        }
    };
    let mut area = Look::new();
    shape(&mut area, &settings.area)?;
    text(&mut area, &settings.text)?;
    extra("A".into(), area);
    extra("T".into(), title(&settings.title)?);
    let mut legend = Look::new();
    shape(&mut legend, &settings.legend.shape)?;
    text(&mut legend, &settings.legend.text)?;
    extra("L".into(), legend);
    let mut wall = Look::new();
    shape(&mut wall, &settings.plot)?;
    extra("W".into(), wall);
    for (slot, axes) in [&source.primary, &source.secondary].into_iter().enumerate() {
        if slot == 1 && !plot.secondary {
            continue;
        }
        let (x, y) = logical(axes, plot.horizontal);
        let suffix = ["", "2"][slot];
        for (name, own) in [("X", x), ("Y", y)] {
            let mut look = axis(&own.look, slot == 1)?;
            chart(&mut look, "visible", !own.hidden);
            chart(&mut look, "reverse-direction", own.reversed);
            if name == "Y" {
                let stacked = source.series.iter().any(|s| {
                    usize::from(s.secondary) == slot
                        && s.stacking != Stacking::None
                        && matches!(s.kind, ChartKind::Column | ChartKind::Bar)
                });
                if let Some(gap) = settings.gap_width[slot] {
                    chart(&mut look, "gap-width", gap);
                }
                if let Some(overlap) = settings.overlap[slot].or(stacked.then_some(100)) {
                    chart(&mut look, "overlap", overlap);
                }
            }
            extra(format!("{name}{suffix}"), look);
            extra(format!("T{name}{suffix}"), title(&own.look.title)?);
            for (kind, grid) in [("G", &own.look.major_grid), ("M", &own.look.minor_grid)] {
                let mut look = Look::new();
                line(&mut look, grid.as_ref())?;
                extra(format!("{kind}{name}{suffix}"), look);
            }
        }
    }
    if let Some(own) = &settings.rows_axis {
        let mut look = axis(&own.look, false)?;
        chart(&mut look, "visible", !own.hidden);
        chart(&mut look, "reverse-direction", own.reversed);
        extra("Z".into(), look);
        extra("TZ".into(), title(&own.look.title)?);
        for (kind, grid) in [("GZ", &own.look.major_grid), ("MZ", &own.look.minor_grid)] {
            let mut look = Look::new();
            line(&mut look, grid.as_ref())?;
            extra(kind.into(), look);
        }
    }
    all.insert("P".into(), plot_area(source, plot)?);
    for (place, series) in source.series.iter().enumerate() {
        series_styles(&mut all, place, series, version, sheets)
            .map_err(|stop| stop.in_series(place))?;
    }
    Ok(all)
}

fn series_styles(
    all: &mut BTreeMap<String, Look>,
    index: usize,
    series: &Series,
    version: OdfVersion,
    sheets: &[(ObjectId, &str)],
) -> Result<()> {
    let settings = &series.look;
    refuse(settings.invert_negative, ChartDetail::InvertNegative)?;
    refuse(settings.color_index.is_some(), ChartDetail::Color)?;
    let mut look = Look::new();
    shape(&mut look, &settings.shape)?;
    marker(&mut look, &settings.marker)?;
    labels(&mut look, series.labels, &settings.labels, version)?;
    let curved = matches!(series.kind, ChartKind::Line | ChartKind::Scatter);
    if curved || series.kind == ChartKind::Radar {
        // Without this word Office draws no markers.
        look.entry((Kind::Chart, "symbol-type"))
            .or_insert_with(|| "automatic".into());
    }
    if curved {
        let curve = ["none", "cubic-spline"][usize::from(settings.smooth)];
        chart(&mut look, "interpolation", curve);
    }
    // Office reads here how each axis and each kind of a chart stacks its values.
    if series.kind.stacks() {
        for (name, stack) in [
            ("stacked", Stacking::Stacked),
            ("percentage", Stacking::Percent),
        ] {
            chart(&mut look, name, series.stacking == stack);
        }
    }
    if let Some(distance) = settings.explosion {
        chart(&mut look, "pie-offset", distance);
    }
    if let Some(body) = settings.solid {
        let name = match body {
            BarShape::Box => "cuboid",
            BarShape::Cylinder => "cylinder",
            BarShape::Cone => "cone",
            BarShape::Pyramid => "pyramid",
            BarShape::ConeToMax | BarShape::PyramidToMax => {
                return Err(ChartDetail::BodyToMaximum.into());
            }
        };
        chart(&mut look, "solid-type", name);
    }
    all.insert(format!("S{index}"), look);
    for bars in &settings.errors {
        all.insert(error_key(index, bars.across), error_bars(bars, sheets)?);
    }
    let mut area = Look::new();
    shape(&mut area, &settings.labels.shape)?;
    if !area.is_empty() {
        all.insert(format!("DS{index}"), area);
    }
    if let Some(kind) = series.trendline {
        all.insert(format!("R{index}"), trend(kind, series, version)?);
    }
    for (at, source) in &settings.points {
        point(all, format!("S{index}P{at}"), source, version)?;
    }
    Ok(())
}

/// The property elements of one style, after the attributes and children that `raw` keeps.
/// Number formats stand here by name.
pub(in crate::chart::odf) fn properties(
    look: &Look,
    raw: &[(String, String); 3],
) -> crate::Result<String> {
    let mut xml = String::new();
    for ((kind, tag), (attrs, children)) in PROPERTIES.into_iter().zip(raw) {
        let mut attrs = attrs.clone();
        let mut children = children.clone();
        for (&(owner, name), value) in look {
            if owner != kind {
                continue;
            }
            if name == SEPARATOR {
                let text = paragraph(value)?;
                children.insert_str(
                    0,
                    &format!("<chart:label-separator>{text}</chart:label-separator>"),
                );
            } else {
                let value = escape(value)?;
                attrs.push_str(&format!(r#" {}:{name}="{value}""#, prefix(kind, name)));
            }
        }
        if !attrs.is_empty() || !children.is_empty() {
            xml.push_str(&format!("<style:{tag}{attrs}>{children}</style:{tag}>"));
        }
    }
    Ok(xml)
}
