use std::collections::BTreeMap;

use eoc_model::{DataLabels, Trendline};
use roxmltree::Node;

use super::look::{Look, Named, SEPARATOR, collect};
use super::{CHART, single};
use crate::odf::sheet::{NUMBER, decode_number};
use crate::odf::{OFFICE, STYLE, SVG};
use crate::{Error, OdfVersion, Result};

/// What came after ODF 1.2.
const LATER: [&str; 5] = [
    "data-label-series",
    "regression-max-degree",
    "regression-period",
    "regression-moving-type",
    "regression-name",
];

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
    pub stacked: Option<bool>,
    pub percentage: Option<bool>,
    /// The style holds a setting without a place here. Its chart is drawn without it.
    unknown: bool,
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
            stacked: self.stacked.or(parent.stacked),
            percentage: self.percentage.or(parent.percentage),
            unknown: self.unknown,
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
        let known = |n: Node<'_, '_>| {
            n.has_tag_name((CHART, SEPARATOR)) || n.has_tag_name((CHART, "symbol-image"))
        };
        props.unknown = !node.children().filter(Node::is_element).all(known);
        for attr in node.attributes().filter(|a| a.namespace() == Some(CHART)) {
            let value = attr.value();
            let boolean = || match value {
                "true" | "1" => Ok(true),
                "false" | "0" => Ok(false),
                _ => Err(Error::InvalidXml),
            };
            // Programs write settings into files of a version that does not name them yet.
            props.unknown |= version == OdfVersion::V1_2 && LATER.contains(&attr.name());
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
                "data-label-series" => props.series = Some(boolean()?),
                "gap-width" => {
                    let gap = value.trim_end_matches('%').parse::<u16>();
                    props.gap = Some(gap.map_err(|_| Error::InvalidXml)?.min(500));
                }
                "regression-type" => props.regression = Some(value),
                "regression-max-degree" => {
                    props.degree = Some(value.parse().map_err(|_| Error::InvalidXml)?);
                }
                "regression-period" => {
                    props.period = Some(value.parse().map_err(|_| Error::InvalidXml)?);
                }
                "regression-moving-type" if value == "prior" => {}
                "stacked" => props.stacked = Some(boolean()?),
                "percentage" => props.percentage = Some(boolean()?),
                "logarithmic"
                | "data-label-symbol"
                | "include-hidden-cells"
                | "three-dimensional"
                | "deep"
                | "error-upper-indicator"
                | "error-lower-indicator" => {
                    boolean()?;
                }
                "mean-value"
                | "sort-by-x-values"
                | "minor-logarithmic"
                | "regression-force-intercept" => {
                    if boolean()? {
                        return Err(Error::Unsupported);
                    }
                }
                // Lines between the parts of stacked bars.
                "connect-bars" => props.unknown |= boolean()?,
                "series-source" if value == "columns" => {}
                "minimum" | "maximum" | "interval-major" | "error-percentage" | "error-margin"
                | "error-upper-limit" | "error-lower-limit" => {
                    if !value.trim().parse::<f64>().is_ok_and(f64::is_finite) {
                        return Err(Error::InvalidXml);
                    }
                }
                "origin" | "major-origin" if value.trim().parse() == Ok(0.) => {}
                "scale-text"
                | "axis-position"
                | "interpolation"
                | "spline-order"
                | "spline-resolution"
                | "treat-empty-cells"
                | "interval-minor-divisor"
                | "regression-name"
                | "solid-type"
                | "error-category"
                | "error-upper-range"
                | "error-lower-range"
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
                _ => props.unknown = true,
            }
        }
        Ok(props)
    }
}

struct Style<'a> {
    parent: Option<&'a str>,
    properties: Result<Properties<'a>>,
    look: Look,
    /// Some settings have no place in the look.
    missing: bool,
}

#[derive(Default)]
pub(super) struct Styles<'a> {
    styles: BTreeMap<&'a str, Style<'a>>,
    default: Option<Properties<'a>>,
    default_look: Look,
}

impl<'a> Styles<'a> {
    pub fn new(root: Node<'a, '_>, version: OdfVersion) -> Result<Self> {
        let mut result = Self::default();
        let mut named = Named::default();
        if let Some(fonts) = single(root, OFFICE, "font-face-decls")? {
            for font in fonts
                .children()
                .filter(|n| n.has_tag_name((STYLE, "font-face")))
            {
                if let (Some(name), Some(family)) = (
                    font.attribute((STYLE, "name")),
                    font.attribute((SVG, "font-family")),
                ) {
                    named.faces.insert(name, family);
                }
            }
        }
        for group in ["styles", "automatic-styles"] {
            let set = single(root, OFFICE, group)?
                .into_iter()
                .flat_map(|n| n.children());
            for format in set.filter(|n| n.tag_name().namespace() == Some(NUMBER)) {
                if let Some(name) = format.attribute((STYLE, "name")) {
                    // Office writes the format General as a number without decimals.
                    let general = |code: String| match code.as_str() {
                        "" => "General".to_owned(),
                        _ => code,
                    };
                    named
                        .formats
                        .insert(name, decode_number(format).map(general));
                }
            }
        }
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
                    result.default_look = collect(style, &named)?.0;
                } else if style.has_tag_name((STYLE, "style")) {
                    let (look, missing) = collect(style, &named)?;
                    let key = style.attribute((STYLE, "name")).ok_or(Error::InvalidXml)?;
                    let properties = Properties::parse(style, version);
                    let unknown = properties.is_ok_and(|own| own.unknown);
                    let record = Style {
                        parent: style.attribute((STYLE, "parent-style-name")),
                        properties,
                        look,
                        missing: missing || unknown,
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
            // PowerPoint names styles for the labels of slices that it does not write.
            let Some(record) = self.styles.get(name) else {
                break;
            };
            props = props.inherit(record.properties?);
            key = record.parent;
        }
        Ok(props
            .inherit(parent)
            .inherit(self.default.unwrap_or_default()))
    }

    /// The formatting that a node takes from its own style, and whether some of it is left out.
    pub fn look(&self, node: Node<'_, '_>) -> Result<(Look, bool)> {
        let mut key = node.attribute((CHART, "style-name"));
        let mut look = Look::new();
        let mut missing = false;
        let mut remaining = 64usize;
        while let Some(name) = key {
            remaining = remaining.checked_sub(1).ok_or(Error::Limit)?;
            let Some(record) = self.styles.get(name) else {
                break;
            };
            missing |= record.missing;
            for (property, value) in &record.look {
                look.entry(*property).or_insert_with(|| value.clone());
            }
            key = record.parent;
        }
        for (property, value) in &self.default_look {
            look.entry(*property).or_insert_with(|| value.clone());
        }
        Ok((look, missing))
    }
}
