use super::*;
use eoc_model::{DiagnosticKind, Location};
use std::sync::Arc;

pub(crate) fn report(
    model: &mut Model,
    page: SlideId,
    path: &str,
    node: Node<'_, '_>,
) -> Result<()> {
    Ok(model.report_slide(
        page,
        DiagnosticKind::UnsupportedObject,
        Location::Source {
            part: Arc::from(path),
            bytes: node.range(),
            object: None,
        },
    )?)
}

pub(crate) fn check(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::Unrepresentable)
    }
}

pub(crate) fn timed<T>(result: std::result::Result<T, eoc_model::ModelError>) -> Result<T> {
    result.map_err(|error| match error {
        eoc_model::ModelError::ResourceLimit => Error::Limit,
        other => Error::Model(other),
    })
}

/// Shortens the active time to an end offset measured from the same origin as the begin.
pub(crate) fn end_at(event: &mut EffectNode, begin: u64, end: u64) -> Result<()> {
    let limit = end
        .checked_sub(begin)
        .filter(|&ms| ms > 0)
        .ok_or(Error::Unrepresentable)?;
    let limit = u32::try_from(limit).map_err(|_| Error::Limit)?;
    event.repeat_for_ms = Some(event.repeat_for_ms.map_or(limit, |old| old.min(limit)));
    Ok(())
}

pub(crate) fn validated(model: &Model, page: SlideId, event: EffectNode) -> Result<EffectNode> {
    match event.validate(model, page) {
        Ok(()) => Ok(event),
        Err(eoc_model::ModelError::ResourceLimit) => Err(Error::Limit),
        Err(_) => Err(Error::Unsupported),
    }
}

pub(crate) fn number<T: std::str::FromStr>(s: &str) -> Result<T> {
    s.trim().parse().map_err(|_| Error::Unrepresentable)
}

pub(crate) fn flag(value: Option<&str>) -> Result<bool> {
    match value {
        Some("true" | "1") => Ok(true),
        None | Some("false" | "0") => Ok(false),
        _ => Err(Error::Unrepresentable),
    }
}

pub(crate) fn reversed(d: Direction) -> Direction {
    use Direction::*;
    match d {
        Left => Right,
        Right => Left,
        Up => Down,
        Down => Up,
        UpLeft => DownRight,
        UpRight => DownLeft,
        DownLeft => UpRight,
        DownRight => UpLeft,
    }
}

pub(crate) fn vector(direction: Option<Direction>) -> (i32, i32) {
    use Direction::*;
    match direction.unwrap_or(Up) {
        Up => (0, -1),
        Right => (1, 0),
        Down => (0, 1),
        Left => (-1, 0),
        UpLeft => (-1, -1),
        UpRight => (1, -1),
        DownLeft => (-1, 1),
        DownRight => (1, 1),
    }
}

pub(crate) fn interactive(start: &Start) -> bool {
    !start.main()
}

pub(crate) fn groups(mut effects: &[EffectNode]) -> Vec<&[EffectNode]> {
    let mut result = Vec::new();
    while !effects.is_empty() {
        let len = 1 + effects[1..]
            .iter()
            .take_while(|a| a.start.follows())
            .count();
        let (group, next) = effects.split_at(len);
        result.push(group);
        effects = next;
    }
    result
}

fn stripped(before: &Model, after: &Model, page: SlideId) -> Result<bool> {
    let Ok(current) = after.slide_animations(page) else {
        return Ok(false);
    };
    let original = before.slide_animations(page)?;
    // Bind removed targets and marker names against the source model while they are still resolvable.
    Ok(original != current
        && original
            .iter()
            .any(|event| event.validate(after, page).is_err()))
}

fn changed(before: &Model, after: &Model, page: SlideId) -> Result<bool> {
    let current = after.slide_animations(page)?;
    if let Ok(old) = before.slide_animations(page) {
        return Ok(old != current);
    }
    if !current.is_empty() {
        return Ok(true);
    }
    Ok(after
        .slide_source(page)
        .and_then(|id| before.slide_animations(id).ok())
        .is_some_and(|old| !old.is_empty()))
}

pub(crate) fn affected(before: &Model, after: &Model, strip: bool) -> Result<BTreeSet<SlideId>> {
    let model = if strip { before } else { after };
    let check = if strip { stripped } else { changed };
    let mut pages = BTreeSet::new();
    for &page in model.slides() {
        if check(before, after, page)? {
            pages.insert(page);
        }
    }
    Ok(pages)
}

pub(crate) fn push(buffer: &mut String, piece: &str) -> Result<()> {
    if piece.len() > crate::MAX_EXPANDED_BYTES.saturating_sub(buffer.len()) {
        return Err(Error::Limit);
    }
    buffer.push_str(piece);
    Ok(())
}
