//! Chartex parts, [MS-ODRAWXML] 2.24. Kinds without a drawn form are refused and stay in the file.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    BinLimit, BinRule, Binning, BoxParts, CellRange, ChartLine, ChartNumberFormat, ChartShape,
    ChartText, DataLabels, DockAlign, Docking, ExtendedAxis, ExtendedAxisLook, ExtendedChart,
    ExtendedKind, ExtendedLabels, ExtendedLegend, ExtendedLook, ExtendedScale, ExtendedSeries,
    ExtendedStyle, ExtendedTitle, GroupLabels, LabelLook, LabelPosition, LegendPosition, ObjectId,
    Quartiles, Scalar, TickMark,
};
use roxmltree::Node;

use super::fields::{Scope, boolean, content, parsed};
use super::style::{self, Styles};
use super::{Notes, parse};
use crate::chart::parse_reference;
use crate::{Conformance, Error, Result};

pub(crate) const CHARTEX: &str = "http://schemas.microsoft.com/office/drawing/2014/chartex";

/// Children in schema order. One that nobody asked for refuses the chart.
struct Children<'n, 'a, 'i> {
    scope: Scope<'n>,
    next: Option<Node<'a, 'i>>,
}

impl<'n, 'a, 'i> Children<'n, 'a, 'i> {
    fn new(scope: Scope<'n>, parent: Node<'a, 'i>) -> Self {
        Self {
            scope,
            next: parent.first_element_child(),
        }
    }

    fn take(&mut self, tag: &str) -> Option<Node<'a, 'i>> {
        while let Some(node) = self.next
            && node.tag_name().namespace() != Some(CHARTEX)
        {
            self.scope.note(node, true);
            self.next = node.next_sibling_element();
        }
        let node = self.next.filter(|n| n.has_tag_name((CHARTEX, tag)))?;
        self.next = node.next_sibling_element();
        Some(node)
    }

    fn require(&mut self, tag: &str) -> Result<Node<'a, 'i>> {
        self.take(tag).ok_or(Error::InvalidXml)
    }

    fn leave(&mut self, tag: &str, visible: bool) {
        while let Some(node) = self.take(tag) {
            self.scope.note(node, visible);
        }
    }

    fn end(mut self) -> Result<()> {
        self.leave("extLst", false);
        match self.next {
            Some(node) => Err(self.scope.refuse(node)),
            None => Ok(()),
        }
    }

    fn shape(&mut self) -> Result<ChartShape> {
        let node = self.take("spPr");
        self.scope.shape(node)
    }

    /// Excel takes these settings from the end of the paragraph and ignores its defaults.
    fn font(&mut self) -> Result<ChartText> {
        let node = self.take("txPr");
        self.scope.stated_text(node, end_of)
    }
}

fn end_of<'a, 'i>(paragraph: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    let mut runs = paragraph.children();
    runs.find(|c| c.tag_name().name() == "endParaRPr")
}

fn required<'a>(node: Node<'a, '_>, name: &str) -> Result<&'a str> {
    node.attribute(name).ok_or(Error::InvalidXml)
}

fn flag(node: Node<'_, '_>, name: &str) -> Result<Option<bool>> {
    node.attribute(name).map(boolean).transpose()
}

fn scalar(value: &str) -> Result<Scalar> {
    Scalar::new(parsed(value)?).map_err(|_| Error::InvalidXml)
}

/// None when the application chooses the number.
fn automatic(node: Node<'_, '_>, name: &str) -> Result<Option<Scalar>> {
    let value = node.attribute(name).filter(|value| *value != "auto");
    value.map(scalar).transpose()
}

fn docking(node: Node<'_, '_>, default: LegendPosition) -> Result<Docking> {
    Ok(Docking {
        side: match node.attribute("pos") {
            None => default,
            Some("l") => LegendPosition::Left,
            Some("t") => LegendPosition::Top,
            Some("r") => LegendPosition::Right,
            Some("b") => LegendPosition::Bottom,
            _ => return Err(Error::InvalidXml),
        },
        align: match node.attribute("align") {
            None | Some("ctr") => DockAlign::Center,
            Some("min") => DockAlign::Near,
            Some("max") => DockAlign::Far,
            _ => return Err(Error::InvalidXml),
        },
        overlay: flag(node, "overlay")?.unwrap_or(false),
    })
}

fn number_format(
    scope: Scope<'_>,
    node: Option<Node<'_, '_>>,
) -> Result<Option<ChartNumberFormat>> {
    let Some(node) = node else {
        return Ok(None);
    };
    let code = required(node, "formatCode")?;
    let linked = flag(node, "sourceLinked")?.unwrap_or(false);
    if code.is_empty() || linked && code == "General" {
        return Ok(None);
    }
    if eoc_model::format::NumberFormat::parse(code).is_err() {
        scope.note(node, true);
        return Ok(None);
    }
    Ok(Some(ChartNumberFormat {
        code: code.to_owned(),
        linked,
    }))
}

fn tick(node: Option<Node<'_, '_>>) -> Result<TickMark> {
    Ok(match node.and_then(|n| n.attribute("type")) {
        None if node.is_some() => TickMark::Cross,
        None | Some("none") => TickMark::None,
        Some("in") => TickMark::Inside,
        Some("out") => TickMark::Outside,
        Some("cross") => TickMark::Cross,
        _ => return Err(Error::InvalidXml),
    })
}

fn grid(scope: Scope<'_>, node: Option<Node<'_, '_>>) -> Result<Option<ChartLine>> {
    let Some(node) = node else {
        return Ok(None);
    };
    let mut fields = Children::new(scope, node);
    let shape = fields.shape()?;
    fields.end()?;
    Ok(Some(shape.line.unwrap_or_default()))
}

struct Data {
    values: Option<CellRange>,
    categories: Option<CellRange>,
    across: bool,
}

/// What the formulas of a part mean. Excel writes `_xlchart.v1.0` instead of a range.
#[derive(Clone, Copy)]
pub(crate) struct Names<'a> {
    pub sheets: &'a [(ObjectId, &'a str)],
    /// The workbook names with the text they stand for.
    pub defined: &'a BTreeMap<String, String>,
}

impl Names<'_> {
    pub fn range(&self, text: &str) -> Result<CellRange> {
        let text = text.trim();
        let text = self.defined.get(text).map_or(text, |range| range.as_str());
        parse_reference(text.trim_start_matches('='), self.sheets, false)
    }
}

struct Reader<'a, 'n> {
    scope: Scope<'n>,
    names: &'a Names<'a>,
    styles: Styles<'a>,
}

impl<'n> Reader<'_, 'n> {
    fn range(&self, node: Node<'_, '_>) -> Result<CellRange> {
        let range = self.names.range(&content(node));
        range.map_err(|_| self.scope.refuse(node))
    }

    fn data(&self, node: Node<'_, '_>) -> Result<Data> {
        let mut found = Data {
            values: None,
            categories: None,
            across: false,
        };
        let mut fields = Children::new(self.scope, node);
        while let Some(dimension) = fields.take("strDim").or_else(|| fields.take("numDim")) {
            let mut inner = Children::new(self.scope, dimension);
            let formula = inner.require("f")?;
            let range = self.range(formula)?;
            let across = match formula.attribute("dir") {
                None | Some("col") => false,
                Some("row") => true,
                Some(_) => return Err(Error::InvalidXml),
            };
            let slot = match required(dimension, "type")? {
                "cat" => &mut found.categories,
                // The names follow the direction of the values, whatever they say themselves.
                "val" | "size" => {
                    found.across = across;
                    &mut found.values
                }
                _ => return Err(self.scope.refuse(dimension)),
            };
            // The cells say the same as the stored points.
            inner.leave("nf", false);
            inner.leave("lvl", false);
            inner.end()?;
            if slot.replace(range).is_some() {
                return Err(self.scope.refuse(dimension));
            }
        }
        fields.end()?;
        Ok(found)
    }

    fn rich(&self, node: Node<'_, '_>) -> Result<(String, ChartText)> {
        let drawing = self.scope.class.drawing();
        let lines = || node.children().filter(|n| n.has_tag_name((drawing, "p")));
        let centered = |line: Node<'_, '_>| {
            let props = line.children().find(|n| n.has_tag_name((drawing, "pPr")));
            props.and_then(|n| n.attribute("algn")) == Some("ctr")
        };
        // Several lines are always drawn centered.
        if lines().count() > 1 && !lines().all(centered) {
            self.scope.note(node, true);
        }
        self.scope.rich(node, &mut None)
    }

    fn title(&self, node: Node<'_, '_>) -> Result<ExtendedTitle> {
        let docking = docking(node, LegendPosition::Top)?;
        let mut fields = Children::new(self.scope, node);
        let (mut text, mut cell, mut run) = (None, None, None);
        if let Some(node) = fields.take("tx") {
            let mut tx = Children::new(self.scope, node);
            if let Some(node) = tx.take("txData") {
                let cells;
                (text, cells) = self.linked(node)?;
                if cells.is_some_and(|range| (range.row_count, range.column_count) != (1, 1)) {
                    return Err(self.scope.refuse(node));
                }
                cell = cells.map(CellRange::start);
            } else {
                let (value, props) = self.rich(tx.require("rich")?)?;
                (text, run) = (Some(value), Some(props));
            }
            tx.end()?;
        }
        let shape = fields.shape()?;
        if let Some(node) = fields.take("txPr") {
            // Excel shows the runs in here instead of any other text, and nothing without them.
            let (value, mut props) = self.rich(node)?;
            if value.is_empty() {
                props = self.scope.stated_text(Some(node), end_of)?;
            }
            (text, cell, run) = (Some(value), None, Some(props));
        }
        fields.end()?;
        Ok(ExtendedTitle {
            text,
            cell,
            docking,
            shape,
            font: run.unwrap_or_default(),
        })
    }

    fn linked(&self, node: Node<'_, '_>) -> Result<(Option<String>, Option<CellRange>)> {
        let mut fields = Children::new(self.scope, node);
        let cells = fields.take("f").map(|n| self.range(n)).transpose()?;
        // A linked text follows its cells, not the stored copy.
        let text = fields.take("v").map(content).filter(|_| cells.is_none());
        fields.end()?;
        Ok((text, cells))
    }

    fn labels(&self, node: Node<'_, '_>) -> Result<ExtendedLabels> {
        let position = match node.attribute("pos") {
            None => None,
            Some("bestFit") => Some(LabelPosition::BestFit),
            Some("b") => Some(LabelPosition::Below),
            Some("ctr") => Some(LabelPosition::Center),
            Some("inBase") => Some(LabelPosition::InsideBase),
            Some("inEnd") => Some(LabelPosition::InsideEnd),
            Some("l") => Some(LabelPosition::Left),
            Some("outEnd") => Some(LabelPosition::OutsideEnd),
            Some("r") => Some(LabelPosition::Right),
            Some("t") => Some(LabelPosition::Above),
            _ => return Err(Error::InvalidXml),
        };
        let mut fields = Children::new(self.scope, node);
        let number_format = number_format(self.scope, fields.take("numFmt"))?;
        let shape = fields.shape()?;
        let text = fields.font()?;
        let mut shown = DataLabels::default();
        if let Some(node) = fields.take("visibility") {
            shown.series = flag(node, "seriesName")?.unwrap_or(false);
            shown.category = flag(node, "categoryName")?.unwrap_or(false);
            shown.value = flag(node, "value")?.unwrap_or(false);
        }
        let separator = fields.take("separator").map(content);
        fields.leave("dataLabel", true);
        fields.leave("dataLabelHidden", true);
        fields.end()?;
        Ok(ExtendedLabels {
            shown,
            look: Box::new(LabelLook {
                position,
                number_format,
                separator,
                legend_key: false,
                shape,
                text,
            }),
        })
    }

    fn binning(&self, node: Node<'_, '_>) -> Result<Binning> {
        let limit = |name| -> Result<Option<BinLimit>> {
            Ok(match node.attribute(name) {
                None => None,
                Some("auto") => Some(BinLimit::Automatic),
                Some(value) => Some(BinLimit::At(scalar(value)?)),
            })
        };
        let closed_left = match node.attribute("intervalClosed") {
            None | Some("r") => false,
            Some("l") => true,
            _ => return Err(Error::InvalidXml),
        };
        let (underflow, overflow) = (limit("underflow")?, limit("overflow")?);
        let mut fields = Children::new(self.scope, node);
        let rule = if let Some(node) = fields.take("binSize") {
            BinRule::Width(scalar(required(node, "val")?)?)
        } else if let Some(node) = fields.take("binCount") {
            BinRule::Count(parsed(required(node, "val")?)?)
        } else {
            BinRule::Automatic
        };
        fields.end()?;
        Ok(Binning {
            rule,
            closed_left,
            underflow,
            overflow,
        })
    }

    fn kind(&self, series: Node<'_, '_>, layout: Option<Node<'_, '_>>) -> Result<ExtendedKind> {
        let mut fields = layout.map(|node| Children::new(self.scope, node));
        let mut take = |tag: &str| fields.as_mut().and_then(|fields| fields.take(tag));
        let kind = match required(series, "layoutId")? {
            "waterfall" => {
                let connected = take("visibility")
                    .map(|node| flag(node, "connectorLines"))
                    .transpose()?
                    .flatten()
                    .unwrap_or(true);
                let mut totals = BTreeSet::new();
                if let Some(node) = take("subtotals") {
                    let mut list = Children::new(self.scope, node);
                    while let Some(index) = list.take("idx") {
                        totals.insert(parsed(required(index, "val")?)?);
                    }
                    list.end()?;
                }
                ExtendedKind::Waterfall { connected, totals }
            }
            "clusteredColumn" => {
                if let Some(node) = take("binning") {
                    ExtendedKind::Histogram(self.binning(node)?)
                } else {
                    take("aggregation").ok_or_else(|| self.scope.refuse(series))?;
                    ExtendedKind::Categories
                }
            }
            "boxWhisker" => {
                let shown = take("visibility");
                // Without an attribute Excel shows everything but the line.
                let shown = |name: &str| match shown {
                    Some(node) => Ok::<_, Error>(flag(node, name)?.unwrap_or(name != "meanLine")),
                    None => Ok(name != "meanLine"),
                };
                let method = take("statistics").and_then(|n| n.attribute("quartileMethod"));
                ExtendedKind::BoxWhisker(BoxParts {
                    mean_line: shown("meanLine")?,
                    mean_mark: shown("meanMarker")?,
                    inner_points: shown("nonoutliers")?,
                    outliers: shown("outliers")?,
                    quartiles: match method {
                        None | Some("exclusive") => Quartiles::Exclusive,
                        Some("inclusive") => Quartiles::Inclusive,
                        _ => return Err(Error::InvalidXml),
                    },
                })
            }
            "funnel" => ExtendedKind::Funnel,
            "sunburst" => ExtendedKind::Sunburst,
            "treemap" => {
                let labels = take("parentLabelLayout").and_then(|n| n.attribute("val"));
                ExtendedKind::Treemap(match labels {
                    None | Some("overlapping") => GroupLabels::Overlapping,
                    Some("banner") => GroupLabels::Banner,
                    Some("none") => GroupLabels::None,
                    _ => return Err(Error::InvalidXml),
                })
            }
            "paretoLine" => ExtendedKind::ParetoLine {
                owner: parsed(required(series, "ownerIdx")?)?,
            },
            _ => return Err(self.scope.refuse(series)),
        };
        if let Some(fields) = fields {
            fields.end()?;
        }
        Ok(kind)
    }

    fn series(&self, node: Node<'_, '_>, data: &BTreeMap<u32, Data>) -> Result<ExtendedSeries> {
        let mut fields = Children::new(self.scope, node);
        let (mut name, mut name_cells) = (None, None);
        if let Some(node) = fields.take("tx") {
            let mut tx = Children::new(self.scope, node);
            (name, name_cells) = self.linked(tx.require("txData")?)?;
            tx.end()?;
        }
        let shape = fields.shape()?;
        fields.leave("valueColors", true);
        fields.leave("valueColorPositions", true);
        let mut points = BTreeMap::new();
        while let Some(node) = fields.take("dataPt") {
            let mut point = Children::new(self.scope, node);
            points.insert(parsed(required(node, "idx")?)?, point.shape()?);
            point.end()?;
        }
        let labels = fields
            .take("dataLabels")
            .map(|n| self.labels(n))
            .transpose()?;
        let source = match fields.take("dataId") {
            Some(node) => {
                let id = parsed(required(node, "val")?)?;
                Some(data.get(&id).ok_or(Error::InvalidXml)?)
            }
            None => None,
        };
        let layout = fields.take("layoutPr");
        let kind = self.kind(node, layout)?;
        let mut axes = Vec::new();
        while let Some(node) = fields.take("axisId") {
            axes.push(parsed(required(node, "val")?)?);
        }
        fields.end()?;
        Ok(ExtendedSeries {
            kind,
            name: name.unwrap_or_default(),
            name_cells,
            across: source.is_some_and(|data| data.across),
            values: source.and_then(|data| data.values),
            categories: source.and_then(|data| data.categories),
            hidden: flag(node, "hidden")?.unwrap_or(false),
            axes,
            labels,
            shape,
            points,
        })
    }

    fn axis(&self, node: Node<'_, '_>) -> Result<ExtendedAxis> {
        let id = parsed(required(node, "id")?)?;
        let hidden = flag(node, "hidden")?.unwrap_or(false);
        let mut fields = Children::new(self.scope, node);
        let scale = if let Some(node) = fields.take("catScaling") {
            ExtendedScale::Category {
                gap: automatic(node, "gapWidth")?,
            }
        } else {
            let node = fields.require("valScaling")?;
            ExtendedScale::Value {
                minimum: automatic(node, "min")?,
                maximum: automatic(node, "max")?,
                major: automatic(node, "majorUnit")?,
                minor: automatic(node, "minorUnit")?,
            }
        };
        let title = fields.take("title").map(|n| self.title(n)).transpose()?;
        let mut percent = false;
        if let Some(node) = fields.take("units") {
            percent = node.attribute("unit") == Some("percentage");
            if !percent {
                self.scope.note(node, true);
            }
        }
        let major_grid = grid(self.scope, fields.take("majorGridlines"))?;
        let minor_grid = grid(self.scope, fields.take("minorGridlines"))?;
        let major_tick = tick(fields.take("majorTickMarks"))?;
        let minor_tick = tick(fields.take("minorTickMarks"))?;
        let labels = fields.take("tickLabels").is_some();
        let number_format = number_format(self.scope, fields.take("numFmt"))?;
        let shape = fields.shape()?;
        let font = fields.font()?;
        fields.end()?;
        Ok(ExtendedAxis {
            id,
            scale,
            hidden,
            title,
            percent,
            labels,
            number_format,
            look: Box::new(ExtendedAxisLook {
                major_grid,
                minor_grid,
                major_tick,
                minor_tick,
                shape,
                font,
            }),
        })
    }

    fn style(&self) -> Result<ExtendedStyle> {
        // The places belong to another part.
        let notes = Notes::default();
        let style = style::read(self.styles, self.scope.class, &notes)?;
        if notes.partial() {
            self.scope.styled();
        }
        Ok(style)
    }

    fn chart(&self, root: Node<'_, '_>) -> Result<ExtendedChart> {
        if !root.has_tag_name((CHARTEX, "chartSpace")) {
            return Err(Error::Unsupported);
        }
        let mut space = Children::new(self.scope, root);
        let mut sources = Children::new(self.scope, space.require("chartData")?);
        // An embedded workbook is only reached through its own relationship.
        if let Some(node) = sources.take("externalData") {
            return Err(self.scope.refuse(node));
        }
        let mut data = BTreeMap::new();
        while let Some(node) = sources.take("data") {
            let id: u32 = parsed(required(node, "id")?)?;
            if data.insert(id, self.data(node)?).is_some() {
                return Err(Error::InvalidXml);
            }
        }
        sources.end()?;
        let mut chart = Children::new(self.scope, space.require("chart")?);
        let title = match chart.take("title") {
            Some(node) => {
                let title = self.title(node)?;
                if title.docking.side != LegendPosition::Top {
                    self.scope.note(node, true);
                }
                Some(title)
            }
            None => None,
        };
        let mut area = Children::new(self.scope, chart.require("plotArea")?);
        let mut region = Children::new(self.scope, area.require("plotAreaRegion")?);
        let mut plot = ChartShape::default();
        if let Some(node) = region.take("plotSurface") {
            let mut surface = Children::new(self.scope, node);
            plot = surface.shape()?;
            surface.end()?;
        }
        let mut series = Vec::new();
        while let Some(node) = region.take("series") {
            series.push(self.series(node, &data)?);
        }
        region.end()?;
        let mut axes = Vec::new();
        while let Some(node) = area.take("axis") {
            axes.push(self.axis(node)?);
        }
        area.leave("spPr", true);
        area.end()?;
        let legend = match chart.take("legend") {
            Some(node) => {
                let docking = docking(node, LegendPosition::Right)?;
                let mut fields = Children::new(self.scope, node);
                let (shape, font) = (fields.shape()?, fields.font()?);
                fields.end()?;
                Some(ExtendedLegend {
                    docking,
                    shape,
                    font,
                })
            }
            None => None,
        };
        chart.end()?;
        let (area, font) = (space.shape()?, space.font()?);
        space.leave("clrMapOvr", true);
        space.leave("fmtOvrs", true);
        space.leave("printSettings", false);
        space.end()?;
        let result = ExtendedChart {
            title,
            series,
            axes,
            legend,
            look: Box::new(ExtendedLook {
                area,
                plot,
                font,
                style: self.style()?,
            }),
        };
        result.validate().map_err(|_| Error::Unsupported)?;
        Ok(result)
    }
}

pub(crate) fn read_extended(
    xml: &str,
    class: Conformance,
    names: &Names<'_>,
    styles: Styles<'_>,
    notes: &Notes,
) -> Result<ExtendedChart> {
    let doc = parse(xml)?;
    let reader = Reader {
        scope: Scope::new(class, notes),
        names,
        styles,
    };
    let root = doc.root_element();
    reader
        .chart(root)
        .inspect_err(|_| notes.refuse(root.range()))
}
