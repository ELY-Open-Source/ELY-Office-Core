use super::super::transition::{clock, duration, page_filter};
use super::*;
use common::{check, flag, number, reversed};

type Targets<'a> = BTreeMap<&'a str, (ObjectId, Build)>;

pub(super) struct Scan<'a, 'i> {
    pub effects: Vec<(Node<'a, 'i>, EffectNode)>,
    pub unsupported: Vec<Node<'a, 'i>>,
}

fn targets<'a>(frames: &[Frame<'a, '_>]) -> Result<Targets<'a>> {
    let mut keys = BTreeMap::new();
    for &(frame, id) in frames {
        if let Some(name) = key(frame)? {
            check(keys.insert(name, (id, Build::Whole)).is_none())?;
        }
        for (i, n) in paragraphs(frame).into_iter().enumerate() {
            if let Some(name) = key(n)? {
                let index = i.try_into().map_err(|_| Error::Limit)?;
                check(keys.insert(name, (id, Build::Paragraph(index))).is_none())?;
            }
        }
    }
    Ok(keys)
}

fn identify(n: Node<'_, '_>) -> Result<Effect> {
    let class = n.attribute((PRESENTATION, "preset-class"));
    if class == Some("motion-path") || n.has_tag_name((ANIM, "animateMotion")) {
        let mut paths = n
            .descendants()
            .filter(|n| n.has_tag_name((ANIM, "animateMotion")));
        let item = paths.next().ok_or(Error::Unrepresentable)?;
        check(
            paths.next().is_none()
                && item
                    .attribute((SVG, "origin"))
                    .is_none_or(|v| v == "default"),
        )?;
        let path = item
            .attribute((SVG, "path"))
            .ok_or(Error::Unrepresentable)?;
        return Ok(Effect::Path(path.to_owned()));
    }
    let preset = n
        .attribute((PRESENTATION, "preset-id"))
        .ok_or(Error::Unrepresentable)?;
    let position = encode::PRESETS
        .iter()
        .position(|&name| name == preset)
        .ok_or(Error::Unrepresentable)?;
    let effect = Effect::PRESETS[position].clone();
    check(class.is_none_or(|class| class == encode::class(&effect)))?;
    Ok(effect)
}

fn direction(n: Node<'_, '_>, value: &Effect) -> Result<Option<Direction>> {
    use Direction::*;
    let Some(sub) = n.attribute((PRESENTATION, "preset-sub-type")) else {
        return Ok(None);
    };
    if sub.is_empty() || sub == "default" {
        return Ok(None);
    }
    if matches!(value, Effect::ZoomIn | Effect::ZoomOut) && matches!(sub, "in" | "out") {
        return Ok(None);
    }
    let (side, source) = if let Some(from) = sub.strip_prefix("from-") {
        (from, true)
    } else if let Some(to) = sub.strip_prefix("to-") {
        (to, false)
    } else {
        (sub, false)
    };
    let raw = match side {
        "top" | "up" => Up,
        "bottom" | "down" => Down,
        "left" => Left,
        "right" => Right,
        "top-left" | "upper-left" => UpLeft,
        "top-right" | "upper-right" => UpRight,
        "bottom-left" | "lower-left" => DownLeft,
        "bottom-right" | "lower-right" => DownRight,
        _ => return Err(Error::Unrepresentable),
    };
    Ok(Some(if source { reversed(raw) } else { raw }))
}

fn millis(input: &str) -> Result<u32> {
    clock(input)
        .or_else(|| duration(input))
        .ok_or(Error::Unrepresentable)
}

fn timing(n: Node<'_, '_>, targets: &Targets<'_>, previous: Option<&str>) -> Result<(Start, u32)> {
    let mut start = match n.attribute((PRESENTATION, "node-type")) {
        Some("with-previous") => Start::WithPrevious,
        Some("after-previous") => Start::AfterPrevious,
        Some("on-click") | None | Some("default") => Start::Click,
        _ => return Err(Error::Unrepresentable),
    };
    let mut delay = 0u32;
    let mut interactive = false;
    for container in n
        .ancestors()
        .take_while(|n| n.tag_name().namespace() == Some(ANIM))
    {
        let kind = container.attribute((PRESENTATION, "node-type"));
        if matches!(kind, Some("timing-root" | "main-sequence")) {
            break;
        }
        interactive |= kind == Some("interactive-sequence");
        let Some(raw) = container.attribute((SMIL, "begin")).map(str::trim) else {
            continue;
        };
        if raw == "next" || raw == "indefinite" {
            continue;
        }
        // SMIL 2.0 §10.3.1 media-marker-value is a complete event, not a syncbase with an offset.
        if let Some((id, mark)) = raw.split_once(".marker(") {
            let name = mark.strip_suffix(')').ok_or(Error::Unrepresentable)?.trim();
            let &(media, build) = targets.get(id).ok_or(Error::Unrepresentable)?;
            check(build == Build::Whole && !name.is_empty() && !name.contains([';', '(', ')']))?;
            if n == container || matches!(start, Start::Click) {
                start = Start::Bookmark {
                    media,
                    name: name.to_owned(),
                };
            }
            continue;
        }
        let (event, offset) = if let Some((event, offset)) = raw.split_once('+') {
            (event.trim_end(), millis(offset.trim_start())?)
        } else if let Ok(offset) = millis(raw) {
            ("", offset)
        } else {
            (raw, 0)
        };
        if let Some(id) = event.strip_suffix(".click") {
            let &(obj, build) = targets.get(id).ok_or(Error::Unrepresentable)?;
            check(build == Build::Whole)?;
            if n == container || matches!(start, Start::Click) {
                start = Start::Object(obj);
            }
        } else if let Some(id) = event.strip_suffix(".begin") {
            check(previous == Some(id))?;
            start = Start::WithPrevious;
        } else if let Some(id) = event.strip_suffix(".end") {
            check(previous == Some(id))?;
            start = Start::AfterPrevious;
        } else {
            check(event.is_empty() || event == "next")?;
        }
        delay = delay.checked_add(offset).ok_or(Error::Limit)?;
    }
    check(!interactive || !matches!(start, Start::Click))?;
    Ok((start, delay))
}

fn identifier<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attribute((XML, "id"))
        .or_else(|| node.attribute((ANIM, "id")))
}

fn post<'a, 'i>(n: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    let id = identifier(n)?;
    n.next_siblings()
        .skip(1)
        .find(Node::is_element)
        .filter(|node| {
            node.has_tag_name((ANIM, "set"))
                && node.attribute((SMIL, "attributeName")) == Some("visibility")
                && node.attribute((SMIL, "to")) == Some("hidden")
                && node
                    .attribute((SMIL, "begin"))
                    .and_then(|s| s.strip_suffix(".end"))
                    == Some(id)
        })
}

fn decode(n: Node<'_, '_>, targets: &Targets<'_>, previous: Option<&str>) -> Result<EffectNode> {
    let effect = identify(n)?;
    let direction = direction(n, &effect)?;
    let mut bound = None;
    let mut background = false;
    let mut ms = None;
    let mut actions = 0;
    for item in n.descendants().filter(Node::is_element) {
        check(item.tag_name().namespace() == Some(ANIM))?;
        if item != n || n.has_tag_name((ANIM, "animateMotion")) {
            check(matches!(
                item.tag_name().name(),
                "set" | "animate" | "animateMotion" | "animateTransform" | "transitionFilter"
            ))?;
            actions += 1;
            if let Some(time) = item.attribute((SMIL, "dur")) {
                let value = millis(time)?;
                ms = Some(ms.unwrap_or(0).max(value));
            }
            if let Some(kind) = item.attribute((SMIL, "type")) {
                check(matches!(kind, "fade" | "barWipe"))?;
            }
        }
        if let Some(target) = item.attribute((SMIL, "targetElement")) {
            check(bound.replace(target).is_none_or(|old| old == target))?;
        }
        if let Some(sub) = item.attribute((ANIM, "sub-item")) {
            check(matches!(sub, "background" | "text" | "whole"))?;
            if sub == "background" {
                background = true;
            }
        }
        check(!item.has_attribute((SMIL, "repeatDur")) && !item.has_attribute((SMIL, "end")))?;
    }
    check(actions > 0)?;
    let key = bound.ok_or(Error::Unrepresentable)?;
    let &(target, mut build) = targets.get(key).ok_or(Error::Unrepresentable)?;
    let mut result = EffectNode::new(target, effect);
    result.direction = direction;
    (result.start, result.delay_ms) = timing(n, targets, previous)?;
    result.duration_ms = n
        .attribute((SMIL, "dur"))
        .map(millis)
        .transpose()?
        .or(ms)
        .ok_or(Error::Unrepresentable)?;
    result.auto_reverse = flag(n.attribute((SMIL, "autoReverse")))?;
    result.repeat = match n.attribute((SMIL, "repeatCount")) {
        None => Some(1.),
        Some("indefinite") => None,
        Some(v) => Some(number(v)?),
    };
    result.accelerate = number(n.attribute((SMIL, "accelerate")).unwrap_or("0"))?;
    result.decelerate = number(n.attribute((SMIL, "decelerate")).unwrap_or("0"))?;
    let fill = n.attribute((SMIL, "fill")).or_else(|| {
        n.ancestors()
            .find_map(|n| n.attribute((SMIL, "fillDefault")))
    });
    result.exit = match fill {
        Some("remove") => End::Reset,
        Some("freeze" | "hold" | "auto" | "default") | None => End::Hold,
        _ => return Err(Error::Unrepresentable),
    };
    if let Some(hide) = post(n) {
        check(hide.attribute((SMIL, "targetElement")) == Some(key))?;
        result.exit = End::Hide;
    }
    if n.has_tag_name((ANIM, "iterate")) {
        check(!background && build == Build::Whole)?;
        build = match n
            .attribute((ANIM, "iterate-type"))
            .unwrap_or("by-paragraph")
        {
            "by-paragraph" => Build::Paragraphs,
            "by-word" => Build::Words,
            "by-letter" => Build::Characters,
            _ => return Err(Error::Unrepresentable),
        };
        result.interval_ms = n
            .attribute((ANIM, "iterate-interval"))
            .map(millis)
            .transpose()?
            .unwrap_or(0);
    }
    if background {
        check(build == Build::Whole)?;
        build = Build::Background;
    }
    result.build = build;
    Ok(result)
}

pub(super) fn preset(n: Node<'_, '_>) -> bool {
    n.tag_name().namespace() == Some(ANIM)
        && n.attribute((PRESENTATION, "preset-class")) != Some("media-call")
        && (n.has_attribute((PRESENTATION, "preset-class"))
            || n.has_attribute((PRESENTATION, "preset-id")))
}

fn candidate(n: Node<'_, '_>) -> bool {
    preset(n) || n.has_tag_name((ANIM, "animateMotion")) && !n.ancestors().any(preset)
}

pub(super) fn scan<'a, 'i>(
    page: Node<'a, 'i>,
    frames: &[Frame<'_, '_>],
    model: &Model,
    slide: SlideId,
) -> Result<Scan<'a, 'i>> {
    let targets = targets(frames)?;
    let mut effects = Vec::new();
    let mut unsupported = Vec::new();
    let mut previous = None;
    let mut unresolved = false;
    let mut posts = BTreeSet::new();
    for root in page.children().filter(Node::is_element) {
        if root.has_tag_name((PRESENTATION, "animations")) {
            unsupported.push(root);
            continue;
        }
        if root.tag_name().namespace() != Some(ANIM) {
            continue;
        }
        for n in root.descendants().filter(Node::is_element) {
            if candidate(n) {
                match decode(n, &targets, previous).and_then(|value| {
                    check(
                        !unresolved
                            || !matches!(value.start, Start::AfterPrevious | Start::WithPrevious),
                    )?;
                    common::validated(model, slide, value)
                }) {
                    Ok(value) => {
                        unresolved = false;
                        if let Some(extra) = post(n) {
                            posts.insert(extra.range().start);
                        }
                        effects.push((n, value));
                    }
                    Err(Error::Limit) => return Err(Error::Limit),
                    Err(_) => {
                        unresolved = true;
                        unsupported.push(n);
                    }
                }
                previous = identifier(n);
            } else if n.tag_name().namespace() == Some(ANIM)
                && matches!(
                    n.tag_name().name(),
                    "animate" | "animateColor" | "animateTransform" | "set" | "transitionFilter"
                )
                && !posts.contains(&n.range().start)
                && !page_filter(page, n)
                && !n.ancestors().any(preset)
            {
                unsupported.push(n);
            }
        }
    }
    Ok(Scan {
        effects,
        unsupported,
    })
}
