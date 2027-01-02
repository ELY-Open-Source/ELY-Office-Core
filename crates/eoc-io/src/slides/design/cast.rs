//! Effects of shapes, ECMA-376 Part 1 §20.1.8.
use eoc_model::{ChartColor, Effects, Glow, InnerShadow, Reflection, Shadow};

use super::style::{Recipe, recipe};
use super::*;

pub(super) const ANCHORS: [(&str, [u8; 2]); 9] = [
    ("tl", [0, 0]),
    ("t", [1, 0]),
    ("tr", [2, 0]),
    ("l", [0, 1]),
    ("ctr", [1, 1]),
    ("r", [2, 1]),
    ("bl", [0, 2]),
    ("b", [1, 2]),
    ("br", [2, 2]),
];

/// The effects of a list with the colors that the theme or a style still decides.
#[derive(Clone, Default)]
pub(super) struct Cast {
    shadow: Option<(Shadow, Recipe)>,
    glow: Option<(u64, Recipe)>,
    inner: Option<(InnerShadow, Recipe)>,
    /// What needs no color.
    plain: Effects,
    /// Nothing in the list is left out.
    pub complete: bool,
}

impl Cast {
    /// A list that casts nothing at all.
    pub fn is_empty(&self) -> bool {
        self.complete
            && self.shadow.is_none()
            && self.glow.is_none()
            && self.inner.is_none()
            && self.plain == Effects::default()
    }

    /// None when a color is not known.
    pub fn resolve(
        &self,
        theme: Option<&Theme>,
        supplied: Option<&ChartColor>,
    ) -> Option<(Option<Shadow>, Effects)> {
        let color = |recipe: &Recipe| recipe.color(theme, supplied);
        let shadow = match &self.shadow {
            Some((shadow, recipe)) => Some(Shadow {
                rgba: color(recipe)?,
                ..*shadow
            }),
            None => None,
        };
        let mut effects = self.plain;
        if let Some((radius_emu, recipe)) = &self.glow {
            effects.glow = Some(Glow {
                radius_emu: *radius_emu,
                rgba: color(recipe)?,
            });
        }
        if let Some((inner, recipe)) = &self.inner {
            effects.inner_shadow = Some(InnerShadow {
                rgba: color(recipe)?,
                ..*inner
            });
        }
        Some((shadow, effects))
    }
}

fn share(node: Node<'_, '_>, name: &str, default: i32) -> Option<i32> {
    let Some(raw) = node.attribute(name).map(str::trim) else {
        return Some(default);
    };
    let (raw, sign) = raw.strip_prefix('-').map_or((raw, 1), |rest| (rest, -1));
    let amount = i32::try_from(percentage(raw).ok()?).ok()?;
    Some(sign * amount)
}

fn offset(node: Node<'_, '_>) -> Result<[i64; 2]> {
    let distance = numeric::<u32>(node, "dist")?.unwrap_or(0);
    let direction = f64::from(numeric::<i32>(node, "dir")?.unwrap_or(0)) / 60_000.;
    let (sin, cos) = direction.to_radians().sin_cos();
    Ok([cos, sin].map(|part| (f64::from(distance) * part).round() as i64))
}

/// None for a shadow that is not understood in full.
fn outer(node: Node<'_, '_>) -> Result<Option<Shadow>> {
    let anchor = node.attribute("algn").unwrap_or("b");
    let anchor = ANCHORS.iter().find(|(name, _)| *name == anchor);
    let (Some((_, anchor)), Some(wide), Some(high)) = (
        anchor,
        share(node, "sx", 100_000),
        share(node, "sy", 100_000),
    ) else {
        return Ok(None);
    };
    let skew = [
        numeric::<i32>(node, "kx")?.unwrap_or(0),
        numeric::<i32>(node, "ky")?.unwrap_or(0),
    ];
    // At a right angle the shadow would be endless.
    if skew.iter().any(|angle| angle.unsigned_abs() >= 90 * 60_000) {
        return Ok(None);
    }
    Ok(Some(Shadow {
        offset_emu: offset(node)?,
        blur_emu: numeric(node, "blurRad")?.unwrap_or(0),
        scale: [wide, high],
        skew,
        anchor: *anchor,
        turns: boolean(node, "rotWithShape")?.unwrap_or(true),
        ..Shadow::default()
    }))
}

/// Only the upright mirror picture below the object, as all presets of PowerPoint have it.
fn reflection(node: Node<'_, '_>) -> Result<Option<Reflection>> {
    let part = |name, default| share(node, name, default).and_then(|n| u32::try_from(n).ok());
    let parts = [
        part("stPos", 0),
        part("endPos", 100_000),
        part("stA", 100_000),
        part("endA", 0),
    ];
    let angle = |name, default: i32| -> Result<i32> { Ok(numeric(node, name)?.unwrap_or(default)) };
    let upright = share(node, "sx", 100_000) == Some(100_000)
        && share(node, "sy", 100_000) == Some(-100_000)
        && angle("kx", 0)? == 0
        && angle("ky", 0)? == 0
        && angle("fadeDir", 5_400_000)? == 5_400_000
        && (angle("dir", 0)? == 5_400_000 || numeric::<u32>(node, "dist")?.unwrap_or(0) == 0)
        && matches!(node.attribute("algn").unwrap_or("b"), "bl" | "b" | "br")
        && boolean(node, "rotWithShape")? == Some(false);
    let [Some(start), Some(end), Some(first), Some(last)] = parts else {
        return Ok(None);
    };
    Ok(upright.then_some(Reflection {
        distance_emu: numeric(node, "dist")?.unwrap_or(0),
        blur_emu: numeric(node, "blurRad")?.unwrap_or(0),
        places: [start, end],
        strengths: [first, last],
    }))
}

/// Reads the effects that are drawn. The others leave the list incomplete.
pub(super) fn read(list: Node<'_, '_>, class: Conformance) -> Result<Cast> {
    let mut cast = Cast {
        complete: true,
        ..Cast::default()
    };
    for node in xml::children(list).filter(Node::is_element) {
        let known = match node.tag_name().name() {
            _ if node.tag_name().namespace() != Some(class.drawing()) => false,
            "outerShdw" => {
                cast.shadow = outer(node)?.zip(recipe(node, class)?);
                cast.shadow.is_some()
            }
            "glow" => {
                let radius = numeric(node, "rad")?.unwrap_or(0);
                cast.glow = recipe(node, class)?.map(|color| (radius, color));
                cast.glow.is_some()
            }
            "innerShdw" => {
                let inner = InnerShadow {
                    offset_emu: offset(node)?,
                    blur_emu: numeric(node, "blurRad")?.unwrap_or(0),
                    rgba: [0; 4],
                };
                cast.inner = recipe(node, class)?.map(|color| (inner, color));
                cast.inner.is_some()
            }
            "softEdge" => {
                cast.plain.soft_edge_emu = numeric(node, "rad")?.ok_or(Error::InvalidXml)?;
                true
            }
            "reflection" => {
                cast.plain.reflection = reflection(node)?;
                cast.plain.reflection.is_some()
            }
            _ => false,
        };
        cast.complete &= known;
    }
    Ok(cast)
}

/// Whether a list holds nothing but effects that are drawn.
pub(in crate::slides) fn complete(list: Node<'_, '_>, class: Conformance) -> Result<bool> {
    Ok(read(list, class)?.complete)
}

/// The effects in the order that the schema asks for. `color` writes a color.
pub(in crate::slides) fn list(
    class: Conformance,
    shadow: Option<&Shadow>,
    effects: &Effects,
    color: impl Fn([u8; 4]) -> String,
) -> String {
    let mut text = String::new();
    if let Some(glow) = effects.glow {
        let color = color(glow.rgba);
        text.push_str(&format!(
            r#"<a:glow rad="{}">{color}</a:glow>"#,
            glow.radius_emu
        ));
    }
    if let Some(inner) = effects.inner_shadow {
        let (distance, direction) = polar(inner.offset_emu);
        let color = color(inner.rgba);
        text.push_str(&format!(
            r#"<a:innerShdw blurRad="{}" dist="{distance}" dir="{direction}">{color}</a:innerShdw>"#,
            inner.blur_emu
        ));
    }
    if let Some(shadow) = shadow {
        text.push_str(&write(class, shadow, &color(shadow.rgba)));
    }
    if let Some(mirror) = effects.reflection {
        let [start, end] = mirror.places.map(|n| measure(class, n));
        let [first, last] = mirror.strengths.map(|n| measure(class, n));
        text.push_str(&format!(
            r#"<a:reflection blurRad="{}" stA="{first}" stPos="{start}" endA="{last}" endPos="{end}" dist="{}" dir="5400000" sy="-{}" algn="bl" rotWithShape="0"/>"#,
            mirror.blur_emu,
            mirror.distance_emu,
            measure(class, 100_000)
        ));
    }
    if effects.soft_edge_emu > 0 {
        text.push_str(&format!(r#"<a:softEdge rad="{}"/>"#, effects.soft_edge_emu));
    }
    text
}

fn polar(offset_emu: [i64; 2]) -> (u64, u32) {
    let [x, y] = offset_emu.map(|n| n as f64);
    let direction = (y.atan2(x).to_degrees().rem_euclid(360.) * 60_000.).round() as u32;
    (x.hypot(y).round() as u64, direction % (360 * 60_000))
}

/// An outer shadow with everything that it does not leave at its default.
fn write(class: Conformance, shadow: &Shadow, color: &str) -> String {
    let (distance, direction) = polar(shadow.offset_emu);
    let mut text = String::from("<a:outerShdw");
    let mut add = |name: &str, value: String| {
        text.push_str(&format!(r#" {name}="{value}""#));
    };
    if shadow.blur_emu > 0 {
        add("blurRad", shadow.blur_emu.to_string());
    }
    if shadow.offset_emu != [0; 2] {
        add("dist", distance.to_string());
        add("dir", direction.to_string());
    }
    for (name, value) in ["sx", "sy"].into_iter().zip(shadow.scale) {
        if value != 100_000 {
            let sign = if value < 0 { "-" } else { "" };
            add(
                name,
                format!("{sign}{}", measure(class, value.unsigned_abs())),
            );
        }
    }
    for (name, value) in ["kx", "ky"].into_iter().zip(shadow.skew) {
        if value != 0 {
            add(name, value.to_string());
        }
    }
    let anchor = ANCHORS.iter().find(|(_, anchor)| *anchor == shadow.anchor);
    if let Some((name, _)) = anchor.filter(|(name, _)| *name != "b") {
        add("algn", (*name).to_owned());
    }
    if !shadow.turns {
        add("rotWithShape", "0".to_owned());
    }
    text.push_str(&format!(">{color}</a:outerShdw>"));
    text
}
