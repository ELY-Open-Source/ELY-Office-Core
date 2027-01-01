use std::collections::BTreeMap;

use eoc_model::{ThemeColor, ThemeColor::*};
use roxmltree::Node;

use super::{Mapping, Palette, SLOTS, drawing_name, preset};
use crate::word::{whitespace, wrapper, xml_space};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, Result};

type Rgb = [f64; 3];

fn hex(value: &str) -> Result<Rgb> {
    let text = value.trim_ascii();
    if text.len() != 6 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::InvalidPackage);
    }
    let parsed = u32::from_str_radix(text, 16).map_err(|_| Error::InvalidPackage)?;
    let [_, red, green, blue] = parsed.to_be_bytes();
    Ok(normalize([red, green, blue]))
}

fn normalize(bytes: [u8; 3]) -> Rgb {
    bytes.map(|value| f64::from(value) / 255.0)
}

fn encode(value: f64) -> f64 {
    let value = value.clamp(0., 1.);
    if value <= 0.0031308 {
        value * 12.92
    } else {
        1.055 * value.powf(1. / 2.4) - 0.055
    }
}

fn linear(value: f64) -> f64 {
    if value <= 0.04045 {
        value / 12.92
    } else {
        ((value + 0.055) / 1.055).powf(2.4)
    }
}

fn ratio(raw: &str, class: Conformance) -> Result<f64> {
    let raw = raw.trim_ascii();
    if let Some(number) = raw.strip_suffix('%') {
        if !number
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'.'))
        {
            return Err(Error::InvalidPackage);
        }
        let n = number.parse::<f64>().map_err(|_| Error::InvalidPackage)?;
        if !n.is_finite() || n.abs() > i32::MAX as f64 {
            return Err(Error::InvalidPackage);
        }
        Ok(n / 100.)
    } else if class == Conformance::Transitional {
        let n = raw.parse::<i32>().map_err(|_| Error::InvalidPackage)?;
        Ok(f64::from(n) / 100_000.)
    } else {
        Err(Error::InvalidPackage)
    }
}

fn angle(raw: &str, offset: bool) -> Result<f64> {
    let n = raw
        .trim_ascii()
        .parse::<i32>()
        .map_err(|_| Error::InvalidPackage)?;
    if !offset && !(0..21_600_000).contains(&n) {
        return Err(Error::InvalidPackage);
    }
    Ok(f64::from(n) / 21_600_000.)
}

fn rgb([hue, saturation, luminance]: Rgb) -> Rgb {
    let l = luminance.clamp(0., 1.);
    let scale = saturation.clamp(0., 1.) * l.min(1. - l);
    [0., 8., 4.].map(|channel| {
        let phase = (channel + 12. * hue).rem_euclid(12.);
        l - scale * (phase - 3.).min(9. - phase).clamp(-1., 1.)
    })
}

fn hsl([r, g, b]: Rgb) -> Rgb {
    let high = r.max(g).max(b);
    let low = r.min(g).min(b);
    let l = (high + low) / 2.;
    let delta = high - low;
    if delta <= f64::EPSILON {
        return [0., 0., l];
    }
    let hue = if high == r {
        (g - b) / delta
    } else if high == g {
        (b - r) / delta + 2.
    } else {
        (r - g) / delta + 4.
    };
    [
        hue.rem_euclid(6.) / 6.,
        delta / (1. - (2. * l - 1.).abs()),
        l,
    ]
}

// MS-OI29500 §2.1.72: Word modifies HSL luminance, with tint taking precedence over shade.
pub(in crate::word) fn word_color(
    base: [u8; 3],
    tint: Option<&str>,
    shade: Option<&str>,
) -> Result<[u8; 3]> {
    let Some(raw) = tint.or(shade) else {
        return Ok(base);
    };
    if raw.len() != 2 || !raw.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Error::InvalidPackage);
    }
    let amount = f64::from(u8::from_str_radix(raw, 16).map_err(|_| Error::InvalidPackage)?) / 255.;
    let mut value = hsl(normalize(base));
    value[2] *= amount;
    if tint.is_some() {
        value[2] += 1. - amount;
    }
    Ok(rgb(value).map(|v| (255. * v.clamp(0., 1.)).round() as u8))
}

/// ECMA-376-1 §18.8.19. The tint of a cell color moves its HSL luminance toward black or white.
pub(crate) fn sheet_tint(base: [u8; 3], tint: f64) -> [u8; 3] {
    let mut value = hsl(normalize(base));
    value[2] = if tint < 0. {
        value[2] * (1. + tint)
    } else {
        value[2] * (1. - tint) + tint
    };
    rgb(value).map(|v| (255. * v.clamp(0., 1.)).round() as u8)
}

fn required<'a>(node: Node<'a, '_>, key: &str) -> Result<&'a str> {
    node.attribute(key).ok_or(Error::InvalidPackage)
}

fn system(node: Node<'_, '_>) -> Result<Option<Rgb>> {
    match required(node, "val")?.trim_ascii() {
        "scrollBar"
        | "background"
        | "activeCaption"
        | "inactiveCaption"
        | "menu"
        | "window"
        | "windowFrame"
        | "menuText"
        | "windowText"
        | "captionText"
        | "activeBorder"
        | "inactiveBorder"
        | "appWorkspace"
        | "highlight"
        | "highlightText"
        | "btnFace"
        | "btnShadow"
        | "grayText"
        | "btnText"
        | "inactiveCaptionText"
        | "btnHighlight"
        | "3dDkShadow"
        | "3dLight"
        | "infoText"
        | "infoBk"
        | "hotLight"
        | "gradientActiveCaption"
        | "gradientInactiveCaption"
        | "menuHighlight"
        | "menuBar" => node.attribute("lastClr").map(hex).transpose(),
        _ => Err(Error::InvalidPackage),
    }
}

fn adjust(key: &str, initial: f64, value: f64) -> f64 {
    if key.ends_with("Mod") {
        initial * value
    } else if key.ends_with("Off") {
        initial + value
    } else {
        value
    }
    .clamp(0., 1.)
}

// ECMA-376-1 §20.1.2.3. Tint and shade mix linear channels, channel modulation uses sRGB.
fn transforms(node: Node<'_, '_>, class: Conformance, mut value: Rgb) -> Result<Option<Rgb>> {
    let mut alpha = 1.;
    for transform in
        xml::children(node).filter(|n| n.tag_name().namespace() == Some(class.drawing()))
    {
        let key = transform.tag_name().name();
        let percentage = || ratio(required(transform, "val")?, class);
        match key {
            "shade" | "tint" => {
                let p = percentage()?;
                if !(0.0..=1.0).contains(&p) {
                    return Err(Error::InvalidPackage);
                }
                let white = if key == "tint" { 1. - p } else { 0. };
                value = value.map(|v| encode(linear(v) * p + white));
            }
            "red" | "redOff" | "redMod" | "green" | "greenOff" | "greenMod" | "blue"
            | "blueOff" | "blueMod" => {
                let i = match key.as_bytes()[0] {
                    b'r' => 0,
                    b'g' => 1,
                    _ => 2,
                };
                value[i] = adjust(key, value[i], percentage()?);
            }
            "hue" | "hueMod" | "hueOff" | "sat" | "satMod" | "satOff" | "lum" | "lumMod"
            | "lumOff" | "comp" => {
                let mut state = hsl(value);
                if key == "comp" {
                    state[0] = (state[0] + 0.5) % 1.;
                } else {
                    let i = match key.as_bytes()[0] {
                        b'h' => 0,
                        b's' => 1,
                        _ => 2,
                    };
                    let n = if matches!(key, "hue" | "hueOff") {
                        angle(required(transform, "val")?, key == "hueOff")?
                    } else {
                        percentage()?
                    };
                    state[i] = adjust(key, state[i], n);
                }
                value = rgb(state);
            }
            "alpha" | "alphaOff" | "alphaMod" => alpha = adjust(key, alpha, percentage()?),
            "inv" => value = value.map(|v| 1. - v),
            "gamma" => value = value.map(encode),
            "invGamma" => value = value.map(linear),
            _ => return Ok(None),
        }
    }
    Ok((alpha == 1.).then_some(value))
}

fn base(node: Node<'_, '_>, class: Conformance) -> Result<Option<Rgb>> {
    let part = |key| ratio(required(node, key)?, class);
    Ok(Some(match node.tag_name().name() {
        "srgbClr" => hex(required(node, "val")?)?,
        "sysClr" => return system(node),
        "scrgbClr" => [part("r")?, part("g")?, part("b")?].map(encode),
        "hslClr" => rgb([
            angle(required(node, "hue")?, false)?,
            part("sat")?,
            part("lum")?,
        ]),
        "prstClr" => normalize(
            preset::rgb(required(node, "val")?.trim_ascii()).ok_or(Error::InvalidPackage)?,
        ),
        _ => return Ok(None),
    }))
}

/// The octets of a color that names no theme slot, before its transforms.
pub(crate) fn explicit(node: Node<'_, '_>, class: Conformance) -> Result<Option<[u8; 3]>> {
    Ok(base(node, class)?.map(|rgb| rgb.map(|v| (255. * v.clamp(0., 1.)).round() as u8)))
}

fn reference(value: &str, mapping: &Mapping) -> Result<Option<ThemeColor>> {
    match value.trim_ascii() {
        "tx1" => Ok(Some(mapping[&Dark1])),
        "bg1" => Ok(Some(mapping[&Light1])),
        "tx2" => Ok(Some(mapping[&Dark2])),
        "bg2" => Ok(Some(mapping[&Light2])),
        "phClr" => Ok(None),
        token => SLOTS
            .into_iter()
            .find(|&slot| drawing_name(slot) == token)
            .map(Some)
            .ok_or(Error::InvalidPackage),
    }
}

pub(super) fn single(
    node: Node<'_, '_>,
    class: Conformance,
    palette: &Palette,
    placeholder: Option<[u8; 3]>,
) -> Result<Option<[u8; 3]>> {
    let start = if node.has_tag_name((class.drawing(), "schemeClr")) {
        let same = SLOTS.into_iter().map(|k| (k, k)).collect();
        match reference(required(node, "val")?, &same)? {
            Some(slot) => palette.get(&slot).copied(),
            None => placeholder,
        }
        .map(normalize)
    } else {
        base(node, class)?
    };
    let Some(start) = start else {
        return Ok(None);
    };
    let color = transforms(node, class, start)?;
    Ok(color.map(|rgb| rgb.map(|v| (255. * v.clamp(0., 1.)).round() as u8)))
}

// Resolve at most twelve color slots. A stalled pass is a circular scheme reference.
pub(super) fn resolve(
    slots: &BTreeMap<ThemeColor, Node<'_, '_>>,
    class: Conformance,
    mapping: &Mapping,
) -> Result<Palette> {
    let mut done = BTreeMap::new();
    while done.len() != SLOTS.len() {
        let count = done.len();
        for (&slot, &node) in slots {
            if done.contains_key(&slot) {
                continue;
            }
            let original = if node.has_tag_name((class.drawing(), "schemeClr")) {
                match reference(required(node, "val")?, mapping)? {
                    Some(dependency) => {
                        let Some(&color) = done.get(&dependency) else {
                            continue;
                        };
                        color
                    }
                    None => None,
                }
            } else {
                base(node, class)?
            };
            let value = match original {
                Some(color) => transforms(node, class, color)?,
                None => None,
            };
            done.insert(slot, value);
        }
        if done.len() == count {
            return Err(Error::InvalidPackage);
        }
    }
    Ok(done
        .into_iter()
        .filter_map(|(slot, value)| {
            value.map(|rgb| (slot, rgb.map(|v| (255. * v.clamp(0., 1.)).round() as u8)))
        })
        .collect())
}

fn rename(node: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
    let range = node.range();
    let source = &node.document().input_text()[range.clone()];
    let old = node.tag_name().name();
    let name = source[1..]
        .split(|c| xml_space(c) || c == '>' || c == '/')
        .next()
        .ok_or(Error::InvalidXml)?;
    let prefix = name.strip_suffix(old).ok_or(Error::InvalidXml)?;
    let local = range.start + 1 + prefix.len();
    edits.replace(local..local + old.len(), "srgbClr".into());
    if !source.ends_with("/>") {
        let end = source.rfind("</").ok_or(Error::InvalidXml)?;
        let local = range.start + end + 2 + prefix.len();
        edits.replace(local..local + old.len(), "srgbClr".into());
    }
    Ok(())
}

pub(super) fn write(
    node: Node<'_, '_>,
    class: Conformance,
    rgb: [u8; 3],
    edits: &mut Edits,
) -> Result<()> {
    if node.children().any(wrapper) || node.parent_element() != xml::parent(node) {
        return Err(Error::Unrepresentable);
    }
    if node.has_children() {
        let supported = match node.tag_name().name() {
            "schemeClr" => transforms(node, class, [0.; 3])?.is_some(),
            _ => match base(node, class)? {
                Some(value) => transforms(node, class, value)?.is_some(),
                None => false,
            },
        };
        if !supported {
            return Err(Error::Unrepresentable);
        }
        for transform in node
            .children()
            .filter(|n| n.tag_name().namespace() == Some(class.drawing()))
        {
            if !transform.children().all(whitespace)
                || transform
                    .attributes()
                    .any(|a| a.namespace().is_some() || a.name() != "val")
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(transform.range(), String::new());
        }
    }
    let keys: &[&str] = match node.tag_name().name() {
        "srgbClr" | "schemeClr" | "prstClr" => &["val"],
        "sysClr" => &["val", "lastClr"],
        "scrgbClr" => &["r", "g", "b"],
        "hslClr" => &["hue", "sat", "lum"],
        _ => return Err(Error::Unrepresentable),
    };
    let [r, g, b] = rgb;
    let value = format!("{r:02X}{g:02X}{b:02X}");
    if !node.has_tag_name((class.drawing(), "srgbClr")) {
        rename(node, edits)?;
    }
    let attr = node.attribute_node(keys[0]).ok_or(Error::InvalidPackage)?;
    if keys[0] == "val" {
        edits.replace(attr.range_value(), value);
    } else {
        if node.has_attribute("val") {
            return Err(Error::Unrepresentable);
        }
        edits.replace(attr.range(), format!(r#"val="{value}""#));
    }
    for &key in &keys[1..] {
        if let Some(attr) = node.attribute_node(key) {
            edits.replace(attr.range(), String::new());
        }
    }
    Ok(())
}
