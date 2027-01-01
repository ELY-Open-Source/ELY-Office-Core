//! ODF 1.4 Part 3 §15.6.1 and §19.5: media commands and their play position in seconds.
use super::*;
use crate::slides::animation::calls::in_seconds;
use common::{check, number};
use eoc_model::MediaCall as Call;

const START: &str = "ooo-media-start";
const TOGGLE: &str = "ooo-media-toggle-pause";
const STOP: &str = "ooo-media-stop";

pub(super) fn is_call(n: Node<'_, '_>) -> bool {
    n.attribute((PRESENTATION, "preset-class")) == Some("media-call")
}

fn position(command: Node<'_, '_>) -> Result<Option<u64>> {
    let mut params = command.children().filter(Node::is_element);
    let Some(param) = params.next() else {
        return Ok(None);
    };
    // §19.5 calls the parameter both "media-time" and "play".
    check(
        params.next().is_none()
            && param.has_tag_name((ANIM, "param"))
            && matches!(param.attribute((ANIM, "name")), Some("media-time" | "play")),
    )?;
    let value = param
        .attribute((ANIM, "value"))
        .ok_or(Error::Unrepresentable)?;
    let ms = (number::<f64>(value)? * 1000.).round();
    check((0. ..=f64::from(u32::MAX)).contains(&ms))?;
    Ok(Some(ms as u64))
}

/// The call of an effect node and the ID of the shape it acts on.
pub(super) fn command<'a>(n: Node<'a, '_>) -> Result<(Call, &'a str)> {
    let mut actions = n
        .descendants()
        .filter(|n| n.is_element() && !n.has_tag_name((ANIM, "param")));
    let mut command = actions.next().ok_or(Error::Unrepresentable)?;
    if !command.has_tag_name((ANIM, "command")) {
        check(command.has_tag_name((ANIM, "par")))?;
        command = actions.next().ok_or(Error::Unrepresentable)?;
    }
    check(
        actions.next().is_none()
            && command.has_tag_name((ANIM, "command"))
            && (command == n
                || matches!(
                    command.attribute((SMIL, "begin")),
                    None | Some("0" | "0s" | "0ms")
                ))
            && !command.has_attribute((SMIL, "end")),
    )?;
    let from = position(command)?;
    let call = match (command.attribute((ANIM, "command")), from) {
        (Some("play"), Some(at)) => Call::PlayFrom(at),
        (Some("play"), None) => Call::Play,
        (Some("toggle-pause"), None) => Call::Toggle,
        (Some("stop"), None) => Call::Stop,
        _ => return Err(Error::Unrepresentable),
    };
    let target = command
        .attribute((SMIL, "targetElement"))
        .or_else(|| n.attribute((SMIL, "targetElement")))
        .ok_or(Error::Unrepresentable)?;
    Ok((call, target))
}

/// A sequence that only plays or pauses the clip that was clicked is its media control.
pub(super) fn controlled(n: Node<'_, '_>) -> bool {
    let Some(seq) = n.ancestors().find(|n| {
        n.attribute((PRESENTATION, "node-type")) == Some("interactive-sequence")
            && n.has_tag_name((ANIM, "seq"))
    }) else {
        return false;
    };
    let mut effects = seq
        .descendants()
        .filter(|n| n.has_attribute((PRESENTATION, "preset-class")));
    let Some(effect) = effects.next().filter(|&n| is_call(n)) else {
        return false;
    };
    let commands = seq
        .descendants()
        .filter(|n| n.has_tag_name((ANIM, "command")));
    let Ok((Call::Toggle, target)) = command(effect) else {
        return false;
    };
    let mut begins = seq
        .descendants()
        .filter_map(|n| n.attribute((SMIL, "begin")))
        .filter(|begin| !matches!(*begin, "0" | "0s" | "0ms"));
    effects.next().is_none()
        && commands.count() == 1
        && begins.next().and_then(|begin| begin.strip_suffix(".click")) == Some(target)
        && begins.next().is_none()
}

pub(super) fn write(call: Call, target: &str) -> Result<(&'static str, String)> {
    let (preset, name, param) = match call {
        Call::Play => (START, "play", String::new()),
        Call::PlayFrom(at) => (
            START,
            "play",
            format!(
                r#"<anim:param anim:name="media-time" anim:value="{}"/>"#,
                in_seconds(at)
            ),
        ),
        Call::Toggle => (TOGGLE, "toggle-pause", String::new()),
        Call::Stop => (STOP, "stop", String::new()),
        // ODF can only toggle, which would play a clip that already waits.
        Call::Pause => return Err(Error::Unrepresentable),
    };
    Ok((
        preset,
        format!(r#"<anim:command {target} anim:command="{name}">{param}</anim:command>"#),
    ))
}
