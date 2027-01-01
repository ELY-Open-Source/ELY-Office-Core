use super::*;
use crate::opc::picture::set_attribute;
use crate::xml::{Edits, escape};

fn token(speed: TransitionSpeed) -> &'static str {
    match speed {
        TransitionSpeed::Slow => "slow",
        TransitionSpeed::Medium => "med",
        TransitionSpeed::Fast => "fast",
    }
}

fn element(p: &str, effect: TransitionEffect) -> Result<String> {
    use TransitionEffect::*;
    let way = |way: AnimationDirection| {
        let known = WAYS.iter().find(|(_, known)| *known == way);
        known.map_or("", |(name, _)| *name)
    };
    let side = |vertical: bool| if vertical { "vert" } else { "horz" };
    let run = |out: bool| if out { "out" } else { "in" };
    let (tag, flags) = match effect.parts() {
        None => return Ok(String::new()),
        FadeSmoothly => ("fade", String::new()),
        FadeThroughBlack => ("fade", r#" thruBlk="1""#.into()),
        CutThroughBlack => ("cut", r#" thruBlk="1""#.into()),
        Move(kind, direction) => {
            let tag = match kind {
                PageMove::Push => "push",
                PageMove::Cover => "cover",
                PageMove::Uncover => "pull",
            };
            (tag, format!(r#" dir="{}""#, way(direction)))
        }
        Reveal(pattern) => match pattern {
            RevealPattern::Wipe(edge) => ("wipe", format!(r#" dir="{}""#, way(opposite(edge)))),
            RevealPattern::Strips(corner) => ("strips", format!(r#" dir="{}""#, way(corner))),
            RevealPattern::Barn { vertical, out } => (
                "split",
                format!(r#" orient="{}" dir="{}""#, side(vertical), run(out)),
            ),
            RevealPattern::Box { out } => ("zoom", format!(r#" dir="{}""#, run(out))),
            RevealPattern::RandomBars { vertical } => {
                ("randomBar", format!(r#" dir="{}""#, side(vertical)))
            }
            RevealPattern::Wheel { spokes } => ("wheel", format!(r#" spokes="{spokes}""#)),
            RevealPattern::Circle { out: true } => ("circle", String::new()),
            RevealPattern::Diamond { out: true } => ("diamond", String::new()),
            RevealPattern::Plus { out: true } => ("plus", String::new()),
            RevealPattern::Wedge => ("wedge", String::new()),
            RevealPattern::Dissolve => ("dissolve", String::new()),
            _ => return Err(Error::Unrepresentable),
        },
        _ => return Err(Error::Unrepresentable),
    };
    Ok(format!(r#"<p:{tag} xmlns:p="{p}"{flags}/>"#))
}

fn create(p: &str, value: SlideTransition) -> Result<String> {
    let mut attrs = String::new();
    if let Some(speed) = value.speed {
        attrs.push_str(&format!(r#" spd="{}""#, token(speed)));
    }
    if let Some(click) = value.advance_click {
        attrs.push_str(&format!(r#" advClick="{}""#, u8::from(click)));
    }
    if let Some(ms) = value.advance_after_ms {
        attrs.push_str(&format!(r#" advTm="{ms}""#));
    }
    let effect = element(p, value.effect)?;
    let render = |duration: &str| {
        format!(r#"<p:transition xmlns:p="{p}"{attrs}{duration}>{effect}</p:transition>"#)
    };
    let base = render("");
    let Some(ms) = value.duration_ms else {
        return Ok(base);
    };
    let exact = render(&format!(r#" p14:dur="{ms}""#));
    Ok(format!(
        r#"<mc:AlternateContent xmlns:mc="{MC}" xmlns:p14="{P14}"><mc:Choice Requires="p14">{exact}</mc:Choice><mc:Fallback>{base}</mc:Fallback></mc:AlternateContent>"#
    ))
}

fn optional(
    node: Node<'_, '_>,
    name: &str,
    value: Option<String>,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(value) = value {
        set_attribute(node, name, &value, edits)?;
    } else if let Some(attr) = node.attribute_node(name) {
        edits.replace(attr.range(), String::new());
    }
    Ok(())
}

pub(super) fn prefix(
    node: Node<'_, '_>,
    namespace: &str,
    base: &str,
    edits: &mut Edits,
) -> Result<String> {
    if let Some(prefix) = node.lookup_prefix(namespace) {
        return Ok(prefix.to_owned());
    }
    let prefix = (0..=u16::MAX)
        .map(|i| {
            if i == 0 {
                base.to_owned()
            } else {
                format!("{base}_{i}")
            }
        })
        .find(|value| node.lookup_namespace_uri(Some(value)).is_none())
        .ok_or(Error::Limit)?;
    set_attribute(node, &format!("xmlns:{prefix}"), namespace, edits)?;
    Ok(prefix)
}

fn duration(node: Node<'_, '_>, value: Option<u32>, direct: bool, edits: &mut Edits) -> Result<()> {
    if let Some(attr) = node.attribute_node((P14, "dur")) {
        if let Some(value) = value {
            edits.replace(attr.range_value(), value.to_string());
        } else {
            edits.replace(attr.range(), String::new());
        }
    } else if let Some(value) = value {
        let p14 = prefix(node, P14, "p14", edits)?;
        if direct {
            if let Some(attr) = node.attribute_node((MC, "Ignorable")) {
                if !attr.value().split_ascii_whitespace().any(|p| p == p14) {
                    edits.replace(
                        attr.range_value(),
                        format!("{} {p14}", escape(attr.value())?),
                    );
                }
            } else {
                let mc = prefix(node, MC, "mc", edits)?;
                set_attribute(node, &format!("{mc}:Ignorable"), &p14, edits)?;
            }
        }
        set_attribute(node, &format!("{p14}:dur"), &value.to_string(), edits)?;
    }
    Ok(())
}

fn clean(child: Node<'_, '_>) -> bool {
    child.attributes().all(|a| {
        a.namespace().is_none() && matches!(a.name(), "dir" | "orient" | "spokes" | "thruBlk")
    }) && child
        .children()
        .all(|n| n.is_text() && n.text().is_none_or(|t| t.trim().is_empty()))
}

pub(super) fn change_effect(
    node: Node<'_, '_>,
    p: &str,
    effect: TransitionEffect,
    edits: &mut Edits,
) -> Result<()> {
    let next = element(p, effect)?;
    if let Some(child) = effect_node(node, p)? {
        match (child.tag_name().name(), effect) {
            ("fade", TransitionEffect::FadeSmoothly | TransitionEffect::FadeThroughBlack) => {
                let value = if effect == TransitionEffect::FadeSmoothly {
                    "0"
                } else {
                    "1"
                };
                set_attribute(child, "thruBlk", value, edits)?;
            }
            ("push", TransitionEffect::PushLeft | TransitionEffect::PushUp) => {
                let value = if effect == TransitionEffect::PushLeft {
                    "l"
                } else {
                    "u"
                };
                set_attribute(child, "dir", value, edits)?;
            }
            _ if clean(child) => edits.replace(child.range(), next),
            _ => return Err(Error::Unrepresentable),
        }
    } else if let Some(first) = node.first_element_child() {
        let pos = first.range().start;
        edits.replace(pos..pos, next);
    } else {
        edits.append(node, next)?;
    }
    Ok(())
}

pub(in crate::slides) fn insert(
    root: Node<'_, '_>,
    p: &str,
    text: String,
    edits: &mut Edits,
) -> Result<()> {
    for child in root.children().filter(Node::is_element) {
        let trailing =
            |n: Node<'_, '_>| n.has_tag_name((p, "timing")) || n.has_tag_name((p, "extLst"));
        if trailing(child)
            || child.has_tag_name((MC, "AlternateContent"))
                && child
                    .descendants()
                    .any(|n| xml::parent(n) == Some(root) && trailing(n))
        {
            if child.descendants().any(|n| {
                xml::parent(n) == Some(root)
                    && (n.has_tag_name((p, "cSld")) || n.has_tag_name((p, "clrMapOvr")))
            }) {
                return Err(Error::Unrepresentable);
            }
            let pos = child.range().start;
            edits.replace(pos..pos, text);
            return Ok(());
        }
    }
    edits.append(root, text)
}

pub(super) fn update(
    root: Node<'_, '_>,
    p: &str,
    entry: &Slot<'_, '_>,
    next: SlideTransition,
) -> Result<String> {
    let mut edits = Edits::default();
    let old = entry.value;
    if !entry.writable || (old.effect != next.effect && old.effect == TransitionEffect::Unknown) {
        return Err(Error::Unrepresentable);
    }
    if let Some(container) = entry.container {
        for (i, &node) in entry.branches.iter().enumerate() {
            if old.advance_click != next.advance_click {
                optional(
                    node,
                    "advClick",
                    next.advance_click.map(|v| u8::from(v).to_string()),
                    &mut edits,
                )?;
            }
            if old.advance_after_ms != next.advance_after_ms {
                optional(
                    node,
                    "advTm",
                    next.advance_after_ms.map(|v| v.to_string()),
                    &mut edits,
                )?;
            }
            if old.speed != next.speed {
                optional(node, "spd", next.speed.map(|v| token(v).into()), &mut edits)?;
            }
            if old.duration_ms != next.duration_ms && (i == 0 || node.has_attribute((P14, "dur"))) {
                duration(node, next.duration_ms, node == container, &mut edits)?;
            }
            if old.effect != next.effect {
                change_effect(node, p, next.effect, &mut edits)?;
            }
        }
    } else {
        insert(root, p, create(p, next)?, &mut edits)?;
    }
    edits.apply(root.document().input_text())
}
