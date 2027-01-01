use std::collections::BTreeMap;

use eoc_model::{
    Axes, Axis, CellAddress, CellRange, Chart, ChartKind, ChartLook, LegendPosition, ObjectId,
    Series,
};
use roxmltree::Node;

use super::styles::{Properties, Styles};
use super::{CHART, Plot, cache, required, single};
use crate::chart::parse_reference;
use crate::odf::{OFFICE, TABLE, TEXT, XLINK, read_text};
use crate::xml::parse;
use crate::{Error, MAX_EXPANDED_BYTES, OdfVersion, Result};

fn chart_children(node: Node<'_, '_>, allowed: &[&str]) -> Result<()> {
    for child in node.children().filter(Node::is_element) {
        if child.tag_name().namespace() != Some(CHART)
            || !allowed.contains(&child.tag_name().name())
        {
            return Err(Error::Unsupported);
        }
    }
    Ok(())
}

fn title(parent: Node<'_, '_>, budget: &mut usize) -> Result<String> {
    let Some(node) = single(parent, CHART, "title")? else {
        return Ok(String::new());
    };
    if node.has_attribute((TABLE, "cell-range"))
        || node
            .children()
            .filter(Node::is_element)
            .any(|n| !n.has_tag_name((TEXT, "p")))
    {
        return Err(Error::Unsupported);
    }
    let paragraph = required(node, TEXT, "p")?;
    let value = read_text(paragraph, *budget)?;
    *budget = budget.checked_sub(value.len()).ok_or(Error::Limit)?;
    Ok(value)
}

fn legend(parent: Node<'_, '_>) -> Result<Option<LegendPosition>> {
    let Some(node) = single(parent, CHART, "legend")? else {
        return Ok(None);
    };
    Ok(Some(match node.attribute((CHART, "legend-position")) {
        Some("start") => LegendPosition::Left,
        Some("end") => LegendPosition::Right,
        Some("top") => LegendPosition::Top,
        Some("bottom") => LegendPosition::Bottom,
        _ => return Err(Error::Unsupported),
    }))
}

fn kind(node: Node<'_, '_>, horizontal: bool) -> Result<Option<ChartKind>> {
    let Some(class) = node.attribute((CHART, "class")) else {
        return Ok(None);
    };
    let (prefix, token) = class.split_once(':').ok_or(Error::Unsupported)?;
    if node.lookup_namespace_uri(Some(prefix)) != Some(CHART) {
        return Err(Error::Unsupported);
    }
    Ok(Some(match token {
        "bar" if horizontal => ChartKind::Bar,
        "bar" => ChartKind::Column,
        "line" => ChartKind::Line,
        "area" => ChartKind::Area,
        "scatter" => ChartKind::Scatter,
        "circle" => ChartKind::Pie,
        "ring" => ChartKind::Doughnut,
        _ => return Err(Error::Unsupported),
    }))
}

struct Source<'a> {
    sheets: &'a [(ObjectId, &'a str)],
    local: Option<&'a str>,
}

impl Source<'_> {
    fn range(&self, text: &str) -> Result<CellRange> {
        let range = parse_reference(text, self.sheets, true)?;
        if range.row_count > 1 && range.column_count > 1 {
            return Err(Error::Unsupported);
        }
        if let Some(name) = self.local
            && !self.sheets.contains(&(range.table, name))
        {
            return Err(Error::InvalidRange);
        }
        Ok(range)
    }

    fn cell(&self, text: &str) -> Result<CellAddress> {
        let range = self.range(text)?;
        if range.row_count != 1 || range.column_count != 1 {
            return Err(Error::InvalidRange);
        }
        Ok(CellAddress {
            table: range.table,
            row: range.first_row,
            column: range.first_column,
        })
    }

    fn data(&self, node: Node<'_, '_>) -> Result<CellRange> {
        self.range(
            node.attribute((TABLE, "cell-range-address"))
                .ok_or(Error::InvalidXml)?,
        )
    }
}

#[derive(Default)]
struct AxisBindings<'a> {
    names: BTreeMap<&'a str, bool>,
    categories: [Option<CellRange>; 2],
    axes: [Axes; 2],
    look: ChartLook,
}

impl<'a> AxisBindings<'a> {
    fn read(
        plot: Node<'a, '_>,
        source: &Source<'_>,
        styles: &Styles<'a>,
        horizontal: bool,
        budget: &mut usize,
    ) -> Result<Self> {
        let mut bindings = Self::default();
        let mut counts = [0usize; 2];
        for node in plot.children().filter(|n| n.has_tag_name((CHART, "axis"))) {
            chart_children(node, &["title", "categories", "grid"])?;
            let x = match node.attribute((CHART, "dimension")) {
                Some("x") => true,
                Some("y") => false,
                _ => return Err(Error::Unsupported),
            };
            let count = &mut counts[usize::from(!x)];
            let index = *count;
            if index >= 2 {
                return Err(Error::Unsupported);
            }
            *count += 1;
            if let Some(name) = node.attribute((CHART, "name"))
                && (name.is_empty() || bindings.names.insert(name, index == 1).is_some())
            {
                return Err(Error::InvalidXml);
            }
            let style = styles.get(node, Properties::default())?;
            let axis = Axis {
                title: title(node, budget)?,
                hidden: style.visible == Some(false),
                reversed: style.reversed.unwrap_or_default(),
            };
            if !x {
                bindings.look.gap_width[index] = style.gap;
                bindings.look.gridlines[index] = node.children().any(|n| {
                    n.has_tag_name((CHART, "grid"))
                        && n.attribute((CHART, "class"))
                            .is_none_or(|class| class == "major")
                });
            }
            if x != horizontal {
                bindings.axes[index].x = axis;
            } else {
                bindings.axes[index].y = axis;
            }
            if let Some(categories) = single(node, CHART, "categories")? {
                if !x {
                    return Err(Error::Unsupported);
                }
                bindings.categories[index] = Some(source.data(categories)?);
            }
        }
        if counts[0] == 1 {
            bindings.categories[1] = bindings.categories[0];
        }
        Ok(bindings)
    }

    fn secondary(&self, node: Node<'_, '_>) -> Result<bool> {
        match node.attribute((CHART, "attached-axis")) {
            Some(name) => self.names.get(name).copied().ok_or(Error::InvalidXml),
            None => Ok(false),
        }
    }
}

fn series_style<'a>(
    series: &mut Series,
    node: Node<'a, '_>,
    styles: &Styles<'a>,
    plot: Properties<'a>,
) -> Result<()> {
    let style = styles.get(node, plot)?;
    if style.visible == Some(false) {
        return Err(Error::Unsupported);
    }
    let labels = if let Some(label) = single(node, CHART, "data-label")? {
        chart_children(label, &[])?;
        styles.get(label, style)?
    } else {
        style
    };
    if labels.visible == Some(false) {
        return Err(Error::Unsupported);
    }
    series.labels = labels.labels();
    let regression = if let Some(curve) = single(node, CHART, "regression-curve")? {
        chart_children(curve, &[])?;
        styles.get(curve, style)?
    } else {
        style
    };
    if regression.visible == Some(false) {
        return Err(Error::Unsupported);
    }
    series.trendline = regression.trend()?;
    let mut points = 0u32;
    let count = series.values.row_count.max(series.values.column_count);
    for point in node
        .children()
        .filter(|n| n.has_tag_name((CHART, "data-point")))
    {
        let repeat = point
            .attribute((CHART, "repeated"))
            .unwrap_or("1")
            .parse::<u32>()
            .map_err(|_| Error::InvalidXml)?;
        points = points.checked_add(repeat).ok_or(Error::Limit)?;
        if repeat == 0 || points > count {
            return Err(Error::InvalidRange);
        }
        chart_children(point, &[])?;
        let props = styles.get(point, labels)?;
        if props.visible == Some(false) || props.labels() != series.labels {
            return Err(Error::Unsupported);
        }
    }
    Ok(())
}

fn series<'a>(
    plot: Node<'a, '_>,
    source: &Source<'_>,
    axes: &AxisBindings<'_>,
    styles: &Styles<'a>,
    style: Properties<'a>,
    default: ChartKind,
) -> Result<Vec<Series>> {
    let mut result = Vec::new();
    let mut domain = None;
    let mut remaining = 4_194_304u64;
    for node in plot
        .children()
        .filter(|n| n.has_tag_name((CHART, "series")))
    {
        chart_children(
            node,
            &["domain", "regression-curve", "data-point", "data-label"],
        )?;
        let class = kind(node, style.vertical.unwrap_or_default())?.unwrap_or(default);
        let reference = node
            .attribute((CHART, "values-cell-range-address"))
            .ok_or(Error::Unsupported)?;
        let mut item = Series::new(String::new(), class, source.range(reference)?);
        item.secondary = axes.secondary(node)?;
        item.name_cell = node
            .attribute((CHART, "label-cell-address"))
            .map(|text| source.cell(text))
            .transpose()?;
        let next = single(node, CHART, "domain")?;
        item.categories = if class == ChartKind::Scatter {
            if let Some(next) = next {
                domain = Some(source.data(next)?);
            }
            Some(domain.ok_or(Error::InvalidRange)?)
        } else {
            if next.is_some() {
                return Err(Error::Unsupported);
            }
            axes.categories[usize::from(item.secondary)]
        };
        for range in [Some(item.values), item.categories].into_iter().flatten() {
            remaining = remaining
                .checked_sub(u64::from(range.row_count.max(range.column_count)))
                .ok_or(Error::Limit)?;
        }
        series_style(&mut item, node, styles, style)?;
        result.push(item);
    }
    Ok(result)
}

/// Read an ODF chart content.xml, binding references only to the supplied tables.
pub fn read_odf(xml: &str, sheets: &[(ObjectId, &str)]) -> Result<Chart> {
    let tree = parse(xml)?;
    read_source(&tree, sheets, true)
}

pub(super) fn version(root: Node<'_, '_>) -> Result<OdfVersion> {
    if !root.has_tag_name((OFFICE, "document-content")) && !root.has_tag_name((OFFICE, "document"))
    {
        return Err(Error::Unsupported);
    }
    match root.attribute((OFFICE, "version")) {
        Some("1.2") => Ok(OdfVersion::V1_2),
        Some("1.3") => Ok(OdfVersion::V1_3),
        Some("1.4") => Ok(OdfVersion::V1_4),
        _ => Err(Error::Unsupported),
    }
}

pub(super) fn read_source(
    tree: &roxmltree::Document<'_>,
    sheets: &[(ObjectId, &str)],
    cached_names: bool,
) -> Result<Chart> {
    let root = tree.root_element();
    let version = version(root)?;
    let body = required(root, OFFICE, "body")?;
    let object = required(body, OFFICE, "chart")?;
    let node = required(object, CHART, "chart")?;
    for other in tree.descendants() {
        if other.is_pi()
            || other.has_attribute(("http://www.w3.org/XML/1998/namespace", "base"))
            || (other != node && other.has_attribute((XLINK, "href")))
            || other.has_tag_name((OFFICE, "scripts"))
        {
            return Err(Error::Unsupported);
        }
    }
    for child in node.children().filter(Node::is_element) {
        if !child.has_tag_name((TABLE, "table"))
            && !(child.tag_name().namespace() == Some(CHART)
                && matches!(child.tag_name().name(), "title" | "legend" | "plot-area"))
        {
            return Err(Error::Unsupported);
        }
    }
    if node.has_attribute((CHART, "row-mapping"))
        || node.has_attribute((CHART, "column-mapping"))
        || node
            .attribute((XLINK, "type"))
            .is_some_and(|v| v != "simple")
    {
        return Err(Error::Unsupported);
    }
    let table = single(node, TABLE, "table")?;
    let local = match node.attribute((XLINK, "href")).unwrap_or("..") {
        ".." => None,
        "." => Some(
            table
                .and_then(|t| t.attribute((TABLE, "name")))
                .ok_or(Error::InvalidXml)?,
        ),
        _ => return Err(Error::Unsupported),
    };
    let source = Source { sheets, local };
    let styles = Styles::new(root, version)?;
    let plot = required(node, CHART, "plot-area")?;
    chart_children(
        plot,
        &["coordinate-region", "axis", "series", "wall", "floor"],
    )?;
    let style = styles.get(plot, Properties::default())?;
    if style.visible == Some(false) {
        return Err(Error::Unsupported);
    }
    let horizontal = style.vertical.unwrap_or_default();
    let default = kind(node, horizontal)?.ok_or(Error::InvalidXml)?;
    let mut budget = MAX_EXPANDED_BYTES;
    let axes = AxisBindings::read(plot, &source, &styles, horizontal, &mut budget)?;
    let series = series(plot, &source, &axes, &styles, style, default)?;
    let mut look = axes.look;
    for (secondary, gap) in [false, true].into_iter().zip(&mut look.gap_width) {
        let bars = |s: &Series| {
            s.secondary == secondary && matches!(s.kind, ChartKind::Column | ChartKind::Bar)
        };
        *gap = gap.filter(|_| series.iter().any(bars));
    }
    let [primary, secondary] = axes.axes;
    let mut chart = Chart {
        title: title(node, &mut budget)?,
        series,
        primary,
        secondary,
        legend: legend(node)?,
        look,
    };
    let actual = Plot::from_chart(&chart, version, Error::Unsupported)?;
    if actual.horizontal != horizontal {
        return Err(Error::Unsupported);
    }
    chart.validate()?;
    if cached_names && let Some(table) = table {
        let headers = matches!(
            plot.attribute((CHART, "data-source-has-labels")),
            Some("row" | "both")
        );
        cache::names(&mut chart, table, local.is_some(), headers, &mut budget)?;
    }
    Ok(chart)
}
