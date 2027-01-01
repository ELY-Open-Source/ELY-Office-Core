use eoc_model::{SlideTransition, TransitionEffect};
pub(crate) use eoc_render::blend;
use eoc_render::{CpuTile, MAX_PIXEL_BYTES, Passage, Target};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewError {
    Cancelled,
    IncompatibleFrames,
    UnknownEffect,
    /// Morph samples objects through `morph::Morph` instead of two finished frames.
    NeedsObjects,
    /// A caret, selection, comment or handle was drawn into a frame.
    Private(Target),
    Limit,
}

pub(crate) fn over(front: [u8; 4], back: [u8; 4]) -> [u8; 4] {
    let weight = 255 - u16::from(front[3]);
    std::array::from_fn(|i| {
        front[i].saturating_add(((u16::from(back[i]) * weight + 127) / 255) as u8)
    })
}

// Both inputs are complete premultiplied RGBA8 presentation frames from one snapshot.
pub fn preview(
    transition: &SlideTransition,
    from: &CpuTile,
    to: &CpuTile,
    elapsed_ms: u32,
) -> Result<Vec<u8>, PreviewError> {
    preview_until(transition, from, to, elapsed_ms, &mut || false)
}

pub fn preview_until(
    transition: &SlideTransition,
    from: &CpuTile,
    to: &CpuTile,
    elapsed_ms: u32,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>, PreviewError> {
    if cancelled() {
        return Err(PreviewError::Cancelled);
    }
    if let Some(mark) = from.overlay().or(to.overlay()) {
        return Err(PreviewError::Private(mark));
    }
    let (first, last) = (from.key(), to.key());
    let area = from.area();
    if first.version != last.version
        || first.resources != last.resources
        || first.layout != last.layout
        || first.viewport != last.viewport
        || area != to.area()
        || area.x != 0
        || area.y != 0
        || area.width != first.viewport.width()
        || area.height != first.viewport.height()
    {
        return Err(PreviewError::IncompatibleFrames);
    }
    if matches!(transition.effect, TransitionEffect::Morph(_)) {
        return Err(PreviewError::NeedsObjects);
    }
    let passage = transition
        .effective_duration_ms()
        .and_then(|duration| Passage::new(transition.effect, elapsed_ms, duration))
        .ok_or(PreviewError::UnknownEffect)?;
    let old = from.pixels().as_chunks::<4>().0;
    let new = to.pixels().as_chunks::<4>().0;
    if from.pixels().len() > MAX_PIXEL_BYTES {
        return Err(PreviewError::Limit);
    }
    let mut result = Vec::new();
    result
        .try_reserve_exact(old.len())
        .map_err(|_| PreviewError::Limit)?;
    if !passage.paint(old, new, area.width as usize, &mut result, cancelled) {
        return Err(PreviewError::Cancelled);
    }
    Ok(result.into_flattened())
}
