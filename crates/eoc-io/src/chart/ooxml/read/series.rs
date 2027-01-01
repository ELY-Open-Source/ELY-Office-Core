use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    CellAddress, CellRange, ChartKind, ChartMarker, DataLabels, LabelLook, LabelPosition,
    MarkerSymbol, PointLabel, PointLook, Series, Trendline,
};
use roxmltree::Node;

use super::Reader;
use super::fields::{Fields, Scope, content};
use crate::chart::parse_reference;
use crate::sheet::decode_name;
use crate::{Error, Result};

#[derive(Clone, Copy, Default)]
struct Shown {
    value: Option<bool>,
    category: Option<bool>,
    series: Option<bool>,
    percent: Option<bool>,
}

impl Shown {
    fn hidden() -> Self {
        let off = Some(false);
        Self {
            value: off,
            category: off,
            series: off,
            percent: off,
        }
    }

    fn within(self, outer: Self) -> Self {
        Self {
            value: self.value.or(outer.value),
            category: self.category.or(outer.category),
            series: self.series.or(outer.series),
            percent: self.percent.or(outer.percent),
        }
    }

    // Only a pie has parts of a whole.
    fn resolve(self, round: bool) -> DataLabels {
        DataLabels {
            value: self.value.unwrap_or(false),
            category: self.category.unwrap_or(false),
            series: self.series.unwrap_or(false),
            percent: round && self.percent.unwrap_or(false),
        }
    }
}

struct Single {
    index: u32,
    deleted: bool,
    shown: Shown,
    look: LabelLook,
    text: Option<String>,
}

#[derive(Default)]
struct Labels {
    shown: Shown,
    look: Option<LabelLook>,
    points: Vec<Single>,
}

fn shared(fields: &mut Fields<'_, '_, '_>) -> Result<(Shown, LabelLook)> {
    let scope = fields.scope;
    let number_format = scope.number_format(fields)?;
    let shape = scope.shape(fields.take("spPr"))?;
    let text = scope.default_text(fields.take("txPr"))?;
    let position = fields
        .take("dLblPos")
        .map(|node| {
            Ok::<_, Error>(match scope.val(node, None)? {
                "bestFit" => LabelPosition::BestFit,
                "ctr" => LabelPosition::Center,
                "inBase" => LabelPosition::InsideBase,
                "inEnd" => LabelPosition::InsideEnd,
                "outEnd" => LabelPosition::OutsideEnd,
                "l" => LabelPosition::Left,
                "r" => LabelPosition::Right,
                "t" => LabelPosition::Above,
                "b" => LabelPosition::Below,
                _ => return Err(Error::InvalidXml),
            })
        })
        .transpose()?;
    let legend_key = fields.flag("showLegendKey")?.unwrap_or(false);
    let shown = Shown {
        value: fields.flag("showVal")?,
        category: fields.flag("showCatName")?,
        series: fields.flag("showSerName")?,
        percent: fields.flag("showPercent")?,
    };
    fields.leave("showBubbleSize", false);
    let separator = fields.take("separator").map(content);
    Ok((
        shown,
        LabelLook {
            position,
            number_format,
            separator,
            legend_key,
            shape,
            text,
        },
    ))
}

fn single(scope: Scope<'_>, node: Node<'_, '_>) -> Result<Single> {
    let mut fields = scope.chart(node)?;
    let index = fields.number("idx")?;
    if fields.flag("delete")?.unwrap_or(false) {
        fields.extensions();
        fields.end()?;
        return Ok(Single {
            index,
            deleted: true,
            shown: Shown::hidden(),
            look: LabelLook::default(),
            text: None,
        });
    }
    fields.layout();
    let mut text = None;
    let mut typed = None;
    if let Some(node) = fields.take("tx") {
        let mut tx = scope.chart(node)?;
        if let Some(rich) = tx.take("rich") {
            let (value, look) = scope.rich(rich, &mut None)?;
            text = Some(value);
            typed = Some(look);
        } else {
            let link = tx.require("strRef")?;
            scope.note(link, true);
        }
        tx.end()?;
    }
    let (shown, mut look) = shared(&mut fields)?;
    if let Some(typed) = typed {
        look.text = typed.within(&look.text);
    }
    fields.extensions();
    fields.end()?;
    Ok(Single {
        index,
        deleted: false,
        shown,
        look,
        text,
    })
}

fn labels(parent: &mut Fields<'_, '_, '_>) -> Result<Option<Labels>> {
    let scope = parent.scope;
    let Some(node) = parent.take("dLbls") else {
        return Ok(None);
    };
    let mut fields = scope.chart(node)?;
    let mut result = Labels::default();
    while let Some(node) = fields.take("dLbl") {
        result.points.push(single(scope, node)?);
    }
    if let Some(delete) = fields.flag("delete")? {
        fields.extensions();
        fields.end()?;
        if delete {
            result.shown = Shown::hidden();
        }
        return Ok(Some(result));
    }
    let (shown, look) = shared(&mut fields)?;
    result.shown = shown;
    result.look = Some(look);
    // Lines appear only next to labels that were moved by hand.
    fields.leave("showLeaderLines", false);
    fields.leave("leaderLines", false);
    fields.extensions();
    fields.end()?;
    Ok(Some(result))
}

fn marker(scope: Scope<'_>, node: Node<'_, '_>) -> Result<ChartMarker> {
    let mut fields = scope.chart(node)?;
    let symbol = match fields.take("symbol") {
        Some(node) => match scope.val(node, None)? {
            "auto" => None,
            "none" => Some(MarkerSymbol::None),
            "circle" => Some(MarkerSymbol::Circle),
            "square" => Some(MarkerSymbol::Square),
            "diamond" => Some(MarkerSymbol::Diamond),
            "triangle" => Some(MarkerSymbol::Triangle),
            "x" => Some(MarkerSymbol::Cross),
            "plus" => Some(MarkerSymbol::Plus),
            "star" => Some(MarkerSymbol::Star),
            "dash" => Some(MarkerSymbol::Dash),
            "dot" => Some(MarkerSymbol::Dot),
            "picture" => {
                scope.note(node, true);
                None
            }
            _ => return Err(Error::InvalidXml),
        },
        None => None,
    };
    let size = fields.optional_number("size")?;
    let shape = scope.shape(fields.take("spPr"))?;
    fields.extensions();
    fields.end()?;
    Ok(ChartMarker {
        symbol,
        size,
        shape,
    })
}

fn point(scope: Scope<'_>, node: Node<'_, '_>) -> Result<(u32, PointLook)> {
    let mut fields = scope.chart(node)?;
    let index = fields.number("idx")?;
    let mut look = PointLook::default();
    fields.leave("invertIfNegative", false);
    if let Some(node) = fields.take("marker") {
        look.marker = marker(scope, node)?;
    }
    fields.leave("bubble3D", false);
    look.explosion = fields.optional_number("explosion")?;
    look.shape = scope.shape(fields.take("spPr"))?;
    fields.leave("pictureOptions", true);
    fields.extensions();
    fields.end()?;
    Ok((index, look))
}

fn trendline(scope: Scope<'_>, node: Node<'_, '_>, series: &mut Series) -> Result<()> {
    let mut fields = scope.chart(node)?;
    series.look.trend_name = fields
        .take("name")
        .map(|n| decode_name(&content(n)))
        .transpose()?;
    series.look.trend_line = scope.shape(fields.take("spPr"))?.line;
    let kind = scope.val(fields.require("trendlineType")?, Some("linear"))?;
    let order = fields.optional_number("order")?.unwrap_or(2);
    let period = fields.optional_number("period")?.unwrap_or(2);
    series.trendline = Some(match kind {
        "linear" => Trendline::Linear,
        "exp" => Trendline::Exponential,
        "log" => Trendline::Logarithmic,
        "power" => Trendline::Power,
        "poly" => Trendline::Polynomial(order),
        "movingAvg" => Trendline::MovingAverage(period),
        _ => return Err(scope.refuse(node)),
    });
    for tag in ["forward", "backward"] {
        if let Some(node) = fields.take(tag) {
            scope.note(node, scope.val(node, None)?.parse() != Ok(0.));
        }
    }
    for tag in ["dispRSqr", "dispEq"] {
        if let Some(node) = fields.take(tag) {
            scope.note(node, scope.val(node, Some("1"))? != "0");
        }
    }
    fields.leave("trendlineLbl", false);
    fields.extensions();
    fields.end()
}

// Only the cached series name enters the model. Rows hidden in the source may be left out.
fn cache(
    scope: Scope<'_>,
    node: Node<'_, '_>,
    numeric: bool,
    count: u32,
) -> Result<Option<String>> {
    let mut fields = scope.chart(node)?;
    if numeric {
        fields.take("formatCode");
    }
    let stored = fields.optional_number::<u32>("ptCount")?.unwrap_or(count);
    if stored > count {
        return Err(Error::InvalidXml);
    }
    let mut seen = BTreeSet::new();
    let mut first = None;
    while let Some(pt) = fields.take("pt") {
        let index = pt
            .attribute("idx")
            .ok_or(Error::InvalidXml)?
            .parse::<u32>()
            .map_err(|_| Error::InvalidXml)?;
        if index >= stored || !seen.insert(index) {
            return Err(Error::InvalidXml);
        }
        let mut point = scope.drawing(pt);
        let node = point.peek().ok_or(Error::InvalidXml)?;
        point.advance();
        point.end()?;
        let value = decode_name(&scope.text(node)?)?;
        let known = |v: &str| v.starts_with('#') || v.parse::<f64>().is_ok_and(f64::is_finite);
        if numeric && !known(value.trim()) {
            return Err(Error::InvalidXml);
        }
        if index == 0 && count == 1 {
            first = Some(value);
        }
    }
    fields.extensions();
    fields.end()?;
    Ok(first)
}

impl Reader<'_, '_> {
    fn reference(
        &mut self,
        node: Node<'_, '_>,
        numeric: bool,
        name: bool,
    ) -> Result<(CellRange, Option<String>)> {
        let scope = self.scope;
        let mut fields = scope.chart(node)?;
        let formula = scope.text(fields.require("f")?)?;
        let range = parse_reference(&formula, self.sheets, false)?;
        if range.row_count > 1 && range.column_count > 1 {
            return Err(Error::InvalidRange);
        }
        let count = range.row_count.max(range.column_count);
        if name {
            if count != 1 {
                return Err(Error::InvalidRange);
            }
        } else {
            self.remaining = self
                .remaining
                .checked_sub(u64::from(count))
                .ok_or(Error::Limit)?;
        }
        let tag = if numeric { "numCache" } else { "strCache" };
        let value = fields
            .take(tag)
            .map(|n| cache(scope, n, numeric, count))
            .transpose()?
            .flatten();
        fields.extensions();
        fields.end()?;
        Ok((range, value))
    }

    fn name(&mut self, parent: &mut Fields<'_, '_, '_>) -> Result<(String, Option<CellAddress>)> {
        let Some(node) = parent.take("tx") else {
            return Ok((String::new(), None));
        };
        let mut fields = self.scope.chart(node)?;
        let result = if let Some(literal) = fields.take("v") {
            (decode_name(&self.scope.text(literal)?)?, None)
        } else {
            let (range, cached) = self.reference(fields.require("strRef")?, false, true)?;
            let addr = CellAddress {
                table: range.table,
                row: range.first_row,
                column: range.first_column,
            };
            (cached.unwrap_or_default(), Some(addr))
        };
        fields.end()?;
        Ok(result)
    }

    /// Values are numbers. Categories may be either and follow the cells.
    fn source(&mut self, node: Node<'_, '_>, values: bool) -> Result<CellRange> {
        let mut fields = self.scope.chart(node)?;
        let text = if values { None } else { fields.take("strRef") };
        let (source, numeric) = match text {
            Some(source) => (source, false),
            None => (fields.require("numRef")?, true),
        };
        fields.end()?;
        Ok(self.reference(source, numeric, false)?.0)
    }

    fn one(
        &mut self,
        node: Node<'_, '_>,
        kind: ChartKind,
    ) -> Result<(u32, u32, Series, Option<Labels>)> {
        let scope = self.scope;
        let mut fields = scope.chart(node)?;
        let index = fields.number("idx")?;
        let order = fields.number("order")?;
        let (name, name_cell) = self.name(&mut fields)?;
        let shape = scope.shape(fields.take("spPr"))?;
        let invert = fields.flag("invertIfNegative")?.unwrap_or(false);
        fields.leave("pictureOptions", true);
        let mut marks = ChartMarker::default();
        if let Some(node) = fields.take("marker") {
            marks = marker(scope, node)?;
        }
        let explosion = fields.optional_number("explosion")?;
        let mut points = BTreeMap::new();
        while let Some(node) = fields.take("dPt") {
            let (index, look) = point(scope, node)?;
            points.insert(index, (look, node.range()));
        }
        let label = labels(&mut fields)?;
        let mut trends = Vec::new();
        while let Some(node) = fields.take("trendline") {
            trends.push(node);
        }
        fields.leave("errBars", true);
        let scatter = kind == ChartKind::Scatter;
        let categories = if scatter {
            Some(self.source(fields.require("xVal")?, true)?)
        } else {
            fields
                .take("cat")
                .map(|node| self.source(node, false))
                .transpose()?
        };
        let values = self.source(fields.require(if scatter { "yVal" } else { "val" })?, true)?;
        let smooth = matches!(kind, ChartKind::Line | ChartKind::Scatter)
            && fields.flag("smooth")?.unwrap_or(false);
        fields.leave("shape", false);
        fields.extensions();
        fields.end()?;
        let mut series = Series::new(name, kind, values);
        series.name_cell = name_cell;
        series.categories = categories;
        series.look.shape = shape;
        series.look.marker = marks;
        series.look.explosion = explosion;
        series.look.smooth = smooth;
        series.look.invert_negative = invert;
        let count = values.row_count.max(values.column_count);
        for (index, (look, _)) in points {
            // A shorter range leaves formatting behind that Office ignores.
            if index < count && look != PointLook::default() {
                series.look.points.insert(index, look);
            }
        }
        if let Some((&first, more)) = trends.split_first() {
            trendline(scope, first, &mut series)?;
            for &node in more {
                scope.note(node, true);
            }
        }
        Ok((index, order, series, label))
    }

    pub(super) fn series_list(
        &mut self,
        parent: &mut Fields<'_, '_, '_>,
        kind: ChartKind,
    ) -> Result<Vec<(u32, u32, Series)>> {
        let mut all = Vec::new();
        while let Some(node) = parent.take("ser") {
            all.push(self.one(node, kind)?);
        }
        if all.is_empty() {
            return Err(match parent.peek() {
                Some(node) => self.scope.refuse(node),
                None => Error::Unsupported,
            });
        }
        let group = labels(parent)?.unwrap_or_default();
        let round = matches!(kind, ChartKind::Pie | ChartKind::Doughnut);
        Ok(all
            .into_iter()
            .map(|(index, order, mut series, labels)| {
                let own = labels.unwrap_or_default();
                let shown = own.shown.within(group.shown);
                series.labels = shown.resolve(round);
                series.look.labels = own.look.or_else(|| group.look.clone()).unwrap_or_default();
                let count = series.values.row_count.max(series.values.column_count);
                for item in own.points.into_iter().filter(|item| item.index < count) {
                    let point = series.look.points.entry(item.index).or_default();
                    point.label = Some(PointLabel {
                        deleted: item.deleted,
                        shown: item.shown.within(shown).resolve(round),
                        look: item.look,
                        text: item.text,
                    });
                }
                (index, order, series)
            })
            .collect())
    }
}
