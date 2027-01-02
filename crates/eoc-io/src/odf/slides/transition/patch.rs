use super::*;
use crate::odf::pages::{Names, attribute};
use crate::xml::{Edits, escape};

type Values = BTreeMap<(&'static str, &'static str), Option<String>>;

fn set(node: Node<'_, '_>, changes: &Values, edits: &mut Edits) -> Result<()> {
    for (&(ns, key), value) in changes {
        if let Some(value) = value {
            attribute(node, ns, key, value, edits)?;
        } else if let Some(attr) = node.attribute_node((ns, key)) {
            edits.replace(attr.range(), String::new());
        }
    }
    Ok(())
}

fn encoded(node: &str, changes: &Values) -> Result<String> {
    let raw = format!(
        r#"<{node} xmlns:anim="{ANIM}" xmlns:style="{STYLE}" xmlns:smil="{SMIL}" xmlns:presentation="{PRESENTATION}"/>"#
    );
    let tree = parse(&raw)?;
    let mut edits = Edits::default();
    set(tree.root_element(), changes, &mut edits)?;
    edits.apply(&raw)
}

fn settings(
    body: Node<'_, '_>,
    catalog: &Catalog<'_, '_>,
    after: &Model,
    edits: &mut Edits,
) -> Result<()> {
    let Some((&first, rest)) = after.slides().split_first() else {
        return Ok(());
    };
    let click = after.slide_transition(first)?.advance_click;
    for &id in rest {
        if after.slide_transition(id)?.advance_click != click {
            return Err(Error::Unrepresentable);
        }
    }
    if click == catalog.click {
        return Ok(());
    }
    let mut values = Values::new();
    values.insert(
        (PRESENTATION, "transition-on-click"),
        click.map(|enabled| {
            if enabled {
                "enabled".into()
            } else {
                "disabled".into()
            }
        }),
    );
    if let Some(settings) = catalog.settings {
        set(settings, &values, edits)
    } else {
        edits.append(body, encoded("presentation:settings", &values)?)
    }
}

fn effect(values: &mut Values, kind: TransitionEffect) -> Result<()> {
    let (name, sub, reverse, black) = match kind {
        TransitionEffect::None => ("none", "", false, false),
        TransitionEffect::FadeSmoothly => ("fade", "crossfade", false, false),
        TransitionEffect::FadeThroughBlack => ("fade", "fadeOverColor", false, true),
        TransitionEffect::PushLeft => ("pushWipe", "fromRight", false, false),
        TransitionEffect::PushUp => ("pushWipe", "fromBottom", false, false),
        TransitionEffect::CoverLeft => ("slideWipe", "fromRight", false, false),
        TransitionEffect::UncoverLeft => ("slideWipe", "fromLeft", true, false),
        TransitionEffect::WipeRight => ("barWipe", "leftToRight", false, false),
        TransitionEffect::SplitVerticalOut => ("barnDoorWipe", "vertical", false, false),
        TransitionEffect::Dissolve => ("dissolve", "", false, false),
        other => {
            let named = NAMED.iter().find(|row| row.0 == other);
            let &(_, name, sub, reverse) = named.ok_or(Error::Unrepresentable)?;
            (name, sub, reverse, false)
        }
    };
    values.insert((SMIL, "type"), Some(name.into()));
    values.insert((SMIL, "subtype"), (!sub.is_empty()).then(|| sub.into()));
    values.insert((SMIL, "direction"), reverse.then(|| "reverse".into()));
    values.insert((SMIL, "fadeColor"), black.then(|| "#000000".into()));
    Ok(())
}

fn removable(node: Node<'_, '_>) -> bool {
    node.attributes().all(|a| {
        a.namespace() == Some(SMIL)
            && matches!(
                a.name(),
                "type" | "subtype" | "direction" | "dur" | "fadeColor" | "mode"
            )
    }) && node
        .children()
        .all(|n| n.is_text() && n.text().is_none_or(|s| s.trim().is_empty()))
}

fn adjust_filter(
    page: Node<'_, '_>,
    active: Option<Node<'_, '_>>,
    next: SlideTransition,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(node) = active
        && next.effect == TransitionEffect::None
        && next.duration_ms.is_none()
    {
        if !removable(node) {
            return Err(Error::Unrepresentable);
        }
        edits.replace(node.range(), String::new());
        return Ok(());
    }
    let mut changes = Values::new();
    effect(&mut changes, next.effect)?;
    changes.insert((SMIL, "dur"), next.duration_ms.map(|t| format!("{t}ms")));
    if let Some(node) = active {
        return set(node, &changes, edits);
    }
    before_timing(page, encoded("anim:transitionFilter", &changes)?, edits)
}

/// The transition as the first part of the element that holds the effects.
pub(in crate::odf::slides) fn at_start(value: &str) -> String {
    format!(
        r#"<anim:par xmlns:anim="{ANIM}" xmlns:smil="{SMIL}" smil:begin="0s">{value}</anim:par>"#
    )
}

pub(super) fn in_root(value: &str) -> String {
    format!(
        r#"<anim:par xmlns:anim="{ANIM}" xmlns:presentation="{PRESENTATION}" presentation:node-type="timing-root">{}</anim:par>"#,
        at_start(value)
    )
}

/// Puts what belongs to the transition before the effects. A page holds one animation element. Microsoft
/// PowerPoint 16.0.20625 joins the following slides to a page with two.
pub(super) fn before_timing(page: Node<'_, '_>, value: String, edits: &mut Edits) -> Result<()> {
    let boundary = page.children().find(|node| {
        node.tag_name().namespace() == Some(ANIM)
            || node.has_tag_name((PRESENTATION, "animations"))
            || node.has_tag_name((PRESENTATION, "notes"))
            || node.has_tag_name((OFFICE, "annotation"))
    });
    let Some(child) = boundary else {
        return edits.append(page, in_root(&value));
    };
    let root = child.attribute((PRESENTATION, "node-type")) == Some("timing-root");
    let (place, value) = match child.first_element_child().filter(|_| root) {
        Some(first) => (first, at_start(&value)),
        None if root => return edits.append(child, at_start(&value)),
        None => (child, in_root(&value)),
    };
    let pos = place.range().start;
    edits.replace(pos..pos, value);
    Ok(())
}

fn changes(
    page: Node<'_, '_>,
    old: &Parsed<'_, '_>,
    next: SlideTransition,
    edits: &mut Edits,
) -> Result<Values> {
    let mut values = Values::new();
    if old.value.effect != next.effect || old.value.duration_ms != next.duration_ms {
        if old.value.effect == TransitionEffect::Unknown {
            return Err(Error::Unrepresentable);
        }
        let filter = old.filter.is_some() || next.duration_ms.is_some();
        if filter {
            adjust_filter(page, old.filter, next, edits)?;
        }
        if !filter && next.effect != TransitionEffect::None {
            effect(&mut values, next.effect)?;
            values.insert((PRESENTATION, "transition-style"), None);
        } else if old.style_effect.is_some() {
            values.insert((PRESENTATION, "transition-style"), None);
            for key in ["type", "subtype", "direction", "fadeColor"] {
                values.insert((SMIL, key), None);
            }
        }
    }
    if old.value.speed != next.speed {
        values.insert(
            (PRESENTATION, "transition-speed"),
            next.speed.map(|speed| match speed {
                TransitionSpeed::Slow => "slow".into(),
                TransitionSpeed::Medium => "medium".into(),
                TransitionSpeed::Fast => "fast".into(),
            }),
        );
    }
    let smil_style = values
        .get(&(SMIL, "type"))
        .map_or(old.smil_style, Option::is_some);
    if old.value.advance_after_ms != next.advance_after_ms
        || smil_style != old.smil_style && old.method.is_some()
    {
        let method = match (next.advance_after_ms, old.method) {
            (Some(_), Some("automatic")) => "automatic",
            (Some(_), _) => "semi-automatic",
            (None, _) => "manual",
        };
        if !smil_style || old.method.is_some() {
            values.insert((PRESENTATION, "transition-type"), Some(method.into()));
        }
        values.insert(
            (PRESENTATION, "duration"),
            next.advance_after_ms
                .map(|t| format!("PT{}.{:03}S", t / 1000, t % 1000)),
        );
    }
    Ok(values)
}

pub(super) fn clone_style(
    catalog: &Catalog<'_, '_>,
    old: &str,
    name: &str,
    values: &Values,
) -> Result<String> {
    let original = if old.is_empty() {
        None
    } else {
        Some(*catalog.styles.get(old).ok_or(Error::Unrepresentable)?)
    };
    let Some(style) = original.filter(|n| {
        n.parent_element()
            .is_some_and(|p| p.has_tag_name((OFFICE, "automatic-styles")))
    }) else {
        let parent = if old.is_empty() {
            String::new()
        } else {
            format!(r#" style:parent-style-name="{}""#, escape(old)?)
        };
        let properties = encoded("style:drawing-page-properties", values)?;
        return Ok(format!(
            r#"<style:style xmlns:style="{STYLE}" style:family="drawing-page" style:name="{name}"{parent}>{properties}</style:style>"#
        ));
    };
    if style.descendants().filter(Node::is_element).any(|n| {
        n.attributes()
            .any(|a| matches!(a.name(), "id" | "display-name"))
    }) {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    attribute(style, STYLE, "name", name, &mut edits)?;
    if let Some(node) = one(style, STYLE, "drawing-page-properties")? {
        set(node, values, &mut edits)?;
    } else {
        let properties = encoded("style:drawing-page-properties", values)?;
        if let Some(first) = style.first_element_child() {
            let pos = first.range().start;
            edits.replace(pos..pos, properties);
        } else {
            edits.append(style, properties)?;
        }
    }
    edits.apply_node(style)
}

pub(super) fn update<'a, 'i>(
    root: Node<'a, 'i>,
    common: Node<'a, 'i>,
    body: Node<'a, 'i>,
    catalog: &Catalog<'a, 'i>,
    after: &Model,
) -> Result<String> {
    let mut edits = Edits::default();
    settings(body, catalog, after, &mut edits)?;
    let mut names = Names::default();
    names.reserve(root);
    names.reserve(common);
    let mut styles = BTreeMap::new();
    let mut additional = String::new();
    let mut pages = units(body, DocumentApp::Show);
    for &id in after.slides() {
        let page = pages.next().ok_or(Error::InvalidSlideIndex)?;
        let old = catalog.parse(page)?;
        let next = *after.slide_transition(id)?;
        let values = changes(page, &old, next, &mut edits)?;
        if values.is_empty() {
            continue;
        }
        let original = page.attribute((DRAW, "style-name")).unwrap_or("");
        let key = (original, values);
        if !styles.contains_key(&key) {
            let name = names.fresh("dp")?;
            let fragment = clone_style(catalog, original, &name, &key.1)?;
            if fragment.len() > crate::MAX_EXPANDED_BYTES.saturating_sub(additional.len()) {
                return Err(Error::Limit);
            }
            additional.push_str(&fragment);
            styles.insert(key.clone(), name);
        }
        attribute(page, DRAW, "style-name", &styles[&key], &mut edits)?;
    }
    if !additional.is_empty() {
        if let Some(auto) = one(root, OFFICE, "automatic-styles")? {
            edits.append(auto, additional)?;
        } else {
            let at = body
                .parent_element()
                .ok_or(Error::InvalidXml)?
                .range()
                .start;
            edits.replace(at..at,format!(r#"<office:automatic-styles xmlns:office="{OFFICE}">{additional}</office:automatic-styles>"#));
        }
    }
    edits.apply(root.document().input_text())
}
