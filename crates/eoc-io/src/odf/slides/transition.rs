//! ODF 1.4 Part 3 §§15.2.7, 19.427 and 20.237–245.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    DiagnosticKind, Location, Model, SlideTransition, TransitionEffect, TransitionSpeed,
};
use roxmltree::Node;

use super::{ANIM, PRESENTATION};
use crate::odf::{self, CONTENT, DRAW, OFFICE, STYLE, STYLES, units};
use crate::slides::transition::time_ms;
use crate::xml::parse;
use crate::{DocumentApp, Error, Parts, Result};

mod patch;
pub(crate) mod sound;
#[cfg(test)]
pub(crate) mod tests;

const SMIL: &str = "urn:oasis:names:tc:opendocument:xmlns:smil-compatible:1.0";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

fn one<'a, 'i>(node: Node<'a, 'i>, namespace: &str, tag: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut nodes = node.children().filter(|n| n.has_tag_name((namespace, tag)));
    let first = nodes.next();
    if nodes.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(first)
}

pub(super) fn page_filter(page: Node<'_, '_>, node: Node<'_, '_>) -> bool {
    node.has_tag_name((ANIM, "transitionFilter")) && page_entry(page, node)
}

fn page_entry(page: Node<'_, '_>, node: Node<'_, '_>) -> bool {
    let matches_page = |id: &str| {
        page.attribute((XML, "id")) == Some(id) || page.attribute((DRAW, "id")) == Some(id)
    };
    for item in node.ancestors() {
        if item == page {
            return true;
        }
        if item != node && !item.has_tag_name((ANIM, "par"))
            || item
                .attribute((PRESENTATION, "node-type"))
                .is_some_and(|kind| kind != "timing-root")
            || item
                .attribute((SMIL, "targetElement"))
                .is_some_and(|id| !matches_page(id))
        {
            return false;
        }
    }
    false
}

pub(super) fn clock(input: &str) -> Option<u32> {
    let input = input.trim();
    if !input.contains(':') {
        return time_ms(input, "s");
    }
    let mut parts = input.rsplit(':');
    let seconds = parts.next()?;
    let minutes = parts.next()?;
    let hours = parts.next().unwrap_or("00");
    if seconds.split('.').next()?.len() != 2
        || !seconds.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || minutes.len() != 2
        || hours.len() < 2
    {
        return None;
    }
    let ms = time_ms(seconds, "s")?;
    let minutes = integer(minutes)?;
    let hours = integer(hours)?;
    if parts.next().is_some() || ms >= 60_000 || minutes >= 60 {
        return None;
    }
    hours
        .checked_mul(3_600_000)?
        .checked_add(minutes * 60_000 + ms)
}

fn integer(input: &str) -> Option<u32> {
    if !input.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    input.parse().ok()
}

pub(in crate::odf) fn duration(input: &str) -> Option<u32> {
    let mut rest = input.trim().strip_prefix('P')?;
    let days = if let Some((d, r)) = rest.split_once('D') {
        rest = r;
        integer(d)?
    } else {
        0
    };
    let mut value = days.checked_mul(86_400_000)?;
    if rest.is_empty() {
        return input.trim().ends_with('D').then_some(value);
    }
    rest = rest.strip_prefix('T')?;
    if rest.is_empty() {
        return None;
    }
    for (suffix, factor) in [('H', 3_600_000), ('M', 60_000)] {
        if let Some((amount, tail)) = rest.split_once(suffix) {
            let amount = integer(amount)?;
            value = value.checked_add(amount.checked_mul(factor)?)?;
            rest = tail;
        }
    }
    if rest.is_empty() {
        return Some(value);
    }
    let seconds = rest.strip_suffix('S')?;
    if !seconds.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    value.checked_add(time_ms(seconds, "s")?)
}

fn effect(kind: &str, sub: Option<&str>, reverse: bool, color: Option<&str>) -> TransitionEffect {
    use TransitionEffect::*;
    match (kind, sub.unwrap_or(""), reverse) {
        ("none", "", _) => None,
        ("fade", "" | "crossfade", _) => FadeSmoothly,
        ("fade", "fadeOverColor", _) if color.is_none_or(|c| c == "#000000") => FadeThroughBlack,
        ("pushWipe", "fromRight", false) | ("pushWipe", "fromLeft" | "", true) => PushLeft,
        ("pushWipe", "fromBottom", false) | ("pushWipe", "fromTop", true) => PushUp,
        ("slideWipe", "fromRight", false) => CoverLeft,
        ("slideWipe", "fromLeft" | "", true) => UncoverLeft,
        ("barWipe", "leftToRight" | "", false) => WipeRight,
        ("barnDoorWipe", "vertical" | "", false) => SplitVerticalOut,
        ("dissolve", "" | "default", _) => Dissolve,
        _ => Unknown,
    }
}

fn legacy(raw: &str) -> TransitionEffect {
    use TransitionEffect::*;
    match raw {
        "none" => None,
        "move-from-right" => CoverLeft,
        "uncover-to-left" => UncoverLeft,
        "open-vertical" => SplitVerticalOut,
        "dissolve" => Dissolve,
        _ => Unknown,
    }
}

struct Catalog<'a, 'i> {
    styles: BTreeMap<&'a str, Node<'a, 'i>>,
    settings: Option<Node<'a, 'i>>,
    click: Option<bool>,
}

struct Parsed<'a, 'i> {
    value: SlideTransition,
    filter: Option<Node<'a, 'i>>,
    style_effect: Option<TransitionEffect>,
    smil_style: bool,
    method: Option<&'a str>,
}

impl<'a, 'i> Catalog<'a, 'i> {
    fn new(root: Node<'a, 'i>, common: Node<'a, 'i>, body: Node<'a, 'i>) -> Result<Self> {
        let mut styles = BTreeMap::new();
        for (node, tag) in [(root, "automatic-styles"), (common, "styles")] {
            for style in one(node, OFFICE, tag)?
                .into_iter()
                .flat_map(|n| n.children())
            {
                if style.attribute((STYLE, "family")) != Some("drawing-page") {
                    continue;
                }
                let name = if style.has_tag_name((STYLE, "default-style")) {
                    ""
                } else if style.has_tag_name((STYLE, "style")) {
                    style
                        .attribute((STYLE, "name"))
                        .ok_or(Error::InvalidPackage)?
                } else {
                    continue;
                };
                if styles.insert(name, style).is_some() {
                    return Err(Error::InvalidPackage);
                }
            }
        }
        let settings = one(body, PRESENTATION, "settings")?;
        let click = match settings.and_then(|n| n.attribute((PRESENTATION, "transition-on-click")))
        {
            Some("disabled") => Some(false),
            Some("enabled") => Some(true),
            Some(_) => return Err(Error::InvalidXml),
            None => None,
        };
        Ok(Self {
            styles,
            settings,
            click,
        })
    }

    fn properties(&self, page: Node<'a, 'i>) -> Result<Vec<Node<'a, 'i>>> {
        let mut name = page.attribute((DRAW, "style-name")).unwrap_or("");
        let mut seen = BTreeSet::new();
        let mut properties = Vec::new();
        while let Some(&style) = self.styles.get(name) {
            if !seen.insert(name) {
                return Err(Error::InvalidPackage);
            }
            if let Some(node) = one(style, STYLE, "drawing-page-properties")? {
                properties.push(node);
            }
            if name.is_empty() {
                break;
            }
            name = style.attribute((STYLE, "parent-style-name")).unwrap_or("");
        }
        Ok(properties)
    }

    fn parse(&self, page: Node<'a, 'i>) -> Result<Parsed<'a, 'i>> {
        let properties = self.properties(page)?;
        let attr = |ns: &str, key: &str| properties.iter().find_map(|n| n.attribute((ns, key)));
        let mut filters = page.descendants().filter(|n| page_filter(page, *n));
        let filter = filters.next();
        let mut unknown = filters.next().is_some();
        let smil = attr(SMIL, "type");
        let style_effect = if let Some(kind) = smil {
            Some(effect(
                kind,
                attr(SMIL, "subtype"),
                attr(SMIL, "direction") == Some("reverse"),
                attr(SMIL, "fadeColor"),
            ))
        } else {
            attr(PRESENTATION, "transition-style").map(legacy)
        };
        let mut selected = style_effect.unwrap_or_default();
        let mut duration_ms = None;
        if let Some(node) = filter {
            let prop = |key: &str| node.attribute((SMIL, key));
            if let Some(kind) = prop("type") {
                let direct = effect(
                    kind,
                    prop("subtype"),
                    prop("direction") == Some("reverse"),
                    prop("fadeColor"),
                );
                if selected != TransitionEffect::None && selected != direct {
                    unknown = true;
                }
                selected = direct;
            }
            if let Some(raw) = prop("dur") {
                duration_ms = clock(raw);
                unknown |= duration_ms.is_none();
            }
            unknown |= prop("mode").is_some_and(|mode| mode != "in")
                || prop("direction").is_some_and(|v| !matches!(v, "forward" | "reverse"))
                || [
                    "repeatCount",
                    "repeatDur",
                    "autoReverse",
                    "by",
                    "from",
                    "to",
                    "values",
                    "accelerate",
                    "decelerate",
                ]
                .iter()
                .any(|k| prop(k).is_some());
        }
        unknown |= attr(SMIL, "direction").is_some_and(|v| !matches!(v, "forward" | "reverse"));
        let speed = match attr(PRESENTATION, "transition-speed") {
            Some("slow") => Some(TransitionSpeed::Slow),
            Some("medium") => Some(TransitionSpeed::Medium),
            Some("fast") => Some(TransitionSpeed::Fast),
            None => None,
            Some(_) => {
                unknown = true;
                None
            }
        };
        // ODF 1.4 §20.245 gives smil:type precedence over both legacy transition attributes.
        let method = attr(PRESENTATION, "transition-type");
        let active = method.filter(|_| smil.is_none());
        let wait = attr(PRESENTATION, "duration");
        let advance_after_ms = match active {
            Some("manual") => None,
            Some("automatic" | "semi-automatic") | None => {
                let result = wait.and_then(duration);
                unknown |= result.is_none() && (wait.is_some() || active.is_some());
                result
            }
            Some(_) => {
                unknown = true;
                None
            }
        };
        let value = SlideTransition {
            effect: if unknown {
                TransitionEffect::Unknown
            } else {
                selected
            },
            duration_ms,
            speed,
            advance_click: self.click,
            advance_after_ms,
        };
        Ok(Parsed {
            value,
            filter,
            style_effect,
            method,
            smil_style: smil.is_some(),
        })
    }
}

pub(crate) fn read(parts: &Parts, model: &mut Model, start: usize) -> Result<()> {
    let data = parse(parts.text(CONTENT)?)?;
    let common = parse(parts.text(STYLES)?)?;
    let root = data.root_element();
    let body = odf::body(root, DocumentApp::Show)?;
    let catalog = Catalog::new(root, common.root_element(), body)?;
    let mut pages = units(body, DocumentApp::Show).skip(start);
    for index in 0..model.slides().len() {
        let id = model.slides()[index];
        let page = pages.next().ok_or(Error::InvalidSlideIndex)?;
        let info = catalog.parse(page)?;
        if info.value.effect == TransitionEffect::Unknown {
            model.report_slide(
                id,
                DiagnosticKind::UnknownLayoutOption,
                Location::Source {
                    part: CONTENT.into(),
                    bytes: info.filter.unwrap_or(page).range(),
                    object: None,
                },
            )?;
        }
        model.record_slide_transition(id, info.value)?;
    }
    Ok(())
}

/// ODF 1.4 and SMIL 2.0 define no transition that matches objects between pages.
pub(crate) fn check(model: &Model) -> Result<()> {
    for &id in model.slides() {
        if matches!(
            model.slide_transition(id)?.effect,
            TransitionEffect::Morph(_)
        ) {
            return Err(Error::UnsupportedTransition(id));
        }
    }
    Ok(())
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    if before.slides() == after.slides()
        && after
            .slides()
            .iter()
            .all(|&id| before.slide_transition(id) == after.slide_transition(id))
    {
        return Ok(());
    }
    check(after)?;
    let source = out.text(CONTENT)?;
    let data = parse(source)?;
    let root = data.root_element();
    let common = parse(out.text(STYLES)?)?;
    let body = odf::body(root, DocumentApp::Show)?;
    let catalog = Catalog::new(root, common.root_element(), body)?;
    let edited = patch::update(root, common.root_element(), body, &catalog, after)?;
    let saved = parse(&edited)?;
    let root = saved.root_element();
    let body = odf::body(root, DocumentApp::Show)?;
    let catalog = Catalog::new(root, common.root_element(), body)?;
    let mut pages = units(body, DocumentApp::Show);
    for &id in after.slides() {
        let page = pages.next().ok_or(Error::InvalidSlideIndex)?;
        if catalog.parse(page)?.value != *after.slide_transition(id)? {
            return Err(Error::Unrepresentable);
        }
    }
    if pages.next().is_some() {
        return Err(Error::InvalidSlideIndex);
    }
    drop(pages);
    if edited != source {
        out.set(CONTENT, edited)?;
    }
    Ok(())
}
