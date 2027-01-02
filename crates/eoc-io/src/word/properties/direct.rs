use eoc_model::{
    CharacterStyle, ComplexValues, Emphasis, Ligatures, Script, Strike, StyleId, StyleKind,
    Underline,
};

use super::*;

const PALETTE: [(&str, [u8; 3]); 16] = [
    ("black", [0, 0, 0]),
    ("blue", [0, 0, 255]),
    ("cyan", [0, 255, 255]),
    ("green", [0, 255, 0]),
    ("magenta", [255, 0, 255]),
    ("red", [255, 0, 0]),
    ("yellow", [255, 255, 0]),
    ("white", [255, 255, 255]),
    ("darkBlue", [0, 0, 128]),
    ("darkCyan", [0, 128, 128]),
    ("darkGreen", [0, 128, 0]),
    ("darkMagenta", [128, 0, 128]),
    ("darkRed", [128, 0, 0]),
    ("darkYellow", [128, 128, 0]),
    ("darkGray", [128, 128, 128]),
    ("lightGray", [192, 192, 192]),
];

fn rgb(value: &str) -> Option<[u8; 3]> {
    if value.len() != 6 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let [_, r, g, b] = u32::from_str_radix(value, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

pub(super) fn child<'a, 'i>(node: Node<'a, 'i>, w: &str, name: &str) -> Option<Node<'a, 'i>> {
    xml::children(node).find(|n| n.has_tag_name((w, name)))
}

fn val<'a>(pr: Node<'a, '_>, w: &str, key: &str) -> Option<&'a str> {
    child(pr, w, key)?.attribute((w, "val"))
}

pub(in crate::word) fn common_font<'a>(font: Node<'a, '_>, w: &str) -> Option<&'a str> {
    let ascii = font.attribute((w, "ascii"))?;
    if ascii.trim().is_empty()
        || ["hAnsi", "eastAsia", "cs"]
            .iter()
            .any(|&k| font.attribute((w, k)) != Some(ascii))
        || font
            .attributes()
            .any(|a| a.namespace() == Some(w) && a.name().to_ascii_lowercase().ends_with("theme"))
    {
        return None;
    }
    Some(ascii)
}

const UNDERLINES: [(&str, Underline); 18] = [
    ("none", Underline::None),
    ("single", Underline::Single),
    ("double", Underline::Double),
    ("words", Underline::Words),
    ("thick", Underline::Heavy),
    ("dotted", Underline::Dotted),
    ("dottedHeavy", Underline::DottedHeavy),
    ("dash", Underline::Dash),
    ("dashedHeavy", Underline::DashHeavy),
    ("dashLong", Underline::DashLong),
    ("dashLongHeavy", Underline::DashLongHeavy),
    ("dotDash", Underline::DotDash),
    ("dashDotHeavy", Underline::DotDashHeavy),
    ("dotDotDash", Underline::DotDotDash),
    ("dashDotDotHeavy", Underline::DotDotDashHeavy),
    ("wave", Underline::Wavy),
    ("wavyHeavy", Underline::WavyHeavy),
    ("wavyDouble", Underline::WavyDouble),
];

const SIGNS: [(&str, Emphasis); 5] = [
    ("none", Emphasis::None),
    ("dot", Emphasis::Dot),
    ("comma", Emphasis::Comma),
    ("circle", Emphasis::Circle),
    ("underDot", Emphasis::UnderDot),
];

/// The value of `w14:ligatures` for these kinds, [MS-DOCX] 2.5.1.30.
pub(super) fn ligatures_name(ligatures: Ligatures) -> String {
    let kinds = [
        (ligatures.standard, "standard"),
        (ligatures.contextual, "contextual"),
        (ligatures.historical, "historical"),
        (ligatures.discretional, "discretional"),
    ];
    let named: Vec<_> = kinds
        .iter()
        .filter_map(|(on, name)| on.then_some(*name))
        .collect();
    match named.as_slice() {
        [] => "none".to_owned(),
        [_, _, _, _] => "all".to_owned(),
        [first, others @ ..] => others.iter().fold((*first).to_owned(), |mut text, name| {
            text.push_str(&name[..1].to_uppercase());
            text + &name[1..]
        }),
    }
}

fn ligatures(name: &str) -> Option<Ligatures> {
    (0..16)
        .map(|bits| Ligatures {
            standard: bits & 1 != 0,
            contextual: bits & 2 != 0,
            historical: bits & 4 != 0,
            discretional: bits & 8 != 0,
        })
        .find(|kinds| ligatures_name(*kinds) == name)
}

pub(super) fn emphasis_name(emphasis: Emphasis) -> &'static str {
    let same = |(_, known): &&(&str, Emphasis)| *known == emphasis;
    SIGNS.iter().find(same).map_or("none", |(name, _)| name)
}

pub(super) fn underline_name(line: Underline) -> Option<&'static str> {
    let same = |(_, known): &&(&str, Underline)| *known == line;
    UNDERLINES.iter().find(same).map(|(name, _)| *name)
}

fn half_points(raw: &str) -> Result<i32> {
    if let Ok(value) = raw.trim_ascii().parse() {
        return Ok(value);
    }
    let twips = crate::word::sections::measure(Some(raw), 0i32)?;
    if twips % 10 != 0 {
        return Err(Error::Unrepresentable);
    }
    Ok(twips / 10)
}

/// In hundredths of a point.
pub(in crate::word) fn font_size(raw: &str) -> Result<NonZeroU32> {
    let points = half_points(raw)?;
    if !(2..=3277).contains(&points) {
        return Err(Error::InvalidPackage);
    }
    NonZeroU32::new(points as u32 * 50).ok_or(Error::InvalidPackage)
}

/// The set of values for complex scripts. One that cannot be read counts as missing, because most text
/// never uses them.
pub(in crate::word) fn complex_values(pr: Node<'_, '_>, w: &str) -> ComplexValues {
    let value = |name| child(pr, w, name).map(|n| n.attribute((w, "val")));
    let bit = |name| value(name).and_then(|raw| crate::word::sections::on(raw, true).ok());
    let size = value("szCs").flatten();
    ComplexValues {
        size_hundredths_pt: size.and_then(|raw| font_size(raw).ok()),
        bold: bit("bCs"),
        italic: bit("iCs"),
    }
}

/// The properties of a run or a paragraph mark. Word keeps a second size, weight and slant for runs of
/// complex scripts, whatever their letters are.
pub(in crate::word) fn run(pr: Node<'_, '_>, w: &str) -> Result<Format> {
    let on = |name| {
        let flag = child(pr, w, name).map(|n| n.attribute((w, "val")));
        flag.map_or(Ok(false), |value| crate::word::sections::on(value, true))
    };
    read(pr, w, on("cs")? || on("rtl")?)
}

/// The properties of a style. Its second set is handed down apart from these, see [`complex_values`].
pub(in crate::word) fn usual(pr: Node<'_, '_>, w: &str) -> Result<Format> {
    read(pr, w, false)
}

fn read(pr: Node<'_, '_>, w: &str, complex: bool) -> Result<Format> {
    use crate::word::sections::{measure, on, one};
    let bit = |name| {
        one(pr, w, name)?
            .map(|n| on(n.attribute((w, "val")), true))
            .transpose()
    };
    let number = |name| {
        one(pr, w, name)?
            .map(|n| n.attribute((w, "val")).ok_or(Error::InvalidPackage))
            .transpose()
    };
    let spacing = number("spacing")?
        .map(|s| measure(Some(s), 0i32))
        .transpose()?;
    let position = number("position")?.map(half_points).transpose()?;
    let kern = number("kern")?
        .map(half_points)
        .transpose()?
        .map(u32::try_from)
        .transpose()
        .map_err(|_| Error::InvalidPackage)?;
    let width_percent = number("w")?
        .map(|raw| {
            let text = raw.trim_ascii();
            text.strip_suffix('%')
                .unwrap_or(text)
                .parse::<u16>()
                .ok()
                .filter(|n| (1..=600).contains(n))
                .ok_or(Error::InvalidPackage)
        })
        .transpose()?;
    let family = child(pr, w, "rFonts")
        .and_then(|font| common_font(font, w))
        .map(str::to_owned);
    let language = one(pr, w, "lang")?
        .and_then(|lang| lang.attribute((w, "val")))
        .map(str::to_owned);
    // Beside a theme color, tinted or not, Word keeps the color that it comes to.
    let color_rgb = child(pr, w, "color")
        .and_then(|c| c.attribute((w, "val")))
        .and_then(rgb);
    let [size, bold, italic] = if complex {
        ["szCs", "bCs", "iCs"]
    } else {
        ["sz", "b", "i"]
    };
    let size = number(size)?.map(font_size).transpose()?;
    let highlight_rgb = match val(pr, w, "highlight") {
        Some(name) => PALETTE.iter().find(|(s, _)| name == *s).map(|(_, c)| *c),
        None => child(pr, w, "shd")
            .filter(|s| {
                s.attribute((w, "val")) == Some("clear") && !s.has_attribute((w, "themeFill"))
            })
            .and_then(|s| s.attribute((w, "fill")))
            .and_then(rgb),
    };
    let script = match val(pr, w, "vertAlign") {
        Some("baseline") => Some(Script::Baseline),
        Some("superscript") => Some(Script::Superscript),
        Some("subscript") => Some(Script::Subscript),
        _ => None,
    };
    let line = one(pr, w, "u")?;
    let underline = line
        .and_then(|n| n.attribute((w, "val")))
        .and_then(|name| UNDERLINES.iter().find(|(known, _)| *known == name))
        .map(|(_, line)| *line);
    let strike = match (bit("dstrike")?, bit("strike")?) {
        (Some(true), _) => Some(Strike::Double),
        (_, Some(true)) => Some(Strike::Single),
        (None, None) => None,
        _ => Some(Strike::None),
    };
    Ok(Format {
        underline,
        underline_rgb: line.and_then(|n| n.attribute((w, "color"))).and_then(rgb),
        strike,
        caps: bit("caps")?,
        small_caps: bit("smallCaps")?,
        ligatures: val(pr, W14, "ligatures").and_then(ligatures),
        emphasis: val(pr, w, "em")
            .and_then(|name| SIGNS.iter().find(|(known, _)| *known == name))
            .map(|(_, emphasis)| *emphasis),
        rtl: bit("rtl")?,
        spacing,
        position,
        kern,
        width_percent,
        language,
        snap_to_grid: bit("snapToGrid")?,
        font_family: family,
        font_size_hundredths_pt: size,
        bold: bit(bold)?,
        italic: bit(italic)?,
        hidden: bit("vanish")?,
        color_rgb,
        script,
        highlight_rgb,
        ..Format::default()
    })
}

pub(super) fn style(
    model: &Model,
    pr: Node<'_, '_>,
    w: &str,
    kind: StyleKind,
) -> Result<Option<StyleId>> {
    let tag = match kind {
        StyleKind::Character => "rStyle",
        StyleKind::Paragraph => "pStyle",
    };
    let Some(key) = val(pr, w, tag) else {
        return Ok(None);
    };
    let Some(id) = model.style_by_key(key) else {
        return Ok(None);
    };
    if model.named_style(id)?.is_some_and(|info| info.kind == kind) {
        Ok(Some(id))
    } else {
        Ok(None)
    }
}

pub(in crate::word) fn record(
    model: &mut Model,
    id: ObjectId,
    p: Node<'_, '_>,
    segments: &[Segment<'_, '_>],
    w: &str,
    default: Option<StyleId>,
    budget: &mut usize,
) -> Result<()> {
    let paragraph = match child(p, w, "pPr") {
        Some(pr) => paragraph_style(model, pr, w, default)?,
        None => default,
    };
    if paragraph.is_some() {
        model.set_style(id, paragraph)?;
    }
    let mut formatted = Vec::new();
    let mut characters: Vec<CharacterStyle> = Vec::new();
    for group in segments.chunk_by(|a, b| a.node.parent_element() == b.node.parent_element()) {
        let bytes = group[0].bytes.start..group[group.len() - 1].bytes.end;
        if bytes.is_empty() {
            continue;
        }
        let Some(pr) = group[0]
            .node
            .parent_element()
            .and_then(|r| child(r, w, "rPr"))
        else {
            continue;
        };
        if let Some(style) = style(model, pr, w, StyleKind::Character)? {
            if let Some(previous) = characters.last_mut()
                && previous.style == style
                && previous.bytes.end == bytes.start
            {
                previous.bytes.end = bytes.end;
            } else {
                charge(budget, size_of::<CharacterStyle>())?;
                characters.push(CharacterStyle {
                    bytes: bytes.clone(),
                    style,
                });
            }
        }
        let format = run(pr, w)?;
        if format != Format::default() {
            charge(budget, size_of::<TextFormat>() + format_bytes(&format))?;
            formatted.push(TextFormat { bytes, format });
        }
    }
    if !formatted.is_empty() {
        model.record_text_formats(id, &formatted)?;
    }
    let mark = child(p, w, "pPr")
        .and_then(|pr| child(pr, w, "rPr"))
        .map(|pr| run(pr, w))
        .transpose()?
        .unwrap_or_default();
    if mark != Format::default() || !characters.is_empty() {
        charge(budget, format_bytes(&mark))?;
        let mut props = model.paragraph_properties(id)?.clone();
        props.mark = mark;
        props.characters = characters;
        model.set_paragraph_properties(id, props)?;
    }
    Ok(())
}

pub(super) fn highlight(rgb: [u8; 3]) -> Property {
    if let Some((name, _)) = PALETTE.iter().find(|(_, color)| *color == rgb) {
        Property::set("highlight", *name)
    } else {
        let [r, g, b] = rgb;
        Property::set("shd", format!("{r:02X}{g:02X}{b:02X}"))
    }
}

pub(super) fn changes(old: &Format, new: &Format) -> Result<Vec<Property>> {
    let mut result = Vec::new();
    let previous = run_properties(old)?;
    let mut target = run_properties(new)?;
    for &name in RUN_ORDER {
        let old = previous.iter().find(|p| p.name == name);
        let new = target.iter_mut().find(|p| p.name == name);
        let state = |p: Option<&Property>| p.map(|p| (p.value.clone(), p.second.clone()));
        if state(old) == state(new.as_deref()) {
            continue;
        }
        let second = old
            .and_then(|p| p.second.as_ref())
            .map(|(key, _)| (*key, None));
        result.push(match new {
            Some(new) => Property {
                name,
                value: new.value.take(),
                second: new.second.take(),
            },
            None => Property {
                name,
                value: None,
                second,
            },
        });
    }
    Ok(result)
}
