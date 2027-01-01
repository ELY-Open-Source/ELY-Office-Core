use eoc_model::{
    Axis, CellRange, Chart, ChartKind, DataLabels, LegendPosition, Object, ObjectId, Series,
    SeriesData, Snapshot, Trendline,
};

use super::super::reference;
use super::{Plane, namespace, planes, valid_id};
use crate::sheet::encode_name;
use crate::xml::escape;
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result};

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
    chart.validate()?;
    let planes = planes(chart, Error::Unrepresentable)?;
    if embedded_relation.is_some_and(|id| !valid_id(id)) {
        return Err(Error::Unrepresentable);
    }
    let data = snapshot.chart_data(id)?;
    let language = chart.look.language.as_deref();
    let mut xml = Xml(String::new());
    xml.add(&format!(
        r#"<c:chartSpace xmlns:c="{}" xmlns:a="{}" xmlns:r="{}"><c:chart>"#,
        namespace(class),
        class.drawing(),
        class.rel()
    ))?;
    if chart.title.is_empty() {
        xml.flag("autoTitleDeleted", true)?;
    } else {
        xml.title(&chart.title, language)?;
    }
    xml.add("<c:plotArea>")?;
    xml.plots(chart, &data.series, sheets)?;
    for (i, axes) in [&chart.primary, &chart.secondary].into_iter().enumerate() {
        if let Some(plane) = planes[i] {
            let [x, y] = plane.axis_names();
            let [first, second] = axis_ids(i == 1);
            let grid = chart.look.gridlines[i];
            let sideways = plane == Plane::Horizontal;
            let place = (["b", "t"][i], grid && sideways);
            xml.axis(&axes.x, x, [first, second], place, language)?;
            let place = (["l", "r"][i], grid && !sideways);
            xml.axis(&axes.y, y, [second, first], place, language)?;
        }
    }
    xml.add("</c:plotArea>")?;
    if let Some(pos) = chart.legend {
        let val = match pos {
            LegendPosition::Left => "l",
            LegendPosition::Right => "r",
            LegendPosition::Top => "t",
            LegendPosition::Bottom => "b",
        };
        xml.add(&format!(
            r#"<c:legend><c:legendPos val="{val}"/></c:legend>"#
        ))?;
    }
    xml.add(r#"<c:dispBlanksAs val="gap"/></c:chart>"#)?;
    if let Some(rel) = embedded_relation {
        xml.add(&format!(
            r#"<c:externalData r:id="{rel}"><c:autoUpdate val="0"/></c:externalData>"#
        ))?;
    }
    xml.add("</c:chartSpace>")?;
    Ok(xml.0)
}

fn axis_ids(secondary: bool) -> [u32; 2] {
    if secondary { [3, 4] } else { [1, 2] }
}

enum Points<'a> {
    Name(&'a str),
    Categories(&'a [Option<String>]),
    X(&'a [Option<String>]),
    Values(&'a [Option<f64>]),
}

impl Points<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Name(_) => 1,
            Self::Categories(values) | Self::X(values) => values.len(),
            Self::Values(values) => values.len(),
        }
    }

    fn encoded(&self, index: usize) -> Result<Option<String>> {
        match self {
            Self::Name(s) => encode_name(s).map(Some),
            Self::Categories(strings) => strings[index].as_deref().map(encode_name).transpose(),
            Self::X(strings) => strings[index]
                .as_deref()
                .map(|s| {
                    s.trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|x| x.is_finite())
                        .map(|x| x.to_string())
                        .ok_or(Error::Unrepresentable)
                })
                .transpose(),
            Self::Values(values) => Ok(values[index].map(|v| v.to_string())),
        }
    }
}

struct Xml(String);

impl Xml {
    fn add(&mut self, fragment: &str) -> Result<()> {
        if fragment.len() > MAX_EXPANDED_BYTES - self.0.len() {
            return Err(Error::Limit);
        }
        self.0
            .try_reserve(fragment.len())
            .map_err(|_| Error::Limit)?;
        self.0.push_str(fragment);
        Ok(())
    }

    fn flag(&mut self, name: &str, value: bool) -> Result<()> {
        self.add(&format!(r#"<c:{name} val="{}"/>"#, u8::from(value)))
    }

    fn title(&mut self, text: &str, language: Option<&str>) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        self.add("<c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/>")?;
        for line in text.split('\n') {
            self.add("<a:p><a:r>")?;
            if let Some(tag) = language {
                self.add(&format!(r#"<a:rPr lang="{}"/>"#, escape(tag)?))?;
            }
            self.add("<a:t>")?;
            self.add(&escape(line)?)?;
            self.add("</a:t></a:r></a:p>")?;
        }
        self.add("</c:rich></c:tx></c:title>")
    }

    fn axis(
        &mut self,
        axis: &Axis,
        tag: &str,
        [id, cross]: [u32; 2],
        (pos, grid): (&str, bool),
        language: Option<&str>,
    ) -> Result<()> {
        let orientation = if axis.reversed { "maxMin" } else { "minMax" };
        self.add(&format!(
            r#"<c:{tag}><c:axId val="{id}"/><c:scaling><c:orientation val="{orientation}"/></c:scaling>"#
        ))?;
        self.flag("delete", axis.hidden)?;
        self.add(&format!(r#"<c:axPos val="{pos}"/>"#))?;
        if grid {
            self.add("<c:majorGridlines/>")?;
        }
        self.title(&axis.title, language)?;
        let crossing = if matches!(pos, "t" | "r") {
            "max"
        } else {
            "autoZero"
        };
        self.add(&format!(
            r#"<c:crossAx val="{cross}"/><c:crosses val="{crossing}"/></c:{tag}>"#
        ))
    }

    fn plots(
        &mut self,
        chart: &Chart,
        data: &[SeriesData],
        sheets: &[(ObjectId, &str)],
    ) -> Result<()> {
        let mut groups = Vec::new();
        for series in &chart.series {
            let key = (series.kind, series.secondary);
            if !groups.contains(&key) {
                groups.push(key);
            }
        }
        for (kind, secondary) in groups {
            let tag = match kind {
                ChartKind::Bar | ChartKind::Column => "barChart",
                ChartKind::Line => "lineChart",
                ChartKind::Area => "areaChart",
                ChartKind::Scatter => "scatterChart",
                ChartKind::Pie => "pieChart",
                ChartKind::Doughnut => "doughnutChart",
            };
            self.add(&format!("<c:{tag}>"))?;
            match kind {
                ChartKind::Bar | ChartKind::Column => {
                    let dir = if kind == ChartKind::Bar { "bar" } else { "col" };
                    self.add(&format!(
                        r#"<c:barDir val="{dir}"/><c:grouping val="clustered"/>"#
                    ))?;
                }
                ChartKind::Line | ChartKind::Area => self.add(r#"<c:grouping val="standard"/>"#)?,
                ChartKind::Scatter => self.add(r#"<c:scatterStyle val="marker"/>"#)?,
                ChartKind::Pie | ChartKind::Doughnut => self.flag("varyColors", true)?,
            }
            for (index, series) in chart.series.iter().enumerate() {
                if (series.kind, series.secondary) == (kind, secondary) {
                    self.series(index, series, &data[index], sheets)?;
                }
            }
            if matches!(kind, ChartKind::Column | ChartKind::Bar)
                && let Some(gap) = chart.look.gap_width[usize::from(secondary)]
            {
                self.add(&format!(r#"<c:gapWidth val="{gap}"/>"#))?;
            }
            if let Some(plane) = Plane::for_kind(kind) {
                let mut ids = axis_ids(secondary);
                if plane == Plane::Horizontal {
                    ids.reverse();
                }
                for id in ids {
                    self.add(&format!(r#"<c:axId val="{id}"/>"#))?;
                }
            }
            self.add(&format!("</c:{tag}>"))?;
        }
        Ok(())
    }

    fn series(
        &mut self,
        index: usize,
        series: &Series,
        data: &SeriesData,
        sheets: &[(ObjectId, &str)],
    ) -> Result<()> {
        self.add(&format!(
            r#"<c:ser><c:idx val="{index}"/><c:order val="{index}"/>"#
        ))?;
        if let Some(cell) = series.name_cell {
            let range = CellRange {
                table: cell.table,
                first_row: cell.row,
                first_column: cell.column,
                row_count: 1,
                column_count: 1,
            };
            self.source("tx", range, Points::Name(&data.name), sheets)?;
        } else if !series.name.is_empty() {
            self.add("<c:tx><c:v>")?;
            self.add(&encode_name(&series.name)?)?;
            self.add("</c:v></c:tx>")?;
        }
        self.labels(series.labels)?;
        if let Some(trend) = series.trendline {
            self.trendline(trend)?;
        }
        let scatter = series.kind == ChartKind::Scatter;
        if let Some(range) = series.categories {
            let values = data.categories.as_deref().ok_or(Error::Unrepresentable)?;
            if scatter {
                self.source("xVal", range, Points::X(values), sheets)?;
            } else {
                self.source("cat", range, Points::Categories(values), sheets)?;
            }
        }
        let tag = if scatter { "yVal" } else { "val" };
        self.source(tag, series.values, Points::Values(&data.values), sheets)?;
        self.add("</c:ser>")
    }

    fn labels(&mut self, labels: DataLabels) -> Result<()> {
        if labels != DataLabels::default() {
            self.add("<c:dLbls>")?;
            self.flag("showVal", labels.value)?;
            self.flag("showCatName", labels.category)?;
            self.flag("showSerName", labels.series)?;
            self.flag("showPercent", labels.percent)?;
            self.add("</c:dLbls>")?;
        }
        Ok(())
    }

    fn trendline(&mut self, trend: Trendline) -> Result<()> {
        let kind = match trend {
            Trendline::Linear => "linear",
            Trendline::Exponential => "exp",
            Trendline::Logarithmic => "log",
            Trendline::Power => "power",
            Trendline::Polynomial(_) => "poly",
            Trendline::MovingAverage(_) => "movingAvg",
        };
        self.add(&format!(r#"<c:trendline><c:trendlineType val="{kind}"/>"#))?;
        match trend {
            Trendline::Polynomial(n) => self.add(&format!(r#"<c:order val="{n}"/>"#))?,
            Trendline::MovingAverage(n) => self.add(&format!(r#"<c:period val="{n}"/>"#))?,
            _ => {}
        }
        self.add("</c:trendline>")
    }

    fn source(
        &mut self,
        tag: &str,
        range: CellRange,
        values: Points<'_>,
        sheets: &[(ObjectId, &str)],
    ) -> Result<()> {
        let formula = escape(&reference(range, sheets, false)?)?;
        let numeric = matches!(values, Points::X(_) | Points::Values(_));
        let kind = if numeric { "num" } else { "str" };
        self.add(&format!(
            "<c:{tag}><c:{kind}Ref><c:f>{formula}</c:f><c:{kind}Cache>"
        ))?;
        if numeric {
            self.add("<c:formatCode>General</c:formatCode>")?;
        }
        self.add(&format!(r#"<c:ptCount val="{}"/>"#, values.len()))?;
        // Blanks leave holes in the indexed cache. Never shift a later point.
        for index in 0..values.len() {
            if let Some(value) = values.encoded(index)? {
                self.add(&format!(r#"<c:pt idx="{index}"><c:v>{value}</c:v></c:pt>"#))?;
            }
        }
        self.add(&format!("</c:{kind}Cache></c:{kind}Ref></c:{tag}>"))
    }
}
