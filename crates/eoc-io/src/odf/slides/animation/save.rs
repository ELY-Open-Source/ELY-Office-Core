use super::super::transition::{at_start, page_filter};
use super::*;
use common::{check, groups, interactive, push};
use odf::pages::Names;
use tree::ordered;

pub(crate) fn equivalent(x: &EffectNode, y: &EffectNode) -> bool {
    if let (Effect::Path(a), Effect::Path(b)) = (&x.effect, &y.effect) {
        if path(a) != path(b) {
            return false;
        }
        let mut value = x.clone();
        value.effect = y.effect.clone();
        // Authoring hints have no ODF counterpart and do not affect playback.
        value.motion = MotionGuide {
            origin: x.motion.origin,
            fixed: x.motion.fixed,
            ..y.motion.clone()
        };
        value == *y
    } else {
        x == y
    }
}

fn timing(n: Node<'_, '_>) -> bool {
    n.has_tag_name((ANIM, "par")) && n.attribute((PRESENTATION, "node-type")) == Some("timing-root")
}

fn sequence(n: Node<'_, '_>) -> bool {
    n.has_tag_name((ANIM, "seq"))
        && matches!(
            n.attribute((PRESENTATION, "node-type")),
            Some("main-sequence" | "interactive-sequence")
        )
}

fn fragment<'a, 'i>(node: Node<'a, 'i>, page: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    let mut cursor = node;
    while let Some(parent) = cursor.parent_element() {
        if parent == page
            || timing(parent)
            || (sequence(parent)
                && parent.attribute((PRESENTATION, "node-type")) == Some("main-sequence"))
        {
            return Ok(cursor);
        }
        cursor = parent;
    }
    Err(Error::Unrepresentable)
}

fn known(n: Node<'_, '_>, ids: &BTreeSet<usize>) -> bool {
    if n.is_text() {
        return n.text().is_none_or(|s| s.trim().is_empty());
    }
    if n.tag_name().namespace() != Some(ANIM)
        || !matches!(
            n.tag_name().name(),
            "seq"
                | "par"
                | "iterate"
                | "set"
                | "animate"
                | "animateTransform"
                | "animateMotion"
                | "transitionFilter"
                | "command"
                | "param"
        )
        || decode::preset(n) && !ids.contains(&n.range().start)
    {
        return false;
    }
    n.attributes().all(|attr| {
        matches!(
            (attr.namespace(), attr.name()),
            (
                Some(PRESENTATION),
                "node-type"
                    | "preset-id"
                    | "preset-class"
                    | "preset-sub-type"
                    | "group-id"
                    | "master-element"
            ) | (Some(XML), "id")
                | (
                    Some(ANIM),
                    "id" | "iterate-type"
                        | "iterate-interval"
                        | "sub-item"
                        | "command"
                        | "name"
                        | "value"
                )
                | (Some(SVG), "type" | "path" | "origin")
                | (
                    Some(SMIL),
                    "targetElement"
                        | "attributeName"
                        | "begin"
                        | "dur"
                        | "fill"
                        | "fillDefault"
                        | "repeatCount"
                        | "repeatDur"
                        | "end"
                        | "autoReverse"
                        | "accelerate"
                        | "decelerate"
                        | "type"
                        | "subtype"
                        | "direction"
                        | "mode"
                        | "from"
                        | "to"
                        | "values"
                        | "keyTimes"
                        | "additive"
                        | "calcMode"
                        | "restart"
                        | "restartDefault"
                )
        )
    })
}

fn safe(n: Node<'_, '_>, ids: &BTreeSet<usize>, unsupported: &BTreeSet<usize>) -> bool {
    n.descendants()
        .all(|item| !unsupported.contains(&item.range().start) && known(item, ids))
}

fn detached(page: Node<'_, '_>, cuts: &[Node<'_, '_>]) -> Result<()> {
    let mut removed = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for n in cuts {
        removed.insert(n.range().start);
        for item in n.descendants().filter(Node::is_element) {
            if let Some(id) = item
                .attribute((XML, "id"))
                .or_else(|| item.attribute((ANIM, "id")))
            {
                ids.insert(id);
            }
        }
    }
    if ids.is_empty() {
        return Ok(());
    }
    for node in page.document().descendants().filter(Node::is_element) {
        if node
            .ancestors()
            .any(|parent| removed.contains(&parent.range().start))
        {
            continue;
        }
        for attr in node.attributes() {
            match (attr.namespace(), attr.name()) {
                (Some(SMIL), "begin" | "end") => {
                    for value in attr.value().split(';') {
                        if let Some((key, _)) = value.trim().rsplit_once('.') {
                            check(!ids.contains(key))?;
                        }
                    }
                }
                (Some(PRESENTATION), "master-element") | (Some(SMIL), "targetElement") => {
                    check(!ids.contains(attr.value()))?
                }
                (_, "href") if attr.value().starts_with('#') => {
                    check(!ids.contains(&attr.value()[1..]))?
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn rewrite<'a, 'i>(
    model: &Model,
    page: Node<'a, 'i>,
    frames: &[Frame<'_, '_>],
    scan: decode::Scan<'a, 'i>,
    names: &mut Names,
    desired: &[EffectNode],
    edits: &mut Edits,
) -> Result<()> {
    if scan.effects.len() == desired.len()
        && scan
            .effects
            .iter()
            .zip(desired)
            .all(|((_, a), b)| equivalent(a, b))
    {
        return Ok(());
    }
    let mut roots = page.children().filter(|n| timing(*n));
    let root = roots.next();
    check(roots.next().is_none())?;
    let ids = scan
        .effects
        .iter()
        .map(|(n, _)| n.range().start)
        .collect::<BTreeSet<_>>();
    let unsupported = scan
        .unsupported
        .into_iter()
        .map(|n| n.range().start)
        .collect::<BTreeSet<_>>();
    let mut slots = Vec::new();
    let mut values: Vec<Vec<&EffectNode>> = Vec::new();
    for (node, value) in &scan.effects {
        let item = fragment(*node, page)?;
        if slots.last() != Some(&item) {
            slots.push(item);
            values.push(Vec::new());
        }
        values.last_mut().ok_or(Error::Unrepresentable)?.push(value);
    }
    let groups = groups(desired);
    let per_slot = slots.len() == groups.len()
        && slots.iter().zip(&groups).all(|(slot, group)| {
            slot.parent_element()
                .is_some_and(|p| sequence(p) || timing(p))
                && sequence(*slot) == interactive(&group[0].start)
        });
    let mut writer = encode::Writer::new(frames, names, edits);
    let mut changes = Vec::new();
    if per_slot {
        for ((node, old), group) in slots.into_iter().zip(values).zip(groups) {
            if old.len() == group.len() && old.into_iter().zip(group).all(|(a, b)| equivalent(a, b))
            {
                continue;
            }
            check(safe(node, &ids, &unsupported))?;
            changes.push((node, writer.group(model, group)?));
        }
    } else {
        let mut sections = BTreeMap::new();
        for item in slots {
            let top = item
                .ancestors()
                .find(|n| n.parent_element() == Some(root.unwrap_or(page)))
                .ok_or(Error::Unrepresentable)?;
            let whole = *sections
                .entry(top.range().start)
                .or_insert_with(|| safe(top, &ids, &unsupported));
            if whole {
                if changes.last().is_none_or(|(n, _)| *n != top) {
                    changes.push((top, String::new()));
                }
            } else {
                check(safe(item, &ids, &unsupported))?;
                changes.push((item, String::new()));
            }
        }
        let holder = root.unwrap_or(page);
        let (main, branches) =
            groups.split_at(groups.partition_point(|group| !interactive(&group[0].start)));
        let kept = holder.children().find(|n| {
            sequence(*n)
                && n.attribute((PRESENTATION, "node-type")) == Some("main-sequence")
                && !changes.iter().any(|(cut, _)| cut == n)
        });
        let mut xml = writer.steps(model, main)?;
        if let Some(seq) = kept.filter(|_| !main.is_empty()) {
            if let Some((_, content)) = changes
                .iter_mut()
                .find(|(n, _)| n.parent_element() == Some(seq))
            {
                *content = xml;
            } else {
                writer.append(seq, xml)?;
            }
            xml = String::new();
        } else if !main.is_empty() {
            xml = encode::sequence("main-sequence", "", &xml);
        }
        let entries = xml.len();
        push(&mut xml, &writer.steps(model, branches)?)?;
        if !xml.is_empty() {
            if let Some((_, content)) = changes
                .iter_mut()
                .find(|(n, _)| n.parent_element() == Some(holder))
            {
                *content = xml;
            } else if let Some(root) = root {
                let tail = xml.split_off(entries);
                if let Some(first) = root.children().find(Node::is_element) {
                    let at = first.range().start;
                    edits.replace(at..at, xml);
                    edits.append(root, tail)?;
                } else {
                    edits.append(root, xml + &tail)?;
                }
            } else {
                let mut first = String::new();
                for node in page.children() {
                    if page_filter(page, node) || node.has_tag_name((ANIM, "audio")) {
                        first.push_str(&node.document().input_text()[node.range()]);
                        edits.replace(node.range(), String::new());
                    }
                }
                if !first.is_empty() {
                    first = at_start(&first);
                }
                super::super::append(
                    page,
                    format!(
                        r#"<anim:par xmlns:anim="{ANIM}" xmlns:presentation="{PRESENTATION}" presentation:node-type="timing-root">{first}{xml}</anim:par>"#
                    ),
                    edits,
                )?;
            }
        }
    }
    let removed = changes.iter().map(|(n, _)| *n).collect::<Vec<_>>();
    detached(page, &removed)?;
    for (n, value) in changes {
        edits.replace(n.range(), value);
    }
    Ok(())
}

fn desired(model: &Model, slide: SlideId, strip: bool) -> Result<Vec<EffectNode>> {
    if strip {
        return Ok(Vec::new());
    }
    ordered(model, model.slide_animations(slide)?)
}

fn update(parts: &mut Parts, before: &Model, after: &Model, strip: bool) -> Result<()> {
    let model = if strip { before } else { after };
    let changed = common::affected(before, after, strip)?;
    if changed.is_empty() {
        return Ok(());
    }
    let pages = model.page_objects()?;
    let mut edits = Edits::default();
    let source = parts.text(CONTENT)?;
    let doc = parse(source)?;
    let mut names = Names::default();
    names.reserve(doc.root_element());
    let body = odf::body(doc.root_element(), DocumentApp::Show)?;
    {
        let mut nodes = units(body, DocumentApp::Show);
        for &slide in model.slides() {
            let page = nodes.next().ok_or(Error::InvalidSlideIndex)?;
            if !changed.contains(&slide) {
                continue;
            }
            let desired = desired(model, slide, strip)?;
            let frames = frames(parts, page, model, &pages[&slide])?;
            let scan = decode::scan(page, &frames, model, slide)?;
            rewrite(model, page, &frames, scan, &mut names, &desired, &mut edits)?;
        }
    }
    let output = edits.apply(source)?;
    {
        let saved = parse(&output)?;
        let body = odf::body(saved.root_element(), DocumentApp::Show)?;
        let mut pages_xml = units(body, DocumentApp::Show);
        for &slide in model.slides() {
            let page = pages_xml.next().ok_or(Error::InvalidSlideIndex)?;
            if !changed.contains(&slide) {
                continue;
            }
            let desired = desired(model, slide, strip)?;
            let frames = frames(parts, page, model, &pages[&slide])?;
            let actual = decode::scan(page, &frames, model, slide)?;
            check(
                actual.effects.len() == desired.len()
                    && actual
                        .effects
                        .iter()
                        .zip(&desired)
                        .all(|((_, a), b)| equivalent(a, b)),
            )?;
        }
    }
    parts.set(CONTENT, output)?;
    Ok(())
}

pub(crate) fn prepare(parts: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    update(parts, before, after, true)
}

pub(crate) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    update(out, before, after, false)
}
