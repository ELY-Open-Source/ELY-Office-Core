use eoc_model::{
    Axes, Axis, CellRange, Chart, ChartKind, DataLabels, LegendPosition, Object, ObjectId, Series,
    Snapshot, Trendline,
};

use super::{CHART, Plot, cache};
use crate::chart::reference;
use crate::odf::{OFFICE, STYLE, TABLE, TEXT, XLINK, paragraph};
use crate::xml::{escape, parse};
use crate::{Error, MAX_EXPANDED_BYTES, OdfVersion, Result};

#[derive(Default)]
pub(super) struct Xml(String);

impl Xml {
    pub(super) fn push(&mut self, value: &str) -> Result<()> {
        if value.len() > MAX_EXPANDED_BYTES - self.0.len() {
            return Err(Error::Limit);
        }
        self.0.try_reserve(value.len()).map_err(|_| Error::Limit)?;
        self.0.push_str(value);
        Ok(())
    }

    fn style(&mut self, name: &str, attrs: &str) -> Result<()> {
        self.push(&format!(
            r#"<style:style style:name="{name}" style:family="chart"><style:chart-properties {attrs}/></style:style>"#
        ))
    }

    fn title(&mut self, title: &str) -> Result<()> {
        if !title.is_empty() {
            self.push("<chart:title>")?;
            self.push(&paragraph(title)?)?;
            self.push("</chart:title>")?;
        }
        Ok(())
    }

    fn axis_style(
        &mut self,
        name: &str,
        axis: &Axis,
        secondary: bool,
        gap: Option<u16>,
    ) -> Result<()> {
        let visible = !axis.hidden;
        let reversed = axis.reversed;
        let position = if secondary {
            r#" chart:axis-position="end""#
        } else {
            ""
        };
        let gap = gap.map_or(String::new(), |n| format!(r#" chart:gap-width="{n}""#));
        self.style(
            name,
            &format!(
                r#"chart:visible="{visible}" chart:reverse-direction="{reversed}"{position}{gap}"#
            ),
        )
    }

    fn series_style(
        &mut self,
        index: usize,
        labels: DataLabels,
        version: OdfVersion,
    ) -> Result<()> {
        let number = match (labels.value, labels.percent) {
            (true, true) => "value-and-percentage",
            (true, false) => "value",
            (false, true) => "percentage",
            (false, false) => "none",
        };
        let mut attrs = format!(
            r#"chart:data-label-number="{number}" chart:data-label-text="{}""#,
            labels.category
        );
        if version != OdfVersion::V1_2 {
            attrs.push_str(&format!(r#" chart:data-label-series="{}""#, labels.series));
        }
        self.style(&format!("S{index}"), &attrs)
    }

    fn regression(&mut self, index: usize, trend: Trendline) -> Result<()> {
        let (kind, extra) = match trend {
            Trendline::Linear => ("linear", String::new()),
            Trendline::Exponential => ("exponential", String::new()),
            Trendline::Logarithmic => ("logarithmic", String::new()),
            Trendline::Power => ("power", String::new()),
            Trendline::Polynomial(n) => (
                "polynomial",
                format!(r#" chart:regression-max-degree="{n}""#),
            ),
            Trendline::MovingAverage(n) => (
                "moving-average",
                format!(r#" chart:regression-period="{n}""#),
            ),
        };
        self.style(
            &format!("R{index}"),
            &format!(r#"chart:regression-type="{kind}"{extra}"#),
        )
    }

    fn styles(&mut self, chart: &Chart, plot: &Plot, version: OdfVersion) -> Result<()> {
        self.push("<office:automatic-styles>")?;
        self.style("P", &format!(r#"chart:vertical="{}""#, plot.horizontal))?;
        let (x, y) = logical(&chart.primary, plot.horizontal);
        let [first, second] = chart.look.gap_width;
        self.axis_style("X", x, false, None)?;
        self.axis_style("Y", y, false, first)?;
        if plot.secondary {
            let (x, y) = logical(&chart.secondary, plot.horizontal);
            self.axis_style("X2", x, true, None)?;
            self.axis_style("Y2", y, true, second)?;
        }
        for (index, item) in chart.series.iter().enumerate() {
            self.series_style(index, item.labels, version)?;
            if let Some(trend) = item.trendline {
                self.regression(index, trend)?;
            }
        }
        self.push("</office:automatic-styles>")
    }

    fn axes(
        &mut self,
        (x, y): (&Axis, &Axis),
        (secondary, grid): (bool, bool),
        categories: Option<CellRange>,
        sheets: &[(ObjectId, &str)],
    ) -> Result<()> {
        let (prefix, suffix) = if secondary {
            ("secondary", "2")
        } else {
            ("primary", "")
        };
        for (dim, style, axis) in [("x", "X", x), ("y", "Y", y)] {
            self.push(&format!(
                r#"<chart:axis chart:dimension="{dim}" chart:name="{prefix}-{dim}" chart:style-name="{style}{suffix}">"#
            ))?;
            self.title(&axis.title)?;
            if dim == "x"
                && let Some(range) = categories
            {
                let src = address(range, sheets)?;
                self.push(&format!(
                    r#"<chart:categories table:cell-range-address="{src}"/>"#
                ))?;
            }
            if dim == "y" && grid {
                self.push(r#"<chart:grid chart:class="major"/>"#)?;
            }
            self.push("</chart:axis>")?;
        }
        Ok(())
    }

    fn series(&mut self, index: usize, item: &Series, sheets: &[(ObjectId, &str)]) -> Result<()> {
        let kind = class(item.kind);
        let axis = if item.secondary {
            "secondary-y"
        } else {
            "primary-y"
        };
        let values = address(item.values, sheets)?;
        self.push(&format!(
            r#"<chart:series chart:class="chart:{kind}" chart:style-name="S{index}" chart:attached-axis="{axis}" chart:values-cell-range-address="{values}""#
        ))?;
        if let Some(cell) = item.name_cell {
            let range = CellRange {
                table: cell.table,
                first_row: cell.row,
                first_column: cell.column,
                row_count: 1,
                column_count: 1,
            };
            let src = address(range, sheets)?;
            self.push(&format!(r#" chart:label-cell-address="{src}""#))?;
        }
        self.push(">")?;
        if item.kind == ChartKind::Scatter {
            let src = address(item.categories.ok_or(Error::Unrepresentable)?, sheets)?;
            self.push(&format!(
                r#"<chart:domain table:cell-range-address="{src}"/>"#
            ))?;
        }
        if item.trendline.is_some() {
            self.push(&format!(
                r#"<chart:regression-curve chart:style-name="R{index}"/>"#
            ))?;
        }
        self.push("</chart:series>")
    }
}

// ODF §20.72 rotates the logical axes while the model stores physical directions.
pub(super) fn logical(axes: &Axes, horizontal: bool) -> (&Axis, &Axis) {
    if horizontal {
        (&axes.y, &axes.x)
    } else {
        (&axes.x, &axes.y)
    }
}

pub(super) fn address(range: CellRange, sheets: &[(ObjectId, &str)]) -> Result<String> {
    escape(&reference(range, sheets, true)?)
}

pub(super) fn class(kind: ChartKind) -> &'static str {
    match kind {
        ChartKind::Column | ChartKind::Bar => "bar",
        ChartKind::Line => "line",
        ChartKind::Area => "area",
        ChartKind::Scatter => "scatter",
        ChartKind::Pie => "circle",
        ChartKind::Doughnut => "ring",
    }
}

pub(super) fn position(legend: LegendPosition) -> &'static str {
    match legend {
        LegendPosition::Left => "start",
        LegendPosition::Right => "end",
        LegendPosition::Top => "top",
        LegendPosition::Bottom => "bottom",
    }
}

/// Write an ODF chart content.xml with parent-document references and a snapshot cache.
pub fn write_odf(
    snapshot: &Snapshot,
    id: ObjectId,
    sheets: &[(ObjectId, &str)],
    version: OdfVersion,
) -> Result<String> {
    let Object::Chart(chart) = snapshot.model().object(id)? else {
        return Err(Error::Unrepresentable);
    };
    if snapshot.model().object_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    chart.validate()?;
    let plot = Plot::from_chart(chart, version, Error::Unrepresentable)?;
    let data = snapshot.chart_data(id)?;
    let extra = if version == OdfVersion::V1_4Extended {
        r#" xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0""#
    } else {
        ""
    };
    let mut out = Xml::default();
    out.push(&format!(
        r#"<office:document-content xmlns:office="{OFFICE}" xmlns:chart="{CHART}" xmlns:style="{STYLE}" xmlns:table="{TABLE}" xmlns:text="{TEXT}" xmlns:xlink="{XLINK}"{extra} office:version="{}">"#,
        version.as_str()
    ))?;
    out.styles(chart, &plot, version)?;
    let kind = class(chart.series[0].kind);
    out.push(&format!(
        r#"<office:body><office:chart><chart:chart chart:class="chart:{kind}" xlink:type="simple" xlink:href="..">"#
    ))?;
    out.title(&chart.title)?;
    if let Some(legend) = chart.legend {
        out.push(&format!(
            r#"<chart:legend chart:legend-position="{}"/>"#,
            position(legend)
        ))?;
    }
    out.push(r#"<chart:plot-area chart:style-name="P">"#)?;
    out.axes(
        logical(&chart.primary, plot.horizontal),
        (false, chart.look.gridlines[0]),
        plot.categories[0],
        sheets,
    )?;
    if plot.secondary {
        out.axes(
            logical(&chart.secondary, plot.horizontal),
            (true, chart.look.gridlines[1]),
            plot.categories[1],
            sheets,
        )?;
    }
    for (index, series) in chart.series.iter().enumerate() {
        out.series(index, series, sheets)?;
    }
    out.push("</chart:plot-area>")?;
    cache::write(&mut out, chart, &data)?;
    out.push("</chart:chart></office:chart></office:body></office:document-content>")?;
    // Enforce the same XML node and attribute budgets on both sides.
    parse(&out.0)?;
    Ok(out.0)
}
