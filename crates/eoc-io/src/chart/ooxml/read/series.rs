use std::collections::BTreeMap;

use eoc_model::{
    CategorySpan, CellAddress, CellRange, ChartKind, ChartMarker, DataLabels, ErrorAmount,
    ErrorBars, ErrorSides, ErrorSource, LOST_REFERENCE, LabelLook, LabelPosition, MarkerSymbol,
    PivotSeries, PointLabel, PointLook, Scalar, Series, Trendline,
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
    let mut fields = scope.chart(node);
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
        let mut tx = scope.chart(node);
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
    let mut fields = scope.chart(node);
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
    let mut fields = scope.chart(node);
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
    let mut fields = scope.chart(node);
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
    let mut fields = scope.chart(node);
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

#[derive(Clone, Copy, PartialEq)]
enum Source {
    Name,
    Numbers,
    Text,
    Levels,
}

impl Source {
    fn cache(self) -> &'static str {
        match self {
            Self::Numbers => "numCache",
            Self::Name | Self::Text => "strCache",
            Self::Levels => "multiLvlStrCache",
        }
    }
}

/// The stored points of a reference, one list for every level.
#[derive(Default)]
struct Cache {
    count: u32,
    format: Option<String>,
    levels: Vec<BTreeMap<u32, String>>,
}

impl Cache {
    fn list(&self, points: usize) -> Vec<Option<String>> {
        let mut list = vec![None; points];
        for (&index, value) in self.levels.first().into_iter().flatten() {
            if let Some(slot) = list.get_mut(index as usize) {
                *slot = Some(value.clone());
            }
        }
        list
    }
}

fn points(
    fields: &mut Fields<'_, '_, '_>,
    stored: u32,
    numeric: bool,
    keep: bool,
) -> Result<BTreeMap<u32, String>> {
    let scope = fields.scope;
    let mut found = BTreeMap::new();
    while let Some(pt) = fields.take("pt") {
        let index = pt
            .attribute("idx")
            .ok_or(Error::InvalidXml)?
            .parse::<u32>()
            .map_err(|_| Error::InvalidXml)?;
        let mut point = scope.data(pt);
        let node = point.peek().ok_or(Error::InvalidXml)?;
        point.advance();
        point.end()?;
        let value = decode_name(&scope.text(node)?)?;
        let known = |v: &str| v.starts_with('#') || v.parse::<f64>().is_ok_and(f64::is_finite);
        if numeric && !known(value.trim()) {
            return Err(Error::InvalidXml);
        }
        let value = if keep { value } else { String::new() };
        if index >= stored || found.insert(index, value).is_some() {
            return Err(Error::InvalidXml);
        }
    }
    Ok(found)
}

// Rows hidden in the source may be left out.
fn cache(
    scope: Scope<'_>,
    node: Node<'_, '_>,
    source: Source,
    most: u32,
    keep: bool,
) -> Result<Cache> {
    let mut fields = scope.chart(node);
    let numeric = source == Source::Numbers;
    let format = if numeric {
        fields.take("formatCode").map(content)
    } else {
        None
    };
    let count = fields.optional_number("ptCount")?.unwrap_or(most);
    if count > most {
        return Err(Error::InvalidXml);
    }
    let mut levels = Vec::new();
    if source == Source::Levels {
        while let Some(level) = fields.take("lvl") {
            let mut inner = scope.chart(level);
            levels.push(points(&mut inner, count, false, keep)?);
            inner.end()?;
        }
    } else {
        levels.push(points(&mut fields, count, numeric, keep)?);
    }
    fields.extensions();
    fields.end()?;
    Ok(Cache {
        count,
        format,
        levels,
    })
}

/// The points that Excel stored for a chart of a pivot table.
fn stored(
    name_cells: Option<CellRange>,
    categories: Option<Cache>,
    values: Cache,
) -> Result<PivotSeries> {
    let points = values.count as usize;
    let number = |text: Option<String>| {
        let number = text.and_then(|text| text.trim().parse().ok());
        number.map(Scalar::new).transpose()
    };
    let numbers = values.list(points).into_iter().map(number);
    let span = |(first, label): (u32, String)| CategorySpan {
        first: first as usize,
        label,
    };
    let names = categories.as_ref().map(|cache| cache.list(points));
    let levels = categories
        .into_iter()
        .flat_map(|cache| cache.levels)
        .skip(1);
    Ok(PivotSeries {
        name_cells,
        values: numbers
            .collect::<std::result::Result<_, _>>()
            .map_err(|_| Error::InvalidXml)?,
        value_format: values.format,
        categories: names,
        outer: levels
            .map(|level| {
                let spans = level.into_iter().map(span);
                spans.take_while(|span| span.first < points).collect()
            })
            .collect(),
    })
}

impl Reader<'_, '_> {
    fn reference(&mut self, node: Node<'_, '_>, source: Source) -> Result<(CellRange, Cache)> {
        let scope = self.scope;
        let mut fields = scope.chart(node);
        let formula = scope.text(fields.require("f")?)?;
        let range = parse_reference(&formula, self.sheets, false)?;
        let line = range.row_count == 1 || range.column_count == 1;
        if !line && source != Source::Levels {
            return Err(Error::InvalidRange);
        }
        let count = range.row_count.max(range.column_count);
        if source == Source::Name {
            // Excel names the series of a pivot table itself and refers to all its headings.
            if count != 1 && !self.pivot {
                return Err(Error::InvalidRange);
            }
        } else {
            let cells = u64::from(range.row_count) * u64::from(range.column_count);
            self.remaining = self.remaining.checked_sub(cells).ok_or(Error::Limit)?;
        }
        let keep = self.pivot || source == Source::Name;
        let stored = fields.take(source.cache());
        if stored.is_none() && self.pivot {
            return Err(scope.refuse(node));
        }
        let cache = stored
            .map(|n| cache(scope, n, source, count, keep))
            .transpose()?
            .unwrap_or_default();
        fields.extensions();
        fields.end()?;
        Ok((range, cache))
    }

    /// None for bars whose amounts stand where they cannot be read.
    fn error_bars(&mut self, node: Node<'_, '_>) -> Result<Option<ErrorBars>> {
        let scope = self.scope;
        let mut fields = scope.chart(node);
        let across = match fields.optional_val("errDir", "y")? {
            None | Some("y") => false,
            Some("x") => true,
            _ => return Err(Error::InvalidXml),
        };
        let sides = match fields.optional_val("errBarType", "both")? {
            None | Some("both") => ErrorSides::Both,
            Some("plus") => ErrorSides::Plus,
            Some("minus") => ErrorSides::Minus,
            _ => return Err(Error::InvalidXml),
        };
        let kind = fields.optional_val("errValType", "fixedVal")?;
        let capped = !fields.flag("noEndCap")?.unwrap_or(false);
        let mut own = [None, None];
        if kind == Some("cust") {
            for (slot, tag) in own.iter_mut().zip(["plus", "minus"]) {
                if let Some(node) = fields.take(tag) {
                    match self.error_source(node) {
                        Ok(source) => *slot = Some(source),
                        Err(Error::Limit) => return Err(Error::Limit),
                        // Cells of another file or a name keep these bars in the file only.
                        Err(_) => return Ok(None),
                    }
                }
            }
        }
        let value: Option<f64> = fields.optional_number("val")?;
        let value = value.map(|v| Scalar::new(v).map_err(|_| Error::InvalidXml));
        let value = || value.unwrap_or(Err(Error::InvalidXml));
        let amount = match kind {
            None | Some("fixedVal") => ErrorAmount::Fixed(value()?),
            Some("percentage") => ErrorAmount::Percent(value()?),
            Some("stdDev") => ErrorAmount::Deviations(value()?),
            Some("stdErr") => ErrorAmount::Standard,
            Some("cust") => {
                let [plus, minus] = own;
                ErrorAmount::Own { plus, minus }
            }
            _ => return Err(Error::InvalidXml),
        };
        let line = scope.shape(fields.take("spPr"))?.line;
        fields.extensions();
        fields.end()?;
        Ok(Some(ErrorBars {
            across,
            sides,
            amount,
            capped,
            line,
        }))
    }

    fn error_source(&mut self, node: Node<'_, '_>) -> Result<ErrorSource> {
        const MOST: u32 = 65_536;
        let scope = self.scope;
        let mut fields = scope.chart(node);
        let source = if let Some(list) = fields.take("numLit") {
            let stored = cache(scope, list, Source::Numbers, MOST, true)?;
            let number = |text: Option<String>| {
                let value = text?.trim().parse().ok()?;
                Scalar::new(value).ok()
            };
            let values = stored.list(stored.count as usize).into_iter().map(number);
            ErrorSource::List(values.collect())
        } else {
            let node = fields.require("numRef")?;
            if self.lost(node)? {
                ErrorSource::Lost
            } else {
                ErrorSource::Cells(self.reference(node, Source::Numbers)?.0)
            }
        };
        fields.end()?;
        Ok(source)
    }

    fn name(&mut self, parent: &mut Fields<'_, '_, '_>) -> Result<(String, Option<CellRange>)> {
        let Some(node) = parent.take("tx") else {
            return Ok((String::new(), None));
        };
        let mut fields = self.scope.chart(node);
        let result = if let Some(literal) = fields.take("v") {
            (decode_name(&self.scope.text(literal)?)?, None)
        } else {
            let node = fields.require("strRef")?;
            if self.lost(node)? {
                fields.end()?;
                return Ok((LOST_REFERENCE.into(), None));
            }
            let (range, mut cache) = self.reference(node, Source::Name)?;
            let text = cache.levels.first_mut().and_then(|level| level.remove(&0));
            (text.unwrap_or_default(), Some(range))
        };
        fields.end()?;
        Ok(result)
    }

    /// Values are numbers. Categories may be either and follow the cells. None when the cells are gone.
    fn source(&mut self, node: Node<'_, '_>, values: bool) -> Result<Option<(CellRange, Cache)>> {
        let mut fields = self.scope.chart(node);
        let text = [("multiLvlStrRef", Source::Levels), ("strRef", Source::Text)];
        let mut text = text.into_iter().filter(|_| !values);
        let found = text.find_map(|(tag, source)| Some((fields.take(tag)?, source)));
        let (node, source) = match found {
            Some(found) => found,
            None => (fields.require("numRef")?, Source::Numbers),
        };
        fields.end()?;
        if self.lost(node)? {
            return Ok(None);
        }
        self.reference(node, source).map(Some)
    }

    /// Whether the cells of a reference were deleted. Only a chart above a worksheet may say so, as
    /// others bring their cells along, and a report always has its own.
    fn lost(&self, node: Node<'_, '_>) -> Result<bool> {
        if self.embedded || self.pivot {
            return Ok(false);
        }
        let formula = self.scope.text(self.scope.chart(node).require("f")?)?;
        let sheet = formula.trim().strip_suffix(LOST_REFERENCE);
        Ok(sheet.is_some_and(|sheet| sheet.is_empty() || sheet.ends_with('!')))
    }

    fn one(
        &mut self,
        node: Node<'_, '_>,
        kind: ChartKind,
    ) -> Result<(u32, u32, Series, Option<Labels>)> {
        let scope = self.scope;
        let mut fields = scope.chart(node);
        let index = fields.number("idx")?;
        let order = fields.number("order")?;
        let (name, name_cells) = self.name(&mut fields)?;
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
        let mut errors = Vec::new();
        while let Some(node) = fields.take("errBars") {
            match self.error_bars(node)? {
                Some(bars) => errors.push(bars),
                None => scope.note(node, true),
            }
        }
        let scatter = kind == ChartKind::Scatter;
        let categories = if scatter {
            // Excel stores the places as text if one of them is a text, and counts points without any.
            let places = fields.take("xVal");
            places.map(|node| self.source(node, false)).transpose()?
        } else {
            fields
                .take("cat")
                .map(|node| self.source(node, false))
                .transpose()?
        };
        let categories = categories.flatten();
        let values = self.source(fields.require(if scatter { "yVal" } else { "val" })?, true)?;
        let smooth = matches!(kind, ChartKind::Line | ChartKind::Scatter)
            && fields.flag("smooth")?.unwrap_or(false);
        let solid = fields.optional_val("shape", "box")?;
        let solid = solid.map(super::bar_shape).transpose()?;
        fields.extensions();
        fields.end()?;
        let (area, values) = values.unzip();
        let mut series = Series::new(name, kind, area);
        series.categories = categories.as_ref().map(|(range, _)| *range);
        if self.pivot {
            let labels = categories.map(|(_, cache)| cache);
            series.pivot = Some(Box::new(stored(
                name_cells,
                labels,
                values.unwrap_or_default(),
            )?));
        } else {
            series.name_cell = name_cells.map(|range| CellAddress {
                table: range.table,
                row: range.first_row,
                column: range.first_column,
            });
        }
        series.look.shape = shape;
        series.look.marker = marks;
        series.look.explosion = explosion;
        series.look.smooth = smooth;
        series.look.solid = solid;
        series.look.invert_negative = invert;
        series.look.errors = errors;
        let count = series.point_count();
        for (index, (look, _)) in points {
            // A shorter range leaves formatting behind that Office ignores.
            if u64::from(index) < count && look != PointLook::default() {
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
                let count = series.point_count();
                let points = own.points.into_iter();
                for item in points.filter(|item| u64::from(item.index) < count) {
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
