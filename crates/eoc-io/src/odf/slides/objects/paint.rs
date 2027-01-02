use super::*;
use crate::xml::{escape, parse};
use eoc_model::{Fill, LineJoin, Shadow, Stroke};

fn family<'a>(frame: Node<'a, '_>) -> (&'static str, &'static str, &'a str) {
    match frame.attribute((PRESENTATION, "style-name")) {
        Some(name) => ("presentation", PRESENTATION, name),
        None => (
            "graphic",
            DRAW,
            frame.attribute((DRAW, "style-name")).unwrap_or(""),
        ),
    }
}

fn color(raw: &str) -> Option<[u8; 4]> {
    let value = raw.strip_prefix('#')?;
    if value.len() != 6 || !value.is_ascii() {
        return None;
    }
    Some([
        u8::from_str_radix(&value[..2], 16).ok()?,
        u8::from_str_radix(&value[2..4], 16).ok()?,
        u8::from_str_radix(&value[4..], 16).ok()?,
        255,
    ])
}

fn alpha(raw: &str) -> Option<u8> {
    let percentage = raw.strip_suffix('%')?.parse::<f64>().ok()?;
    (0.0..=100.)
        .contains(&percentage)
        .then(|| (percentage * 255. / 100.).round() as u8)
}

pub(super) fn inherited<'a>(
    frame: Node<'a, '_>,
    styles: &GraphicStyles<'a, '_>,
) -> BTreeMap<(&'a str, &'a str), &'a str> {
    let (family, _, mut name) = family(frame);
    let mut seen = BTreeSet::new();
    let mut values = BTreeMap::new();
    while seen.insert(name) {
        let Some(Some(style)) = styles.get(&(family, name)) else {
            break;
        };
        if let Some(props) = style
            .children()
            .find(|n| n.has_tag_name((STYLE, "graphic-properties")))
        {
            for attr in props.attributes() {
                if let Some(ns @ (DRAW | SVG)) = attr.namespace() {
                    values.entry((ns, attr.name())).or_insert(attr.value());
                }
            }
        }
        if name.is_empty() {
            break;
        }
        name = style.attribute((STYLE, "parent-style-name")).unwrap_or("");
    }
    values
}

pub(super) fn read(
    frame: Node<'_, '_>,
    styles: &GraphicStyles<'_, '_>,
    turn: transform::Turn,
) -> DrawingStyle {
    let values = inherited(frame, styles);
    let get = |ns: &str, key: &str| values.get(&(ns, key)).copied();
    let mut style = DrawingStyle {
        angle: turn.angle,
        flip_x: turn.flip_x,
        flip_y: turn.flip_y,
        ..Default::default()
    };
    let opacity = get(DRAW, "opacity")
        .filter(|_| get(DRAW, "opacity-name").is_none())
        .and_then(alpha)
        .unwrap_or(255);
    if get(DRAW, "fill") == Some("solid")
        && let Some(mut rgba) = get(DRAW, "fill-color").and_then(color)
    {
        rgba[3] = opacity;
        style.fill = Some(Fill::Solid(rgba));
    } else if frame.children().any(|n| n.has_tag_name((DRAW, "image"))) {
        style.opacity = opacity;
    }
    if get(DRAW, "stroke") == Some("solid")
        && let Some(width_emu) = get(SVG, "stroke-width")
            .and_then(|v| emu(v).ok())
            .and_then(|n| u64::try_from(n).ok())
            .filter(|&n| n > 0)
        && let Some(mut rgba) = get(SVG, "stroke-color").and_then(color)
    {
        rgba[3] = get(SVG, "stroke-opacity").and_then(alpha).unwrap_or(255);
        style.stroke = Some(Stroke { width_emu, rgba });
        style.join = match get(DRAW, "stroke-linejoin") {
            Some("round") => LineJoin::Round,
            Some("bevel") => LineJoin::Bevel,
            _ => LineJoin::default(),
        };
    }
    if get(DRAW, "shadow") == Some("visible")
        && let Some(mut rgba) = get(DRAW, "shadow-color").and_then(color)
        && let Some(x) = get(DRAW, "shadow-offset-x")
            .and_then(|v| emu(v).ok())
            .and_then(|n| i64::try_from(n).ok())
        && let Some(y) = get(DRAW, "shadow-offset-y")
            .and_then(|v| emu(v).ok())
            .and_then(|n| i64::try_from(n).ok())
    {
        rgba[3] = get(DRAW, "shadow-opacity").and_then(alpha).unwrap_or(255);
        style.shadow = Some(Shadow {
            offset_emu: [x, y],
            blur_emu: 0,
            rgba,
            ..Shadow::default()
        });
    }
    style
}

fn rgb([r, g, b, _]: [u8; 4]) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn percent(a: u8) -> String {
    format!("{:.6}%", f64::from(a) * 100. / 255.)
}

type Properties = Vec<(&'static str, &'static str, String)>;

pub(super) fn properties(
    old: &DrawingStyle,
    new: &DrawingStyle,
    image: bool,
    previous: (bool, bool),
    current: (bool, bool),
) -> Result<Properties> {
    let mut out = Properties::new();
    if previous != current {
        let flags = match current {
            (true, true) => "position size",
            (true, false) => "position",
            (false, true) => "size",
            (false, false) => "none",
        };
        out.push((STYLE, "protect", flags.into()));
    }
    check(old.clip == new.clip && old.form == new.form && old.effects == new.effects)?;
    let mut opacity = (new.opacity != old.opacity).then_some(new.opacity);
    if new.opacity != 255
        && (new.opacity != old.opacity
            || new.fill != old.fill
            || new.stroke != old.stroke
            || new.shadow != old.shadow)
    {
        check(image && new.fill.is_none() && new.stroke.is_none() && new.shadow.is_none())?;
    }
    if new.fill != old.fill {
        match new.fill {
            None => {
                out.push((DRAW, "fill", "none".into()));
                opacity = Some(new.opacity);
            }
            Some(Fill::Solid(rgba)) => {
                out.push((DRAW, "fill", "solid".into()));
                out.push((DRAW, "fill-color", rgb(rgba)));
                opacity = Some(rgba[3]);
            }
            _ => return Err(Error::Unrepresentable),
        }
    }
    if let Some(opacity) = opacity {
        out.push((DRAW, "opacity", percent(opacity)));
    }
    if new.stroke != old.stroke {
        if let Some(stroke) = new.stroke {
            out.push((DRAW, "stroke", "solid".into()));
            out.push((SVG, "stroke-width", cm(stroke.width_emu.into())));
            out.push((SVG, "stroke-color", rgb(stroke.rgba)));
            out.push((SVG, "stroke-opacity", percent(stroke.rgba[3])));
        } else {
            out.push((DRAW, "stroke", "none".into()));
        }
    }
    if new.stroke.is_some() && new.join != old.join {
        let name = match new.join {
            LineJoin::Round => "round",
            LineJoin::Bevel => "bevel",
            LineJoin::Miter(_) => "miter",
        };
        out.push((DRAW, "stroke-linejoin", name.into()));
    }
    if new.shadow != old.shadow {
        if let Some(shadow) = new.shadow {
            check(shadow.blur_emu == 0)?;
            out.push((DRAW, "shadow", "visible".into()));
            out.push((DRAW, "shadow-offset-x", cm(shadow.offset_emu[0].into())));
            out.push((DRAW, "shadow-offset-y", cm(shadow.offset_emu[1].into())));
            out.push((DRAW, "shadow-color", rgb(shadow.rgba)));
            out.push((DRAW, "shadow-opacity", percent(shadow.rgba[3])));
        } else {
            out.push((DRAW, "shadow", "hidden".into()));
        }
    }
    Ok(out)
}

fn patch(properties: Node<'_, '_>, values: &Properties, edits: &mut Edits) -> Result<()> {
    for (ns, key, value) in values {
        attribute(properties, ns, key, value, edits)?;
    }
    Ok(())
}

fn xml(values: &Properties) -> Result<String> {
    let source =
        format!(r#"<s:graphic-properties xmlns:s="{STYLE}" xmlns:d="{DRAW}" xmlns:v="{SVG}"/>"#);
    let doc = parse(&source)?;
    let mut edits = Edits::default();
    patch(doc.root_element(), values, &mut edits)?;
    edits.apply(&source)
}

pub(super) fn style(
    frame: Node<'_, '_>,
    graphics: &GraphicStyles<'_, '_>,
    name: &str,
    values: Properties,
    edits: &mut Edits,
) -> Result<String> {
    let (family, ns, old) = family(frame);
    if values.iter().any(|(_, key, _)| *key == "opacity") {
        check(!inherited(frame, graphics).contains_key(&(DRAW, "opacity-name")))?;
    }
    let style = if old.is_empty() {
        None
    } else {
        Some(
            graphics
                .get(&(family, old))
                .copied()
                .flatten()
                .ok_or(Error::Unrepresentable)?,
        )
    };
    let result = if let Some(style) = style.filter(|s| {
        s.parent_element()
            .is_some_and(|p| p.has_tag_name((OFFICE, "automatic-styles")))
    }) {
        check(!style.descendants().filter(Node::is_element).any(|n| {
            n.attributes()
                .any(|a| matches!(a.name(), "id" | "display-name"))
        }))?;
        let mut local = Edits::default();
        attribute(style, STYLE, "name", name, &mut local)?;
        let mut items = style
            .children()
            .filter(|n| n.has_tag_name((STYLE, "graphic-properties")));
        if let Some(props) = items.next() {
            check(items.next().is_none())?;
            patch(props, &values, &mut local)?;
        } else if let Some(first) = style.first_element_child() {
            let at = first.range().start;
            local.replace(at..at, xml(&values)?);
        } else {
            local.append(style, xml(&values)?)?;
        }
        local.apply_node(style)?
    } else {
        let parent = if old.is_empty() {
            String::new()
        } else {
            format!(r#" s:parent-style-name="{}""#, escape(old)?)
        };
        format!(
            r#"<s:style xmlns:s="{STYLE}" s:name="{name}" s:family="{family}"{parent}>{}</s:style>"#,
            xml(&values)?
        )
    };
    attribute(frame, ns, "style-name", name, edits)?;
    Ok(result)
}
