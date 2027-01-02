use eoc_model::{
    Axis, BarShape, Blanks, CellRange, Chart, ChartKind, ChartMarker, Crossing, DataLabels,
    ErrorAmount, ErrorBars, ErrorSides, ErrorSource, LOST_REFERENCE, LabelLook, LabelPosition,
    LegendPosition, MarkerSymbol, Object, ObjectId, PointLook, Series, SeriesData, Snapshot,
    Stacking, TickLabels, TickMark, TimeUnit, TitleLook, Trendline, View3d,
};

use super::super::reference;
use super::{Plane, UNITS, namespace, planes, valid_id};
use crate::sheet::encode_name;
use crate::xml::{escape, number};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result};

mod extended;
mod shape;

pub(crate) use extended::patch_extended;

pub(super) const AXIS_IDS: [[u32; 2]; 2] = [[1, 2], [3, 4]];

/// Write references and all chart caches from a single snapshot.
pub fn write_ooxml(
    snapshot: &Snapshot,
    id: ObjectId,
    sheets: &[(ObjectId, &str)],
    class: Conformance,
    embedded_relation: Option<&str>,
) -> Result<String> {
    let Object::Chart(chart) = snapshot.model().object(id)? else {
        return Err(Error::Unrepresentable);
    };
    if embedded_relation.is_some_and(|id| !valid_id(id)) {
        return Err(Error::Unrepresentable);
    }
    chart.validate()?;
    // Only the part that Excel wrote holds the link to the pivot table. Series behind each other
    // need the axis that names them.
    let rows = chart.look.view.is_some_and(|view| view.rows) && chart.look.rows_axis.is_none();
    if rows || chart.series.iter().any(|series| series.pivot.is_some()) {
        return Err(Error::Unrepresentable);
    }
    planes(chart, Error::Unrepresentable)?;
    let data = snapshot.chart_data(id)?;
    canonical(
        chart,
        &data.series,
        sheets,
        class,
        embedded_relation,
        AXIS_IDS,
    )
}

/// The markup that says exactly what the model holds. `ids` are the axes in physical order.
pub(super) fn canonical(
    chart: &Chart,
    data: &[SeriesData],
    sheets: &[(ObjectId, &str)],
    class: Conformance,
    embedded_relation: Option<&str>,
    ids: [[u32; 2]; 2],
) -> Result<String> {
    chart.validate()?;
    let planes = planes(chart, Error::Unrepresentable)?;
    let look = &chart.look;
    let mut xml = Xml {
        out: String::new(),
        strict: class == Conformance::Strict,
        language: look.language.as_deref().map(escape).transpose()?,
    };
    xml.add(&format!(
        r#"<c:chartSpace xmlns:c="{}" xmlns:a="{}" xmlns:r="{}">"#,
        namespace(class),
        class.drawing(),
        class.rel()
    ))?;
    if look.dates_1904 {
        xml.flag("date1904", true)?;
    }
    xml.flag("roundedCorners", look.rounded)?;
    if let Some(style) = look.style {
        xml.value("style", style)?;
    }
    xml.add("<c:chart>")?;
    let titled = !chart.title.is_empty() || look.title.automatic;
    xml.title(&chart.title, &look.title)?;
    xml.flag("autoTitleDeleted", !titled)?;
    if let Some(view) = &look.view {
        xml.view(view)?;
    }
    xml.add("<c:plotArea>")?;
    xml.plots(chart, data, sheets, ids)?;
    for (slot, axes) in [&chart.primary, &chart.secondary].into_iter().enumerate() {
        if let Some(plane) = planes[slot] {
            let [x, y] = plane.axis_names();
            let [first, second] = ids[slot];
            xml.axis(&axes.x, x, [first, second], ["b", "t"][slot])?;
            xml.axis(&axes.y, y, [second, first], ["l", "r"][slot])?;
        }
    }
    if let Some(axis) = &look.rows_axis {
        let value = ids[0][usize::from(planes[0] != Some(Plane::Horizontal))];
        xml.axis(axis, "serAx", [rows_id(ids), value], "b")?;
    }
    if let Some(table) = &look.table {
        xml.add("<c:dTable>")?;
        for (name, shown) in [
            ("showHorzBorder", table.horizontal),
            ("showVertBorder", table.vertical),
            ("showOutline", table.outline),
            ("showKeys", table.keys),
        ] {
            xml.flag(name, shown)?;
        }
        xml.shape(&table.shape)?;
        xml.text(&table.text)?;
        xml.add("</c:dTable>")?;
    }
    xml.shape(&look.plot)?;
    xml.add("</c:plotArea>")?;
    if let Some(pos) = chart.legend {
        xml.add("<c:legend>")?;
        xml.value(
            "legendPos",
            match pos {
                LegendPosition::Left => "l",
                LegendPosition::Right => "r",
                LegendPosition::Top => "t",
                LegendPosition::Bottom => "b",
                LegendPosition::TopRight => "tr",
            },
        )?;
        for index in &look.legend.hidden {
            xml.add("<c:legendEntry>")?;
            xml.value("idx", index)?;
            xml.flag("delete", true)?;
            xml.add("</c:legendEntry>")?;
        }
        xml.flag("overlay", look.legend.overlay)?;
        xml.shape(&look.legend.shape)?;
        xml.text(&look.legend.text)?;
        xml.add("</c:legend>")?;
    }
    xml.flag("plotVisOnly", !look.plot_hidden)?;
    xml.value(
        "dispBlanksAs",
        match look.blanks {
            Blanks::Gap => "gap",
            Blanks::Zero => "zero",
            Blanks::Span => "span",
        },
    )?;
    xml.add("</c:chart>")?;
    xml.shape(&look.area)?;
    xml.text(&look.text)?;
    if let Some(rel) = embedded_relation {
        xml.add(&format!(
            r#"<c:externalData r:id="{rel}"><c:autoUpdate val="0"/></c:externalData>"#
        ))?;
    }
    xml.add("</c:chartSpace>")?;
    Ok(xml.out)
}

enum Points<'a> {
    Name(&'a str),
    Text(&'a [Option<String>]),
    Numbers(&'a [Option<f64>]),
}

impl Points<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Name(_) => 1,
            Self::Text(values) => values.len(),
            Self::Numbers(values) => values.len(),
        }
    }

    fn encoded(&self, index: usize) -> Result<Option<String>> {
        match self {
            Self::Name(s) => encode_name(s).map(Some),
            Self::Text(strings) => strings[index].as_deref().map(encode_name).transpose(),
            Self::Numbers(values) => Ok(values[index].map(number)),
        }
    }
}

struct Xml {
    out: String,
    strict: bool,
    language: Option<String>,
}

fn symbol(value: MarkerSymbol) -> &'static str {
    match value {
        MarkerSymbol::None => "none",
        MarkerSymbol::Circle => "circle",
        MarkerSymbol::Square => "square",
        MarkerSymbol::Diamond => "diamond",
        MarkerSymbol::Triangle => "triangle",
        MarkerSymbol::Cross => "x",
        MarkerSymbol::Plus => "plus",
        MarkerSymbol::Star => "star",
        MarkerSymbol::Dash => "dash",
        MarkerSymbol::Dot => "dot",
    }
}

fn place(value: LabelPosition) -> &'static str {
    match value {
        LabelPosition::BestFit => "bestFit",
        LabelPosition::Center => "ctr",
        LabelPosition::InsideBase => "inBase",
        LabelPosition::InsideEnd => "inEnd",
        LabelPosition::OutsideEnd => "outEnd",
        LabelPosition::Left => "l",
        LabelPosition::Right => "r",
        LabelPosition::Above => "t",
        LabelPosition::Below => "b",
    }
}

fn unit(value: TimeUnit) -> &'static str {
    match value {
        TimeUnit::Days => "days",
        TimeUnit::Months => "months",
        TimeUnit::Years => "years",
    }
}

impl Xml {
    fn add(&mut self, fragment: &str) -> Result<()> {
        if fragment.len() > MAX_EXPANDED_BYTES - self.out.len() {
            return Err(Error::Limit);
        }
        self.out
            .try_reserve(fragment.len())
            .map_err(|_| Error::Limit)?;
        self.out.push_str(fragment);
        Ok(())
    }

    fn value(&mut self, name: &str, value: impl std::fmt::Display) -> Result<()> {
        self.add(&format!(r#"<c:{name} val="{value}"/>"#))
    }

    fn flag(&mut self, name: &str, value: bool) -> Result<()> {
        self.value(name, u8::from(value))
    }

    fn title(&mut self, text: &str, look: &TitleLook) -> Result<()> {
        if text.is_empty() && !look.automatic {
            return Ok(());
        }
        self.add("<c:title>")?;
        if !text.is_empty() {
            self.add("<c:tx>")?;
            self.rich(text, &look.text)?;
            self.add("</c:tx>")?;
        }
        self.flag("overlay", look.overlay)?;
        self.shape(&look.shape)?;
        if text.is_empty() {
            self.text(&look.text)?;
        }
        self.add("</c:title>")
    }

    fn axis(&mut self, axis: &Axis, tag: &str, [id, cross]: [u32; 2], pos: &str) -> Result<()> {
        let look = &axis.look;
        let scale = &look.scale;
        let dates = scale.dates.filter(|_| tag == "catAx");
        if tag == "valAx" && scale.dates.is_some() || tag == "catAx" && scale.log_base.is_some() {
            return Err(Error::Unrepresentable);
        }
        let tag = if dates.is_some() { "dateAx" } else { tag };
        self.add(&format!("<c:{tag}>"))?;
        self.value("axId", id)?;
        self.add("<c:scaling>")?;
        if let Some(base) = scale.log_base {
            self.value("logBase", base.get())?;
        }
        self.value(
            "orientation",
            if axis.reversed { "maxMin" } else { "minMax" },
        )?;
        for (name, value) in [("max", scale.maximum), ("min", scale.minimum)] {
            if let Some(value) = value {
                self.value(name, value.get())?;
            }
        }
        self.add("</c:scaling>")?;
        self.flag("delete", axis.hidden)?;
        self.value("axPos", pos)?;
        for (name, grid) in [
            ("majorGridlines", &look.major_grid),
            ("minorGridlines", &look.minor_grid),
        ] {
            let Some(line) = grid else {
                continue;
            };
            if *line == Default::default() {
                self.add(&format!("<c:{name}/>"))?;
            } else {
                self.add(&format!("<c:{name}>"))?;
                self.line_only(Some(line))?;
                self.add(&format!("</c:{name}>"))?;
            }
        }
        self.title(&axis.title, &look.title)?;
        self.number_format(look.number_format.as_ref())?;
        for (name, tick) in [
            ("majorTickMark", look.major_tick),
            ("minorTickMark", look.minor_tick),
        ] {
            self.value(
                name,
                match tick {
                    TickMark::None => "none",
                    TickMark::Inside => "in",
                    TickMark::Outside => "out",
                    TickMark::Cross => "cross",
                },
            )?;
        }
        self.value(
            "tickLblPos",
            match look.labels {
                TickLabels::NextToAxis => "nextTo",
                TickLabels::Low => "low",
                TickLabels::High => "high",
                TickLabels::None => "none",
            },
        )?;
        self.line_only(look.line.as_ref())?;
        self.text(&look.text)?;
        self.value("crossAx", cross)?;
        let secondary = matches!(pos, "t" | "r");
        match look.crossing {
            Crossing::Automatic if secondary => self.value("crosses", "max")?,
            Crossing::Automatic | Crossing::Origin => self.value("crosses", "autoZero")?,
            Crossing::Minimum => self.value("crosses", "min")?,
            Crossing::Maximum => self.value("crosses", "max")?,
            Crossing::At(value) => self.value("crossesAt", value.get())?,
        }
        let major = scale.major.map(|v| v.get());
        let minor = scale.minor.map(|v| v.get());
        if let Some(dates) = dates {
            self.flag("auto", false)?;
            if let Some(base) = dates.base {
                self.value("baseTimeUnit", unit(base))?;
            }
            for (name, step, kind, value) in [
                ("majorUnit", major, "majorTimeUnit", dates.major),
                ("minorUnit", minor, "minorTimeUnit", dates.minor),
            ] {
                if let Some(step) = step {
                    self.value(name, step)?;
                }
                if let Some(value) = value {
                    self.value(kind, unit(value))?;
                }
            }
        } else if tag == "valAx" {
            let between = look.between.unwrap_or(true);
            self.value("crossBetween", if between { "between" } else { "midCat" })?;
            for (name, value) in [("majorUnit", major), ("minorUnit", minor)] {
                if let Some(value) = value {
                    self.value(name, value)?;
                }
            }
            if let Some(size) = scale.unit.map(|v| v.get()) {
                self.add("<c:dispUnits>")?;
                match UNITS.iter().find(|(_, value)| *value == size) {
                    Some((name, _)) => self.value("builtInUnit", name)?,
                    None => self.value("custUnit", size)?,
                }
                self.add("</c:dispUnits>")?;
            }
        } else {
            for (name, value) in [
                ("tickLblSkip", look.label_step),
                ("tickMarkSkip", look.tick_step),
            ] {
                if let Some(value) = value {
                    self.value(name, value)?;
                }
            }
            if look.flat_levels {
                self.flag("noMultiLvlLbl", true)?;
            }
        }
        self.add(&format!("</c:{tag}>"))
    }

    fn view(&mut self, view: &View3d) -> Result<()> {
        self.add("<c:view3D>")?;
        self.value("rotX", view.elevation)?;
        if let Some(height) = view.height {
            self.value("hPercent", height)?;
        }
        self.value("rotY", view.rotation)?;
        self.value("depthPercent", view.depth)?;
        self.flag("rAngAx", view.right_angled)?;
        if !view.right_angled {
            self.value("perspective", view.perspective)?;
        }
        self.add("</c:view3D>")
    }

    fn plots(
        &mut self,
        chart: &Chart,
        data: &[SeriesData],
        sheets: &[(ObjectId, &str)],
        ids: [[u32; 2]; 2],
    ) -> Result<()> {
        let mut groups = Vec::new();
        for series in &chart.series {
            let key = (series.kind, series.secondary);
            if !groups.contains(&key) {
                groups.push(key);
            }
        }
        let rows = rows_id(ids);
        let colors = chart.color_indices();
        for (kind, secondary) in groups {
            let slot = usize::from(secondary);
            let members: Vec<_> = (0..chart.series.len())
                .filter(|&i| (chart.series[i].kind, chart.series[i].secondary) == (kind, secondary))
                .collect();
            let first = &chart.series[members[0]];
            let solid = first.look.solid;
            let disc = kind == ChartKind::Pie && chart.look.view.is_some();
            let tag = if solid.is_some() {
                "bar3DChart"
            } else if disc {
                "pie3DChart"
            } else {
                group_tag(kind)
            };
            self.add(&format!("<c:{tag}>"))?;
            let grouping = |plain| match first.stacking {
                Stacking::None => plain,
                Stacking::Stacked => "stacked",
                Stacking::Percent => "percentStacked",
            };
            match kind {
                ChartKind::Bar | ChartKind::Column => {
                    self.value("barDir", if kind == ChartKind::Bar { "bar" } else { "col" })?;
                    let rows = chart.look.view.is_some_and(|view| view.rows);
                    self.value(
                        "grouping",
                        grouping(if rows { "standard" } else { "clustered" }),
                    )?;
                }
                ChartKind::Line | ChartKind::Area => {
                    self.value("grouping", grouping("standard"))?
                }
                ChartKind::Scatter => {
                    let style = if first.look.connected {
                        "lineMarker"
                    } else {
                        "marker"
                    };
                    self.value("scatterStyle", style)?;
                }
                ChartKind::Radar => self.value("radarStyle", "marker")?,
                ChartKind::FilledRadar => self.value("radarStyle", "filled")?,
                ChartKind::Pie | ChartKind::Doughnut => {}
            }
            let round = matches!(kind, ChartKind::Pie | ChartKind::Doughnut);
            self.flag("varyColors", chart.look.vary_colors.unwrap_or(round))?;
            for index in members {
                let series = &chart.series[index];
                self.series([index as u32, colors[index]], series, &data[index], sheets)?;
            }
            match kind {
                ChartKind::Column | ChartKind::Bar => {
                    if let Some(gap) = chart.look.gap_width[slot] {
                        self.value("gapWidth", gap)?;
                    }
                    let usual = if first.stacking == Stacking::None {
                        None
                    } else {
                        Some(100)
                    };
                    if let (Some(shape), Some(view)) = (solid, &chart.look.view) {
                        if let Some(gap) = view.gap_depth {
                            self.value("gapDepth", gap)?;
                        }
                        self.value("shape", bar_shape(shape))?;
                    } else if let Some(overlap) = chart.look.overlap[slot].or(usual) {
                        self.value("overlap", overlap)?;
                    }
                }
                ChartKind::Line => self.flag("marker", true)?,
                // The first slice of a disc starts at the rotation of its view.
                ChartKind::Pie if disc => {}
                ChartKind::Pie | ChartKind::Doughnut => {
                    self.value("firstSliceAng", chart.look.first_angle)?;
                    if kind == ChartKind::Doughnut
                        && let Some(size) = chart.look.hole_size
                    {
                        self.value("holeSize", size)?;
                    }
                }
                ChartKind::Area
                | ChartKind::Scatter
                | ChartKind::Radar
                | ChartKind::FilledRadar => {}
            }
            if let Some(plane) = Plane::for_kind(kind) {
                let mut ids = ids[slot];
                if plane == Plane::Horizontal {
                    ids.reverse();
                }
                for id in ids {
                    self.value("axId", id)?;
                }
                if solid.is_some() && chart.look.rows_axis.is_some() {
                    self.value("axId", rows)?;
                }
            }
            self.add(&format!("</c:{tag}>"))?;
        }
        Ok(())
    }

    fn series(
        &mut self,
        [place, color]: [u32; 2],
        series: &Series,
        data: &SeriesData,
        sheets: &[(ObjectId, &str)],
    ) -> Result<()> {
        self.add("<c:ser>")?;
        self.value("idx", color)?;
        self.value("order", place)?;
        // Office leaves hidden rows out of its caches.
        let shown: Vec<_> = (0..data.values.len())
            .filter(|&i| !data.is_hidden(i))
            .collect();
        if let Some(range) = series.name_range() {
            self.source(
                "tx",
                Some(range),
                (Points::Name(&data.name), None),
                &[0],
                sheets,
            )?;
        } else if series.name == LOST_REFERENCE {
            self.source(
                "tx",
                None,
                (Points::Name(LOST_REFERENCE), None),
                &[0],
                sheets,
            )?;
        } else if !series.name.is_empty() {
            self.add("<c:tx><c:v>")?;
            self.add(&encode_name(&series.name)?)?;
            self.add("</c:v></c:tx>")?;
        }
        let look = &series.look;
        self.shape(&look.shape)?;
        if look.invert_negative {
            self.flag("invertIfNegative", true)?;
        }
        self.marker(&look.marker)?;
        if let Some(distance) = look.explosion {
            self.value("explosion", distance)?;
        }
        for (index, point) in &look.points {
            self.point(*index, point)?;
        }
        self.labels(series)?;
        if let Some(trend) = series.trendline {
            self.trendline(trend, series)?;
        }
        for (place, bars) in look.errors.iter().enumerate() {
            let amounts = data.errors.get(place).ok_or(Error::Unrepresentable)?;
            self.error_bars(bars, series.kind == ChartKind::Scatter, amounts, sheets)?;
        }
        let scatter = series.kind == ChartKind::Scatter;
        if let Some(range) = series.categories
            && !data.outer.is_empty()
        {
            self.levels(range, data, &shown, sheets)?;
        } else if let Some(range) = series.categories {
            let format = data.category_format.as_deref();
            let points = match (&data.category_numbers, &data.categories) {
                (Some(numbers), _) => Points::Numbers(numbers),
                (None, Some(text)) => Points::Text(text),
                (None, None) => return Err(Error::Unrepresentable),
            };
            let tag = if scatter { "xVal" } else { "cat" };
            // Their count can differ from that of the values when cells went to another sheet.
            let named: Vec<_> = (0..points.len()).filter(|&i| !data.is_hidden(i)).collect();
            self.source(tag, Some(range), (points, format), &named, sheets)?;
        }
        let tag = if scatter { "yVal" } else { "val" };
        let values = (Points::Numbers(&data.values), data.value_format.as_deref());
        self.source(tag, series.values, values, &shown, sheets)?;
        if matches!(series.kind, ChartKind::Line | ChartKind::Scatter) {
            self.flag("smooth", look.smooth)?;
        }
        if let Some(shape) = look.solid {
            self.value("shape", bar_shape(shape))?;
        }
        self.add("</c:ser>")
    }

    fn marker(&mut self, marker: &ChartMarker) -> Result<()> {
        if *marker == ChartMarker::default() {
            return Ok(());
        }
        self.add("<c:marker>")?;
        if let Some(value) = marker.symbol {
            self.value("symbol", symbol(value))?;
        }
        if let Some(size) = marker.size {
            self.value("size", size)?;
        }
        self.shape(&marker.shape)?;
        self.add("</c:marker>")
    }

    fn point(&mut self, index: u32, point: &PointLook) -> Result<()> {
        if point.shape == Default::default()
            && point.marker == ChartMarker::default()
            && point.explosion.is_none()
        {
            return Ok(());
        }
        self.add("<c:dPt>")?;
        self.value("idx", index)?;
        self.marker(&point.marker)?;
        if let Some(distance) = point.explosion {
            self.value("explosion", distance)?;
        }
        self.shape(&point.shape)?;
        self.add("</c:dPt>")
    }

    fn label_settings(&mut self, shown: DataLabels, look: &LabelLook) -> Result<()> {
        self.number_format(look.number_format.as_ref())?;
        self.shape(&look.shape)?;
        self.text(&look.text)?;
        if let Some(position) = look.position {
            self.value("dLblPos", place(position))?;
        }
        self.flag("showLegendKey", look.legend_key)?;
        self.flag("showVal", shown.value)?;
        self.flag("showCatName", shown.category)?;
        self.flag("showSerName", shown.series)?;
        self.flag("showPercent", shown.percent)?;
        self.flag("showBubbleSize", false)?;
        if let Some(text) = &look.separator {
            self.add(&format!("<c:separator>{}</c:separator>", escape(text)?))?;
        }
        Ok(())
    }

    fn labels(&mut self, series: &Series) -> Result<()> {
        let look = &series.look;
        let mut points = look
            .points
            .iter()
            .filter_map(|(index, point)| Some((index, point.label.as_ref()?)))
            .peekable();
        if series.labels == DataLabels::default()
            && look.labels == LabelLook::default()
            && points.peek().is_none()
        {
            return Ok(());
        }
        self.add("<c:dLbls>")?;
        for (index, label) in points {
            self.add("<c:dLbl>")?;
            self.value("idx", index)?;
            if label.deleted {
                self.flag("delete", true)?;
            } else {
                if let Some(text) = &label.text {
                    self.add("<c:tx>")?;
                    self.rich(text, &label.look.text)?;
                    self.add("</c:tx>")?;
                }
                self.label_settings(label.shown, &label.look)?;
            }
            self.add("</c:dLbl>")?;
        }
        self.label_settings(series.labels, &look.labels)?;
        self.add("</c:dLbls>")
    }

    fn trendline(&mut self, trend: Trendline, series: &Series) -> Result<()> {
        self.add("<c:trendline>")?;
        if let Some(name) = &series.look.trend_name {
            self.add(&format!("<c:name>{}</c:name>", encode_name(name)?))?;
        }
        self.line_only(series.look.trend_line.as_ref())?;
        let kind = match trend {
            Trendline::Linear => "linear",
            Trendline::Exponential => "exp",
            Trendline::Logarithmic => "log",
            Trendline::Power => "power",
            Trendline::Polynomial(_) => "poly",
            Trendline::MovingAverage(_) => "movingAvg",
        };
        self.value("trendlineType", kind)?;
        match trend {
            Trendline::Polynomial(n) => self.value("order", n)?,
            Trendline::MovingAverage(n) => self.value("period", n)?,
            _ => {}
        }
        self.add("</c:trendline>")
    }

    fn error_bars(
        &mut self,
        bars: &ErrorBars,
        directed: bool,
        amounts: &[Vec<Option<f64>>; 2],
        sheets: &[(ObjectId, &str)],
    ) -> Result<()> {
        self.add("<c:errBars>")?;
        if directed {
            self.value("errDir", if bars.across { "x" } else { "y" })?;
        }
        let sides = match bars.sides {
            ErrorSides::Both => "both",
            ErrorSides::Plus => "plus",
            ErrorSides::Minus => "minus",
        };
        self.value("errBarType", sides)?;
        let (kind, value) = match &bars.amount {
            ErrorAmount::Fixed(value) => ("fixedVal", Some(value)),
            ErrorAmount::Percent(value) => ("percentage", Some(value)),
            ErrorAmount::Deviations(value) => ("stdDev", Some(value)),
            ErrorAmount::Standard => ("stdErr", None),
            ErrorAmount::Own { .. } => ("cust", None),
        };
        self.value("errValType", kind)?;
        self.flag("noEndCap", !bars.capped)?;
        for ((tag, source), values) in ["plus", "minus"]
            .into_iter()
            .zip(bars.sources())
            .zip(amounts)
        {
            let (open, close) = match source {
                None => continue,
                Some(source @ (ErrorSource::Cells(_) | ErrorSource::Lost)) => {
                    let range = match source {
                        ErrorSource::Cells(range) => Some(*range),
                        _ => None,
                    };
                    let formula = formula(range, sheets)?;
                    (
                        format!("<c:numRef><c:f>{formula}</c:f><c:numCache>"),
                        "</c:numCache></c:numRef>",
                    )
                }
                Some(ErrorSource::List(_)) => ("<c:numLit>".to_owned(), "</c:numLit>"),
            };
            self.add(&format!(
                "<c:{tag}>{open}<c:formatCode>General</c:formatCode>"
            ))?;
            self.value("ptCount", values.len())?;
            for (place, value) in values.iter().enumerate() {
                if let Some(value) = value {
                    self.add(&format!(r#"<c:pt idx="{place}"><c:v>{value}</c:v></c:pt>"#))?;
                }
            }
            self.add(&format!("{close}</c:{tag}>"))?;
        }
        if let Some(value) = value {
            self.value("val", value.get())?;
        }
        self.line_only(bars.line.as_ref())?;
        self.add("</c:errBars>")
    }

    fn levels(
        &mut self,
        range: CellRange,
        data: &SeriesData,
        shown: &[usize],
        sheets: &[(ObjectId, &str)],
    ) -> Result<()> {
        let formula = escape(&reference(range, sheets, false)?)?;
        self.add(&format!(
            "<c:cat><c:multiLvlStrRef><c:f>{formula}</c:f><c:multiLvlStrCache>"
        ))?;
        self.value("ptCount", shown.len())?;
        let inner = data.categories.as_deref().ok_or(Error::Unrepresentable)?;
        let inner = shown.iter().enumerate().filter_map(|(place, &index)| {
            let label = inner.get(index)?.as_deref()?;
            Some((place, label))
        });
        self.level(inner)?;
        for level in &data.outer {
            let spans = data.shown_spans(level).into_iter();
            self.level(spans.map(|(places, label)| (places.start, label)))?;
        }
        self.add("</c:multiLvlStrCache></c:multiLvlStrRef></c:cat>")
    }

    fn level<'a>(&mut self, labels: impl Iterator<Item = (usize, &'a str)>) -> Result<()> {
        self.add("<c:lvl>")?;
        for (place, label) in labels {
            let label = encode_name(label)?;
            self.add(&format!(r#"<c:pt idx="{place}"><c:v>{label}</c:v></c:pt>"#))?;
        }
        self.add("</c:lvl>")
    }

    fn source(
        &mut self,
        tag: &str,
        range: Option<CellRange>,
        (values, format): (Points<'_>, Option<&str>),
        shown: &[usize],
        sheets: &[(ObjectId, &str)],
    ) -> Result<()> {
        let formula = formula(range, sheets)?;
        let numeric = matches!(values, Points::Numbers(_));
        let kind = if numeric { "num" } else { "str" };
        self.add(&format!(
            "<c:{tag}><c:{kind}Ref><c:f>{formula}</c:f><c:{kind}Cache>"
        ))?;
        if numeric {
            let code = encode_name(format.unwrap_or("General"))?;
            self.add(&format!("<c:formatCode>{code}</c:formatCode>"))?;
        }
        let shown = &shown[..shown.len().min(values.len())];
        self.value("ptCount", shown.len())?;
        // Blanks leave holes in the indexed cache. Never shift a later point.
        for (place, &index) in shown.iter().enumerate() {
            if let Some(value) = values.encoded(index)? {
                self.add(&format!(r#"<c:pt idx="{place}"><c:v>{value}</c:v></c:pt>"#))?;
            }
        }
        self.add(&format!("</c:{kind}Cache></c:{kind}Ref></c:{tag}>"))
    }
}

fn formula(range: Option<CellRange>, sheets: &[(ObjectId, &str)]) -> Result<String> {
    match range {
        Some(range) => escape(&reference(range, sheets, false)?),
        None => Ok(LOST_REFERENCE.into()),
    }
}

/// An identifier that no other axis has.
fn rows_id(ids: [[u32; 2]; 2]) -> u32 {
    let used = ids.as_flattened();
    let last = used.iter().copied().max().unwrap_or(0);
    (0..=last.saturating_add(1))
        .rev()
        .find(|id| !used.contains(id))
        .unwrap_or(0)
}

fn bar_shape(shape: BarShape) -> &'static str {
    match shape {
        BarShape::Box => "box",
        BarShape::Cylinder => "cylinder",
        BarShape::Cone => "cone",
        BarShape::Pyramid => "pyramid",
        BarShape::ConeToMax => "coneToMax",
        BarShape::PyramidToMax => "pyramidToMax",
    }
}

pub(super) fn group_tag(kind: ChartKind) -> &'static str {
    match kind {
        ChartKind::Bar | ChartKind::Column => "barChart",
        ChartKind::Line => "lineChart",
        ChartKind::Area => "areaChart",
        ChartKind::Scatter => "scatterChart",
        ChartKind::Pie => "pieChart",
        ChartKind::Doughnut => "doughnutChart",
        ChartKind::Radar | ChartKind::FilledRadar => "radarChart",
    }
}
