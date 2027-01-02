//! Formatting of ODF charts as flat properties, ODF 1.3 Part 3 §§16.2, 17.22 and 20.
use std::collections::BTreeMap;

use eoc_model::{
    AxisLook, BarShape, Blanks, CellRange, Chart, ChartColor, ChartFill, ChartKind, ChartLine,
    ChartMarker, ChartNumberFormat, ChartShape, ChartText, ColorChange, Crossing, DataLabels,
    ErrorAmount, ErrorBars, ErrorSides, ErrorSource, LabelLook, LabelPosition, LineDash,
    MarkerSymbol, Scalar, Stacking, TickLabels, TickMark, TitleLook,
};
use roxmltree::Node;

use super::{CHART, single};
use crate::odf::slides::scaled_emu;
use crate::odf::{DRAW, FO, STYLE, SVG, TEXT, read_text};
use crate::{MAX_EXPANDED_BYTES, Result};

mod encode;
pub(super) use encode::{Stop, properties, styles};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Kind {
    Style,
    Chart,
    Graphic,
    Text,
}

/// Property values of one style. A number format is held as its code.
pub(super) type Look = BTreeMap<(Kind, &'static str), String>;

pub(super) const PROPERTIES: [(Kind, &str); 3] = [
    (Kind::Chart, "chart-properties"),
    (Kind::Graphic, "graphic-properties"),
    (Kind::Text, "text-properties"),
];
pub(super) const VALUE_FORMAT: &str = "data-style-name";
pub(super) const PERCENT_FORMAT: &str = "percentage-data-style-name";
/// An element of the chart properties that is handled like an attribute.
pub(super) const SEPARATOR: &str = "label-separator";
const TURN: i32 = 360 * 60_000;

const KNOWN: [(Kind, &str, &str, &[&str]); 9] = [
    (Kind::Style, "style", STYLE, &[VALUE_FORMAT, PERCENT_FORMAT]),
    (
        Kind::Chart,
        "chart",
        CHART,
        &[
            "stacked",
            "percentage",
            "vertical",
            "treat-empty-cells",
            "include-hidden-cells",
            "group-bars-per-axis",
            "angle-offset",
            "hole-size",
            "lines",
            "interpolation",
            "visible",
            "reverse-direction",
            "minimum",
            "maximum",
            "interval-major",
            "interval-minor-divisor",
            "logarithmic",
            "tick-marks-major-inner",
            "tick-marks-major-outer",
            "tick-marks-minor-inner",
            "tick-marks-minor-outer",
            "axis-position",
            "axis-label-position",
            "display-label",
            "gap-width",
            "overlap",
            "link-data-style-to-source",
            "symbol-type",
            "symbol-name",
            "symbol-width",
            "symbol-height",
            "pie-offset",
            "data-label-number",
            "data-label-text",
            "data-label-series",
            "data-label-symbol",
            "label-position",
            SEPARATOR,
            "regression-type",
            "regression-max-degree",
            "regression-period",
            "regression-name",
            "three-dimensional",
            "deep",
            "right-angled-axes",
            "solid-type",
            "error-category",
            "error-percentage",
            "error-upper-limit",
            "error-lower-limit",
            "error-upper-indicator",
            "error-lower-indicator",
            "error-upper-range",
            "error-lower-range",
        ],
    ),
    (Kind::Chart, "style", STYLE, &["rotation-angle"]),
    (
        Kind::Graphic,
        "draw",
        DRAW,
        &["fill", "fill-color", "opacity", "stroke"],
    ),
    (
        Kind::Graphic,
        "svg",
        SVG,
        &["stroke-width", "stroke-color", "stroke-opacity"],
    ),
    (
        Kind::Text,
        "fo",
        FO,
        &[
            "font-size",
            "font-weight",
            "font-style",
            "color",
            "font-family",
        ],
    ),
    (
        Kind::Text,
        "style",
        STYLE,
        &[
            "font-size-asian",
            "font-weight-asian",
            "font-style-asian",
            "font-family-asian",
        ],
    ),
    (Kind::Text, "style", STYLE, &["font-name"]),
    (Kind::Text, "style", STYLE, &["font-name-asian"]),
];

pub(super) fn known(kind: Kind, ns: Option<&str>, name: &str) -> Option<&'static str> {
    let groups = KNOWN
        .iter()
        .filter(|(k, _, uri, _)| *k == kind && ns == Some(uri));
    let mut names = groups.flat_map(|(_, _, _, names)| names.iter().copied());
    names.find(|known| *known == name)
}

fn prefix(kind: Kind, name: &str) -> &'static str {
    KNOWN
        .iter()
        .find(|(k, _, _, names)| *k == kind && names.contains(&name))
        .map_or("chart", |group| group.1)
}

/// Families and number formats that the styles of one document name.
#[derive(Default)]
pub(super) struct Named<'a> {
    pub faces: BTreeMap<&'a str, &'a str>,
    /// None for a format without a code.
    pub formats: BTreeMap<&'a str, Option<String>>,
}

/// The properties that one style states itself, and whether some have no place here.
pub(super) fn collect(style: Node<'_, '_>, named: &Named<'_>) -> Result<(Look, bool)> {
    let mut look = Look::new();
    let mut missing = false;
    for attr in style.attributes() {
        if let Some(name) = known(Kind::Style, attr.namespace(), attr.name()) {
            match named.formats.get(attr.value()) {
                Some(Some(code)) => {
                    look.insert((Kind::Style, name), code.clone());
                }
                _ => missing |= !attr.value().is_empty(),
            }
        }
    }
    for (kind, tag) in PROPERTIES {
        let Some(node) = single(style, STYLE, tag)? else {
            continue;
        };
        for attr in node.attributes() {
            let Some(name) = known(kind, attr.namespace(), attr.name()) else {
                continue;
            };
            let (name, value) = match name {
                "font-name" | "font-name-asian" => {
                    let slot = if name == "font-name" {
                        "font-family"
                    } else {
                        "font-family-asian"
                    };
                    let face = named.faces.get(attr.value()).copied();
                    if look.contains_key(&(kind, slot)) {
                        continue;
                    }
                    (slot, face.unwrap_or(attr.value()))
                }
                name => (name, attr.value()),
            };
            look.insert((kind, name), value.to_owned());
        }
        if kind == Kind::Chart {
            missing |= single(node, CHART, "symbol-image")?.is_some();
            if let Some(separator) = single(node, CHART, SEPARATOR)? {
                let text = match single(separator, TEXT, "p")? {
                    Some(p) => read_text(p, MAX_EXPANDED_BYTES)?,
                    None => String::new(),
                };
                look.insert((kind, SEPARATOR), text);
            }
        }
    }
    Ok((look, missing))
}

/// Label, symbol and line settings of the plot area hold for each series.
pub(super) fn inherit(look: &mut Look, plot: &Look) {
    const SHARED: [&str; 9] = [
        "solid-type",
        "interpolation",
        "symbol-type",
        "symbol-name",
        "symbol-width",
        "symbol-height",
        "label-position",
        "data-label-symbol",
        SEPARATOR,
    ];
    for name in SHARED {
        let key = (Kind::Chart, name);
        if let Some(value) = plot.get(&key) {
            look.entry(key).or_insert_with(|| value.clone());
        }
    }
}

fn get<'l>(look: &'l Look, kind: Kind, name: &'static str) -> Option<&'l str> {
    look.get(&(kind, name)).map(String::as_str)
}

pub(super) fn flag(look: &Look, name: &'static str) -> Option<bool> {
    match get(look, Kind::Chart, name)? {
        "true" | "1" => Some(true),
        "false" | "0" => Some(false),
        _ => None,
    }
}

fn number(look: &Look, name: &'static str) -> Option<Scalar> {
    let value = get(look, Kind::Chart, name)?.trim().parse().ok()?;
    Scalar::new(value).ok()
}

/// The body of the bars in a chart with depth.
pub(super) fn body(look: &Look) -> BarShape {
    match get(look, Kind::Chart, "solid-type") {
        Some("cylinder") => BarShape::Cylinder,
        Some("cone") => BarShape::Cone,
        Some("pyramid") => BarShape::Pyramid,
        _ => BarShape::Box,
    }
}

/// Whether a style outside of an error indicator asks for error bars.
pub(super) fn asks_for_errors(look: &Look) -> bool {
    get(look, Kind::Chart, "error-category").is_some_and(|category| category != "none")
}

/// The error bars that an indicator shows, if their amounts have a place here.
/// `cells` finds the cells that a range names.
pub(super) fn error_bars(
    look: &Look,
    across: bool,
    cells: &dyn Fn(&str) -> Result<CellRange>,
    missing: &mut bool,
) -> Option<ErrorBars> {
    let shown = |name| flag(look, name) == Some(true);
    let sides = match (
        shown("error-upper-indicator"),
        shown("error-lower-indicator"),
    ) {
        (true, true) => ErrorSides::Both,
        (true, false) => ErrorSides::Plus,
        (false, true) => ErrorSides::Minus,
        (false, false) => return None,
    };
    let amount = match get(look, Kind::Chart, "error-category")? {
        "none" => return None,
        "percentage" => number(look, "error-percentage").map(ErrorAmount::Percent),
        "constant" => {
            let upper = number(look, "error-upper-limit");
            let lower = number(look, "error-lower-limit");
            let same = match sides {
                ErrorSides::Plus => upper,
                ErrorSides::Minus => lower,
                ErrorSides::Both => upper.filter(|_| upper == lower),
            };
            same.map(ErrorAmount::Fixed)
        }
        "standard-deviation" => Scalar::new(1.).ok().map(ErrorAmount::Deviations),
        "standard-error" => Some(ErrorAmount::Standard),
        "cell-range" => {
            let source = |name, shown: bool| {
                let text = get(look, Kind::Chart, name).filter(|_| shown);
                text.map(|text| cells(text).map(ErrorSource::Cells))
                    .transpose()
            };
            let plus = source("error-upper-range", sides != ErrorSides::Minus);
            let minus = source("error-lower-range", sides != ErrorSides::Plus);
            match (plus, minus) {
                (Ok(None), Ok(None)) | (Err(_), _) | (_, Err(_)) => None,
                (Ok(plus), Ok(minus)) => Some(ErrorAmount::Own { plus, minus }),
            }
        }
        _ => None,
    };
    let positive = amount.filter(|amount| match amount {
        ErrorAmount::Percent(n) | ErrorAmount::Fixed(n) => n.get() >= 0.,
        ErrorAmount::Deviations(_) | ErrorAmount::Standard | ErrorAmount::Own { .. } => true,
    });
    let Some(amount) = positive else {
        *missing = true;
        return None;
    };
    Some(ErrorBars {
        across,
        sides,
        amount,
        capped: true,
        line: line(look, missing),
    })
}

/// Bring an angle into the range above -180 and up to 180 degrees.
pub(super) fn upright(angle: i32) -> i32 {
    let turned = angle.rem_euclid(TURN);
    if turned > TURN / 2 {
        turned - TURN
    } else {
        turned
    }
}

fn degrees(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    let (value, scale) = if let Some(value) = raw.strip_suffix("grad") {
        (value, 0.9)
    } else if let Some(value) = raw.strip_suffix("rad") {
        (value, 180. / std::f64::consts::PI)
    } else {
        (raw.strip_suffix("deg").unwrap_or(raw), 1.)
    };
    let value = value.trim().parse::<f64>().ok()? * scale;
    (value.abs() < 1e6).then_some(value)
}

/// Thousandths of a percent.
fn share(raw: &str) -> Option<i32> {
    let (value, scale) = match raw.trim().strip_suffix('%') {
        Some(value) => (value, 1e3),
        None => (raw.trim(), 1e5),
    };
    let value = value.parse::<f64>().ok()? * scale;
    (0. ..=1e5).contains(&value).then(|| value.round() as i32)
}

fn rgb(raw: &str) -> Option<[u8; 3]> {
    let value = raw.trim().strip_prefix('#')?;
    if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(value, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

fn paint(look: &Look, color: &'static str, opacity: &'static str) -> Option<ChartFill> {
    let color = ChartColor::rgb(rgb(get(look, Kind::Graphic, color)?)?);
    let alpha = get(look, Kind::Graphic, opacity).and_then(share);
    Some(ChartFill::Solid(match alpha.filter(|&n| n < 100_000) {
        Some(alpha) => color.with(&[ColorChange::Alpha(alpha)]),
        None => color,
    }))
}

pub(super) fn line(look: &Look, missing: &mut bool) -> Option<ChartLine> {
    let stroke = get(look, Kind::Graphic, "stroke");
    let width = get(look, Kind::Graphic, "stroke-width");
    let line = ChartLine {
        width_emu: width.and_then(|raw| u32::try_from(scaled_emu(raw, 1).ok()?).ok()),
        fill: if stroke == Some("none") {
            Some(ChartFill::None)
        } else {
            paint(look, "stroke-color", "stroke-opacity")
        },
        // The pattern is defined in another part, so the line is drawn with a plain one.
        dash: (stroke == Some("dash")).then_some(LineDash::Dash),
    };
    *missing |= line.dash.is_some();
    (line != ChartLine::default()).then_some(line)
}

pub(super) fn shape(look: &Look, missing: &mut bool) -> ChartShape {
    let fill = match get(look, Kind::Graphic, "fill") {
        Some("none") => Some(ChartFill::None),
        other => {
            *missing |= other.is_some_and(|fill| fill != "solid");
            paint(look, "fill-color", "opacity")
        }
    };
    ChartShape {
        fill,
        line: line(look, missing),
    }
}

pub(super) fn text(look: &Look) -> ChartText {
    let get = |name| get(look, Kind::Text, name);
    let size = get("font-size").and_then(|raw| match raw.trim().strip_suffix("pt") {
        Some(points) => Some((points.trim().parse::<f64>().ok()? * 100.).round() as u32),
        None => u32::try_from(scaled_emu(raw, 1).ok()? / 127).ok(),
    });
    let face = |name| {
        let family: &str = get(name)?;
        let family = family.split(',').next()?.trim().trim_matches(['\'', '"']);
        (!family.is_empty()).then(|| family.to_owned())
    };
    let turn = look.get(&(Kind::Chart, "rotation-angle"));
    ChartText {
        size_hundredths_pt: size.filter(|size| (100..=400_000).contains(size)),
        bold: get("font-weight").and_then(|weight| match weight {
            "normal" => Some(false),
            "bold" => Some(true),
            other => Some(other.parse::<u32>().ok()? >= 600),
        }),
        italic: get("font-style").map(|style| style != "normal"),
        color: get("color")
            .and_then(rgb)
            .map(|c| ChartFill::Solid(ChartColor::rgb(c))),
        latin: face("font-family"),
        east_asian: face("font-family-asian"),
        // ODF counts against the clock.
        angle: turn
            .and_then(|raw| degrees(raw))
            .map(|angle| upright((-angle * 60_000.).round() as i32)),
    }
}

pub(super) fn title(look: &Look, missing: &mut bool) -> TitleLook {
    TitleLook {
        shape: shape(look, missing),
        text: text(look),
        ..TitleLook::default()
    }
}

fn number_format(look: &Look, name: &'static str) -> Option<ChartNumberFormat> {
    let code = get(look, Kind::Style, name)?;
    let linked = flag(look, "link-data-style-to-source").unwrap_or(false);
    (!linked || code != "General").then(|| ChartNumberFormat {
        code: code.to_owned(),
        linked,
    })
}

const SYMBOLS: [(MarkerSymbol, &str); 8] = [
    (MarkerSymbol::Circle, "circle"),
    (MarkerSymbol::Square, "square"),
    (MarkerSymbol::Diamond, "diamond"),
    (MarkerSymbol::Triangle, "arrow-up"),
    (MarkerSymbol::Cross, "x"),
    (MarkerSymbol::Plus, "plus"),
    (MarkerSymbol::Star, "asterisk"),
    (MarkerSymbol::Dash, "horizontal-bar"),
];

/// Whether ODF has a name for the symbol.
pub(super) fn symbol(own: MarkerSymbol) -> bool {
    own == MarkerSymbol::None || SYMBOLS.iter().any(|(known, _)| *known == own)
}

pub(super) fn marker(look: &Look, missing: &mut bool) -> ChartMarker {
    let get = |name| get(look, Kind::Chart, name);
    let symbol = match get("symbol-type") {
        Some("none") => Some(MarkerSymbol::None),
        Some("named-symbol") => {
            let name = get("symbol-name").unwrap_or_default();
            let found = SYMBOLS.iter().find(|(_, known)| *known == name);
            *missing |= found.is_none();
            Some(found.map_or(MarkerSymbol::Diamond, |(symbol, _)| *symbol))
        }
        Some("image") => {
            *missing = true;
            None
        }
        _ => None,
    };
    let size = get("symbol-width").and_then(|raw| scaled_emu(raw, 1).ok());
    ChartMarker {
        symbol,
        size: size.map(|size| ((size + 6350) / 12_700).clamp(2, 72) as u8),
        shape: ChartShape::default(),
    }
}

const POSITIONS: [(LabelPosition, &str); 9] = [
    (LabelPosition::BestFit, "avoid-overlap"),
    (LabelPosition::Center, "center"),
    (LabelPosition::InsideBase, "near-origin"),
    (LabelPosition::InsideEnd, "inside"),
    (LabelPosition::OutsideEnd, "outside"),
    (LabelPosition::Left, "left"),
    (LabelPosition::Right, "right"),
    (LabelPosition::Above, "top"),
    (LabelPosition::Below, "bottom"),
];

/// Whether ODF has a name for the place of a label.
pub(super) fn placed(position: LabelPosition) -> bool {
    POSITIONS.iter().any(|(known, _)| *known == position)
}

fn label_format(shown: DataLabels) -> &'static str {
    if shown.percent && !shown.value {
        PERCENT_FORMAT
    } else {
        VALUE_FORMAT
    }
}

/// Everything of a data label except its box, which is a style of its own.
pub(super) fn labels(look: &Look, shown: DataLabels, missing: &mut bool) -> LabelLook {
    let stated = get(look, Kind::Chart, "label-position");
    let position = stated.and_then(|name| POSITIONS.iter().find(|(_, known)| *known == name));
    *missing |= stated.is_some() && position.is_none();
    LabelLook {
        position: position.map(|(position, _)| *position),
        number_format: number_format(look, label_format(shown)),
        separator: get(look, Kind::Chart, SEPARATOR)
            .filter(|text| *text != " ")
            .map(str::to_owned),
        legend_key: flag(look, "data-label-symbol").unwrap_or(false),
        shape: ChartShape::default(),
        text: text(look),
    }
}

pub(super) fn smooth(look: &Look, missing: &mut bool) -> bool {
    let stated = get(look, Kind::Chart, "interpolation").unwrap_or("none");
    let curve = matches!(stated, "cubic-spline" | "b-spline");
    *missing |= !matches!(stated, "none" | "linear" | "cubic-spline");
    curve
}

pub(super) fn count(look: &Look, name: &'static str) -> Option<u32> {
    get(look, Kind::Chart, name)?
        .trim()
        .trim_end_matches('%')
        .parse()
        .ok()
}

pub(super) fn overlap(look: &Look) -> Option<i8> {
    let raw = get(look, Kind::Chart, "overlap")?
        .trim()
        .trim_end_matches('%');
    Some(raw.parse::<i32>().ok()?.clamp(-100, 100) as i8)
}

pub(super) fn trend_name(look: &Look) -> Option<String> {
    let name = get(look, Kind::Chart, "regression-name")?;
    (!name.is_empty()).then(|| name.to_owned())
}

pub(super) fn blanks(look: &Look, kind: ChartKind, missing: &mut bool) -> Blanks {
    match get(look, Kind::Chart, "treat-empty-cells") {
        Some("leave-gap") => Blanks::Gap,
        Some("use-zero") => Blanks::Zero,
        Some("ignore") => Blanks::Span,
        other => {
            *missing |= other.is_some();
            // §20.71 leaves a gap in every chart but a scatter chart.
            if kind == ChartKind::Scatter {
                Blanks::Span
            } else {
                Blanks::Gap
            }
        }
    }
}

/// Clockwise from the top. §20.2 counts from the right and against the clock.
pub(super) fn first_angle(look: &Look) -> u16 {
    let offset = get(look, Kind::Chart, "angle-offset").and_then(degrees);
    (90. - offset.unwrap_or(90.)).rem_euclid(360.).round() as u16 % 360
}

pub(super) fn axis(look: &Look, secondary: bool, missing: &mut bool) -> AxisLook {
    let mut axis = AxisLook::default();
    let scale = &mut axis.scale;
    scale.minimum = number(look, "minimum");
    scale.maximum = number(look, "maximum");
    scale.major = number(look, "interval-major").filter(|step| step.get() > 0.);
    let divisor = count(look, "interval-minor-divisor").filter(|&n| n > 0);
    scale.minor = scale
        .major
        .zip(divisor)
        .and_then(|(step, n)| Scalar::new(step.get() / f64::from(n)).ok());
    if flag(look, "logarithmic") == Some(true) {
        scale.log_base = Scalar::new(10.).ok();
    }
    let tick = |inner, outer| match (flag(look, inner), flag(look, outer)) {
        (Some(true), Some(true)) => TickMark::Cross,
        (Some(true), _) => TickMark::Inside,
        (_, Some(true)) => TickMark::Outside,
        _ => TickMark::None,
    };
    axis.major_tick = tick("tick-marks-major-inner", "tick-marks-major-outer");
    axis.minor_tick = tick("tick-marks-minor-inner", "tick-marks-minor-outer");
    axis.labels = match get(look, Kind::Chart, "axis-label-position") {
        _ if flag(look, "display-label") == Some(false) => TickLabels::None,
        Some("outside-start") => TickLabels::Low,
        Some("outside-end") => TickLabels::High,
        other => {
            *missing |= other.is_some_and(|place| place != "near-axis");
            TickLabels::NextToAxis
        }
    };
    axis.crossing = match get(look, Kind::Chart, "axis-position") {
        None => Crossing::Automatic,
        Some("start") => Crossing::Minimum,
        Some("end") if secondary => Crossing::Automatic,
        Some("end") => Crossing::Maximum,
        Some(_) => match number(look, "axis-position") {
            Some(value) if value.get() != 0. => Crossing::At(value),
            Some(_) if secondary => Crossing::Origin,
            Some(_) => Crossing::Automatic,
            None => {
                *missing = true;
                Crossing::Automatic
            }
        },
    };
    axis.number_format = number_format(look, VALUE_FORMAT);
    axis.line = line(look, missing);
    axis.text = text(look);
    axis
}

/// How the plot area stacks its values: as the first series that can.
pub(super) fn stacking(chart: &Chart) -> Stacking {
    let first = chart.series.iter().find(|s| s.kind.stacks());
    first.map_or(Stacking::None, |series| series.stacking)
}
