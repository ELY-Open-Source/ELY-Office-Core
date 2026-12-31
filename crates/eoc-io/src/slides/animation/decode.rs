use super::*;
use common::{check, end_at, flag, number, reversed};
use tree::{Begin, Level, Position, Role, Schedule};

type Targets = BTreeMap<u32, ObjectId>;
type Builds<'a, 'i> = BTreeMap<(u32, u32), Node<'a, 'i>>;

pub(super) struct Scan<'a, 'i> {
    pub effects: Vec<(Node<'a, 'i>, EffectNode)>,
    pub unsupported: Vec<Node<'a, 'i>>,
}

fn attr<'a>(n: Node<'a, '_>, key: &str) -> Result<&'a str> {
    n.attribute(key).ok_or(Error::Unrepresentable)
}

fn dir(code: u8) -> Result<Direction> {
    use Direction::*;
    Ok(match code {
        1 => Up,
        2 => Right,
        4 => Down,
        8 => Left,
        3 => UpRight,
        6 => DownRight,
        12 => DownLeft,
        9 => UpLeft,
        _ => return Err(Error::Unrepresentable),
    })
}

fn preset(n: Node<'_, '_>, p: &str) -> Result<(Effect, Option<Direction>)> {
    use Effect::*;
    let id = number::<u32>(n.attribute("presetID").unwrap_or("0"))?;
    let code = number::<u8>(n.attribute("presetSubtype").unwrap_or("0"))?;
    let mut direction = None;
    let effect = match (attr(n, "presetClass")?, id) {
        ("entr", 1) => Appear,
        ("exit", 1) => Disappear,
        ("entr", 10) => FadeIn,
        ("exit", 10) => FadeOut,
        ("entr", 2) => FlyIn,
        ("exit", 2) => FlyOut,
        ("entr", 22) => WipeIn,
        ("exit", 22) => WipeOut,
        ("entr", 23) => ZoomIn,
        ("exit", 23) => ZoomOut,
        ("entr", 30) => FloatIn,
        ("exit", 30) => FloatOut,
        ("emph", 6) => GrowShrink,
        ("emph", 35) => Blink,
        ("path", _) => {
            let mut motions = n
                .descendants()
                .filter(|n| n.has_tag_name((p, "animMotion")));
            let motion = motions.next().ok_or(Error::Unrepresentable)?;
            check(motions.next().is_none())?;
            Path(attr(motion, "path")?.to_owned())
        }
        _ => return Err(Error::Unrepresentable),
    };
    if code != 0 {
        match effect {
            FlyIn | FloatIn => direction = Some(reversed(dir(code)?)),
            FlyOut | FloatOut | WipeIn | WipeOut => direction = Some(dir(code)?),
            ZoomIn | ZoomOut => check(matches!(code, 16 | 32))?,
            _ => return Err(Error::Unrepresentable),
        }
    }
    Ok((effect, direction))
}

fn signed(raw: &str) -> Result<i32> {
    let raw = raw.trim();
    let (sign, size) = raw.strip_prefix('-').map_or((1, raw), |rest| (-1, rest));
    let size = i32::try_from(percentage(size)?).map_err(|_| Error::Unrepresentable)?;
    Ok(sign * size)
}

// MS-OI29500 §19.5.4 supplies the defaults that ECMA-376 leaves open.
fn guide(motion: Node<'_, '_>, p: &str) -> Result<MotionGuide> {
    Ok(MotionGuide {
        origin: match motion.attribute("origin") {
            None | Some("parent") => MotionOrigin::Parent,
            Some("layout") => MotionOrigin::Layout,
            _ => return Err(Error::Unrepresentable),
        },
        fixed: match motion.attribute("pathEditMode") {
            None | Some("relative") => false,
            Some("fixed") => true,
            _ => return Err(Error::Unrepresentable),
        },
        angle: number(motion.attribute("rAng").unwrap_or("0"))?,
        center: child(motion, p, "rCtr")?
            .map(|at| Ok::<_, Error>([signed(attr(at, "x")?)?, signed(attr(at, "y")?)?]))
            .transpose()?,
        points: motion.attribute("ptsTypes").unwrap_or_default().to_owned(),
    })
}

fn build_target(target: Node<'_, '_>, class: Conformance) -> Result<Build> {
    let p = class.presentation();
    let mut children = target.children().filter(Node::is_element);
    let Some(detail) = children.next() else {
        return Ok(Build::Whole);
    };
    check(children.next().is_none())?;
    if detail.has_tag_name((p, "bg")) {
        return Ok(Build::Background);
    }
    if detail.has_tag_name((p, "txEl")) {
        let range = required(detail, p, "pRg")?;
        let first = number(attr(range, "st")?)?;
        check(first == number::<u32>(attr(range, "end")?)?)?;
        return Ok(Build::Paragraph(first));
    }
    if detail.has_tag_name((p, "graphicEl")) {
        let chart = required(detail, class.drawing(), "chart")?;
        return match attr(chart, "bldStep")? {
            "series" => Ok(Build::Series(number(attr(chart, "seriesIdx")?)?)),
            "category" => Ok(Build::Category(number(attr(chart, "categoryIdx")?)?)),
            _ => Err(Error::Unrepresentable),
        };
    }
    if detail.has_tag_name((p, "oleChartEl")) {
        let index = number(attr(detail, "lvl")?)?;
        return match attr(detail, "type")? {
            "series" => Ok(Build::Series(index)),
            "category" => Ok(Build::Category(index)),
            _ => Err(Error::Unrepresentable),
        };
    }
    Err(Error::Unrepresentable)
}

fn text_steps(
    n: Node<'_, '_>,
    p: &str,
    bld: Option<Node<'_, '_>>,
    event: &mut EffectNode,
) -> Result<()> {
    if let Some(iter) = child(n, p, "iterate")? {
        check(event.build == Build::Whole && !flag(iter.attribute("backwards"))?)?;
        event.build = match iter.attribute("type").unwrap_or("el") {
            "el" => Build::Paragraphs,
            "wd" => Build::Words,
            "lt" => Build::Characters,
            _ => return Err(Error::Unrepresentable),
        };
        event.interval_ms = if let Some(time) = child(iter, p, "tmAbs")? {
            number(attr(time, "val")?)?
        } else {
            let scale = percentage(attr(required(iter, p, "tmPct")?, "val")?)?;
            let raw = u64::from(scale) * u64::from(event.duration_ms);
            check(raw.is_multiple_of(100_000))?;
            u32::try_from(raw / 100_000).map_err(|_| Error::Limit)?
        };
    }
    if let Some(bld) = bld {
        match bld.attribute("build") {
            None | Some("whole" | "allAtOnce") => {}
            Some("p" | "byParagraph")
                if matches!(event.build, Build::Whole | Build::Paragraphs) =>
            {
                event.build = if let Some(level) = bld.attribute("bldLvl") {
                    Build::ListLevel(
                        number::<u8>(level)?
                            .checked_sub(1)
                            .ok_or(Error::Unrepresentable)?,
                    )
                } else {
                    Build::Paragraphs
                };
            }
            Some("p" | "byParagraph") if matches!(event.build, Build::Paragraph(_)) => {}
            _ => return Err(Error::Unrepresentable),
        }
    }
    Ok(())
}

fn trigger(node: Node<'_, '_>, p: &str, shapes: &Targets) -> Result<Option<Start>> {
    let Some(el) = child(node, p, "tgtEl")? else {
        return Ok(None);
    };
    if let Some(bookmark) = child(el, P14, "bmkTgt")? {
        let media = *shapes
            .get(&number(attr(bookmark, "spid")?)?)
            .ok_or(Error::Unrepresentable)?;
        return Ok(Some(Start::Bookmark {
            media,
            name: attr(bookmark, "bmkName")?.to_owned(),
        }));
    }
    if let Some(shape) = child(el, p, "spTgt")? {
        check(node.attribute("evt") == Some("onClick"))?;
        return Ok(Some(Start::Object(
            *shapes
                .get(&number(attr(shape, "spid")?)?)
                .ok_or(Error::Unrepresentable)?,
        )));
    }
    check(child(el, p, "sldTgt")?.is_some())?;
    Ok(None)
}

fn begins<'a>(
    n: Node<'a, '_>,
    p: &str,
    shapes: &Targets,
    sequence: Option<&str>,
) -> Result<Vec<Begin<'a>>> {
    match child(n, p, "stCondLst")? {
        Some(list) => conditions(list, p, shapes, sequence),
        None => Ok(Vec::new()),
    }
}

fn conditions<'a>(
    list: Node<'a, '_>,
    p: &str,
    shapes: &Targets,
    sequence: Option<&str>,
) -> Result<Vec<Begin<'a>>> {
    let mut result = Vec::new();
    for cond in list.children().filter(Node::is_element) {
        check(cond.has_tag_name((p, "cond")))?;
        let input = trigger(cond, p, shapes)?;
        let node = child(cond, p, "tn")?;
        let event = cond.attribute("evt");
        let ms = match cond.attribute("delay") {
            Some("indefinite") => {
                check(input.is_none() && node.is_none())?;
                result.push(Begin::Waiting);
                continue;
            }
            value => number::<u32>(value.unwrap_or("0"))?.into(),
        };
        result.push(if let Some(node) = node {
            check(input.is_none())?;
            let key = attr(node, "val")?;
            match event {
                Some("onBegin" | "begin") if sequence == Some(key) => Begin::Entry(ms),
                Some("onBegin" | "begin") => Begin::WithNode(key, ms),
                Some("onEnd" | "end") => Begin::AfterNode(key, ms),
                _ => return Err(Error::Unrepresentable),
            }
        } else if let Some(start) = input {
            Begin::Input(start, ms)
        } else {
            check(matches!(
                event,
                None | Some("onClick" | "onNext" | "onBegin" | "begin")
            ))?;
            Begin::Offset(ms)
        });
    }
    Ok(result)
}

/// A container whose own timing would change the effects inside it cannot be flattened.
fn container(n: Node<'_, '_>, p: &str) -> Result<()> {
    check(
        !candidate(n, p)
            && !["repeatDur", "spd", "accel", "decel"]
                .iter()
                .any(|key| n.has_attribute(*key))
            && matches!(n.attribute("repeatCount"), None | Some("1000"))
            && matches!(n.attribute("dur"), None | Some("indefinite"))
            && n.attribute("fill") != Some("remove")
            && !flag(n.attribute("autoRev"))?
            && ["endCondLst", "endSync", "iterate", "subTnLst"]
                .iter()
                .all(|name| !n.children().any(|c| c.has_tag_name((p, *name)))),
    )
}

fn preceding(n: Node<'_, '_>, p: &str) -> Result<Option<std::ops::Range<usize>>> {
    let item = n.parent_element().ok_or(Error::Unrepresentable)?;
    let time = item
        .parent_element()
        .filter(|list| list.has_tag_name((p, "childTnLst")))
        .and_then(|list| list.parent_element());
    let Some(time) = time else {
        return Ok(None);
    };
    if matches!(
        time.attribute("nodeType"),
        Some("tmRoot" | "mainSeq" | "interactiveSeq")
    ) {
        return Ok(None);
    }
    let parent = time.parent_element().ok_or(Error::Unrepresentable)?;
    check(!parent.has_tag_name((p, "excl")))?;
    if !parent.has_tag_name((p, "seq")) {
        return Ok(None);
    }
    Ok(item
        .prev_siblings()
        .skip(1)
        .find(Node::is_element)
        .map(|n| n.range()))
}

fn outward<'a, 'i>(n: Node<'a, 'i>, p: &str) -> (Vec<Node<'a, 'i>>, Option<Node<'a, 'i>>) {
    let mut levels = Vec::new();
    for time in n.ancestors().filter(|n| n.has_tag_name((p, "cTn"))) {
        match time.attribute("nodeType") {
            Some("tmRoot") => break,
            Some("mainSeq" | "interactiveSeq") => return (levels, Some(time)),
            _ => levels.push(time),
        }
    }
    (levels, None)
}

fn input<'a>(begins: &'a [Begin<'_>]) -> Option<&'a Start> {
    begins.iter().find_map(|begin| match begin {
        Begin::Input(start, _) => Some(start),
        _ => None,
    })
}

// MS-OI29500 §19.5.33(d) supplies the default.
fn restart(time: Node<'_, '_>) -> Result<Restart> {
    common::restart(time.attribute("restart").unwrap_or("always"))
}

/// ECMA-376 Part 1 §19.5.65 for an interactive sequence that advances on its own input.
fn rules(time: Node<'_, '_>, p: &str, shapes: &Targets, start: &Start) -> Result<(Restart, Next)> {
    let restart = restart(time)?;
    let seq = time
        .parent_element()
        .filter(|n| n.has_tag_name((p, "seq")))
        .ok_or(Error::Unrepresentable)?;
    let inputs = match child(seq, p, "nextCondLst")? {
        Some(list) => conditions(list, p, shapes, None)?,
        None => Vec::new(),
    };
    let next = match inputs.as_slice() {
        [] => Next::Ignore,
        [Begin::Input(next, 0)] if next == start => match seq.attribute("nextAc") {
            Some("seek") => Next::Seek,
            // Without concurrency the running step would stop halfway.
            None | Some("none") if flag(seq.attribute("concurrent"))? => Next::Keep,
            _ => return Err(Error::Unrepresentable),
        },
        _ => return Err(Error::Unrepresentable),
    };
    Ok((restart, next))
}

fn position<'a>(n: Node<'a, '_>, p: &str, shapes: &Targets) -> Result<Position<'a>> {
    let role = match n.attribute("nodeType") {
        Some("clickEffect") | None => Role::Click,
        Some("withEffect") => Role::With,
        Some("afterEffect") => Role::After,
        _ => return Err(Error::Unrepresentable),
    };
    let (times, sequence) = outward(n, p);
    let branch = sequence.filter(|s| s.attribute("nodeType") == Some("interactiveSeq"));
    let main = sequence.and_then(|s| s.attribute("id"));
    let mut levels = Vec::new();
    for time in times {
        if time != n {
            container(time, p)?;
        }
        levels.push(Level {
            at: time.range().start,
            begin: begins(time, p, shapes, main)?,
            after: preceding(time, p)?,
        });
    }
    let sequence = match branch {
        Some(time) => begins(time, p, shapes, main)?,
        None => Vec::new(),
    };
    let own = levels
        .iter()
        .zip(outward(n, p).0)
        .find(|(level, _)| input(&level.begin).is_some());
    let rules = match (branch, own) {
        (Some(time), own) => {
            let start = input(&sequence).or(own.and_then(|(level, _)| input(&level.begin)));
            Some(rules(
                time,
                p,
                shapes,
                start.ok_or(Error::Unrepresentable)?,
            )?)
        }
        (None, Some((_, time))) => Some((restart(time)?, Next::Ignore)),
        (None, None) => None,
    };
    Ok(Position {
        role,
        branch: branch.map(|time| time.range().start),
        rules,
        sequence,
        levels,
    })
}

fn ending(n: Node<'_, '_>, p: &str, begin: u64, event: &mut EffectNode) -> Result<()> {
    let Some(list) = child(n, p, "endCondLst")? else {
        return Ok(());
    };
    for cond in list.children().filter(Node::is_element) {
        check(cond.has_tag_name((p, "cond")) && child(cond, p, "tn")?.is_none())?;
        let ms = number::<u32>(cond.attribute("delay").unwrap_or("0"))?;
        match child(cond, p, "tgtEl")? {
            Some(target) => {
                check(
                    child(target, p, "sldTgt")?.is_some()
                        && matches!(cond.attribute("evt"), Some("onNext" | "onClick"))
                        && ms == 0,
                )?;
                event.stop_on_click = true;
            }
            None => {
                check(!cond.has_attribute("evt"))?;
                end_at(event, begin, ms.into())?;
            }
        }
    }
    Ok(())
}

fn half_more(action: Node<'_, '_>, p: &str) -> Result<bool> {
    let scale = |name| -> Result<Option<(u32, u32)>> {
        child(action, p, name)?
            .map(|n| Ok((percentage(attr(n, "x")?)?, percentage(attr(n, "y")?)?)))
            .transpose()
    };
    let grown = Some((150_000, 150_000));
    let (from, to, by) = (scale("from")?, scale("to")?, scale("by")?);
    Ok(matches!(from, None | Some((100_000, 100_000)))
        && (to == grown && by.is_none() || to.is_none() && by == grown))
}

fn read(
    n: Node<'_, '_>,
    class: Conformance,
    shapes: &Targets,
    builds: &Builds<'_, '_>,
    begin: u64,
) -> Result<EffectNode> {
    let p = class.presentation();
    let (effect, direction) = preset(n, p)?;
    let body = required(n, p, "childTnLst")?;
    let mut target = None;
    let mut duration = 0;
    let mut behavior_count = 0;
    for action in body.children().filter(Node::is_element) {
        check(
            action.tag_name().namespace() == Some(p)
                && matches!(
                    action.tag_name().name(),
                    "anim" | "animEffect" | "animMotion" | "animScale" | "set"
                ),
        )?;
        let b = required(action, p, "cBhvr")?;
        let ct = required(b, p, "cTn")?;
        let shape = required(required(b, p, "tgtEl")?, p, "spTgt")?;
        let binding = (
            number::<u32>(attr(shape, "spid")?)?,
            build_target(shape, class)?,
        );
        check(target.replace(binding).is_none_or(|old| old == binding))?;
        check(
            !ct.has_attribute("repeatCount")
                && !ct.has_attribute("repeatDur")
                && !flag(ct.attribute("autoRev"))?,
        )?;
        let offset = match begins(ct, p, shapes, None)?.as_slice() {
            [] => 0,
            [Begin::Offset(ms)] => *ms,
            _ => return Err(Error::Unrepresentable),
        };
        let time = number::<u32>(ct.attribute("dur").unwrap_or("0"))?;
        let end = u32::try_from(offset + u64::from(time)).map_err(|_| Error::Limit)?;
        duration = duration.max(end);
        if effect == Effect::GrowShrink && action.has_tag_name((p, "animScale")) {
            check(half_more(action, p)?)?;
        }
        behavior_count += 1;
        if let Some(filter) = action.attribute("filter") {
            check(matches!(
                filter,
                "fade" | "wipe(up)" | "wipe(right)" | "wipe(down)" | "wipe(left)"
            ))?;
        }
    }
    let (spid, build) = target.ok_or(Error::Unrepresentable)?;
    let id = *shapes.get(&spid).ok_or(Error::Unrepresentable)?;
    let mut event = EffectNode::new(id, effect);
    event.direction = direction;
    event.build = build;
    if matches!(event.effect, Effect::Path(_)) {
        event.motion = guide(required(body, p, "animMotion")?, p)?;
    }
    event.duration_ms = match n.attribute("dur") {
        None | Some("indefinite") => duration,
        Some(v) => number(v)?,
    };
    check(behavior_count != 0 && !n.has_attribute("spd") && child(n, p, "endSync")?.is_none())?;
    event.repeat_for_ms = match n.attribute("repeatDur") {
        None | Some("indefinite") => None,
        Some(ms) => Some(number(ms)?),
    };
    event.repeat = match n.attribute("repeatCount") {
        None if n.has_attribute("repeatDur") => None,
        None => Some(1.),
        Some("indefinite") => None,
        Some(s) => Some(f64::from(number::<u32>(s)?) / 1000.),
    };
    event.auto_reverse = flag(n.attribute("autoRev"))?;
    event.accelerate = f64::from(percentage(n.attribute("accel").unwrap_or("0"))?) / 100_000.;
    event.decelerate = f64::from(percentage(n.attribute("decel").unwrap_or("0"))?) / 100_000.;
    event.exit = match n.attribute("fill") {
        Some("remove") => End::Reset,
        Some("hold" | "freeze") | None => End::Hold,
        _ => return Err(Error::Unrepresentable),
    };
    if let Some(post) = child(n, p, "subTnLst")? {
        let set = required(post, p, "set")?;
        let after = required(required(set, p, "cBhvr")?, p, "cTn")?;
        check(
            flag(after.attribute("afterEffect"))?
                && required(required(set, p, "to")?, p, "strVal")?.attribute("val")
                    == Some("hidden")
                && post.children().filter(Node::is_element).count() == 1,
        )?;
        event.exit = match after.attribute("masterRel") {
            Some("sameClick") => End::Hide,
            Some("nextClick") => End::HideOnClick,
            _ => return Err(Error::Unrepresentable),
        };
    }
    ending(n, p, begin, &mut event)?;
    let bld = n
        .attribute("grpId")
        .map(number::<u32>)
        .transpose()?
        .and_then(|group| builds.get(&(spid, group)).copied());
    text_steps(n, p, bld, &mut event)?;
    Ok(event)
}

pub(super) fn candidate(n: Node<'_, '_>, p: &str) -> bool {
    n.has_tag_name((p, "cTn"))
        && n.attribute("presetClass") != Some("mediacall")
        && (n.has_attribute("presetClass")
            || matches!(
                n.attribute("nodeType"),
                Some("clickEffect" | "withEffect" | "afterEffect")
            ))
}

pub(super) fn scan<'a, 'i>(
    node: Node<'a, 'i>,
    class: Conformance,
    shapes: &Targets,
    model: &Model,
    page: SlideId,
) -> Result<Scan<'a, 'i>> {
    let p = class.presentation();
    let mut effects = Vec::new();
    let mut unsupported = Vec::new();
    let mut builds = BTreeMap::new();
    for b in node.descendants().filter(|b| b.has_tag_name((p, "bldP"))) {
        if let (Some(key), Some(group)) = (b.attribute("spid"), b.attribute("grpId"))
            && let (Ok(key), Ok(group)) = (key.parse(), group.parse())
            && builds.insert((key, group), b).is_none()
        {
            continue;
        }
        unsupported.push(b);
    }
    let mut schedule = Schedule::default();
    for n in node.descendants().filter(|&n| candidate(n, p)) {
        let at = n.range().start;
        let result = position(n, p, shapes).and_then(|position| {
            let mut value = read(n, class, shapes, &builds, position.offset()?)?;
            let slot = schedule.lower(&position, &mut value)?;
            let value = common::validated(model, page, value)?;
            schedule.place(slot, n.attribute("id"), at, model, &value)?;
            Ok(value)
        });
        match result {
            Ok(value) => {
                // MS-PPTX bounce attributes are played without their bounce.
                if n.descendants()
                    .any(|item| item.attributes().any(|a| a.namespace() == Some(P14)))
                {
                    unsupported.push(n);
                }
                effects.push((n, value));
            }
            Err(Error::Limit) => return Err(Error::Limit),
            Err(_) => {
                let (levels, sequence) = outward(n, p);
                schedule.fail(
                    levels.last().map(|step| step.range().start),
                    sequence.map(|time| time.range().start),
                );
                unsupported.push(n);
            }
        }
    }
    for item in node.descendants().filter(|n| {
        n.tag_name().namespace() == Some(p)
            && matches!(
                n.tag_name().name(),
                "anim" | "animMotion" | "animScale" | "animEffect" | "animRot" | "animClr" | "set"
            )
    }) {
        if !item.ancestors().any(|n| candidate(n, p)) {
            unsupported.push(item);
        }
    }
    Ok(Scan {
        effects,
        unsupported,
    })
}
