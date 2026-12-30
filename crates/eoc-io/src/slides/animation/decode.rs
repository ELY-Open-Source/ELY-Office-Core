use super::*;
use common::{check, flag, number, reversed};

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
            check(
                motions.next().is_none()
                    && matches!(motion.attribute("origin"), None | Some("layout"))
                    && matches!(motion.attribute("pathEditMode"), None | Some("relative")),
            )?;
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

fn condition<'a, 'i>(n: Node<'a, 'i>, p: &str) -> Result<Option<Node<'a, 'i>>> {
    child(n, p, "stCondLst")?
        .map(|list| required(list, p, "cond"))
        .transpose()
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

fn begin(
    n: Node<'_, '_>,
    p: &str,
    shapes: &Targets,
    previous: Option<&str>,
) -> Result<(Start, u32)> {
    let mut start = match n.attribute("nodeType") {
        Some("clickEffect") => Start::Click,
        Some("withEffect") => Start::WithPrevious,
        Some("afterEffect") => Start::AfterPrevious,
        None => Start::Click,
        _ => return Err(Error::Unrepresentable),
    };
    let mut delay = 0u32;
    let mut interactive = false;
    for parent in n.ancestors().filter(|n| n.has_tag_name((p, "cTn"))) {
        let kind = parent.attribute("nodeType");
        if matches!(kind, Some("tmRoot" | "mainSeq")) {
            break;
        }
        if parent != n && matches!(kind, Some("clickEffect" | "afterEffect" | "withEffect")) {
            return Err(Error::Unrepresentable);
        }
        interactive |= kind == Some("interactiveSeq");
        let Some(cond) = condition(parent, p)? else {
            continue;
        };
        if let Some(value) = trigger(cond, p, shapes)?
            && (parent == n || matches!(start, Start::Click))
        {
            start = value;
        }
        if let Some(time) = cond.attribute("delay")
            && time != "indefinite"
        {
            delay = delay
                .checked_add(number::<u32>(time)?)
                .ok_or(Error::Limit)?;
        }
        if let Some(target) = child(cond, p, "tn")? {
            check(previous == target.attribute("val"))?;
            start = match cond.attribute("evt") {
                Some("onBegin" | "begin") => Start::WithPrevious,
                Some("onEnd" | "end") => Start::AfterPrevious,
                _ => return Err(Error::Unrepresentable),
            };
        } else {
            check(matches!(
                cond.attribute("evt"),
                None | Some("onClick" | "onNext" | "onBegin" | "begin")
            ))?;
        }
    }
    check(!interactive || !matches!(start, Start::Click))?;
    Ok((start, delay))
}

fn read(
    n: Node<'_, '_>,
    class: Conformance,
    shapes: &Targets,
    builds: &Builds<'_, '_>,
    previous: Option<&str>,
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
        let time = number::<u32>(ct.attribute("dur").unwrap_or("0"))?;
        duration = duration.max(time);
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
    event.duration_ms = match n.attribute("dur") {
        None | Some("indefinite") => duration,
        Some(v) => number(v)?,
    };
    check(
        behavior_count != 0
            && !n.has_attribute("repeatDur")
            && !n.has_attribute("spd")
            && child(n, p, "endCondLst")?.is_none()
            && child(n, p, "endSync")?.is_none(),
    )?;
    event.repeat = match n.attribute("repeatCount") {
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
            after.attribute("masterRel") == Some("sameClick")
                && flag(after.attribute("afterEffect"))?
                && required(required(set, p, "to")?, p, "strVal")?.attribute("val")
                    == Some("hidden")
                && post.children().filter(Node::is_element).count() == 1,
        )?;
        event.exit = End::Hide;
    }
    (event.start, event.delay_ms) = begin(n, p, shapes, previous)?;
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
    let mut previous = None;
    let mut unresolved = false;
    for n in node.descendants().filter(|&n| candidate(n, p)) {
        match read(n, class, shapes, &builds, previous).and_then(|value| {
            check(
                !unresolved || !matches!(value.start, Start::AfterPrevious | Start::WithPrevious),
            )?;
            common::validated(model, page, value)
        }) {
            Ok(value) => {
                unresolved = false;
                effects.push((n, value));
            }
            Err(Error::Limit) => return Err(Error::Limit),
            Err(_) => {
                unresolved = true;
                unsupported.push(n);
            }
        }
        previous = n.attribute("id");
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
