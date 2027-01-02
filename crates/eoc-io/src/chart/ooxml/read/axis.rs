use std::collections::BTreeMap;

use eoc_model::{
    Axes, Axis, AxisLook, AxisScale, Crossing, DateScale, Scalar, TickLabels, TickMark, TimeUnit,
};
use roxmltree::Node;

use super::fields::{Fields, Scope};
use super::shape::title;
use crate::chart::ooxml::{Plane, UNITS};
use crate::{Error, Result};

#[derive(Clone, Copy, PartialEq)]
enum Meets {
    Unstated,
    Zero,
    Minimum,
    Maximum,
    At(Scalar),
}

pub(super) struct BoundAxis {
    tag: &'static str,
    cross: u32,
    horizontal: bool,
    /// At the top or on the right.
    far: bool,
    meets: Meets,
    axis: Axis,
}

impl BoundAxis {
    /// An axis without a partner, whose crossing says nothing.
    pub fn alone(self) -> Axis {
        self.axis
    }
}

fn scalar(value: Option<f64>) -> Result<Option<Scalar>> {
    value
        .map(|v| Scalar::new(v).map_err(|_| Error::InvalidXml))
        .transpose()
}

fn tick(fields: &mut Fields<'_, '_, '_>, tag: &str) -> Result<TickMark> {
    Ok(
        match fields.optional_val(tag, "cross")?.unwrap_or("cross") {
            "none" => TickMark::None,
            "in" => TickMark::Inside,
            "out" => TickMark::Outside,
            "cross" => TickMark::Cross,
            _ => return Err(Error::InvalidXml),
        },
    )
}

fn unit(fields: &mut Fields<'_, '_, '_>, tag: &str) -> Result<Option<TimeUnit>> {
    fields
        .optional_val(tag, "days")?
        .map(|value| match value {
            "days" => Ok(TimeUnit::Days),
            "months" => Ok(TimeUnit::Months),
            "years" => Ok(TimeUnit::Years),
            _ => Err(Error::InvalidXml),
        })
        .transpose()
}

fn display_unit(scope: Scope<'_>, node: Node<'_, '_>) -> Result<Option<f64>> {
    let mut fields = scope.chart(node);
    let value = if let Some(custom) = fields.optional_number("custUnit")? {
        custom
    } else {
        let name = scope.val(fields.require("builtInUnit")?, Some("thousands"))?;
        UNITS
            .iter()
            .find(|(unit, _)| *unit == name)
            .ok_or(Error::InvalidXml)?
            .1
    };
    fields.leave("dispUnitsLbl", true);
    fields.extensions();
    fields.end()?;
    Ok(Some(value))
}

fn scaling(scope: Scope<'_>, node: Node<'_, '_>, scale: &mut AxisScale) -> Result<bool> {
    let mut fields = scope.chart(node);
    scale.log_base = scalar(fields.optional_number("logBase")?)?;
    let reversed = match fields.optional_val("orientation", "minMax")? {
        Some("maxMin") => true,
        Some("minMax") | None => false,
        _ => return Err(Error::InvalidXml),
    };
    scale.maximum = scalar(fields.optional_number("max")?)?;
    scale.minimum = scalar(fields.optional_number("min")?)?;
    fields.extensions();
    fields.end()?;
    Ok(reversed)
}

pub(super) fn read(
    scope: Scope<'_>,
    node: Node<'_, '_>,
    language: &mut Option<String>,
) -> Result<(u32, BoundAxis)> {
    let tag = match node.tag_name().name() {
        "catAx" => "catAx",
        "valAx" => "valAx",
        "dateAx" => "dateAx",
        "serAx" => "serAx",
        _ => return Err(scope.refuse(node)),
    };
    let mut fields = scope.chart(node);
    let mut look = AxisLook::default();
    let id = fields.number("axId")?;
    let scale = fields.require("scaling")?;
    let reversed = scaling(scope, scale, &mut look.scale)?;
    scope.support(scale, tag == "valAx" || look.scale.log_base.is_none())?;
    let hidden = fields.flag("delete")?.unwrap_or(false);
    let position = fields.require("axPos")?;
    let (horizontal, far) = match scope.val(position, None)? {
        "b" => (true, false),
        "t" => (true, true),
        "l" => (false, false),
        "r" => (false, true),
        _ => return Err(Error::InvalidXml),
    };
    for (tag, grid) in [
        ("majorGridlines", &mut look.major_grid),
        ("minorGridlines", &mut look.minor_grid),
    ] {
        if let Some(node) = fields.take(tag) {
            let mut inner = scope.chart(node);
            *grid = Some(scope.shape(inner.take("spPr"))?.line.unwrap_or_default());
            inner.end()?;
        }
    }
    let mut text = String::new();
    if let Some((value, title)) = title(&mut fields, language)? {
        text = value;
        look.title = title;
    }
    look.number_format = scope.number_format(&mut fields)?;
    // PowerPoint draws crossing marks of both kinds when the elements are missing.
    look.major_tick = tick(&mut fields, "majorTickMark")?;
    look.minor_tick = tick(&mut fields, "minorTickMark")?;
    look.labels = match fields.optional_val("tickLblPos", "nextTo")? {
        None | Some("nextTo") => TickLabels::NextToAxis,
        Some("low") => TickLabels::Low,
        Some("high") => TickLabels::High,
        Some("none") => TickLabels::None,
        _ => return Err(Error::InvalidXml),
    };
    look.line = scope.shape(fields.take("spPr"))?.line;
    look.text = scope.default_text(fields.take("txPr"))?;
    let cross = fields.number("crossAx")?;
    let meets = match fields.optional_val("crosses", "autoZero")? {
        Some("autoZero") => Meets::Zero,
        Some("min") => Meets::Minimum,
        Some("max") => Meets::Maximum,
        Some(_) => return Err(Error::InvalidXml),
        None => scalar(fields.optional_number("crossesAt")?)?.map_or(Meets::Unstated, Meets::At),
    };
    if tag == "valAx" {
        look.between = match fields.optional_val("crossBetween", "between")? {
            None | Some("between") => None,
            Some("midCat") => Some(false),
            _ => return Err(Error::InvalidXml),
        };
        look.scale.major = scalar(fields.optional_number("majorUnit")?)?;
        look.scale.minor = scalar(fields.optional_number("minorUnit")?)?;
        look.scale.unit = match fields.take("dispUnits") {
            Some(node) => scalar(display_unit(scope, node)?)?,
            None => None,
        };
    } else {
        fields.leave("auto", false);
        if tag == "dateAx" {
            fields.leave("lblOffset", false);
            let base = unit(&mut fields, "baseTimeUnit")?;
            look.scale.major = scalar(fields.optional_number("majorUnit")?)?;
            let major = unit(&mut fields, "majorTimeUnit")?;
            look.scale.minor = scalar(fields.optional_number("minorUnit")?)?;
            let minor = unit(&mut fields, "minorTimeUnit")?;
            look.scale.dates = Some(DateScale { base, major, minor });
        } else {
            fields.leave("lblAlgn", false);
            fields.leave("lblOffset", false);
            look.label_step = fields.optional_number("tickLblSkip")?;
            look.tick_step = fields.optional_number("tickMarkSkip")?;
            look.flat_levels = fields.flag("noMultiLvlLbl")?.unwrap_or(false);
        }
    }
    fields.extensions();
    fields.end()?;
    Ok((
        id,
        BoundAxis {
            tag,
            cross,
            horizontal,
            far,
            meets,
            axis: Axis {
                title: text,
                hidden,
                reversed,
                look: Box::new(look),
            },
        },
    ))
}

/// The two axes of one coordinate system, in physical x and y order.
pub(super) struct Pair {
    pub ids: [u32; 2],
    plane: Plane,
    axes: [Axis; 2],
    meets: [Meets; 2],
    far: [bool; 2],
}

impl Pair {
    pub fn find(
        map: &BTreeMap<u32, BoundAxis>,
        [first, second]: [u32; 2],
        plane: Plane,
    ) -> Result<Self> {
        let a = map.get(&first).ok_or(Error::InvalidXml)?;
        let b = map.get(&second).ok_or(Error::InvalidXml)?;
        if a.cross != second || b.cross != first || a.horizontal == b.horizontal {
            return Err(Error::InvalidXml);
        }
        let (x, y, ids) = if a.horizontal {
            (a, b, [first, second])
        } else {
            (b, a, [second, first])
        };
        let plain = |tag| if tag == "dateAx" { "catAx" } else { tag };
        if [plain(x.tag), plain(y.tag)] != plane.axis_names() {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            ids,
            plane,
            axes: [x.axis.clone(), y.axis.clone()],
            meets: [x.meets, y.meets],
            far: [x.far, y.far],
        })
    }

    pub fn plane(&self) -> Plane {
        self.plane
    }

    /// Whether a chart with one pair keeps it as the secondary one.
    fn alone_secondary(&self) -> bool {
        self.far == [true; 2] && self.meets == [Meets::Maximum; 2]
    }

    fn finish(self, secondary: bool) -> Axes {
        let [x, y] = [0, 1].map(|i| {
            let mut axis = self.axes[i].clone();
            axis.look.crossing = match self.meets[i] {
                Meets::Unstated => Crossing::Automatic,
                Meets::Zero if secondary => Crossing::Origin,
                Meets::Zero => Crossing::Automatic,
                Meets::Maximum if secondary => Crossing::Automatic,
                Meets::Maximum => Crossing::Maximum,
                Meets::Minimum => Crossing::Minimum,
                Meets::At(value) => Crossing::At(value),
            };
            axis
        });
        Axes { x, y }
    }
}

/// The primary and the secondary axes with their identifiers.
type Arranged = ([Axes; 2], [Option<[u32; 2]>; 2]);

/// Sort the pairs into the primary and the secondary axes.
pub(super) fn arrange(mut pairs: Vec<Pair>) -> Result<Arranged> {
    let mut axes = [Axes::default(), Axes::default()];
    let mut ids = [None; 2];
    if pairs.len() > 2 {
        return Err(Error::Unsupported);
    }
    let swapped = match &pairs[..] {
        [only] => only.alone_secondary(),
        [first, second] => first.far == [true; 2] && second.far == [false; 2],
        _ => false,
    };
    if swapped {
        pairs.reverse();
    }
    let start = usize::from(swapped && pairs.len() == 1);
    for (pair, slot) in pairs.into_iter().zip(start..) {
        ids[slot] = Some(pair.ids);
        axes[slot] = pair.finish(slot == 1);
    }
    Ok((axes, ids))
}
