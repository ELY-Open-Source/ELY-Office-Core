use std::collections::BTreeMap;

use eoc_model::{
    Axes, Axis, CellRange, ChartKind, LegendPosition, Object, ObjectId, Series, Snapshot,
};

use super::look::{Kind, Look, properties, styles};
use super::plain::plain;
use super::{CHART, Plot, cache, lost, swaps};
use crate::chart::odf_reference;
use crate::odf::sheet::encode_number;
use crate::odf::{DRAW, FO, OFFICE, STYLE, SVG, TABLE, TEXT, XLINK, paragraph};
use crate::xml::{escape, parse};
use crate::{Error, MAX_EXPANDED_BYTES, OdfVersion, Result};

#[derive(Default)]
pub(super) struct Xml(String);

/// Number styles that chart styles refer to, one for each code.
pub(super) struct Numbers {
    /// What every name starts with.
    pub tag: String,
    pub version: OdfVersion,
    names: BTreeMap<String, String>,
    pub xml: String,
}

impl Numbers {
    pub fn new(tag: String, version: OdfVersion) -> Self {
        Self {
            tag,
            version,
            names: BTreeMap::new(),
            xml: String::new(),
        }
    }

    /// The attributes that name the formats of `look`.
    pub fn attributes(&mut self, look: &Look) -> Result<String> {
        let mut attrs = String::new();
        for (&(kind, name), code) in look {
            if kind != Kind::Style {
                continue;
            }
            if !self.names.contains_key(code) {
                let key = format!("{}{}", self.tag, self.names.len());
                self.xml.push_str(&encode_number(
                    code,
                    &key,
                    self.version != OdfVersion::V1_2,
                )?);
                self.names.insert(code.clone(), key);
            }
            attrs.push_str(&format!(r#" style:{name}="{}""#, self.names[code]));
        }
        Ok(attrs)
    }
}

/// Elements that take their formatting from a style with a known name.
pub(super) struct Names<'a>(pub &'a BTreeMap<String, String>);

impl Names<'_> {
    pub fn style(&self, key: &str) -> String {
        self.0.get(key).map_or(String::new(), |name| {
            format!(r#" chart:style-name="{name}""#)
        })
    }
}

impl Xml {
    pub(super) fn push(&mut self, value: &str) -> Result<()> {
        if value.len() > MAX_EXPANDED_BYTES - self.0.len() {
            return Err(Error::Limit);
        }
        self.0.try_reserve(value.len()).map_err(|_| Error::Limit)?;
        self.0.push_str(value);
        Ok(())
    }

    fn title(&mut self, title: &str, style: &str) -> Result<()> {
        if !title.is_empty() {
            self.push(&format!("<chart:title{style}>"))?;
            self.push(&paragraph(title)?)?;
            self.push("</chart:title>")?;
        }
        Ok(())
    }

    fn axes(
        &mut self,
        (x, y): (&Axis, &Axis),
        secondary: bool,
        categories: Option<CellRange>,
        sheets: &[(ObjectId, &str)],
        names: &Names<'_>,
    ) -> Result<()> {
        let (prefix, suffix) = if secondary {
            ("secondary", "2")
        } else {
            ("primary", "")
        };
        for (dim, style, axis) in [("x", "X", x), ("y", "Y", y)] {
            let categories = categories.filter(|_| dim == "x");
            let categories = categories.map(|range| address(range, sheets)).transpose()?;
            let key = format!("{style}{suffix}");
            self.axis((axis, &key), (prefix, dim), categories, names)?;
        }
        Ok(())
    }

    fn axis(
        &mut self,
        (axis, key): (&Axis, &str),
        (prefix, dim): (&str, &str),
        categories: Option<String>,
        names: &Names<'_>,
    ) -> Result<()> {
        self.push(&format!(
            r#"<chart:axis chart:dimension="{dim}" chart:name="{prefix}-{dim}"{}>"#,
            names.style(key)
        ))?;
        self.title(&axis.title, &names.style(&format!("T{key}")))?;
        if let Some(src) = categories {
            self.push(&format!(
                r#"<chart:categories table:cell-range-address="{src}"/>"#
            ))?;
        }
        for (class, kind, grid) in [
            ("major", "G", &axis.look.major_grid),
            ("minor", "M", &axis.look.minor_grid),
        ] {
            if grid.is_some() {
                let style = names.style(&format!("{kind}{key}"));
                self.push(&format!(r#"<chart:grid chart:class="{class}"{style}/>"#))?;
            }
        }
        self.push("</chart:axis>")
    }

    fn series(
        &mut self,
        index: usize,
        item: &Series,
        sheets: &[(ObjectId, &str)],
        names: &Names<'_>,
    ) -> Result<()> {
        let kind = class(item.kind);
        let axis = if item.secondary {
            "secondary-y"
        } else {
            "primary-y"
        };
        let values = address(item.values.ok_or(Error::Unrepresentable)?, sheets)?;
        self.push(&format!(
            r#"<chart:series chart:class="chart:{kind}"{} chart:attached-axis="{axis}" chart:values-cell-range-address="{values}""#,
            names.style(&format!("S{index}"))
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
            let style = names.style(&format!("R{index}"));
            self.push(&format!("<chart:regression-curve{style}/>"))?;
        }
        for bars in &item.look.errors {
            self.push(&indicator(index, bars.across, names))?;
        }
        let mut next = 0;
        for &at in item.look.points.keys() {
            if at > next {
                let gap = at - next;
                self.push(&format!(r#"<chart:data-point chart:repeated="{gap}"/>"#))?;
            }
            self.push(&point(index, at, item, names)?)?;
            next = at + 1;
        }
        let label = names.style(&format!("DS{index}"));
        if !label.is_empty() {
            self.push(&format!("<chart:data-label{label}/>"))?;
        }
        self.push("</chart:series>")
    }
}

/// The key of the style and the element of error bars in one direction.
pub(super) fn error_key(index: usize, across: bool) -> String {
    format!("E{index}{}", if across { "x" } else { "y" })
}

pub(super) fn indicator(index: usize, across: bool, names: &Names<'_>) -> String {
    let dim = if across { "x" } else { "y" };
    format!(
        r#"<chart:error-indicator xmlns:chart="{CHART}" chart:dimension="{dim}"{}/>"#,
        names.style(&error_key(index, across))
    )
}

/// One data point with a style of its own.
pub(super) fn point(index: usize, at: u32, item: &Series, names: &Names<'_>) -> Result<String> {
    let key = format!("S{index}P{at}");
    let label = item.look.points.get(&at).and_then(|p| p.label.as_ref());
    let text = label.and_then(|label| label.text.as_deref());
    let area = names.style(&format!("D{key}"));
    let label = if text.is_some() || !area.is_empty() {
        let text = text.map(paragraph).transpose()?.unwrap_or_default();
        format!("<chart:data-label{area}>{text}</chart:data-label>")
    } else {
        String::new()
    };
    Ok(format!(
        r#"<chart:data-point xmlns:chart="{CHART}"{}>{label}</chart:data-point>"#,
        names.style(&key)
    ))
}

// ODF §20.72 rotates the logical axes while the model stores physical directions.
/// Office takes a title without a paragraph for the one that it chooses itself.
pub(super) fn automatic_title(style: &str) -> String {
    format!(r#"<chart:title xmlns:chart="{CHART}"{style}/>"#)
}

pub(super) fn logical(axes: &Axes, horizontal: bool) -> (&Axis, &Axis) {
    if horizontal {
        (&axes.y, &axes.x)
    } else {
        (&axes.x, &axes.y)
    }
}

pub(super) fn address(range: CellRange, sheets: &[(ObjectId, &str)]) -> Result<String> {
    escape(&odf_reference(range, sheets)?)
}

pub(super) fn class(kind: ChartKind) -> &'static str {
    match kind {
        ChartKind::Column | ChartKind::Bar => "bar",
        ChartKind::Line => "line",
        ChartKind::Area => "area",
        ChartKind::Scatter => "scatter",
        ChartKind::Pie => "circle",
        ChartKind::Doughnut => "ring",
        ChartKind::Radar => "radar",
        ChartKind::FilledRadar => "filled-radar",
    }
}

/// The class of a chart with these series first. Excel 16.0.20625 knows a filled web only as a class
/// of its series.
pub(super) fn whole(kind: ChartKind) -> &'static str {
    match kind {
        ChartKind::FilledRadar => class(ChartKind::Radar),
        kind => class(kind),
    }
}

pub(super) fn position(legend: LegendPosition) -> &'static str {
    match legend {
        LegendPosition::Left => "start",
        LegendPosition::Right => "end",
        LegendPosition::Top => "top",
        LegendPosition::Bottom => "bottom",
        LegendPosition::TopRight => "top-end",
    }
}

/// A pattern of a dashed line is defined outside the chart, so a new style cannot name one.
pub(super) fn check_dash(look: &Look) -> Result<()> {
    if look
        .get(&(Kind::Graphic, "stroke"))
        .is_some_and(|stroke| stroke == "dash")
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

/// Write an ODF chart content.xml with parent-document references and a snapshot cache.
/// Settings without words in the standard are refused.
pub fn write_odf(
    snapshot: &Snapshot,
    id: ObjectId,
    sheets: &[(ObjectId, &str)],
    version: OdfVersion,
) -> Result<String> {
    let Object::Chart(source) = snapshot.model().object(id)? else {
        return Err(Error::Unrepresentable);
    };
    if snapshot.model().object_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    source.validate()?;
    let mut chart = plain(source, snapshot.model().chart_theme(id)?.as_ref());
    let plot = Plot::from_chart(&chart, version).map_err(|loss| lost(id, loss))?;
    let mut looks = styles(&chart, &plot, version, sheets).map_err(|stop| stop.on(id))?;
    let mut data = snapshot.chart_data(id)?;
    let swaps = swaps(&chart);
    if !swaps.is_empty() {
        for (a, b) in swaps {
            chart.series.swap(a, b);
            data.series.swap(a, b);
        }
        looks = styles(&chart, &plot, version, sheets).map_err(|stop| stop.on(id))?;
    }
    let chart = &chart;
    let extra = if version == OdfVersion::V1_4Extended {
        r#" xmlns:loext="urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0""#
    } else {
        ""
    };
    let mut out = Xml::default();
    out.push(&format!(
        r#"<office:document-content xmlns:office="{OFFICE}" xmlns:chart="{CHART}" xmlns:style="{STYLE}" xmlns:table="{TABLE}" xmlns:text="{TEXT}" xmlns:draw="{DRAW}" xmlns:svg="{SVG}" xmlns:fo="{FO}" xmlns:xlink="{XLINK}"{extra} office:version="{}"><office:automatic-styles>"#,
        version.as_str()
    ))?;
    let mut numbers = Numbers::new("N".into(), version);
    let mut body = Xml::default();
    for (name, look) in &looks {
        check_dash(look)?;
        let formats = numbers.attributes(look)?;
        let inner = properties(look, &Default::default())?;
        body.push(&format!(
            r#"<style:style style:name="{name}" style:family="chart"{formats}>{inner}</style:style>"#
        ))?;
    }
    out.push(&numbers.xml)?;
    out.push(&body.0)?;
    let names = looks
        .keys()
        .map(|name| (name.clone(), name.clone()))
        .collect();
    let names = Names(&names);
    let kind = whole(chart.series[0].kind);
    out.push(&format!(
        r#"</office:automatic-styles><office:body><office:chart><chart:chart chart:class="chart:{kind}" xlink:type="simple" xlink:href=".."{}>"#,
        names.style("A")
    ))?;
    if chart.look.title.automatic {
        out.push(&automatic_title(&names.style("T")))?;
    } else {
        out.title(&chart.title, &names.style("T"))?;
    }
    if let Some(legend) = chart.legend {
        out.push(&format!(
            r#"<chart:legend chart:legend-position="{}"{}/>"#,
            position(legend),
            names.style("L")
        ))?;
    }
    out.push(r#"<chart:plot-area chart:style-name="P">"#)?;
    let primary = logical(&chart.primary, plot.horizontal);
    out.axes(primary, false, plot.categories[0], sheets, &names)?;
    if plot.secondary {
        let secondary = logical(&chart.secondary, plot.horizontal);
        out.axes(secondary, true, plot.categories[1], sheets, &names)?;
    }
    if let Some(axis) = &chart.look.rows_axis {
        out.axis((axis, "Z"), ("primary", "z"), None, &names)?;
    }
    for (index, series) in chart.series.iter().enumerate() {
        out.series(index, series, sheets, &names)?;
    }
    let wall = names.style("W");
    if !wall.is_empty() {
        out.push(&format!("<chart:wall{wall}/>"))?;
    }
    out.push("</chart:plot-area>")?;
    cache::write(&mut out, chart, &data)?;
    out.push("</chart:chart></office:chart></office:body></office:document-content>")?;
    // Enforce the same XML node and attribute budgets on both sides.
    parse(&out.0)?;
    Ok(out.0)
}
