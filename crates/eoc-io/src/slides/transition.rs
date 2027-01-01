//! ECMA-376 §19.3.1.50 and MS-PPTX §2.3.4.6.
use eoc_model::{
    AnimationDirection, DiagnosticKind, Location, Model, PageMove, RevealPattern, SlideTransition,
    TransitionEffect, TransitionSpeed,
};
use roxmltree::Node;

use super::{MC, paths};
use crate::opc::Opc;
use crate::xml::{self, parse};
use crate::{Error, Parts, Result};

#[cfg(test)]
mod convert;
mod morph;
mod patch;
pub(super) use patch::insert;
#[cfg(test)]
mod tests;

const P14: &str = "http://schemas.microsoft.com/office/powerpoint/2010/main";

pub(crate) fn time_ms(input: &str, default_unit: &str) -> Option<u32> {
    let input = input.trim();
    let index = input
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(input.len());
    let (number, unit) = input.split_at(index);
    let (factor, divisor) = match if unit.is_empty() { default_unit } else { unit } {
        "h" => (3_600_000u128, 1u128),
        "min" => (60_000, 1),
        "s" => (1000, 1),
        "ms" => (1, 1),
        "µs" => (1, 1000),
        "ns" => (1, 1_000_000),
        _ => return None,
    };
    let (whole, fraction) = match number.split_once('.') {
        Some((left, right)) if !right.is_empty() => (left, right.trim_end_matches('0')),
        Some(_) => return None,
        None => (number, ""),
    };
    let scale = 10u128.checked_pow(fraction.len().try_into().ok()?)?;
    let mut digits = whole.parse::<u128>().ok()?.checked_mul(scale)?;
    if !fraction.is_empty() {
        digits = digits.checked_add(fraction.parse::<u128>().ok()?)?;
    }
    let numerator = digits.checked_mul(factor)?;
    let denominator = divisor.checked_mul(scale)?;
    if !numerator.is_multiple_of(denominator) {
        return None;
    }
    u32::try_from(numerator / denominator).ok()
}

fn boolean(value: &str) -> Result<bool> {
    match value.trim() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

fn effect_node<'a, 'i>(node: Node<'a, 'i>, p: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut elements = node
        .children()
        .filter(Node::is_element)
        .filter(|n| !n.has_tag_name((p, "sndAc")) && !n.has_tag_name((p, "extLst")));
    let first = elements.next();
    if elements.next().is_some() {
        return Err(Error::Unsupported);
    }
    Ok(first)
}

/// The ways of ECMA-376 Part 1 §19.7.47 and §19.7.53 in which a page moves.
const WAYS: [(&str, AnimationDirection); 8] = [
    ("l", AnimationDirection::Left),
    ("u", AnimationDirection::Up),
    ("r", AnimationDirection::Right),
    ("d", AnimationDirection::Down),
    ("lu", AnimationDirection::UpLeft),
    ("ru", AnimationDirection::UpRight),
    ("ld", AnimationDirection::DownLeft),
    ("rd", AnimationDirection::DownRight),
];

/// A wipe is named after the way it runs, and the pattern after the edge where it begins.
fn opposite(way: AnimationDirection) -> AnimationDirection {
    use AnimationDirection::*;
    match way {
        Left => Right,
        Right => Left,
        Up => Down,
        Down => Up,
        corner => corner,
    }
}

/// The effects whose only options are attributes. A missing attribute has the default that
/// ECMA-376 Part 1 §19.3.1 gives it, and a value outside its list makes the effect unknown.
fn optional(child: Node<'_, '_>) -> Option<TransitionEffect> {
    use TransitionEffect::{Move, Reveal};
    let option = |key: &str, default: &'static str| child.attribute(key).unwrap_or(default);
    let way = |default: &'static str, count: usize| {
        let name = option("dir", default);
        let found = WAYS[..count].iter().find(|(known, _)| *known == name);
        found.map(|(_, way)| *way)
    };
    let flag = |key: &str, default: &'static str, [no, yes]: [&str; 2]| {
        let value = option(key, default);
        (value == no || value == yes).then_some(value == yes)
    };
    let out = || flag("dir", "out", ["in", "out"]);
    Some(match child.tag_name().name() {
        "push" => Move(PageMove::Push, way("l", 4)?),
        "cover" => Move(PageMove::Cover, way("l", 8)?),
        "pull" => Move(PageMove::Uncover, way("l", 8)?),
        "wipe" => Reveal(RevealPattern::Wipe(opposite(way("l", 4)?))),
        "strips" => Reveal(RevealPattern::Strips(
            way("lu", 8).filter(|way| opposite(*way) == *way)?,
        )),
        "split" => Reveal(RevealPattern::Barn {
            vertical: flag("orient", "horz", ["horz", "vert"])?,
            out: out()?,
        }),
        "zoom" => Reveal(RevealPattern::Box { out: out()? }),
        "randomBar" => Reveal(RevealPattern::RandomBars {
            vertical: flag("dir", "horz", ["horz", "vert"])?,
        }),
        "wheel" => {
            let spokes = option("spokes", "4").parse().ok()?;
            Reveal(
                RevealPattern::SPOKES
                    .contains(&spokes)
                    .then_some(RevealPattern::Wheel { spokes })?,
            )
        }
        "circle" => Reveal(RevealPattern::Circle { out: true }),
        "diamond" => Reveal(RevealPattern::Diamond { out: true }),
        "plus" => Reveal(RevealPattern::Plus { out: true }),
        "wedge" => Reveal(RevealPattern::Wedge),
        _ => return None,
    })
}

fn effect(node: Node<'_, '_>, p: &str) -> Result<TransitionEffect> {
    let child = match effect_node(node, p) {
        Ok(Some(child)) => child,
        Ok(Option::None) => return Ok(TransitionEffect::None),
        Err(Error::Unsupported) => return Ok(TransitionEffect::Unknown),
        Err(error) => return Err(error),
    };
    use TransitionEffect::*;
    if let Some(mode) = morph::read(child) {
        return Ok(if morph::guarded(node) {
            Morph(mode)
        } else {
            Unknown
        });
    }
    if child.tag_name().namespace() != Some(p) || child.first_element_child().is_some() {
        return Ok(Unknown);
    }
    let black = || {
        child
            .attribute("thruBlk")
            .map(boolean)
            .transpose()
            .map(Option::unwrap_or_default)
    };
    Ok(match child.tag_name().name() {
        "fade" if black()? => FadeThroughBlack,
        "fade" => FadeSmoothly,
        "cut" if black()? => CutThroughBlack,
        "cut" => None,
        "dissolve" => Dissolve,
        _ => optional(child).map_or(Unknown, TransitionEffect::preset),
    })
}

fn decode(node: Node<'_, '_>, p: &str) -> Result<SlideTransition> {
    let mut effect = effect(node, p)?;
    let speed = match node.attribute("spd") {
        Some("slow") => Some(TransitionSpeed::Slow),
        Some("med") => Some(TransitionSpeed::Medium),
        Some("fast") => Some(TransitionSpeed::Fast),
        None => None,
        Some(_) => {
            effect = TransitionEffect::Unknown;
            None
        }
    };
    let duration_ms = node.attribute((P14, "dur")).and_then(|value| {
        let exact = time_ms(value, "ms");
        if exact.is_none() {
            effect = TransitionEffect::Unknown;
        }
        exact
    });
    let advance_click = node.attribute("advClick").map(boolean).transpose()?;
    let advance_after_ms = node
        .attribute("advTm")
        .map(|raw| raw.trim().parse().map_err(|_| Error::InvalidXml))
        .transpose()?;
    Ok(SlideTransition {
        effect,
        duration_ms,
        speed,
        advance_click,
        advance_after_ms,
    })
}

struct Slot<'a, 'i> {
    container: Option<Node<'a, 'i>>,
    branches: Vec<Node<'a, 'i>>,
    value: SlideTransition,
    writable: bool,
}

fn slot<'a, 'i>(root: Node<'a, 'i>, p: &str) -> Result<Slot<'a, 'i>> {
    if !root.has_tag_name((p, "sld")) {
        return Err(Error::InvalidPackage);
    }
    let mut candidates = root.children().filter(|node| {
        node.has_tag_name((p, "transition"))
            || node.has_tag_name((MC, "AlternateContent"))
                && node
                    .descendants()
                    .any(|n| n.has_tag_name((p, "transition")) && xml::parent(n) == Some(root))
    });
    let container = candidates.next();
    if candidates.next().is_some() {
        return Err(Error::InvalidXml);
    }
    let mut branches = Vec::new();
    let mut writable = true;
    let mut value = SlideTransition::default();
    if let Some(node) = container {
        if node.has_tag_name((p, "transition")) {
            branches.push(node);
            value = decode(node, p)?;
        } else {
            // Only specialize a complete Office 2010 transition alternative, never an arbitrary MCE branch.
            let mut choices = 0;
            for branch in node.children().filter(Node::is_element) {
                if branch.has_tag_name((MC, "Choice")) {
                    choices += 1;
                    writable &= choices == 1
                        && branch.attribute("Requires").is_some_and(|list| {
                            list.split_ascii_whitespace().all(|prefix| {
                                [Some(P14), Some(morph::P159)]
                                    .contains(&branch.lookup_namespace_uri(Some(prefix)))
                            })
                        });
                }
                let mut items = branch.children().filter(Node::is_element);
                if let Some(first) = items.next().filter(|n| n.has_tag_name((p, "transition"))) {
                    branches.push(first);
                } else {
                    writable = false;
                }
                writable &= items.next().is_none();
            }
            if writable && let Some(&primary) = branches.first() {
                value = decode(primary, p)?;
                for &other in &branches[1..] {
                    let fallback = decode(other, p)?;
                    let same = match value.effect {
                        TransitionEffect::Morph(_) => {
                            !matches!(fallback.effect, TransitionEffect::Morph(_))
                        }
                        effect => fallback.effect == effect,
                    };
                    if !same
                        || fallback.advance_click != value.advance_click
                        || fallback.advance_after_ms != value.advance_after_ms
                    {
                        value.effect = TransitionEffect::Unknown;
                    }
                }
            } else {
                if let Some(active) =
                    xml::children(root).find(|n| n.has_tag_name((p, "transition")))
                {
                    value = decode(active, p)?;
                }
                value.effect = TransitionEffect::Unknown;
            }
        }
    }
    Ok(Slot {
        container,
        branches,
        value,
        writable,
    })
}

pub(crate) fn read(book: &Opc<'_>, model: &mut Model, start: usize) -> Result<()> {
    let names = paths(book)?;
    let end = start
        .checked_add(model.slides().len())
        .ok_or(Error::Limit)?;
    for (index, name) in names
        .get(start..end)
        .ok_or(Error::InvalidSlideIndex)?
        .iter()
        .enumerate()
    {
        let page = model.slides()[index];
        let doc = parse(book.xml(name)?)?;
        let entry = slot(doc.root_element(), book.class.presentation())?;
        if entry.value.effect == TransitionEffect::Unknown
            && let Some(node) = entry.container
        {
            model.report_slide(
                page,
                DiagnosticKind::UnknownLayoutOption,
                Location::Source {
                    part: name.as_str().into(),
                    bytes: node.range(),
                    object: None,
                },
            )?;
        }
        model.record_slide_transition(page, entry.value)?;
    }
    Ok(())
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let book = Opc::open(out)?;
    let p = book.class.presentation();
    let names = paths(&book)?;
    if names.len() != after.slides().len() {
        return Err(Error::InvalidSlideIndex);
    }
    let mut staged = Vec::new();
    for (&id, path) in after.slides().iter().zip(names) {
        let next = *after.slide_transition(id)?;
        let prior = before.slide_transition(id).ok().or_else(|| {
            after
                .slide_source(id)
                .and_then(|old| before.slide_transition(old).ok())
        });
        if prior.copied() == Some(next) {
            continue;
        }
        let input = book.xml(&path)?;
        let doc = parse(input)?;
        let entry = slot(doc.root_element(), p)?;
        if entry.value == next {
            continue;
        }
        let xml = morph::update(doc.root_element(), p, &entry, next)?;
        let saved = parse(&xml)?;
        if slot(saved.root_element(), p)?.value != next {
            return Err(Error::Unrepresentable);
        }
        staged.push((path, xml));
    }
    drop(book);
    for (name, xml) in staged {
        out.set(&name, xml)?;
    }
    Ok(())
}
