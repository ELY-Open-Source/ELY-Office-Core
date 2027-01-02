//! Edited settings of chartex parts. Everything that did not change stays as it is.
use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    BinLimit, BinRule, Binning, CellRange, ChartShape, ChartText, DockAlign, Docking, ExtendedAxis,
    ExtendedChart, ExtendedKind, ExtendedLabels, ExtendedLegend, ExtendedScale, ExtendedSeries,
    ExtendedTitle, GroupLabels, LegendPosition, ModelError, Quartiles, Scalar, TickMark,
};
use roxmltree::Node;

use super::super::read::{CHARTEX, Names, Notes, Styles, read_extended};
use super::{Xml, place, reference};
use crate::opc::picture::set_attribute;
use crate::xml::{self, Edits, escape};
use crate::{Conformance, Error, Result};

const SPACE: [&str; 8] = [
    "chartData",
    "chart",
    "spPr",
    "txPr",
    "clrMapOvr",
    "fmtOvrs",
    "printSettings",
    "extLst",
];
const CHART: [&str; 4] = ["title", "plotArea", "legend", "extLst"];
const REGION: [&str; 3] = ["plotSurface", "series", "extLst"];
const AREA: [&str; 4] = ["plotAreaRegion", "axis", "spPr", "extLst"];
const SERIES: [&str; 10] = [
    "tx",
    "spPr",
    "valueColors",
    "valueColorPositions",
    "dataPt",
    "dataLabels",
    "dataId",
    "layoutPr",
    "axisId",
    "extLst",
];

/// The text that a linked name or title shows, or an error while it waits for a calculation.
pub(crate) type Shown<'a> =
    &'a dyn Fn(CellRange) -> std::result::Result<Option<String>, ModelError>;

fn children<'a, 'i>(parent: Node<'a, 'i>, tag: &str) -> impl Iterator<Item = Node<'a, 'i>> {
    let tag = tag.to_owned();
    parent
        .children()
        .filter(move |n| n.has_tag_name((CHARTEX, tag.as_str())))
}

fn only<'a, 'i>(parent: Node<'a, 'i>, tag: &str) -> Result<Node<'a, 'i>> {
    children(parent, tag).next().ok_or(Error::Unrepresentable)
}

fn docking(docking: Docking) -> Result<String> {
    let side = match docking.side {
        LegendPosition::Left => "l",
        LegendPosition::Right => "r",
        LegendPosition::Top => "t",
        LegendPosition::Bottom => "b",
        LegendPosition::TopRight => return Err(Error::Unrepresentable),
    };
    let align = match docking.align {
        DockAlign::Near => "min",
        DockAlign::Center => "ctr",
        DockAlign::Far => "max",
    };
    let overlay = u8::from(docking.overlay);
    Ok(format!(
        r#"pos="{side}" align="{align}" overlay="{overlay}""#
    ))
}

fn tick(mark: TickMark) -> &'static str {
    match mark {
        TickMark::None => "none",
        TickMark::Inside => "in",
        TickMark::Outside => "out",
        TickMark::Cross => "cross",
    }
}

struct Writer<'a> {
    class: Conformance,
    names: &'a Names<'a>,
    shown: Shown<'a>,
    /// Points that the part stores no longer agree with the cells.
    stale: bool,
}

impl Writer<'_> {
    /// One element with its own namespaces. None when there is nothing to say.
    fn piece(&self, fill: impl FnOnce(&mut Xml) -> Result<()>) -> Result<Option<String>> {
        let mut xml = Xml {
            out: String::new(),
            strict: self.class == Conformance::Strict,
            language: None,
        };
        fill(&mut xml)?;
        let Some(end) = xml.out.find([' ', '>', '/']) else {
            return Ok(None);
        };
        let spaces = format!(r#" xmlns:c="{CHARTEX}" xmlns:a="{}""#, self.class.drawing());
        xml.out.insert_str(end, &spaces);
        Ok(Some(xml.out))
    }

    fn formula(&self, range: CellRange) -> Result<String> {
        escape(&reference(range, self.names.sheets, false)?)
    }

    fn linked(&self, xml: &mut Xml, text: Option<&str>, cells: Option<CellRange>) -> Result<()> {
        xml.add("<c:tx><c:txData>")?;
        let mut current = None;
        if let Some(cells) = cells {
            xml.add(&format!("<c:f>{}</c:f>", self.formula(cells)?))?;
            current = (self.shown)(cells).ok().flatten();
        }
        if let Some(text) = current.as_deref().or(text) {
            xml.add(&format!("<c:v>{}</c:v>", escape(text)?))?;
        }
        xml.add("</c:txData></c:tx>")
    }

    /// Whether the `tx` child still names the cells and holds their present text.
    fn current(&self, parent: Option<Node<'_, '_>>, cells: CellRange) -> bool {
        let text = |tag: &str| {
            let tx = children(parent?, "tx").next()?;
            let data = children(tx, "txData").next()?;
            children(data, tag).next()?.text()
        };
        let bound = text("f").and_then(|text| self.names.range(text).ok());
        bound == Some(cells)
            && (self.shown)(cells).map_or(true, |shown| shown.as_deref() == text("v"))
    }

    fn title(&self, xml: &mut Xml, title: &ExtendedTitle) -> Result<()> {
        xml.add(&format!("<c:title {}>", docking(title.docking)?))?;
        match (&title.text, title.cell) {
            (_, Some(_)) => self.linked(xml, None, title.cell.map(CellRange::from))?,
            (Some(text), None) => {
                xml.add("<c:tx>")?;
                xml.centered(text, &title.font)?;
                xml.add("</c:tx>")?;
            }
            (None, None) => {}
        }
        xml.shape(&title.shape)?;
        xml.add("</c:title>")
    }

    fn legend(&self, xml: &mut Xml, legend: &ExtendedLegend, kept: &str) -> Result<()> {
        xml.add(&format!("<c:legend {}>", docking(legend.docking)?))?;
        xml.shape(&legend.shape)?;
        xml.end_text(&legend.font)?;
        xml.add(kept)?;
        xml.add("</c:legend>")
    }

    fn labels(&self, xml: &mut Xml, labels: &ExtendedLabels, kept: &str) -> Result<()> {
        let look = &labels.look;
        let position = look
            .position
            .map_or(String::new(), |at| format!(r#" pos="{}""#, place(at)));
        xml.add(&format!("<c:dataLabels{position}>"))?;
        xml.number_format(look.number_format.as_ref())?;
        xml.shape(&look.shape)?;
        xml.end_text(&look.text)?;
        let shown = labels.shown;
        let [series, category, value] = [shown.series, shown.category, shown.value].map(u8::from);
        xml.add(&format!(
            r#"<c:visibility seriesName="{series}" categoryName="{category}" value="{value}"/>"#
        ))?;
        if let Some(text) = &look.separator {
            xml.add(&format!("<c:separator>{}</c:separator>", escape(text)?))?;
        }
        xml.add(kept)?;
        xml.add("</c:dataLabels>")
    }

    fn binning(&self, xml: &mut Xml, how: &Binning) -> Result<()> {
        let mut attrs = format!(
            r#" intervalClosed="{}""#,
            if how.closed_left { "l" } else { "r" }
        );
        for (name, limit) in [("underflow", how.underflow), ("overflow", how.overflow)] {
            match limit {
                Some(BinLimit::Automatic) => attrs.push_str(&format!(r#" {name}="auto""#)),
                Some(BinLimit::At(n)) => attrs.push_str(&format!(r#" {name}="{}""#, n.get())),
                None => {}
            }
        }
        xml.add(&format!("<c:binning{attrs}>"))?;
        match how.rule {
            BinRule::Automatic => {}
            BinRule::Width(n) => xml.value("binSize", n.get())?,
            BinRule::Count(n) => xml.value("binCount", n)?,
        }
        xml.add("</c:binning>")
    }

    fn layout(&self, xml: &mut Xml, kind: &ExtendedKind) -> Result<()> {
        if matches!(
            kind,
            ExtendedKind::ParetoLine { .. } | ExtendedKind::Funnel | ExtendedKind::Sunburst
        ) {
            return Ok(());
        }
        xml.add("<c:layoutPr>")?;
        match kind {
            ExtendedKind::Waterfall { connected, totals } => {
                let lines = u8::from(*connected);
                xml.add(&format!(r#"<c:visibility connectorLines="{lines}"/>"#))?;
                xml.add("<c:subtotals>")?;
                for index in totals {
                    xml.value("idx", index)?;
                }
                xml.add("</c:subtotals>")?;
            }
            ExtendedKind::Histogram(how) => self.binning(xml, how)?,
            ExtendedKind::Categories => xml.add("<c:aggregation/>")?,
            ExtendedKind::BoxWhisker(parts) => {
                let [line, mark, inner, far] = [
                    parts.mean_line,
                    parts.mean_mark,
                    parts.inner_points,
                    parts.outliers,
                ]
                .map(u8::from);
                xml.add(&format!(
                    r#"<c:visibility meanLine="{line}" meanMarker="{mark}" nonoutliers="{inner}" outliers="{far}"/>"#
                ))?;
                let method = match parts.quartiles {
                    Quartiles::Exclusive => "exclusive",
                    Quartiles::Inclusive => "inclusive",
                };
                xml.add(&format!(r#"<c:statistics quartileMethod="{method}"/>"#))?;
            }
            ExtendedKind::Treemap(labels) => xml.value(
                "parentLabelLayout",
                match labels {
                    GroupLabels::None => "none",
                    GroupLabels::Banner => "banner",
                    GroupLabels::Overlapping => "overlapping",
                },
            )?,
            ExtendedKind::ParetoLine { .. } | ExtendedKind::Funnel | ExtendedKind::Sunburst => {}
        }
        xml.add("</c:layoutPr>")
    }

    fn series(&self, xml: &mut Xml, series: &ExtendedSeries, data: usize) -> Result<()> {
        let (layout, owner) = match &series.kind {
            ExtendedKind::Waterfall { .. } => ("waterfall", String::new()),
            ExtendedKind::Histogram(_) | ExtendedKind::Categories => {
                ("clusteredColumn", String::new())
            }
            ExtendedKind::BoxWhisker(_) => ("boxWhisker", String::new()),
            ExtendedKind::Funnel => ("funnel", String::new()),
            ExtendedKind::Treemap(_) => ("treemap", String::new()),
            ExtendedKind::Sunburst => ("sunburst", String::new()),
            ExtendedKind::ParetoLine { owner } => ("paretoLine", format!(r#" ownerIdx="{owner}""#)),
        };
        let hidden = if series.hidden { r#" hidden="1""# } else { "" };
        xml.add(&format!(r#"<c:series layoutId="{layout}"{hidden}{owner}>"#))?;
        if series.name_cells.is_some() || !series.name.is_empty() {
            self.linked(xml, Some(&series.name), series.name_cells)?;
        }
        xml.shape(&series.shape)?;
        for (index, shape) in &series.points {
            self.point(xml, *index, shape)?;
        }
        if let Some(labels) = &series.labels {
            self.labels(xml, labels, "")?;
        }
        if series.values.is_some() {
            xml.value("dataId", data)?;
        }
        self.layout(xml, &series.kind)?;
        for axis in &series.axes {
            xml.value("axisId", axis)?;
        }
        xml.add("</c:series>")
    }

    fn point(&self, xml: &mut Xml, index: u32, shape: &ChartShape) -> Result<()> {
        xml.add(&format!(r#"<c:dataPt idx="{index}">"#))?;
        xml.shape(shape)?;
        xml.add("</c:dataPt>")
    }

    fn data(&self, xml: &mut Xml, series: &ExtendedSeries, id: &str) -> Result<()> {
        xml.add(&format!(r#"<c:data id="{}">"#, escape(id)?))?;
        let dimensions = [
            ("strDim", "cat", series.categories),
            (
                "numDim",
                if series.kind.nested() { "size" } else { "val" },
                series.values,
            ),
        ];
        let direction = if series.across { r#" dir="row""# } else { "" };
        for (tag, kind, range) in dimensions {
            if let Some(range) = range {
                xml.add(&format!(
                    r#"<c:{tag} type="{kind}"><c:f{direction}>{}</c:f></c:{tag}>"#,
                    self.formula(range)?
                ))?;
            }
        }
        xml.add("</c:data>")
    }

    fn axis(&self, xml: &mut Xml, axis: &ExtendedAxis, kept: &str) -> Result<()> {
        let hidden = if axis.hidden { r#" hidden="1""# } else { "" };
        xml.add(&format!(r#"<c:axis id="{}"{hidden}>"#, axis.id))?;
        let number = |name: &str, value: Option<Scalar>| {
            value.map_or(String::new(), |n| format!(r#" {name}="{}""#, n.get()))
        };
        match axis.scale {
            ExtendedScale::Category { gap } => {
                xml.add(&format!("<c:catScaling{}/>", number("gapWidth", gap)))?;
            }
            ExtendedScale::Value {
                minimum,
                maximum,
                major,
                minor,
            } => xml.add(&format!(
                "<c:valScaling{}{}{}{}/>",
                number("max", maximum),
                number("min", minimum),
                number("majorUnit", major),
                number("minorUnit", minor)
            ))?,
        }
        if let Some(title) = &axis.title {
            self.title(xml, title)?;
        }
        if axis.percent {
            xml.add(r#"<c:units unit="percentage"/>"#)?;
        }
        let look = &axis.look;
        for (tag, line) in [
            ("majorGridlines", &look.major_grid),
            ("minorGridlines", &look.minor_grid),
        ] {
            if let Some(line) = line {
                xml.add(&format!("<c:{tag}>"))?;
                xml.line_only(Some(line).filter(|line| **line != Default::default()))?;
                xml.add(&format!("</c:{tag}>"))?;
            }
        }
        for (tag, mark) in [
            ("majorTickMarks", look.major_tick),
            ("minorTickMarks", look.minor_tick),
        ] {
            if mark != TickMark::None {
                xml.add(&format!(r#"<c:{tag} type="{}"/>"#, tick(mark)))?;
            }
        }
        if axis.labels {
            xml.add("<c:tickLabels/>")?;
        }
        xml.number_format(axis.number_format.as_ref())?;
        xml.shape(&look.shape)?;
        xml.end_text(&look.font)?;
        xml.add(kept)?;
        xml.add("</c:axis>")
    }
}

/// The edits of one part, which never touch markup that the reader could not understand.
struct Patch {
    edits: Edits,
    unread: Vec<Range<usize>>,
}

impl Patch {
    fn replace(&mut self, node: Node<'_, '_>, kept: &[Node<'_, '_>], new: String) -> Result<()> {
        let range = node.range();
        let inside = |outer: &Range<usize>, inner: &Range<usize>| {
            outer.start <= inner.start && inner.end <= outer.end
        };
        let lost = self.unread.iter().any(|unread| {
            inside(&range, unread) && !kept.iter().any(|kept| inside(&kept.range(), unread))
        });
        if lost {
            return Err(Error::Unrepresentable);
        }
        self.edits.replace(range, new);
        Ok(())
    }

    /// Puts a new form of one child in the place that the schema gives it.
    fn set(
        &mut self,
        parent: Node<'_, '_>,
        order: &[&str],
        tag: &str,
        kept: &[Node<'_, '_>],
        new: Option<String>,
    ) -> Result<()> {
        match (children(parent, tag).next(), new) {
            (Some(node), new) => self.replace(node, kept, new.unwrap_or_default()),
            (None, Some(new)) => self.insert(parent, order, tag, new),
            (None, None) => Ok(()),
        }
    }

    fn insert(
        &mut self,
        parent: Node<'_, '_>,
        order: &[&str],
        tag: &str,
        new: String,
    ) -> Result<()> {
        let rank = |tag: &str| order.iter().position(|name| *name == tag);
        let own = rank(tag).ok_or(Error::Unrepresentable)?;
        let next = parent
            .children()
            .filter(Node::is_element)
            .find(|n| rank(n.tag_name().name()).is_none_or(|rank| rank > own));
        match next {
            Some(node) => {
                let start = node.range().start;
                self.edits.replace(start..start, new);
                Ok(())
            }
            None => self.edits.append(parent, new),
        }
    }
}

/// Children that the model does not hold, with their own text.
fn kept<'a, 'i>(node: Option<Node<'a, 'i>>, tags: &[&str]) -> (Vec<Node<'a, 'i>>, String) {
    let nodes: Vec<_> = node
        .into_iter()
        .flat_map(|node| node.children())
        .filter(|n| n.is_element() && tags.contains(&n.tag_name().name()))
        .collect();
    let text = nodes
        .iter()
        .map(|n| &n.document().input_text()[n.range()])
        .collect();
    (nodes, text)
}

fn same_form(before: &ExtendedChart, after: &ExtendedChart) -> bool {
    let form = |series: &ExtendedSeries| {
        let owner = match series.kind {
            ExtendedKind::ParetoLine { owner } => Some(owner),
            _ => None,
        };
        (
            std::mem::discriminant(&series.kind),
            owner,
            series.axes.clone(),
        )
    };
    before
        .series
        .iter()
        .map(form)
        .eq(after.series.iter().map(form))
        && (before.axes.iter().map(|a| a.id)).eq(after.axes.iter().map(|a| a.id))
}

fn shape_and_font(
    writer: &Writer<'_>,
    patch: &mut Patch,
    space: Node<'_, '_>,
    old: (&ChartShape, &ChartText),
    new: (&ChartShape, &ChartText),
) -> Result<()> {
    if old.0 != new.0 {
        let piece = writer.piece(|xml| xml.shape(new.0))?;
        patch.set(space, &SPACE, "spPr", &[], piece)?;
    }
    if old.1 != new.1 {
        let piece = writer.piece(|xml| xml.end_text(new.1))?;
        patch.set(space, &SPACE, "txPr", &[], piece)?;
    }
    Ok(())
}

impl Writer<'_> {
    /// Ranges, the shown name and dropped points of one chart whose series stay the same ones.
    fn sources(
        &self,
        patch: &mut Patch,
        data: Node<'_, '_>,
        region: Node<'_, '_>,
        after: &ExtendedChart,
    ) -> Result<()> {
        let mut used = BTreeMap::new();
        for (node, series) in children(region, "series").zip(&after.series) {
            if let Some(id) = children(node, "dataId").next() {
                used.entry(id.attribute("val").unwrap_or_default())
                    .or_insert(series);
            }
        }
        for node in children(data, "data") {
            let id = node.attribute("id").ok_or(Error::InvalidXml)?;
            let Some(series) = used.get(id) else {
                continue;
            };
            let found: Vec<_> = node
                .children()
                .filter(|n| n.is_element() && n.tag_name().name() != "extLst")
                .collect();
            let wanted = |node: &Node<'_, '_>| match node.attribute("type") {
                Some("cat") => series.categories,
                _ => series.values,
            };
            let count = [series.categories, series.values].iter().flatten().count();
            if found.len() != count || !found.iter().all(|n| wanted(n).is_some()) {
                let piece = self.piece(|xml| self.data(xml, series, id))?;
                patch.replace(node, &[], piece.unwrap_or_default())?;
                continue;
            }
            for dimension in &found {
                let range = wanted(dimension).ok_or(Error::Unrepresentable)?;
                let formula = only(*dimension, "f")?;
                if self.names.range(formula.text().unwrap_or_default()).ok() != Some(range) {
                    patch.edits.set_inner(formula, self.formula(range)?)?;
                }
                // The application fills them again from the cells.
                for points in children(*dimension, "lvl").filter(|_| self.stale) {
                    patch.edits.replace(points.range(), String::new());
                }
            }
        }
        Ok(())
    }

    fn series_settings(
        &self,
        patch: &mut Patch,
        node: Node<'_, '_>,
        [old, new]: [&ExtendedSeries; 2],
    ) -> Result<()> {
        let named = match new.name_cells {
            Some(cells) => !self.current(Some(node), cells),
            None => (&old.name, old.name_cells) != (&new.name, None),
        };
        if named {
            let piece = self.piece(|xml| match (new.name_cells, new.name.is_empty()) {
                (None, true) => Ok(()),
                (cells, _) => self.linked(xml, Some(&new.name), cells),
            })?;
            patch.set(node, &SERIES, "tx", &[], piece)?;
        }
        if old.shape != new.shape {
            let piece = self.piece(|xml| xml.shape(&new.shape))?;
            patch.set(node, &SERIES, "spPr", &[], piece)?;
        }
        if old.points != new.points {
            let mut stored = BTreeMap::new();
            for point in children(node, "dataPt") {
                let index = point.attribute("idx").and_then(|n| n.trim().parse().ok());
                stored.insert(index.ok_or(Error::InvalidXml)?, point);
            }
            for (index, point) in &stored {
                if !new.points.contains_key(index) {
                    patch.replace(*point, &[], String::new())?;
                }
            }
            let mut added = String::new();
            for (index, shape) in &new.points {
                if old.points.get(index) == Some(shape) {
                    continue;
                }
                let piece = self.piece(|xml| self.point(xml, *index, shape))?;
                match stored.get(index) {
                    Some(point) => patch.replace(*point, &[], piece.unwrap_or_default())?,
                    None => added.extend(piece),
                }
            }
            if !added.is_empty() {
                patch.insert(node, &SERIES, "dataPt", added)?;
            }
        }
        if old.labels != new.labels {
            let source = children(node, "dataLabels").next();
            let (kept, text) = kept(source, &["dataLabel", "dataLabelHidden", "extLst"]);
            let piece = match &new.labels {
                Some(labels) => self.piece(|xml| self.labels(xml, labels, &text))?,
                None => None,
            };
            patch.set(node, &SERIES, "dataLabels", &kept, piece)?;
        }
        if old.kind != new.kind {
            let piece = self.piece(|xml| self.layout(xml, &new.kind))?;
            patch.set(node, &SERIES, "layoutPr", &[], piece)?;
        }
        if old.hidden != new.hidden {
            let hidden = if new.hidden { "1" } else { "0" };
            set_attribute(node, "hidden", hidden, &mut patch.edits)?;
        }
        Ok(())
    }
}

/// Carries the edits of a chart into its part. `was` and `now` say what its formulas mean.
pub(crate) fn patch_extended(
    source: &str,
    class: Conformance,
    (before, was): (&ExtendedChart, &Names<'_>),
    (after, now): (&ExtendedChart, &Names<'_>),
    styles: Styles<'_>,
    shown: Shown<'_>,
    stale: bool,
) -> Result<String> {
    let notes = Notes::default();
    let known =
        read_extended(source, class, was, styles, &notes).map_err(|_| Error::Unrepresentable)?;
    if known != *before {
        return Err(Error::Unrepresentable);
    }
    let doc = xml::parse(source)?;
    let space = doc.root_element();
    let chart = only(space, "chart")?;
    let area = only(chart, "plotArea")?;
    let region = only(area, "plotAreaRegion")?;
    let data = only(space, "chartData")?;
    let writer = Writer {
        class,
        names: now,
        shown,
        stale,
    };
    let mut patch = Patch {
        edits: Edits::default(),
        unread: notes.visible(),
    };
    let stored = children(chart, "title").next();
    let linked = after.title.as_ref().and_then(|title| title.cell);
    if before.title != after.title
        || linked.is_some_and(|cell| !writer.current(stored, cell.into()))
    {
        let piece = match &after.title {
            Some(title) => writer.piece(|xml| writer.title(xml, title))?,
            None => None,
        };
        patch.set(chart, &CHART, "title", &[], piece)?;
    }
    if before.legend != after.legend {
        let (kept, text) = kept(children(chart, "legend").next(), &["extLst"]);
        let piece = match &after.legend {
            Some(legend) => writer.piece(|xml| writer.legend(xml, legend, &text))?,
            None => None,
        };
        patch.set(chart, &CHART, "legend", &kept, piece)?;
    }
    if before.look.plot != after.look.plot {
        let piece = writer.piece(|xml| {
            xml.add("<c:plotSurface>")?;
            xml.shape(&after.look.plot)?;
            xml.add("</c:plotSurface>")
        })?;
        patch.set(region, &REGION, "plotSurface", &[], piece)?;
    }
    shape_and_font(
        &writer,
        &mut patch,
        space,
        (&before.look.area, &before.look.font),
        (&after.look.area, &after.look.font),
    )?;
    if same_form(before, after) {
        writer.sources(&mut patch, data, region, after)?;
        let pairs = before.series.iter().zip(&after.series);
        for (node, (old, new)) in children(region, "series").zip(pairs) {
            writer.series_settings(&mut patch, node, [old, new])?;
        }
        let pairs = before.axes.iter().zip(&after.axes);
        for (node, (old, new)) in children(area, "axis").zip(pairs) {
            if old != new {
                let (kept, text) = kept(Some(node), &["extLst"]);
                let piece = writer.piece(|xml| writer.axis(xml, new, &text))?;
                patch.replace(node, &kept, piece.unwrap_or_default())?;
            }
        }
    } else {
        // Series that become others take their cells and axes with them.
        for (parent, tag) in [(data, "data"), (region, "series"), (area, "axis")] {
            for node in children(parent, tag) {
                patch.replace(node, &[], String::new())?;
            }
        }
        let mut pieces = [const { String::new() }; 3];
        for (index, series) in after.series.iter().enumerate() {
            if series.values.is_some() {
                let id = index.to_string();
                pieces[0].extend(writer.piece(|xml| writer.data(xml, series, &id))?);
            }
            pieces[1].extend(writer.piece(|xml| writer.series(xml, series, index))?);
        }
        for axis in &after.axes {
            pieces[2].extend(writer.piece(|xml| writer.axis(xml, axis, ""))?);
        }
        let [sources, series, axes] = pieces;
        patch.edits.append(data, sources)?;
        patch.insert(region, &REGION, "series", series)?;
        patch.insert(area, &AREA, "axis", axes)?;
    }
    let updated = patch.edits.apply(source)?;
    let written = read_extended(&updated, class, now, styles, &Notes::default());
    if written.map_err(|_| Error::Unrepresentable)? != *after {
        return Err(Error::Unrepresentable);
    }
    Ok(updated)
}
