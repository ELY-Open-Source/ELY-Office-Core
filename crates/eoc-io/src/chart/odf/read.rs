use std::collections::BTreeMap;

use eoc_model::{
    Axes, Axis, CellAddress, CellRange, Chart, ChartFill, ChartKind, ChartLook, DataLabels,
    LabelLook, LegendPosition, ObjectId, PointLabel, PointLook, Series, Stacking,
};
use roxmltree::Node;

use super::look::{self, Look};
use super::styles::{Properties, Styles};
use super::{CHART, Plot, cache, required, single, turn, usual_disc, usual_view};
use crate::chart::{Notes, parse_reference};
use crate::odf::slides::{DR3D, scaled_emu};
use crate::odf::{OFFICE, SVG, TABLE, TEXT, XLINK, read_text};
use crate::xml::parse;
use crate::{Error, MAX_EXPANDED_BYTES, OdfVersion, Result};

/// Names the elements that have no place here. A chart is drawn without them, and they stay in its file.
fn strange_children(node: Node<'_, '_>, known: &[&str], notes: &Notes) {
    for child in node.children().filter(Node::is_element) {
        if child.tag_name().namespace() != Some(CHART) || !known.contains(&child.tag_name().name())
        {
            notes.add(child.range());
        }
    }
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
    let Some(paragraph) = single(node, TEXT, "p")? else {
        return Ok(String::new());
    };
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
        Some("top-end") => LegendPosition::TopRight,
        None => corner(parent, node).ok_or(Error::Unsupported)?,
        _ => return Err(Error::Unsupported),
    }))
}

/// Office states only the place of a legend in the upper right corner.
fn corner(chart: Node<'_, '_>, legend: Node<'_, '_>) -> Option<LegendPosition> {
    let length = |node: Node<'_, '_>, key| scaled_emu(node.attribute((SVG, key))?, 1).ok();
    let right = 2 * length(legend, "x")? > length(chart, "width")?;
    let above = 4 * length(legend, "y")? < length(chart, "height")?;
    (right && above).then_some(LegendPosition::TopRight)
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
        "radar" => ChartKind::Radar,
        "filled-radar" => ChartKind::FilledRadar,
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
        notes: &Notes,
    ) -> Result<Self> {
        let mut bindings = Self::default();
        let mut counts = [0usize; 2];
        for node in plot.children().filter(|n| n.has_tag_name((CHART, "axis"))) {
            strange_children(node, &["title", "categories", "grid"], notes);
            // The third axis names series that stand behind each other.
            let rows = node.attribute((CHART, "dimension")) == Some("z");
            let x = match node.attribute((CHART, "dimension")) {
                Some("x") => true,
                Some("y" | "z") => false,
                _ => return Err(Error::Unsupported),
            };
            let mut index = 0;
            if !rows {
                let count = &mut counts[usize::from(!x)];
                index = *count;
                *count += 1;
            }
            if index >= 2 || rows && bindings.look.rows_axis.is_some() {
                return Err(Error::Unsupported);
            }
            if let Some(name) = node.attribute((CHART, "name"))
                && (name.is_empty() || bindings.names.insert(name, index == 1).is_some())
            {
                return Err(Error::InvalidXml);
            }
            let style = styles.get(node, Properties::default())?;
            let (own, mut missing) = styles.look(node)?;
            let mut settings = look::axis(&own, index == 1, &mut missing);
            for grid in node.children().filter(|n| n.has_tag_name((CHART, "grid"))) {
                let (own, lost) = styles.look(grid)?;
                missing |= lost;
                let line = look::line(&own, &mut missing).unwrap_or_default();
                match grid.attribute((CHART, "class")) {
                    None | Some("major") => settings.major_grid = Some(line),
                    Some("minor") => settings.minor_grid = Some(line),
                    _ => return Err(Error::InvalidXml),
                }
            }
            if let Some(title) = single(node, CHART, "title")? {
                let (own, lost) = styles.look(title)?;
                missing |= lost;
                settings.title = look::title(&own, &mut missing);
            }
            if missing {
                notes.add(node.range());
            }
            let axis = Axis {
                title: title(node, budget)?,
                hidden: style.visible == Some(false),
                reversed: style.reversed.unwrap_or_default(),
                look: Box::new(settings),
            };
            if rows {
                if single(node, CHART, "categories")?.is_some() {
                    return Err(Error::Unsupported);
                }
                bindings.look.rows_axis = Some(axis);
                continue;
            }
            if !x {
                bindings.look.gap_width[index] = style.gap;
                bindings.look.overlap[index] = look::overlap(&own);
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
            // Excel attaches the series of a pie to axes that it gives no names.
            Some(name) if self.names.is_empty() => Ok(name.starts_with("secondary-")),
            Some(name) => self.names.get(name).copied().ok_or(Error::InvalidXml),
            None => Ok(false),
        }
    }
}

/// The plot area as the outer level of every series.
#[derive(Clone, Copy)]
struct Outer<'a, 'l> {
    styles: &'l Styles<'a>,
    properties: Properties<'a>,
    look: &'l Look,
    notes: &'l Notes,
}

/// How a style stacks values, if it says anything about it.
fn stack(style: Properties<'_>) -> Option<Stacking> {
    match (style.stacked, style.percentage) {
        (_, Some(true)) => Some(Stacking::Percent),
        (Some(true), _) => Some(Stacking::Stacked),
        (None, None) => None,
        _ => Some(Stacking::None),
    }
}

fn accumulates(style: Properties<'_>) -> bool {
    stack(style).is_some_and(|stack| stack != Stacking::None)
}

/// The plot area stacks the first group of series. Office repeats it in each series, and says
/// there what the other groups do.
fn join_stacks(series: &mut [Series], stated: &[Option<Stacking>], plot: Stacking) -> Result<()> {
    let group = |item: &Series| (item.kind, item.secondary);
    let mut groups: Vec<((ChartKind, bool), Stacking)> = Vec::new();
    for (item, own) in series.iter_mut().zip(stated) {
        if !item.kind.stacks() {
            if own.is_some_and(|own| own != Stacking::None) {
                return Err(Error::Unsupported);
            }
            continue;
        }
        let known = groups.iter().find(|known| known.0 == group(item));
        item.stacking = match (known, own) {
            (Some(known), _) => known.1,
            (None, Some(Stacking::None)) if groups.is_empty() => plot,
            (None, Some(own)) => *own,
            // How several kinds share the stack of the plot area is not defined.
            (None, None) if plot != Stacking::None && groups.iter().any(|g| g.0.0 != item.kind) => {
                return Err(Error::Unsupported);
            }
            (None, None) => plot,
        };
        if known.is_none() {
            groups.push((group(item), item.stacking));
        }
    }
    Ok(())
}

/// Settings of a label element replace those of the element around it.
fn cover(look: &mut Look, inner: Look) {
    look.extend(inner);
}

fn data_point<'a>(
    point: Node<'a, '_>,
    labels: Properties<'a>,
    series: &Series,
    outer: Outer<'a, '_>,
) -> Result<PointLook> {
    let styles = outer.styles;
    strange_children(point, &["data-label"], outer.notes);
    let props = styles.get(point, labels)?;
    if props.visible == Some(false) {
        return Err(Error::Unsupported);
    }
    let (mut own, mut missing) = styles.look(point)?;
    let marked = matches!(
        series.kind,
        ChartKind::Line | ChartKind::Scatter | ChartKind::Area | ChartKind::Radar
    );
    let mut item = PointLook {
        shape: look::shape(&own, &mut missing),
        explosion: look::count(&own, "pie-offset")
            .filter(|&n| n != 0 || series.look.explosion.is_some()),
        ..PointLook::default()
    };
    if marked {
        item.marker = look::marker(&own, &mut missing);
    }
    let mut shown = props.labels();
    let mut text = None;
    let mut shape = Default::default();
    if let Some(label) = single(point, CHART, "data-label")? {
        shown = styles.get(label, props)?.labels();
        let (inner, lost) = styles.look(label)?;
        missing |= lost;
        shape = look::shape(&inner, &mut missing);
        cover(&mut own, inner);
        text = single(label, TEXT, "p")?
            .map(|p| read_text(p, MAX_EXPANDED_BYTES))
            .transpose()?;
    }
    let mut settings = look::labels(&own, shown, &mut missing);
    settings.shape = shape;
    let none = DataLabels::default();
    let deleted = shown == none && text.is_none();
    if deleted {
        settings = LabelLook::default();
    }
    if shown != series.labels || settings != LabelLook::default() || text.is_some() {
        item.label = Some(PointLabel {
            deleted,
            shown,
            look: settings,
            text,
        });
    }
    if missing {
        outer.notes.add(point.range());
    }
    Ok(item)
}

/// Runs of formatted points longer than this belong to no chart that can be read.
const POINTS: u32 = 65_536;

fn series_style<'a>(
    series: &mut Series,
    node: Node<'a, '_>,
    outer: Outer<'a, '_>,
    source: &Source<'_>,
) -> Result<()> {
    let styles = outer.styles;
    let style = styles.get(node, outer.properties)?;
    if style.visible == Some(false) {
        return Err(Error::Unsupported);
    }
    let (mut own, mut missing) = styles.look(node)?;
    look::inherit(&mut own, outer.look);
    if look::asks_for_errors(&own) {
        return Err(Error::Unsupported);
    }
    if look::flag(outer.look, "three-dimensional") == Some(true) && series.kind != ChartKind::Pie {
        series.look.solid = Some(look::body(&own));
    }
    series.look.shape = look::shape(&own, &mut missing);
    series.look.explosion = look::count(&own, "pie-offset").filter(|&n| n != 0);
    if matches!(series.kind, ChartKind::Line | ChartKind::Scatter) {
        series.look.smooth = look::smooth(&own, &mut missing);
    }
    if matches!(
        series.kind,
        ChartKind::Line | ChartKind::Scatter | ChartKind::Area | ChartKind::Radar
    ) {
        series.look.marker = look::marker(&own, &mut missing);
    }
    let mut shape = Default::default();
    let labels = if let Some(label) = single(node, CHART, "data-label")? {
        strange_children(label, &[], outer.notes);
        let (inner, lost) = styles.look(label)?;
        missing |= lost;
        shape = look::shape(&inner, &mut missing);
        cover(&mut own, inner);
        styles.get(label, style)?
    } else {
        style
    };
    if labels.visible == Some(false) {
        return Err(Error::Unsupported);
    }
    series.labels = labels.labels();
    series.look.labels = look::labels(&own, series.labels, &mut missing);
    series.look.labels.shape = shape;
    let regression = if let Some(curve) = single(node, CHART, "regression-curve")? {
        strange_children(curve, &[], outer.notes);
        if accumulates(styles.get(curve, Properties::default())?) {
            return Err(Error::Unsupported);
        }
        let (inner, lost) = styles.look(curve)?;
        missing |= lost;
        series.look.trend_line = look::line(&inner, &mut missing);
        series.look.trend_name = look::trend_name(&inner);
        styles.get(curve, style)?
    } else {
        style
    };
    if regression.visible == Some(false) {
        return Err(Error::Unsupported);
    }
    series.trendline = regression.trend()?;
    if series.trendline.is_none() {
        series.look.trend_line = None;
        series.look.trend_name = None;
    }
    for indicator in node
        .children()
        .filter(|n| n.has_tag_name((CHART, "error-indicator")))
    {
        strange_children(indicator, &[], outer.notes);
        let across = match indicator.attribute((CHART, "dimension")) {
            Some("x") => true,
            Some("y") => false,
            _ => return Err(Error::Unsupported),
        };
        styles.get(indicator, Properties::default())?;
        let (inner, lost) = styles.look(indicator)?;
        missing |= lost;
        let cells = |text: &str| source.range(text);
        let Some(bars) = look::error_bars(&inner, across, &cells, &mut missing) else {
            continue;
        };
        if series
            .look
            .errors
            .iter()
            .any(|other| other.across == across)
        {
            return Err(Error::InvalidXml);
        }
        let round = matches!(series.kind, ChartKind::Pie | ChartKind::Doughnut);
        if round || series.look.solid.is_some() || across && series.kind != ChartKind::Scatter {
            missing = true;
        } else {
            series.look.errors.push(bars);
        }
    }
    let mut points = 0u32;
    let count = u32::try_from(series.point_count()).unwrap_or(u32::MAX);
    for point in node
        .children()
        .filter(|n| n.has_tag_name((CHART, "data-point")))
    {
        let repeat = point
            .attribute((CHART, "repeated"))
            .unwrap_or("1")
            .parse::<u32>()
            .map_err(|_| Error::InvalidXml)?;
        let first = points;
        points = points.checked_add(repeat).ok_or(Error::Limit)?;
        if repeat == 0 || points > count {
            return Err(Error::InvalidRange);
        }
        let item = data_point(point, labels, series, outer)?;
        if item != PointLook::default() {
            if points > POINTS {
                return Err(Error::Unsupported);
            }
            let run = (first..points).map(|at| (at, item.clone()));
            series.look.points.extend(run);
        }
    }
    if missing {
        outer.notes.add(node.range());
    }
    Ok(())
}

fn series<'a>(
    plot: Node<'a, '_>,
    source: &Source<'_>,
    axes: &AxisBindings<'_>,
    outer: Outer<'a, '_>,
    default: ChartKind,
) -> Result<(Vec<Series>, Vec<Option<Stacking>>)> {
    let mut result = Vec::new();
    let mut stated = Vec::new();
    let mut domain = None;
    let mut remaining = 4_194_304u64;
    for node in plot
        .children()
        .filter(|n| n.has_tag_name((CHART, "series")))
    {
        strange_children(
            node,
            &[
                "domain",
                "regression-curve",
                "error-indicator",
                "data-point",
                "data-label",
            ],
            outer.notes,
        );
        let class = kind(node, outer.properties.vertical.unwrap_or_default())?.unwrap_or(default);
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
        for range in [item.values, item.categories].into_iter().flatten() {
            remaining = remaining
                .checked_sub(u64::from(range.row_count.max(range.column_count)))
                .ok_or(Error::Limit)?;
        }
        series_style(&mut item, node, outer, source)?;
        // Excel tells a filled web from one of lines by the fill of its series.
        if item.kind == ChartKind::Radar
            && matches!(item.look.shape.fill, Some(ChartFill::Solid(_)))
        {
            item.kind = ChartKind::FilledRadar;
            item.look.marker = Default::default();
        }
        stated.push(stack(outer.styles.get(node, Properties::default())?));
        result.push(item);
    }
    Ok((result, stated))
}

/// Read an ODF chart content.xml, binding references only to the supplied tables.
pub fn read_odf(xml: &str, sheets: &[(ObjectId, &str)]) -> Result<Chart> {
    read_noted(xml, sheets, &Notes::default())
}

/// Like `read_odf`, and the notes say which elements lack some of their settings.
pub(crate) fn read_noted(xml: &str, sheets: &[(ObjectId, &str)], notes: &Notes) -> Result<Chart> {
    let tree = parse(xml)?;
    read_source(&tree, sheets, true, notes)
}

pub(super) fn version(root: Node<'_, '_>) -> Result<OdfVersion> {
    if !root.has_tag_name((OFFICE, "document-content")) && !root.has_tag_name((OFFICE, "document"))
    {
        return Err(Error::Unsupported);
    }
    match root.attribute((OFFICE, "version")) {
        Some("1.2") => Ok(OdfVersion::V1_2),
        Some("1.3") => Ok(OdfVersion::V1_3),
        // Excel 16.0.20625 states the version only in the document around the chart.
        Some("1.4") | None => Ok(OdfVersion::V1_4),
        _ => Err(Error::Unsupported),
    }
}

pub(super) fn read_source(
    tree: &roxmltree::Document<'_>,
    sheets: &[(ObjectId, &str)],
    cached_names: bool,
    notes: &Notes,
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
            notes.add(child.range());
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
    let local = match node.attribute((XLINK, "href")) {
        Some("..") => None,
        // Excel leaves the address of its worksheets out, PowerPoint that of the own table.
        None if cached_names => None,
        None | Some(".") => Some(
            table
                .and_then(|t| t.attribute((TABLE, "name")))
                .ok_or(Error::InvalidXml)?,
        ),
        _ => return Err(Error::Unsupported),
    };
    let source = Source { sheets, local };
    let styles = Styles::new(root, version)?;
    let plot = required(node, CHART, "plot-area")?;
    let light = |n: &Node<'_, '_>| n.has_tag_name((DR3D, "light"));
    for child in plot.children().filter(|n| n.is_element() && !light(n)) {
        let known = ["coordinate-region", "axis", "series", "wall", "floor"];
        // Without all of its data or axes a chart would show something else.
        let own = child.tag_name().namespace() == Some(CHART);
        if !own && ["axis", "series"].contains(&child.tag_name().name()) {
            return Err(Error::Unsupported);
        }
        if child.tag_name().namespace() != Some(CHART) || !known.contains(&child.tag_name().name())
        {
            notes.add(child.range());
        }
    }
    let style = styles.get(plot, Properties::default())?;
    if style.visible == Some(false) {
        return Err(Error::Unsupported);
    }
    let horizontal = style.vertical.unwrap_or_default();
    let default = kind(node, horizontal)?.ok_or(Error::InvalidXml)?;
    let mut budget = MAX_EXPANDED_BYTES;
    let axes = AxisBindings::read(plot, &source, &styles, horizontal, &mut budget, notes)?;
    let (area, mut missing) = styles.look(plot)?;
    if look::asks_for_errors(&area) {
        return Err(Error::Unsupported);
    }
    let outer = Outer {
        styles: &styles,
        properties: style,
        look: &area,
        notes,
    };
    let (mut series, stated) = series(plot, &source, &axes, outer, default)?;
    join_stacks(&mut series, &stated, stack(style).unwrap_or_default())?;
    let connected = look::flag(&area, "lines") == Some(true);
    for item in &mut series {
        item.look.connected = connected && item.kind == ChartKind::Scatter;
    }
    let mut settings = axes.look;
    let bars = |s: &Series| matches!(s.kind, ChartKind::Column | ChartKind::Bar);
    let rows = look::flag(&area, "deep") == Some(true);
    if look::flag(&area, "three-dimensional") == Some(true) {
        // Without right angles the scene is turned and not slanted, which is not drawn.
        let slanted = look::flag(&area, "right-angled-axes") == Some(true);
        let disc = series.iter().all(|s| s.kind == ChartKind::Pie);
        if !disc && (!slanted || !series.iter().all(bars)) {
            return Err(Error::Unsupported);
        }
        settings.view = Some(if disc {
            usual_disc(look::first_angle(&area))
        } else {
            usual_view(rows)
        });
        // The camera and the lights of the file have no place here.
        missing |= plot.children().any(|n| light(&n))
            || plot.attributes().any(|a| a.namespace() == Some(DR3D));
    }
    settings.rows_axis = settings
        .rows_axis
        .filter(|_| settings.view.is_some_and(|view| view.rows));
    for (slot, secondary) in [false, true].into_iter().enumerate() {
        let mut own = series
            .iter()
            .filter(|s| s.secondary == secondary && bars(s));
        let usual = own
            .next()
            .map(|s| if s.stacking == Stacking::None { 0 } else { 100 });
        settings.gap_width[slot] = settings.gap_width[slot].filter(|_| usual.is_some());
        settings.overlap[slot] = settings.overlap[slot].filter(|&n| usual.is_some_and(|v| v != n));
    }
    settings.blanks = look::blanks(&area, default, &mut missing);
    settings.plot_hidden = look::flag(&area, "include-hidden-cells").unwrap_or(true);
    let round = |s: &Series| matches!(s.kind, ChartKind::Pie | ChartKind::Doughnut);
    let [mut primary, mut secondary] = axes.axes;
    if series.iter().all(round) {
        if settings.view.is_none() {
            settings.first_angle = look::first_angle(&area);
        }
        // Axes that a round chart keeps for later say nothing about it.
        for axis in [&mut primary, &mut secondary] {
            *axis.x.look = Default::default();
            *axis.y.look = Default::default();
        }
    }
    if series.iter().any(|s| s.kind == ChartKind::Doughnut) {
        let size = look::count(&area, "hole-size").and_then(|n| u8::try_from(n).ok());
        settings.hole_size = size.filter(|n| (1..=90).contains(n));
    }
    let mut part = |parent, tag| -> Result<Option<Look>> {
        let Some(node) = single(parent, CHART, tag)? else {
            return Ok(None);
        };
        let (own, lost) = styles.look(node)?;
        missing |= lost;
        Ok(Some(own))
    };
    let [heading, key, wall] = [
        part(node, "title")?,
        part(node, "legend")?,
        part(plot, "wall")?,
    ];
    let (whole, lost) = styles.look(node)?;
    missing |= lost;
    settings.area = look::shape(&whole, &mut missing);
    settings.text = look::text(&whole);
    if let Some(own) = heading {
        settings.title = look::title(&own, &mut missing);
        // Office writes the title that it chooses itself without a paragraph.
        let text = required(node, CHART, "title")?;
        settings.title.automatic = single(text, TEXT, "p")?.is_none();
    }
    if let Some(own) = key {
        settings.legend.shape = look::shape(&own, &mut missing);
        settings.legend.text = look::text(&own);
    }
    if let Some(own) = wall {
        settings.plot = look::shape(&own, &mut missing);
    }
    if missing {
        notes.add(node.range());
    }
    let mut chart = Chart {
        title: title(node, &mut budget)?,
        series,
        primary,
        secondary,
        legend: legend(node)?,
        look: Box::new(settings),
    };
    // Files of an older version may hold what only a later one names. What we write keeps to its own.
    let actual = Plot::from_chart(&chart, OdfVersion::V1_4).map_err(|_| Error::Unsupported)?;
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
    turn(&mut chart);
    Ok(chart)
}
