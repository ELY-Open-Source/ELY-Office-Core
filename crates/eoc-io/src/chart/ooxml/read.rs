use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Axes, Axis, Chart, ChartKind, ChartLook, LegendPosition, ObjectId, Series};
use roxmltree::Node;

use super::{Plane, STRICT, TRANSITIONAL, namespace, planes, valid_id};
use crate::xml::parse;
use crate::{Conformance, Error, Result};

mod series;

fn support(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(Error::Unsupported)
}

/// Parse one chart part. The caller must verify any externalData relationship.
pub fn read_ooxml(xml: &str, sheets: &[(ObjectId, &str)]) -> Result<Chart> {
    read_bound(xml, sheets, None)
}

pub(in crate::chart) fn read_bound(
    xml: &str,
    sheets: &[(ObjectId, &str)],
    link: Option<(Conformance, &str)>,
) -> Result<Chart> {
    let doc = parse(xml)?;
    let root = doc.root_element();
    let class = match root.tag_name().namespace() {
        Some(STRICT) => Conformance::Strict,
        Some(TRANSITIONAL) => Conformance::Transitional,
        _ => return Err(Error::Unsupported),
    };
    let c = namespace(class);
    let a = class.drawing();
    support(root.has_tag_name((c, "chartSpace")))?;
    for n in doc.descendants() {
        if n.is_element() {
            let drawing = n.parent_element().is_some_and(|p| {
                p.has_tag_name((c, "rich")) || p.tag_name().namespace() == Some(a)
            });
            support(n.tag_name().namespace() == Some(if drawing { a } else { c }))?;
        } else if n.is_pi() {
            return Err(Error::Unsupported);
        } else if n.is_text()
            && !n.text().unwrap_or_default().trim_ascii().is_empty()
            && !n.parent_element().is_some_and(|p| {
                p.has_tag_name((a, "t")) || matches!(p.tag_name().name(), "v" | "f" | "formatCode")
            })
        {
            return Err(Error::InvalidXml);
        }
    }
    let mut space = Fields::new(root)?;
    support(!space.flag("date1904")?.unwrap_or(false))?;
    support(!space.flag("roundedCorners")?.unwrap_or(false))?;
    let mut chart = Fields::new(space.require("chart")?)?;
    let mut language = Language::default();
    let title = title(&mut chart, &mut language)?;
    if chart.flag("autoTitleDeleted")? == Some(true) {
        support(title.is_empty())?;
    }
    let mut reader = Reader {
        sheets,
        remaining: 4_194_304,
    };
    let (series, [primary, secondary], mut look) =
        reader.plot_area(chart.require("plotArea")?, &mut language)?;
    look.language = language.0.flatten();
    let legend = legend(&mut chart)?;
    support(chart.flag("plotVisOnly")?.unwrap_or(true))?;
    support(
        chart
            .optional_val("dispBlanksAs", "zero")?
            .is_none_or(|v| v == "gap"),
    )?;
    chart.end()?;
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
        let mut data = Fields(node.first_element_child());
        support(!data.flag("autoUpdate")?.unwrap_or(false))?;
        data.end()?;
    } else if link.is_some() {
        return Err(Error::InvalidPackage);
    }
    space.end()?;
    let result = Chart {
        title,
        series,
        primary,
        secondary,
        legend,
        look,
    };
    result.validate().map_err(|_| Error::InvalidXml)?;
    planes(&result, Error::Unsupported)?;
    Ok(result)
}

struct Reader<'a> {
    sheets: &'a [(ObjectId, &'a str)],
    remaining: u64,
}

// Consume direct children in schema order and reject leftover markup.
struct Fields<'a, 'i>(Option<Node<'a, 'i>>);

impl<'a, 'i> Fields<'a, 'i> {
    fn new(parent: Node<'a, 'i>) -> Result<Self> {
        support(parent.attributes().len() == 0)?;
        Ok(Self(parent.first_element_child()))
    }

    fn take(&mut self, tag: &str) -> Option<Node<'a, 'i>> {
        let n = self.0?;
        if n.tag_name().name() != tag {
            return None;
        }
        self.0 = n.next_sibling_element();
        Some(n)
    }

    fn require(&mut self, tag: &str) -> Result<Node<'a, 'i>> {
        self.take(tag).ok_or_else(|| {
            if self.0.is_some() {
                Error::Unsupported
            } else {
                Error::InvalidXml
            }
        })
    }

    fn end(self) -> Result<()> {
        support(self.0.is_none())
    }

    fn empty(&mut self, tag: &str) -> Result<()> {
        if let Some(node) = self.take(tag) {
            Self::new(node)?.end()?;
        }
        Ok(())
    }

    fn val(node: Node<'a, 'i>, default: Option<&'a str>) -> Result<&'a str> {
        support(node.first_element_child().is_none())?;
        if node.attributes().len() == 0 {
            return default.ok_or(Error::InvalidXml);
        }
        support(node.attributes().len() == 1)?;
        node.attribute("val").ok_or(Error::InvalidXml)
    }

    fn optional_val(&mut self, tag: &str, default: &'a str) -> Result<Option<&'a str>> {
        self.take(tag)
            .map(|n| Self::val(n, Some(default)))
            .transpose()
    }

    fn number(&mut self, tag: &str) -> Result<u32> {
        Self::val(self.require(tag)?, None)?
            .parse()
            .map_err(|_| Error::InvalidXml)
    }

    fn flag(&mut self, name: &str) -> Result<Option<bool>> {
        match self.optional_val(name, "1")? {
            None => Ok(None),
            Some("1" | "true") => Ok(Some(true)),
            Some("0" | "false") => Ok(Some(false)),
            _ => Err(Error::InvalidXml),
        }
    }
}

fn text(node: Node<'_, '_>) -> Result<String> {
    support(node.attributes().len() == 0 && node.first_element_child().is_none())?;
    Ok(node
        .children()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect())
}

/// The one `lang` all title runs share. The outer level is empty until a run was read.
#[derive(Default)]
struct Language(Option<Option<String>>);

impl Language {
    fn read(&mut self, properties: Option<Node<'_, '_>>) -> Result<()> {
        let mut found = None;
        if let Some(node) = properties {
            support(node.first_element_child().is_none())?;
            support(
                node.attributes()
                    .all(|a| a.namespace().is_none() && a.name() == "lang"),
            )?;
            found = node.attribute("lang").map(str::to_owned);
        }
        support(self.0.get_or_insert_with(|| found.clone()) == &found)
    }
}

fn title(parent: &mut Fields<'_, '_>, language: &mut Language) -> Result<String> {
    let Some(node) = parent.take("title") else {
        return Ok(String::new());
    };
    let mut fields = Fields::new(node)?;
    let mut tx = Fields::new(fields.require("tx")?)?;
    let mut rich = Fields::new(tx.require("rich")?)?;
    tx.end()?;
    Fields::new(rich.require("bodyPr")?)?.end()?;
    rich.empty("lstStyle")?;
    let mut title = String::new();
    let mut first = true;
    while let Some(p) = rich.take("p") {
        if !first {
            title.push('\n');
        }
        first = false;
        let mut para = Fields::new(p)?;
        para.empty("pPr")?;
        while let Some(node) = para.take("r") {
            let mut run = Fields::new(node)?;
            language.read(run.take("rPr"))?;
            title.push_str(&text(run.require("t")?)?);
            run.end()?;
        }
        para.empty("endParaRPr")?;
        para.end()?;
    }
    rich.end()?;
    if first {
        return Err(Error::InvalidXml);
    }
    fields.empty("layout")?;
    support(!fields.flag("overlay")?.unwrap_or(false))?;
    fields.end()?;
    Ok(title)
}

fn legend(parent: &mut Fields<'_, '_>) -> Result<Option<LegendPosition>> {
    let Some(node) = parent.take("legend") else {
        return Ok(None);
    };
    let mut fields = Fields::new(node)?;
    let pos = match fields.optional_val("legendPos", "r")?.unwrap_or("r") {
        "l" => LegendPosition::Left,
        "r" => LegendPosition::Right,
        "b" => LegendPosition::Bottom,
        "t" => LegendPosition::Top,
        "tr" => return Err(Error::Unsupported),
        _ => return Err(Error::InvalidXml),
    };
    fields.empty("layout")?;
    support(!fields.flag("overlay")?.unwrap_or(false))?;
    fields.end()?;
    Ok(Some(pos))
}

struct Plot {
    kind: ChartKind,
    series: Vec<(u32, u32, Series)>,
    axes: Option<[u32; 2]>,
    gap: Option<u16>,
}

struct BoundAxis {
    tag: &'static str,
    id: u32,
    cross: u32,
    horizontal: bool,
    secondary: bool,
    grid: bool,
    axis: Axis,
}

fn axis(node: Node<'_, '_>, language: &mut Language) -> Result<BoundAxis> {
    let tag = match node.tag_name().name() {
        "catAx" => "catAx",
        "valAx" => "valAx",
        _ => return Err(Error::Unsupported),
    };
    let mut fields = Fields::new(node)?;
    let id = fields.number("axId")?;
    let mut scaling = Fields::new(fields.require("scaling")?)?;
    let reversed = match scaling.optional_val("orientation", "minMax")? {
        Some("maxMin") => true,
        Some("minMax") | None => false,
        _ => return Err(Error::InvalidXml),
    };
    scaling.end()?;
    let hidden = fields.flag("delete")?.unwrap_or(false);
    let (horizontal, secondary) = match Fields::val(fields.require("axPos")?, None)? {
        "b" => (true, false),
        "t" => (true, true),
        "l" => (false, false),
        "r" => (false, true),
        _ => return Err(Error::InvalidXml),
    };
    let grid = fields.take("majorGridlines");
    if let Some(node) = grid {
        Fields::new(node)?.end()?;
    }
    let title = title(&mut fields, language)?;
    if let Some(format) = fields.take("numFmt") {
        support(
            format.attributes().len() == 2
                && format.attribute("formatCode") == Some("General")
                && matches!(format.attribute("sourceLinked"), Some("0" | "1"))
                && format.first_element_child().is_none(),
        )?;
    }
    support(
        fields
            .optional_val("tickLblPos", "nextTo")?
            .is_none_or(|v| v == "nextTo"),
    )?;
    let cross = fields.number("crossAx")?;
    if let Some(crosses) = fields.take("crosses") {
        let crossing = Fields::val(crosses, None)?;
        support(crossing == if secondary { "max" } else { "autoZero" })?;
    }
    if tag == "valAx"
        && let Some(between) = fields.take("crossBetween")
    {
        support(Fields::val(between, None)? == "between")?;
    }
    fields.end()?;
    Ok(BoundAxis {
        tag,
        id,
        cross,
        horizontal,
        secondary,
        grid: grid.is_some(),
        axis: Axis {
            title,
            hidden,
            reversed,
        },
    })
}

impl Reader<'_> {
    fn plot_area(
        &mut self,
        node: Node<'_, '_>,
        language: &mut Language,
    ) -> Result<(Vec<Series>, [Axes; 2], ChartLook)> {
        let mut fields = Fields::new(node)?;
        fields.empty("layout")?;
        let mut plots = Vec::new();
        while let Some(node) = fields.0 {
            if matches!(node.tag_name().name(), "catAx" | "valAx") {
                break;
            }
            plots.push(self.plot(node)?);
            fields.0 = node.next_sibling_element();
        }
        if plots.is_empty() {
            return Err(Error::InvalidXml);
        }
        let mut map = BTreeMap::new();
        while let Some(node) = fields.0 {
            let axis = axis(node, language)?;
            if map.insert(axis.id, axis).is_some() {
                return Err(Error::InvalidXml);
            }
            if map.len() > 4 {
                return Err(Error::Unsupported);
            }
            fields.0 = node.next_sibling_element();
        }
        resolve(plots, &map)
    }

    fn plot(&mut self, node: Node<'_, '_>) -> Result<Plot> {
        let mut fields = Fields::new(node)?;
        let kind = match node.tag_name().name() {
            "barChart" => {
                let direction = Fields::val(fields.require("barDir")?, Some("col"))?;
                support(
                    fields
                        .optional_val("grouping", "clustered")?
                        .is_none_or(|s| s == "clustered"),
                )?;
                match direction {
                    "col" => ChartKind::Column,
                    "bar" => ChartKind::Bar,
                    _ => return Err(Error::InvalidXml),
                }
            }
            "lineChart" => {
                support(Fields::val(fields.require("grouping")?, Some("standard"))? == "standard")?;
                ChartKind::Line
            }
            "areaChart" => {
                support(
                    fields
                        .optional_val("grouping", "standard")?
                        .is_none_or(|s| s == "standard"),
                )?;
                ChartKind::Area
            }
            "scatterChart" => {
                support(Fields::val(fields.require("scatterStyle")?, Some("marker"))? == "marker")?;
                ChartKind::Scatter
            }
            "pieChart" => ChartKind::Pie,
            "doughnutChart" => ChartKind::Doughnut,
            _ => return Err(Error::Unsupported),
        };
        let plane = Plane::for_kind(kind);
        if let Some(vary) = fields.flag("varyColors")? {
            support(vary == plane.is_none())?;
        }
        let series = self.series_list(&mut fields, kind)?;
        if kind == ChartKind::Line {
            support(!fields.flag("smooth")?.unwrap_or(false))?;
        }
        let gap = if matches!(kind, ChartKind::Column | ChartKind::Bar) {
            fields
                .optional_val("gapWidth", "150")?
                .map(|v| v.trim_end_matches('%').parse())
                .transpose()
                .map_err(|_| Error::InvalidXml)?
        } else {
            None
        };
        let axes = if plane.is_some() {
            Some([fields.number("axId")?, fields.number("axId")?])
        } else {
            None
        };
        fields.end()?;
        Ok(Plot {
            kind,
            series,
            axes,
            gap,
        })
    }
}

fn resolve(
    plots: Vec<Plot>,
    map: &BTreeMap<u32, BoundAxis>,
) -> Result<(Vec<Series>, [Axes; 2], ChartLook)> {
    let mut look = ChartLook::default();
    let mut bars = [false; 2];
    let mut axes = [Axes::default(), Axes::default()];
    let mut pairs = [None; 2];
    let mut indices = BTreeSet::new();
    let mut ordered = BTreeMap::new();
    for plot in plots {
        let mut secondary = false;
        if let Some([first, second]) = plot.axes {
            let a = map.get(&first).ok_or(Error::InvalidXml)?;
            let b = map.get(&second).ok_or(Error::InvalidXml)?;
            if a.cross != b.id || b.cross != a.id || a.horizontal == b.horizontal {
                return Err(Error::InvalidXml);
            }
            let (x, y) = if a.horizontal { (a, b) } else { (b, a) };
            let plane = Plane::for_kind(plot.kind).ok_or(Error::InvalidXml)?;
            support(x.secondary == y.secondary && [x.tag, y.tag] == plane.axis_names())?;
            secondary = x.secondary;
            let slot = usize::from(secondary);
            let pair = (x.id, y.id);
            if let Some(old) = pairs[slot] {
                support(old == pair)?;
            } else {
                pairs[slot] = Some(pair);
                axes[slot] = Axes {
                    x: x.axis.clone(),
                    y: y.axis.clone(),
                };
                let [values, other] = if plane == Plane::Horizontal {
                    [x, y]
                } else {
                    [y, x]
                };
                support(!other.grid)?;
                look.gridlines[slot] = values.grid;
            }
            if matches!(plot.kind, ChartKind::Column | ChartKind::Bar) {
                support(
                    !std::mem::replace(&mut bars[slot], true) || look.gap_width[slot] == plot.gap,
                )?;
                look.gap_width[slot] = plot.gap;
            }
        }
        for (index, order, mut series) in plot.series {
            series.secondary = secondary;
            if !indices.insert(index) || ordered.insert(order, series).is_some() {
                return Err(Error::InvalidXml);
            }
        }
    }
    support(map.len() == pairs.iter().flatten().count() * 2)?;
    Ok((ordered.into_values().collect(), axes, look))
}
