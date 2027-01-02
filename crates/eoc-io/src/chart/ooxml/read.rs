use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    BarShape, Blanks, Chart, ChartKind, ChartLook, DataTable, LegendLook, LegendPosition, ObjectId,
    PivotButtons, Series, Stacking, View3d,
};
use roxmltree::Node;

use super::{Plane, STRICT, TRANSITIONAL, namespace, planes, valid_id};
use crate::xml::parse;
use crate::{Conformance, Error, Result};

mod axis;
mod extended;
mod fields;
mod series;
mod shape;
mod style;

pub(crate) use extended::{CHARTEX, Names, read_extended};
use fields::{Fields, Scope, parsed};
pub(crate) use fields::{Found, Notes};
pub(crate) use style::Styles;

/// Parse one chart part. The caller must verify any externalData relationship.
/// Markup that only decorates the chart and has no place in the model is left out.
pub fn read_ooxml(xml: &str, sheets: &[(ObjectId, &str)]) -> Result<Chart> {
    read_bound(xml, sheets, None, &Notes::default())
}

/// Like `read_ooxml`, and the notes say what the model does not hold.
pub(crate) fn read_bound(
    xml: &str,
    sheets: &[(ObjectId, &str)],
    link: Option<(Conformance, &str)>,
    notes: &Notes,
) -> Result<Chart> {
    let doc = parse(xml)?;
    let root = doc.root_element();
    read_root(root, sheets, link, notes).inspect_err(|_| notes.refuse(root.range()))
}

fn read_root(
    root: Node<'_, '_>,
    sheets: &[(ObjectId, &str)],
    link: Option<(Conformance, &str)>,
    notes: &Notes,
) -> Result<Chart> {
    let class = match root.tag_name().namespace() {
        Some(STRICT) => Conformance::Strict,
        Some(TRANSITIONAL) => Conformance::Transitional,
        _ => return Err(Error::Unsupported),
    };
    let scope = Scope::new(class, notes);
    let c = namespace(class);
    if !root.has_tag_name((c, "chartSpace")) {
        return Err(Error::Unsupported);
    }
    for n in root.document().descendants() {
        if n.is_pi() {
            return Err(Error::Unsupported);
        }
        if n.is_text()
            && !n.text().unwrap_or_default().trim_ascii().is_empty()
            && n.parent_element().is_some_and(|p| {
                p.tag_name().namespace() == Some(c)
                    && !matches!(
                        p.tag_name().name(),
                        "v" | "f" | "formatCode" | "separator" | "name"
                    )
            })
        {
            return Err(Error::InvalidXml);
        }
    }
    let mut look = ChartLook::default();
    let mut language = None;
    let mut space = scope.chart(root);
    let repeated = space.fallback("style");
    look.dates_1904 = space.flag("date1904")?.unwrap_or(false);
    space.leave("lang", false);
    // A missing element stands for rounded corners. §21.2.2.159.
    look.rounded = space.flag("roundedCorners")?.unwrap_or(true);
    let style = space.take("style").or(repeated);
    if let Some(node) = style {
        look.style = Some(parsed(scope.val(node, None)?)?).filter(|&style: &u8| style != 2);
        if look.style.is_some() {
            scope.note(node, true);
        }
    }
    space.leave("clrMapOvr", true);
    let pivot = space.take("pivotSource");
    look.pivot_buttons = buttons(root, c);
    if let Some(node) = pivot {
        scope.note(node, false);
    }
    space.leave("protection", false);
    let mut chart = scope.chart(space.require("chart")?);
    let title = shape::title(&mut chart, &mut language)?;
    let deleted = chart.flag("autoTitleDeleted")?.unwrap_or(false);
    let mut heading = String::new();
    let stated = title.is_some();
    if let Some((text, props)) = title {
        look.title = props;
        look.title.automatic &= !deleted;
        heading = text;
    } else {
        look.title.automatic = !deleted;
    }
    chart.leave("pivotFmts", false);
    let seen = chart.take("view3D");
    look.view = seen.map(|n| view(scope, n)).transpose()?;
    for tag in ["floor", "sideWall", "backWall"] {
        while let Some(node) = chart.take(tag) {
            let fills = ["solidFill", "gradFill", "blipFill", "pattFill"];
            let mut inner = node.descendants();
            scope.note(node, inner.any(|n| fills.contains(&n.tag_name().name())));
        }
    }
    let mut reader = Reader {
        sheets,
        remaining: 4_194_304,
        scope,
        pivot: pivot.is_some(),
        embedded: link.is_some(),
    };
    let (series, [primary, secondary]) =
        reader.plot_area(chart.require("plotArea")?, &mut look, &mut language)?;
    look.language = language;
    // Without the element only a single series gives the chart a title.
    look.title.automatic &= stated || series.len() == 1;
    let legend = legend(&mut chart, &mut look.legend)?;
    look.plot_hidden = !chart.flag("plotVisOnly")?.unwrap_or(true);
    look.blanks = match chart.optional_val("dispBlanksAs", "zero")? {
        None | Some("gap") => Blanks::Gap,
        Some("zero") => Blanks::Zero,
        Some("span") => Blanks::Span,
        _ => return Err(Error::InvalidXml),
    };
    chart.leave("showDLblsOverMax", false);
    chart.extensions();
    chart.end()?;
    look.area = scope.shape(space.take("spPr"))?;
    look.text = scope.default_text(space.take("txPr"))?;
    if let Some(node) = space.take("externalData") {
        let id = node
            .attribute((class.rel(), "id"))
            .ok_or(Error::InvalidXml)?;
        if link.is_some_and(|expected| expected != (class, id)) {
            return Err(Error::InvalidPackage);
        }
        if !valid_id(id) || node.attributes().len() != 1 {
            return Err(Error::InvalidXml);
        }
        let mut data = scope.data(node);
        let update = data.flag("autoUpdate")?.unwrap_or(false);
        scope.support(node, !update)?;
        data.end()?;
    } else if link.is_some() {
        return Err(Error::InvalidPackage);
    }
    space.leave("printSettings", false);
    space.leave("userShapes", true);
    space.extensions();
    space.end()?;
    let result = Chart {
        title: heading,
        series,
        primary,
        secondary,
        legend,
        look: Box::new(look),
    };
    // Well-formed settings outside the model refuse this chart and not its document.
    result.validate().map_err(|_| Error::Unsupported)?;
    planes(&result, Error::Unsupported)?;
    Ok(result)
}

/// Without a pivot table the settings have no meaning, [MS-ODRAWXML] 2.7.1.2.
fn buttons(root: Node<'_, '_>, c: &str) -> Option<PivotButtons> {
    const C14: &str = "http://schemas.microsoft.com/office/drawing/2007/8/2/chart";
    const C16: &str = "http://schemas.microsoft.com/office/drawing/2014/chart";
    let mut children = root.children();
    children.find(|n| n.has_tag_name((c, "pivotSource")))?;
    let options = |space: &str, name: &str| {
        let lists = root.children().filter(|n| n.has_tag_name((c, "extLst")));
        let mut settings = lists.flat_map(|n| n.children()).flat_map(|n| n.children());
        settings.find(|n| n.has_tag_name((space, name)))
    };
    let on = |options: Option<Node<'_, '_>>, name: &str| {
        let mut nodes = options.into_iter().flat_map(|n| n.children());
        let node = nodes.find(|n| n.is_element() && n.tag_name().name() == name);
        node.is_some_and(|n| matches!(n.attribute("val"), Some("1" | "true")))
    };
    let parts = options(C14, "pivotOptions");
    let groups = options(C16, "pivotOptions16");
    on(parts, "dropZonesVisible").then(|| PivotButtons {
        filters: on(parts, "dropZoneFilter"),
        categories: on(parts, "dropZoneCategories"),
        values: on(parts, "dropZoneData"),
        series: on(parts, "dropZoneSeries"),
        groups: on(groups, "showExpandCollapseFieldButtons"),
    })
}

fn view(scope: Scope<'_>, node: Node<'_, '_>) -> Result<View3d> {
    let mut fields = scope.chart(node);
    let elevation = fields.optional_number("rotX")?.unwrap_or(0);
    let height = fields.optional_number("hPercent")?;
    let rotation = fields.optional_number("rotY")?.unwrap_or(0);
    let depth = fields.optional_number("depthPercent")?.unwrap_or(100);
    let right_angled = fields.flag("rAngAx")?.unwrap_or(false);
    let perspective = fields.optional_number("perspective")?.unwrap_or(30);
    fields.extensions();
    fields.end()?;
    Ok(View3d {
        elevation,
        rotation,
        height,
        depth,
        right_angled,
        perspective,
        gap_depth: None,
        rows: false,
    })
}

fn bar_shape(value: &str) -> Result<BarShape> {
    Ok(match value {
        "box" => BarShape::Box,
        "cylinder" => BarShape::Cylinder,
        "cone" => BarShape::Cone,
        "pyramid" => BarShape::Pyramid,
        "coneToMax" => BarShape::ConeToMax,
        "pyramidToMax" => BarShape::PyramidToMax,
        _ => return Err(Error::InvalidXml),
    })
}

struct Reader<'a, 'n> {
    sheets: &'a [(ObjectId, &'a str)],
    remaining: u64,
    scope: Scope<'n>,
    /// The series belong to a pivot table, whose stored points are shown.
    pivot: bool,
    /// The chart brings its cells along in a workbook of its own.
    embedded: bool,
}

fn legend(
    parent: &mut Fields<'_, '_, '_>,
    look: &mut LegendLook,
) -> Result<Option<LegendPosition>> {
    let scope = parent.scope;
    let Some(node) = parent.take("legend") else {
        return Ok(None);
    };
    let mut fields = scope.chart(node);
    let pos = match fields.optional_val("legendPos", "r")?.unwrap_or("r") {
        "l" => LegendPosition::Left,
        "r" => LegendPosition::Right,
        "b" => LegendPosition::Bottom,
        "t" => LegendPosition::Top,
        "tr" => LegendPosition::TopRight,
        _ => return Err(Error::InvalidXml),
    };
    while let Some(node) = fields.take("legendEntry") {
        let mut entry = scope.chart(node);
        let index = entry.number("idx")?;
        if entry.flag("delete")?.unwrap_or(false) {
            look.hidden.push(index);
        } else {
            entry.leave("txPr", true);
        }
        entry.extensions();
        entry.end()?;
    }
    look.hidden.sort_unstable();
    look.hidden.dedup();
    fields.layout();
    look.overlay = fields.flag("overlay")?.unwrap_or(false);
    look.shape = scope.shape(fields.take("spPr"))?;
    look.text = scope.default_text(fields.take("txPr"))?;
    fields.extensions();
    fields.end()?;
    Ok(Some(pos))
}

struct Plot<'a, 'i> {
    node: Node<'a, 'i>,
    kind: ChartKind,
    series: Vec<(u32, u32, Series)>,
    axes: Option<[u32; 2]>,
    gap: Option<u16>,
    overlap: Option<i8>,
    vary: Option<bool>,
}

fn stacking(value: Option<&str>, plain: &str) -> Result<Stacking> {
    match value {
        None => Ok(Stacking::None),
        Some("stacked") => Ok(Stacking::Stacked),
        Some("percentStacked") => Ok(Stacking::Percent),
        Some(value) if value == plain => Ok(Stacking::None),
        _ => Err(Error::InvalidXml),
    }
}

impl Reader<'_, '_> {
    fn plot_area(
        &mut self,
        node: Node<'_, '_>,
        look: &mut ChartLook,
        language: &mut Option<String>,
    ) -> Result<(Vec<Series>, [eoc_model::Axes; 2])> {
        let scope = self.scope;
        let mut fields = scope.chart(node);
        fields.layout();
        let mut plots = Vec::new();
        while let Some(node) = fields
            .peek()
            .filter(|n| n.tag_name().name().ends_with("Chart"))
        {
            plots.push(self.plot(node, look)?);
            fields.advance();
        }
        if plots.is_empty() {
            return Err(match fields.peek() {
                Some(node) => scope.refuse(node),
                None => Error::InvalidXml,
            });
        }
        let mut map = BTreeMap::new();
        while let Some(node) = fields
            .peek()
            .filter(|n| n.tag_name().name().ends_with("Ax"))
        {
            // A chart without depth has no third axis. Only this chart is set aside then.
            let rows = node.tag_name().name() == "serAx";
            scope.support(node, !rows || look.view.is_some())?;
            let (id, axis) = axis::read(scope, node, language)?;
            if rows {
                let axis = axis.alone();
                // Its title is kept in the file and not drawn.
                if !axis.title.is_empty() {
                    scope.note(node, true);
                }
                scope.support(node, look.rows_axis.is_none())?;
                look.rows_axis = Some(axis);
                fields.advance();
                continue;
            }
            if map.insert(id, axis).is_some() {
                return Err(Error::InvalidXml);
            }
            scope.support(node, map.len() <= 4)?;
            fields.advance();
        }
        if let Some(node) = fields.take("dTable") {
            let mut inner = scope.chart(node);
            let mut shown = |tag| inner.flag(tag).map(|value| value.unwrap_or(false));
            let [horizontal, vertical] = [shown("showHorzBorder")?, shown("showVertBorder")?];
            let [outline, keys] = [shown("showOutline")?, shown("showKeys")?];
            look.table = Some(DataTable {
                horizontal,
                vertical,
                outline,
                keys,
                shape: scope.shape(inner.take("spPr"))?,
                text: scope.default_text(inner.take("txPr"))?,
            });
            inner.extensions();
            inner.end()?;
            // A table below bars with depth is kept, but not drawn.
            if look.view.is_some() {
                scope.note(node, true);
            }
        }
        look.plot = scope.shape(fields.take("spPr"))?;
        fields.extensions();
        fields.end()?;
        self.resolve(plots, &map, look)
    }

    fn plot<'a, 'i>(&mut self, node: Node<'a, 'i>, look: &mut ChartLook) -> Result<Plot<'a, 'i>> {
        let scope = self.scope;
        let mut fields = scope.chart(node);
        let mut stack = Stacking::None;
        let mut connected = false;
        let mut markers = true;
        let mut solid = None;
        let kind = match node.tag_name().name() {
            tag @ ("barChart" | "bar3DChart") => {
                let direction = scope.val(fields.require("barDir")?, Some("col"))?;
                let mut grouping = fields.optional_val("grouping", "clustered")?;
                if tag == "bar3DChart" {
                    let view = look.view.get_or_insert_default();
                    view.rows = grouping == Some("standard");
                    grouping = grouping.filter(|_| !view.rows);
                    solid = Some(BarShape::Box);
                }
                stack = stacking(grouping, "clustered")?;
                match direction {
                    "col" => ChartKind::Column,
                    "bar" => ChartKind::Bar,
                    _ => return Err(Error::InvalidXml),
                }
            }
            "lineChart" => {
                let grouping = scope.val(fields.require("grouping")?, Some("standard"))?;
                stack = stacking(Some(grouping), "standard")?;
                ChartKind::Line
            }
            "areaChart" => {
                stack = stacking(fields.optional_val("grouping", "standard")?, "standard")?;
                ChartKind::Area
            }
            "scatterChart" => {
                match scope.val(fields.require("scatterStyle")?, Some("marker"))? {
                    "marker" | "none" => {}
                    "lineMarker" | "smoothMarker" => connected = true,
                    "line" | "smooth" => {
                        connected = true;
                        markers = false;
                    }
                    _ => return Err(Error::InvalidXml),
                }
                ChartKind::Scatter
            }
            "pieChart" => {
                // The angles of a view would make a disc of it.
                scope.support(node, look.view.is_none())?;
                ChartKind::Pie
            }
            "pie3DChart" => {
                look.view.get_or_insert_default();
                ChartKind::Pie
            }
            "doughnutChart" => ChartKind::Doughnut,
            "radarChart" => match scope.val(fields.require("radarStyle")?, Some("standard"))? {
                "filled" => ChartKind::FilledRadar,
                "marker" => ChartKind::Radar,
                "standard" => {
                    markers = false;
                    ChartKind::Radar
                }
                _ => return Err(Error::InvalidXml),
            },
            _ => return Err(scope.refuse(node)),
        };
        let plane = Plane::for_kind(kind);
        let vary = fields
            .flag("varyColors")?
            .filter(|&vary| vary != plane.is_none());
        let mut series = self.series_list(&mut fields, kind)?;
        let mut gap = None;
        let mut overlap = None;
        match kind {
            ChartKind::Column | ChartKind::Bar => {
                gap = fields.optional_number("gapWidth")?;
                if let Some(shape) = &mut solid {
                    let depth = fields.optional_number("gapDepth")?;
                    if let Some(view) = &mut look.view {
                        view.gap_depth = depth;
                    }
                    if let Some(value) = fields.optional_val("shape", "box")? {
                        *shape = bar_shape(value)?;
                    }
                } else {
                    let usual = if stack == Stacking::None { 0 } else { 100 };
                    let stored = fields.optional_number("overlap")?.unwrap_or(0);
                    overlap = Some(stored).filter(|&n| n != usual);
                    fields.leave("serLines", true);
                }
            }
            ChartKind::Line | ChartKind::Area => {
                for tag in ["dropLines", "hiLowLines", "upDownBars"] {
                    fields.leave(tag, true);
                }
                if kind == ChartKind::Line {
                    markers = fields.flag("marker")?.unwrap_or(false);
                    let smooth = fields.flag("smooth")?.unwrap_or(false);
                    for (_, _, series) in &mut series {
                        series.look.smooth |= smooth;
                    }
                }
            }
            ChartKind::Pie | ChartKind::Doughnut => {
                look.first_angle = fields.optional_number("firstSliceAng")?.unwrap_or(0);
                if kind == ChartKind::Doughnut {
                    look.hole_size = fields.optional_number("holeSize")?;
                }
            }
            ChartKind::Scatter | ChartKind::Radar | ChartKind::FilledRadar => {}
        }
        for (_, _, series) in &mut series {
            series.stacking = stack;
            series.look.connected = connected;
            // A series may have a body of its own.
            series.look.solid = solid.map(|usual| series.look.solid.unwrap_or(usual));
            if !markers {
                series
                    .look
                    .marker
                    .symbol
                    .get_or_insert(eoc_model::MarkerSymbol::None);
            }
        }
        let axes = if plane.is_some() {
            let own = [fields.number("axId")?, fields.number("axId")?];
            if solid.is_some() {
                fields.take("axId");
            }
            Some(own)
        } else {
            None
        };
        fields.extensions();
        fields.end()?;
        Ok(Plot {
            node,
            kind,
            series,
            axes,
            gap,
            overlap,
            vary,
        })
    }

    fn resolve(
        &self,
        plots: Vec<Plot<'_, '_>>,
        map: &BTreeMap<u32, axis::BoundAxis>,
        look: &mut ChartLook,
    ) -> Result<(Vec<Series>, [eoc_model::Axes; 2])> {
        let scope = self.scope;
        let mut pairs: Vec<axis::Pair> = Vec::new();
        for plot in &plots {
            let (Some(ids), Some(plane)) = (plot.axes, Plane::for_kind(plot.kind)) else {
                continue;
            };
            let pair = axis::Pair::find(map, ids, plane)?;
            match pairs.iter().find(|old| old.ids == pair.ids) {
                Some(old) => scope.support(plot.node, old.plane() == plane)?,
                None => pairs.push(pair),
            }
        }
        if map.len() != pairs.len() * 2 {
            return Err(Error::Unsupported);
        }
        let (axes, ids) = axis::arrange(pairs)?;
        scope.axes(ids);
        let mut bars = [false; 2];
        let mut indices = BTreeSet::new();
        let mut ordered = BTreeMap::new();
        for plot in plots {
            let mut secondary = false;
            if let Some(own) = plot.axes {
                secondary = ids[1].is_some_and(|ids| ids.contains(&own[0]));
            }
            let slot = usize::from(secondary);
            if matches!(plot.kind, ChartKind::Column | ChartKind::Bar) {
                let known = (look.gap_width[slot], look.overlap[slot]);
                if !std::mem::replace(&mut bars[slot], true) {
                    look.gap_width[slot] = plot.gap;
                    look.overlap[slot] = plot.overlap;
                } else if known != (plot.gap, plot.overlap) {
                    // One axis pair has one spacing here, and that of the first bars is drawn.
                    scope.note(plot.node, true);
                }
            }
            look.vary_colors = look.vary_colors.or(plot.vary);
            for (index, order, mut series) in plot.series {
                series.secondary = secondary;
                if !indices.insert(index) || ordered.insert(order, (index, series)).is_some() {
                    return Err(Error::InvalidXml);
                }
            }
        }
        let series = ordered
            .into_values()
            .zip(0..)
            .map(|((index, mut series), place)| {
                series.look.color_index = Some(index).filter(|&index| index != place);
                series
            })
            .collect();
        Ok((series, axes))
    }
}
