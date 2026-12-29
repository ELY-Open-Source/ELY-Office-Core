use std::collections::BTreeSet;

use eoc_model::{CellAddress, CellRange, ChartKind, DataLabels, Series, Trendline};
use roxmltree::Node;

use super::{Fields, Reader, support, text};
use crate::chart::parse_reference;
use crate::sheet::decode_name;
use crate::{Error, Result};

#[derive(Default)]
struct Labels {
    value: Option<bool>,
    category: Option<bool>,
    series: Option<bool>,
    percent: Option<bool>,
}

impl Labels {
    fn resolve(&self, group: &Self) -> DataLabels {
        DataLabels {
            value: self.value.or(group.value).unwrap_or(false),
            category: self.category.or(group.category).unwrap_or(false),
            series: self.series.or(group.series).unwrap_or(false),
            percent: self.percent.or(group.percent).unwrap_or(false),
        }
    }
}

fn labels(parent: &mut Fields<'_, '_>) -> Result<Labels> {
    let Some(node) = parent.take("dLbls") else {
        return Ok(Labels::default());
    };
    let mut fields = Fields::new(node)?;
    if let Some(delete) = fields.flag("delete")? {
        fields.end()?;
        return Ok(Labels {
            value: delete.then_some(false),
            category: delete.then_some(false),
            series: delete.then_some(false),
            percent: delete.then_some(false),
        });
    }
    support(!fields.flag("showLegendKey")?.unwrap_or(false))?;
    let options = Labels {
        value: fields.flag("showVal")?,
        category: fields.flag("showCatName")?,
        series: fields.flag("showSerName")?,
        percent: fields.flag("showPercent")?,
    };
    support(!fields.flag("showBubbleSize")?.unwrap_or(false))?;
    support(!fields.flag("showLeaderLines")?.unwrap_or(false))?;
    fields.end()?;
    Ok(options)
}

fn trendline(node: Node<'_, '_>) -> Result<Trendline> {
    let mut fields = Fields::new(node)?;
    let kind = Fields::val(fields.require("trendlineType")?, Some("linear"))?;
    let trend = match kind {
        "linear" => Trendline::Linear,
        "exp" => Trendline::Exponential,
        "log" => Trendline::Logarithmic,
        "power" => Trendline::Power,
        "poly" => Trendline::Polynomial(
            fields
                .optional_val("order", "2")?
                .unwrap_or("2")
                .parse()
                .map_err(|_| Error::InvalidXml)?,
        ),
        "movingAvg" => Trendline::MovingAverage(
            fields
                .optional_val("period", "2")?
                .unwrap_or("2")
                .parse()
                .map_err(|_| Error::InvalidXml)?,
        ),
        _ => return Err(Error::Unsupported),
    };
    support(!fields.flag("dispRSqr")?.unwrap_or(false))?;
    support(!fields.flag("dispEq")?.unwrap_or(false))?;
    fields.end()?;
    Ok(trend)
}

// Only the cached series name enters the model. All indices include omitted blanks.
fn cache(node: Node<'_, '_>, numeric: bool, count: u32) -> Result<Option<String>> {
    let mut fields = Fields::new(node)?;
    if numeric && let Some(code) = fields.take("formatCode") {
        support(decode_name(&text(code)?)? == "General")?;
    }
    if let Some(size) = fields.take("ptCount")
        && Fields::val(size, None)?
            .parse::<u32>()
            .map_err(|_| Error::InvalidXml)?
            != count
    {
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
        support(pt.attributes().len() == 1)?;
        if index >= count || !seen.insert(index) {
            return Err(Error::InvalidXml);
        }
        let mut point = Fields(pt.first_element_child());
        let value = decode_name(&text(point.require("v")?)?)?;
        point.end()?;
        if numeric && !value.trim().parse::<f64>().is_ok_and(f64::is_finite) {
            return Err(Error::InvalidXml);
        }
        if index == 0 && count == 1 {
            first = Some(value);
        }
    }
    fields.end()?;
    Ok(first)
}

impl Reader<'_> {
    fn reference(
        &mut self,
        node: Node<'_, '_>,
        numeric: bool,
        name: bool,
    ) -> Result<(CellRange, Option<String>)> {
        let mut fields = Fields::new(node)?;
        let formula = text(fields.require("f")?)?;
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
            .map(|n| cache(n, numeric, count))
            .transpose()?
            .flatten();
        fields.end()?;
        Ok((range, value))
    }

    fn name(&mut self, parent: &mut Fields<'_, '_>) -> Result<(String, Option<CellAddress>)> {
        let Some(node) = parent.take("tx") else {
            return Ok((String::new(), None));
        };
        let mut fields = Fields::new(node)?;
        let result = if let Some(literal) = fields.take("v") {
            (decode_name(&text(literal)?)?, None)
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

    fn source(&mut self, node: Node<'_, '_>, numeric: bool) -> Result<CellRange> {
        let mut fields = Fields::new(node)?;
        let source = fields.require(if numeric { "numRef" } else { "strRef" })?;
        fields.end()?;
        Ok(self.reference(source, numeric, false)?.0)
    }

    pub(super) fn series_list(
        &mut self,
        parent: &mut Fields<'_, '_>,
        kind: ChartKind,
    ) -> Result<Vec<(u32, u32, Series)>> {
        let mut all = Vec::new();
        let scatter = kind == ChartKind::Scatter;
        while let Some(node) = parent.take("ser") {
            let mut fields = Fields::new(node)?;
            let index = fields.number("idx")?;
            let order = fields.number("order")?;
            let (name, name_cell) = self.name(&mut fields)?;
            let label = labels(&mut fields)?;
            let trendline = fields.take("trendline").map(trendline).transpose()?;
            let categories = if scatter {
                Some(self.source(fields.require("xVal")?, true)?)
            } else {
                fields
                    .take("cat")
                    .map(|node| self.source(node, false))
                    .transpose()?
            };
            let values =
                self.source(fields.require(if scatter { "yVal" } else { "val" })?, true)?;
            if matches!(kind, ChartKind::Line | ChartKind::Scatter) {
                support(!fields.flag("smooth")?.unwrap_or(false))?;
            }
            fields.end()?;
            let mut series = Series::new(name, kind, values);
            series.name_cell = name_cell;
            series.categories = categories;
            series.trendline = trendline;
            all.push((index, order, series, label));
        }
        if all.is_empty() {
            return Err(Error::Unsupported);
        }
        let group = labels(parent)?;
        Ok(all
            .into_iter()
            .map(|(index, order, mut series, labels)| {
                series.labels = labels.resolve(&group);
                (index, order, series)
            })
            .collect())
    }
}
