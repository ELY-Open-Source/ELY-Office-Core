use super::super::transition::{clock, duration, page_filter, sound};
use super::*;
use common::{check, end_at, flag, number, reversed};
use tree::{Begin, Level, Position, Role, Schedule};

/// The object, the part and the number of paragraphs an ID stands for.
type Targets<'a> = BTreeMap<&'a str, (ObjectId, Build, u32)>;

pub(super) struct Scan<'a, 'i> {
    pub effects: Vec<(Node<'a, 'i>, EffectNode)>,
    pub unsupported: Vec<Node<'a, 'i>>,
}

fn targets<'a>(frames: &[Frame<'a, '_>]) -> Result<Targets<'a>> {
    let mut keys = BTreeMap::new();
    for &(frame, id) in frames {
        let rows = paragraphs(frame);
        let count = rows.len().try_into().map_err(|_| Error::Limit)?;
        if let Some(name) = key(frame)? {
            check(keys.insert(name, (id, Build::Whole, count)).is_none())?;
        }
        for (i, n) in rows.into_iter().enumerate() {
            if let Some(name) = key(n)? {
                let index = i.try_into().map_err(|_| Error::Limit)?;
                check(
                    keys.insert(name, (id, Build::Paragraph(index), 1))
                        .is_none(),
                )?;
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

fn begins<'a>(
    n: Node<'a, '_>,
    targets: &Targets<'_>,
    sequence: Option<&str>,
) -> Result<Vec<Begin<'a>>> {
    let Some(raw) = n.attribute((SMIL, "begin")) else {
        return Ok(Vec::new());
    };
    raw.split(';')
        .map(|value| begin(value.trim(), targets, sequence))
        .collect()
}

fn begin<'a>(raw: &'a str, targets: &Targets<'_>, sequence: Option<&str>) -> Result<Begin<'a>> {
    if raw == "next" || raw == "indefinite" {
        return Ok(Begin::Waiting);
    }
    // SMIL 2.0 §10.3.1 media-marker-value is a complete event, not a syncbase with an offset.
    if let Some((id, mark)) = raw.split_once(".marker(") {
        let name = mark.strip_suffix(')').ok_or(Error::Unrepresentable)?.trim();
        let &(media, build, _) = targets.get(id).ok_or(Error::Unrepresentable)?;
        check(build == Build::Whole && !name.is_empty() && !name.contains([';', '(', ')']))?;
        let name = name.to_owned();
        return Ok(Begin::Input(Start::Bookmark { media, name }, 0));
    }
    let (event, offset) = if let Some((event, offset)) = raw.split_once('+') {
        (event.trim_end(), millis(offset.trim_start())?)
    } else if let Ok(offset) = millis(raw) {
        ("", offset)
    } else {
        (raw, 0)
    };
    let offset = u64::from(offset);
    if let Some(id) = event.strip_suffix(".click") {
        let &(target, build, _) = targets.get(id).ok_or(Error::Unrepresentable)?;
        check(build == Build::Whole)?;
        Ok(Begin::Input(Start::Object(target), offset))
    } else if let Some(id) = event.strip_suffix(".begin") {
        Ok(if sequence == Some(id) {
            Begin::Entry(offset)
        } else {
            Begin::WithNode(id, offset)
        })
    } else if let Some(id) = event.strip_suffix(".end") {
        Ok(Begin::AfterNode(id, offset))
    } else {
        check(event.is_empty())?;
        Ok(Begin::Offset(offset))
    }
}

/// A container whose own timing would change the effects inside it cannot be flattened.
fn container(n: Node<'_, '_>) -> Result<()> {
    check(
        !candidate(n)
            && matches!(n.tag_name().name(), "par" | "seq")
            && ["repeatDur", "end", "accelerate", "decelerate"]
                .iter()
                .all(|key| !n.has_attribute((SMIL, *key)))
            && matches!(n.attribute((SMIL, "repeatCount")), None | Some("1"))
            && matches!(n.attribute((SMIL, "dur")), None | Some("indefinite"))
            && n.attribute((SMIL, "fill")) != Some("remove")
            && !flag(n.attribute((SMIL, "autoReverse")))?,
    )
}

fn sequence(n: Node<'_, '_>) -> bool {
    matches!(
        n.attribute((PRESENTATION, "node-type")),
        Some("main-sequence" | "interactive-sequence")
    )
}

fn outward<'a, 'i>(n: Node<'a, 'i>) -> (Vec<Node<'a, 'i>>, Option<Node<'a, 'i>>) {
    let mut levels = Vec::new();
    for item in n
        .ancestors()
        .take_while(|n| n.tag_name().namespace() == Some(ANIM))
    {
        if sequence(item) {
            return (levels, Some(item));
        }
        if item.attribute((PRESENTATION, "node-type")) == Some("timing-root") {
            break;
        }
        levels.push(item);
    }
    (levels, None)
}

fn inputs(begins: &[Begin<'_>]) -> bool {
    begins.iter().any(|begin| matches!(begin, Begin::Input(..)))
}

/// SMIL 2.0 §10.3.1: an unset value comes from restartDefault, which is inherited and
/// finally "always".
fn restart(nodes: &[Option<Node<'_, '_>>]) -> Result<Restart> {
    let stated = nodes
        .iter()
        .flatten()
        .filter_map(|n| n.attribute((SMIL, "restart")))
        .find(|value| *value != "default");
    let inherited = || {
        let nearest = nodes.iter().flatten().next()?;
        nearest
            .ancestors()
            .filter_map(|n| n.attribute((SMIL, "restartDefault")))
            .find(|value| *value != "inherit")
    };
    common::restart(stated.or_else(inherited).unwrap_or("always"))
}

fn position<'a>(n: Node<'a, '_>, targets: &Targets<'_>) -> Result<Position<'a>> {
    let role = match n.attribute((PRESENTATION, "node-type")) {
        Some("on-click" | "default") | None => Role::Click,
        Some("with-previous") => Role::With,
        Some("after-previous") => Role::After,
        _ => return Err(Error::Unrepresentable),
    };
    let (items, owner) = outward(n);
    let branch =
        owner.filter(|s| s.attribute((PRESENTATION, "node-type")) == Some("interactive-sequence"));
    let main = owner.and_then(identifier);
    let mut levels = Vec::new();
    let mut own = None;
    for item in items {
        if item != n {
            container(item)?;
        }
        let serial = item
            .parent_element()
            .is_some_and(|p| p.has_tag_name((ANIM, "seq")) && !sequence(p));
        let begin = begins(item, targets, main)?;
        if own.is_none() && inputs(&begin) {
            own = Some(item);
        }
        levels.push(Level {
            at: item.range().start,
            begin,
            after: item
                .prev_siblings()
                .skip(1)
                .find(Node::is_element)
                .filter(|_| serial)
                .map(|n| n.range()),
        });
    }
    let sequence = match branch {
        Some(item) => begins(item, targets, main)?,
        None => Vec::new(),
    };
    let rules = if own.is_some() || inputs(&sequence) {
        // ODF has no next action, so the usual one of the start applies.
        let start = levels
            .iter()
            .flat_map(|level| &level.begin)
            .chain(&sequence);
        let start = start.into_iter().find_map(|begin| match begin {
            Begin::Input(start, _) => Some(start),
            _ => None,
        });
        let start = start.ok_or(Error::Unrepresentable)?;
        Some((restart(&[branch, own])?, start.usual_next()))
    } else {
        None
    };
    Ok(Position {
        role,
        branch: branch.map(|item| item.range().start),
        rules,
        sequence,
        levels,
    })
}

fn identifier<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    node.attribute((XML, "id"))
        .or_else(|| node.attribute((ANIM, "id")))
}

fn post<'a, 'i>(n: Node<'a, 'i>) -> Option<(Node<'a, 'i>, End)> {
    let id = identifier(n)?;
    let node = n
        .next_siblings()
        .skip(1)
        .find(Node::is_element)
        .filter(|node| {
            node.has_tag_name((ANIM, "set"))
                && node.attribute((SMIL, "attributeName")) == Some("visibility")
                && node.attribute((SMIL, "to")) == Some("hidden")
        })?;
    let begin = node.attribute((SMIL, "begin"))?.trim();
    if begin.strip_suffix(".end") == Some(id) {
        Some((node, End::Hide))
    } else if begin == "next" && node.attribute((PRESENTATION, "master-element")) == Some(id) {
        Some((node, End::HideOnClick))
    } else {
        None
    }
}

fn repeats(n: Node<'_, '_>) -> Result<Option<f64>> {
    Ok(match n.attribute((SMIL, "repeatCount")) {
        None if n.has_attribute((SMIL, "repeatDur")) => None,
        None => Some(1.),
        Some("indefinite") => None,
        Some(v) => Some(number(v)?),
    })
}

fn ending_fill(n: Node<'_, '_>) -> Result<End> {
    let fill = n.attribute((SMIL, "fill")).or_else(|| {
        n.ancestors()
            .find_map(|n| n.attribute((SMIL, "fillDefault")))
    });
    match fill {
        Some("remove") => Ok(End::Reset),
        Some("freeze" | "hold" | "auto" | "default") | None => Ok(End::Hold),
        _ => Err(Error::Unrepresentable),
    }
}

fn decode_call(n: Node<'_, '_>, targets: &Targets<'_>) -> Result<EffectNode> {
    check(
        ["repeatDur", "end"]
            .iter()
            .all(|key| !n.has_attribute((SMIL, *key))),
    )?;
    let (call, key) = calls::command(n)?;
    let &(target, build, _) = targets.get(key).ok_or(Error::Unrepresentable)?;
    let mut result = EffectNode::new(target, Effect::Media(call));
    result.build = build;
    result.duration_ms = n
        .attribute((SMIL, "dur"))
        .map(millis)
        .transpose()?
        .unwrap_or(0);
    result.repeat = repeats(n)?;
    result.auto_reverse = flag(n.attribute((SMIL, "autoReverse")))?;
    result.accelerate = number(n.attribute((SMIL, "accelerate")).unwrap_or("0"))?;
    result.decelerate = number(n.attribute((SMIL, "decelerate")).unwrap_or("0"))?;
    result.exit = ending_fill(n)?;
    Ok(result)
}

fn decode(n: Node<'_, '_>, targets: &Targets<'_>, begin: u64) -> Result<EffectNode> {
    if calls::is_call(n) {
        return decode_call(n, targets);
    }
    let effect = identify(n)?;
    let direction = direction(n, &effect)?;
    let mut bound = None;
    let mut background = false;
    let mut text = false;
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
                let offset = match begins(item, targets, None)?.as_slice() {
                    [Begin::Offset(ms)] if item != n => *ms,
                    [] => 0,
                    _ if item == n => 0,
                    _ => return Err(Error::Unrepresentable),
                };
                let value =
                    u32::try_from(offset + u64::from(millis(time)?)).map_err(|_| Error::Limit)?;
                ms = Some(ms.unwrap_or(0).max(value));
            }
            if effect == Effect::GrowShrink
                && item.has_tag_name((ANIM, "animateTransform"))
                && let Some(to) = item.attribute((SMIL, "to"))
            {
                check(to.split(',').map(str::trim).eq(["1.5", "1.5"]))?;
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
            background |= sub == "background";
            text |= sub == "text";
        }
        check(
            item == n
                || ["repeatDur", "repeatCount", "autoReverse", "end"]
                    .iter()
                    .all(|key| !item.has_attribute((SMIL, *key))),
        )?;
    }
    check(actions > 0 && !(background && text))?;
    let key = bound.ok_or(Error::Unrepresentable)?;
    let &(target, mut build, count) = targets.get(key).ok_or(Error::Unrepresentable)?;
    let mut result = EffectNode::new(target, effect);
    result.direction = direction;
    result.duration_ms = n
        .attribute((SMIL, "dur"))
        .map(millis)
        .transpose()?
        .or(ms)
        .ok_or(Error::Unrepresentable)?;
    result.auto_reverse = flag(n.attribute((SMIL, "autoReverse")))?;
    result.repeat_for_ms = match n.attribute((SMIL, "repeatDur")) {
        None | Some("indefinite") => None,
        Some(value) => Some(millis(value)?),
    };
    result.repeat = repeats(n)?;
    result.accelerate = number(n.attribute((SMIL, "accelerate")).unwrap_or("0"))?;
    result.decelerate = number(n.attribute((SMIL, "decelerate")).unwrap_or("0"))?;
    result.exit = ending_fill(n)?;
    match n.attribute((SMIL, "end")).map(str::trim) {
        None => {}
        Some("next") => result.stop_on_click = true,
        Some(value) => end_at(&mut result, begin, millis(value)?.into())?,
    }
    if let Some((hide, exit)) = post(n) {
        check(hide.attribute((SMIL, "targetElement")) == Some(key))?;
        result.exit = exit;
    }
    if n.has_tag_name((ANIM, "iterate")) {
        check(!background)?;
        let step = n
            .attribute((ANIM, "iterate-type"))
            .unwrap_or("by-paragraph");
        (build, result.split) = match (build, step) {
            (Build::Whole, "by-paragraph") => (Build::Paragraphs, Split::None),
            (Build::Whole, "by-word") => (Build::Words, Split::None),
            (Build::Whole, "by-letter") => (Build::Characters, Split::None),
            (Build::Paragraph(_), "by-word") => (build, Split::Words),
            (Build::Paragraph(_), "by-letter") => (build, Split::Characters),
            _ => return Err(Error::Unrepresentable),
        };
        result.interval_ms = n
            .attribute((ANIM, "iterate-interval"))
            .map(millis)
            .transpose()?
            .unwrap_or(0);
    } else if text && build == Build::Whole {
        let last = count.checked_sub(1).ok_or(Error::Unrepresentable)?;
        build = Build::block(0, last);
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
        && (n.has_attribute((PRESENTATION, "preset-class"))
            || n.has_attribute((PRESENTATION, "preset-id")))
        && !(calls::is_call(n) && calls::controlled(n))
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
    let mut schedule = Schedule::default();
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
                let result = position(n, &targets).and_then(|position| {
                    let mut value = decode(n, &targets, position.offset()?)?;
                    let slot = schedule.lower(&position, &mut value)?;
                    let value = common::validated(model, slide, value)?;
                    let at = n.range().start;
                    schedule.place(slot, identifier(n), at, model, &value)?;
                    Ok(value)
                });
                match result {
                    Ok(value) => {
                        if let Some((extra, _)) = post(n) {
                            posts.insert(extra.range().start);
                        }
                        effects.push((n, value));
                    }
                    Err(Error::Limit) => return Err(Error::Limit),
                    Err(_) => {
                        let (levels, sequence) = outward(n);
                        schedule.fail(
                            levels.last().map(|step| step.range().start),
                            sequence.map(|item| item.range().start),
                        );
                        unsupported.push(n);
                    }
                }
            } else if n.tag_name().namespace() == Some(ANIM)
                && matches!(
                    n.tag_name().name(),
                    "animate"
                        | "animateColor"
                        | "animateTransform"
                        | "set"
                        | "transitionFilter"
                        | "command"
                )
                && !calls::controlled(n)
                && !sound::event(page, n)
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
