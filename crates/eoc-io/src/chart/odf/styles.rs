use std::collections::BTreeMap;

use eoc_model::{DataLabels, Trendline};
use roxmltree::Node;

use super::{CHART, single};
use crate::odf::{OFFICE, STYLE};
use crate::{Error, OdfVersion, Result};

#[derive(Clone, Copy, Default)]
pub(super) struct Properties<'a> {
    pub vertical: Option<bool>,
    pub visible: Option<bool>,
    pub reversed: Option<bool>,
    number: Option<(bool, bool)>,
    category: Option<bool>,
    series: Option<bool>,
    regression: Option<&'a str>,
    degree: Option<u8>,
    period: Option<u16>,
    pub gap: Option<u16>,
}

impl<'a> Properties<'a> {
    fn inherit(self, parent: Self) -> Self {
        Self {
            vertical: self.vertical.or(parent.vertical),
            visible: self.visible.or(parent.visible),
            reversed: self.reversed.or(parent.reversed),
            number: self.number.or(parent.number),
            category: self.category.or(parent.category),
            series: self.series.or(parent.series),
            regression: self.regression.or(parent.regression),
            degree: self.degree.or(parent.degree),
            period: self.period.or(parent.period),
            gap: self.gap.or(parent.gap),
        }
    }

    pub fn labels(self) -> DataLabels {
        let (value, percent) = self.number.unwrap_or_default();
        DataLabels {
            value,
            percent,
            category: self.category.unwrap_or_default(),
            series: self.series.unwrap_or_default(),
        }
    }

    pub fn trend(self) -> Result<Option<Trendline>> {
        Ok(Some(match self.regression.unwrap_or("none") {
            "none" => return Ok(None),
            "linear" => Trendline::Linear,
            "exponential" => Trendline::Exponential,
            "logarithmic" => Trendline::Logarithmic,
            "power" => Trendline::Power,
            "polynomial" => Trendline::Polynomial(self.degree.unwrap_or(2)),
            "moving-average" => Trendline::MovingAverage(self.period.unwrap_or(2)),
            _ => return Err(Error::Unsupported),
        }))
    }

    fn parse(style: Node<'a, '_>, version: OdfVersion) -> Result<Self> {
        let mut props = Self::default();
        let Some(node) = single(style, STYLE, "chart-properties")? else {
            return Ok(props);
        };
        if node.first_element_child().is_some() {
            return Err(Error::Unsupported);
        }
        for attr in node.attributes().filter(|a| a.namespace() == Some(CHART)) {
            let value = attr.value();
            let boolean = || match value {
                "true" | "1" => Ok(true),
                "false" | "0" => Ok(false),
                _ => Err(Error::InvalidXml),
            };
            match attr.name() {
                "vertical" => props.vertical = Some(boolean()?),
                "visible" => props.visible = Some(boolean()?),
                "reverse-direction" => props.reversed = Some(boolean()?),
                "data-label-number" => {
                    props.number = Some(match value {
                        "none" => (false, false),
                        "value" => (true, false),
                        "percentage" => (false, true),
                        "value-and-percentage" => (true, true),
                        _ => return Err(Error::Unsupported),
                    })
                }
                "data-label-text" => props.category = Some(boolean()?),
                "data-label-series" if version != OdfVersion::V1_2 => {
                    props.series = Some(boolean()?)
                }
                "gap-width" => {
                    let gap = value.trim_end_matches('%').parse::<u16>();
                    props.gap = Some(gap.map_err(|_| Error::InvalidXml)?.min(500));
                }
                "regression-type" => props.regression = Some(value),
                "regression-max-degree" if version != OdfVersion::V1_2 => {
                    props.degree = Some(value.parse().map_err(|_| Error::InvalidXml)?);
                }
                "regression-period" if version != OdfVersion::V1_2 => {
                    props.period = Some(value.parse().map_err(|_| Error::InvalidXml)?);
                }
                "regression-moving-type" if value == "prior" && version != OdfVersion::V1_2 => {}
                "regression-name" if value.is_empty() => {}
                "three-dimensional"
                | "deep"
                | "stacked"
                | "percentage"
                | "mean-value"
                | "sort-by-x-values"
                | "logarithmic"
                | "minor-logarithmic"
                | "regression-force-intercept"
                | "data-label-symbol"
                | "error-upper-indicator"
                | "error-lower-indicator" => {
                    if boolean()? {
                        return Err(Error::Unsupported);
                    }
                }
                "error-category" if value == "none" => {}
                "axis-position" if matches!(value, "start" | "end") => {}
                "series-source" if value == "columns" => {}
                "interpolation" if value == "linear" => {}
                "treat-empty-cells" if value == "leave-gap" => {}
                "scale-text"
                | "auto-position"
                | "auto-size"
                | "link-data-style-to-source"
                | "symbol-type"
                | "symbol-name"
                | "symbol-width"
                | "symbol-height"
                | "lines"
                | "text-overlap"
                | "label-arrangement"
                | "axis-label-position"
                | "label-position"
                | "label-position-negative"
                | "display-label"
                | "tick-mark-position"
                | "overlap"
                | "group-bars-per-axis"
                | "right-angled-axes"
                | "angle-offset"
                | "pie-offset"
                | "hole-size"
                | "tick-marks-major-inner"
                | "tick-marks-major-outer"
                | "tick-marks-minor-inner"
                | "tick-marks-minor-outer" => {}
                _ => return Err(Error::Unsupported),
            }
        }
        Ok(props)
    }
}

struct Style<'a> {
    parent: Option<&'a str>,
    properties: Result<Properties<'a>>,
}

#[derive(Default)]
pub(super) struct Styles<'a> {
    styles: BTreeMap<&'a str, Style<'a>>,
    default: Option<Properties<'a>>,
}

impl<'a> Styles<'a> {
    pub fn new(root: Node<'a, '_>, version: OdfVersion) -> Result<Self> {
        let mut result = Self::default();
        for group in ["styles", "automatic-styles"] {
            let Some(set) = single(root, OFFICE, group)? else {
                continue;
            };
            for style in set
                .children()
                .filter(|n| n.attribute((STYLE, "family")) == Some("chart"))
            {
                if style.has_tag_name((STYLE, "default-style")) {
                    if result
                        .default
                        .replace(Properties::parse(style, version)?)
                        .is_some()
                    {
                        return Err(Error::InvalidXml);
                    }
                } else if style.has_tag_name((STYLE, "style")) {
                    let key = style.attribute((STYLE, "name")).ok_or(Error::InvalidXml)?;
                    let record = Style {
                        parent: style.attribute((STYLE, "parent-style-name")),
                        properties: Properties::parse(style, version),
                    };
                    if key.is_empty() || result.styles.insert(key, record).is_some() {
                        return Err(Error::InvalidXml);
                    }
                }
            }
        }
        Ok(result)
    }

    pub fn get(&self, node: Node<'a, '_>, parent: Properties<'a>) -> Result<Properties<'a>> {
        let mut key = node.attribute((CHART, "style-name"));
        let mut props = Properties::default();
        let mut remaining = 64usize;
        while let Some(name) = key {
            remaining = remaining.checked_sub(1).ok_or(Error::Limit)?;
            let record = self.styles.get(name).ok_or(Error::Unsupported)?;
            props = props.inherit(record.properties?);
            key = record.parent;
        }
        Ok(props
            .inherit(parent)
            .inherit(self.default.unwrap_or_default()))
    }
}
