//! Media calls of the time tree, ECMA-376 Part 1 §19.5.17, as PowerPoint nests them.
use super::common::{check, number};
use super::*;
use eoc_model::{MediaCall as Call, MediaStart};

fn target(behavior: Node<'_, '_>, p: &str) -> Result<u32> {
    let shape = required(required(behavior, p, "tgtEl")?, p, "spTgt")?;
    check(!shape.children().any(|n| n.is_element()))?;
    number(shape.attribute("spid").ok_or(Error::Unrepresentable)?)
}

fn seconds(text: &str) -> Result<u64> {
    let value = number::<f64>(text)?;
    let ms = (value * 1000.).round();
    check((0. ..=f64::from(u32::MAX)).contains(&ms))?;
    Ok(ms as u64)
}

pub(crate) fn in_seconds(ms: u64) -> String {
    let text = format!("{}.{:03}", ms / 1000, ms % 1000);
    let short = text.trim_end_matches('0');
    if short.ends_with('.') {
        format!("{short}0")
    } else {
        short.to_owned()
    }
}

fn parse_call(text: &str) -> Result<Call> {
    Ok(match text {
        "play" => Call::Play,
        "pause" => Call::Pause,
        "stop" => Call::Stop,
        "togglePause" => Call::Toggle,
        _ => {
            let from = text
                .strip_prefix("playFrom(")
                .and_then(|rest| rest.strip_suffix(')'))
                .ok_or(Error::Unrepresentable)?;
            Call::PlayFrom(seconds(from)?)
        }
    })
}

pub(super) fn is_call(n: Node<'_, '_>) -> bool {
    n.attribute("presetClass") == Some("mediacall")
}

/// The command of an effect node, its duration and the shape it acts on.
fn command(n: Node<'_, '_>, p: &str) -> Result<(Call, u32, u32)> {
    let mut actions = required(n, p, "childTnLst")?
        .children()
        .filter(Node::is_element);
    let action = actions.next().ok_or(Error::Unrepresentable)?;
    check(
        actions.next().is_none()
            && action.has_tag_name((p, "cmd"))
            && matches!(action.attribute("type"), None | Some("call")),
    )?;
    let behavior = required(action, p, "cBhvr")?;
    let time = required(behavior, p, "cTn")?;
    let begins = time
        .descendants()
        .filter(|n| n.has_tag_name((p, "cond")))
        .all(|n| n.attribute("delay") == Some("0") && !n.has_attribute("evt"));
    check(
        begins
            && ["repeatCount", "repeatDur", "spd", "accel", "decel"]
                .iter()
                .all(|key| !time.has_attribute(*key))
            && !common::flag(time.attribute("autoRev"))?,
    )?;
    let call = parse_call(action.attribute("cmd").ok_or(Error::Unrepresentable)?)?;
    let duration = number(time.attribute("dur").unwrap_or("0"))?;
    Ok((call, duration, target(behavior, p)?))
}

/// PowerPoint gives every clip a sequence of its own that plays or pauses it on a click.
/// That is how the media control works anyway, so it is no effect of the author.
pub(crate) fn control(seq: Node<'_, '_>, p: &str) -> Option<u32> {
    let time = child(seq, p, "cTn").ok()??;
    if !seq.has_tag_name((p, "seq")) || time.attribute("nodeType") != Some("interactiveSeq") {
        return None;
    }
    let mut effects = time
        .descendants()
        .filter(|n| n.has_tag_name((p, "cTn")) && n.has_attribute("presetClass"));
    let effect = effects.next().filter(|&n| is_call(n))?;
    let commands = time.descendants().filter(|n| n.has_tag_name((p, "cmd")));
    if effects.next().is_some() || commands.count() != 1 {
        return None;
    }
    let (call, _, spid) = command(effect, p).ok()?;
    let conditions = child(time, p, "stCondLst").ok()??;
    let mut starts = conditions.children().filter(Node::is_element);
    let start = starts.next()?;
    let source = target(start, p).ok()?;
    let at_once = time
        .descendants()
        .filter(|n| n.has_tag_name((p, "cond")))
        .all(|n| n.attribute("delay") == Some("0"));
    let own = call == Call::Toggle
        && starts.next().is_none()
        && start.attribute("evt") == Some("onClick")
        && source == spid
        && at_once
        && effect.attribute("fill") != Some("remove")
        && matches!(effect.attribute("repeatCount"), None | Some("1000"));
    own.then_some(spid)
}

pub(super) fn controlled(n: Node<'_, '_>, p: &str) -> bool {
    n.ancestors()
        .find(|n| {
            n.has_tag_name((p, "seq"))
                && child(*n, p, "cTn").is_ok_and(|n| {
                    n.and_then(|n| n.attribute("nodeType")) == Some("interactiveSeq")
                })
        })
        .is_some_and(|seq| control(seq, p).is_some())
}

pub(super) fn read(
    n: Node<'_, '_>,
    p: &str,
    shapes: &BTreeMap<u32, ObjectId>,
) -> Result<EffectNode> {
    let (call, duration, spid) = command(n, p)?;
    check(
        ["spd", "repeatDur", "accel", "decel"]
            .iter()
            .all(|key| !n.has_attribute(*key))
            && ["endCondLst", "endSync", "iterate", "subTnLst"]
                .iter()
                .all(|name| !n.children().any(|c| c.has_tag_name((p, *name)))),
    )?;
    let id = *shapes.get(&spid).ok_or(Error::Unrepresentable)?;
    let mut event = EffectNode::new(id, Effect::Media(call));
    event.duration_ms = duration;
    event.repeat = decode::repeats(n)?;
    event.auto_reverse = common::flag(n.attribute("autoRev"))?;
    event.exit = decode::ending_fill(n)?;
    Ok(event)
}

pub(super) fn write(
    value: &EffectNode,
    call: Call,
    [id, behavior]: [u32; 2],
    spid: u32,
    (mode, delay): (&str, u64),
) -> Result<String> {
    let (preset, command) = match call {
        Call::Play => (1, "play".to_owned()),
        Call::PlayFrom(at) => (1, format!("playFrom({})", in_seconds(at))),
        Call::Pause => (2, "pause".to_owned()),
        Call::Toggle => (2, "togglePause".to_owned()),
        Call::Stop => (3, "stop".to_owned()),
    };
    let repeat = match value.repeat {
        Some(1.) => String::new(),
        value => format!(r#" repeatCount="{}""#, encode::repeats(value)?),
    };
    let fill = encode::ending_fill(value);
    let duration = value.duration_ms;
    Ok(format!(
        r#"<p:par><p:cTn id="{id}" presetID="{preset}" presetClass="mediacall" presetSubtype="0"{repeat} fill="{fill}" nodeType="{mode}"><p:stCondLst><p:cond delay="{delay}"/></p:stCondLst><p:childTnLst><p:cmd type="call" cmd="{command}"><p:cBhvr><p:cTn id="{behavior}" dur="{duration}" fill="hold"/><p:tgtEl><p:spTgt spid="{spid}"/></p:tgtEl></p:cBhvr></p:cmd></p:childTnLst></p:cTn></p:par>"#
    ))
}

/// A playback node that starts by its own condition instead of a call.
pub(super) struct Begun<'a, 'i> {
    pub conditions: Node<'a, 'i>,
    pub spid: u32,
    pub start: MediaStart,
}

pub(super) fn begun<'a, 'i>(timing: Node<'a, 'i>, p: &str) -> Vec<Begun<'a, 'i>> {
    let nodes = timing
        .descendants()
        .filter(|n| n.has_tag_name((p, "cMediaNode")));
    nodes
        .filter_map(|node| {
            let time = child(node, p, "cTn").ok()??;
            let conditions = child(time, p, "stCondLst").ok()??;
            let mut starts = conditions.children().filter(Node::is_element);
            let first = starts.next().filter(|_| starts.next().is_none())?;
            let start = match (first.attribute("evt"), first.attribute("delay")) {
                (None, Some("0")) => MediaStart::Automatic,
                (Some("onNext"), _) => MediaStart::InSequence,
                _ => return None,
            };
            Some(Begun {
                conditions,
                spid: target(node, p).ok()?,
                start,
            })
        })
        .collect()
}
