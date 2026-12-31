use eoc_model::{SlideTransition, TransitionEffect};
use eoc_render::{CpuTile, Target, simd::Kernels};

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

pub(crate) fn blend(a: [u8; 4], b: [u8; 4], at: u64, total: u64) -> [u8; 4] {
    std::array::from_fn(|i| {
        ((u64::from(a[i]) * (total - at) + u64::from(b[i]) * at + total / 2) / total) as u8
    })
}

pub(crate) fn over(front: [u8; 4], back: [u8; 4]) -> [u8; 4] {
    let weight = 255 - u16::from(front[3]);
    std::array::from_fn(|i| {
        front[i].saturating_add(((u16::from(back[i]) * weight + 127) / 255) as u8)
    })
}

// Moves one frame horizontally over the other, which is already in the result.
fn slide_over(
    effect: TransitionEffect,
    (old, new): (&[[u8; 4]], &[[u8; 4]]),
    (width, dx): (usize, usize),
    result: &mut [u8],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<(), PreviewError> {
    let kernels = Kernels::active();
    for (y, row) in result.chunks_exact_mut(width * 4).enumerate() {
        if y.is_multiple_of(64) && cancelled() {
            return Err(PreviewError::Cancelled);
        }
        let line = y * width..(y + 1) * width;
        if effect == TransitionEffect::CoverLeft {
            let front = new[line][..dx].as_flattened();
            kernels.blend(&mut row[(width - dx) * 4..], front);
        } else {
            let front = old[line][dx..].as_flattened();
            kernels.blend(&mut row[..(width - dx) * 4], front);
        }
    }
    Ok(())
}

fn threshold(index: usize) -> u64 {
    // A stable permutation makes a dissolve independent of frame cadence and playback order.
    let mut state = (index as u32).wrapping_add(0x9e37_79b9);
    state = (state ^ (state >> 16)).wrapping_mul(0x7feb_352d);
    state = (state ^ (state >> 15)).wrapping_mul(0x846c_a68b);
    u64::from(state ^ (state >> 16))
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
    use TransitionEffect::*;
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
    if matches!(transition.effect, Morph(_)) {
        return Err(PreviewError::NeedsObjects);
    }
    let total = u64::from(
        transition
            .effective_duration_ms()
            .ok_or(PreviewError::UnknownEffect)?,
    );
    let at = u64::from(elapsed_ms).min(total);
    let old = from.pixels().as_chunks::<4>().0;
    let new = to.pixels().as_chunks::<4>().0;
    let bytes = from.pixels().len();
    if bytes > 256 * 1024 * 1024 {
        return Err(PreviewError::Limit);
    }
    let mut result = Vec::new();
    result
        .try_reserve_exact(bytes)
        .map_err(|_| PreviewError::Limit)?;
    let width = area.width as usize;
    let count = |extent: u32| ((u64::from(extent) * at + total / 2) / total.max(1)) as usize;
    let dx = count(area.width);
    let dy = count(area.height);
    let limit = (at << 32) / total.max(1);
    for i in 0..old.len() {
        if i.is_multiple_of(4096) && cancelled() {
            return Err(PreviewError::Cancelled);
        }
        let x = i % width;
        let pixel = if at == total {
            new[i]
        } else if at == 0 {
            old[i]
        } else {
            match transition.effect {
                None => new[i],
                FadeSmoothly => blend(old[i], new[i], at, total),
                FadeThroughBlack => {
                    let black = [0, 0, 0, 255];
                    if 2 * at <= total {
                        blend(old[i], black, 2 * at, total)
                    } else {
                        blend(black, new[i], 2 * at - total, total)
                    }
                }
                PushLeft if x + dx >= width => new[i + dx - width],
                PushLeft => old[i + dx],
                PushUp if i + dy * width >= old.len() => new[i + dy * width - old.len()],
                PushUp => old[i + dy * width],
                CoverLeft => old[i],
                UncoverLeft => new[i],
                WipeRight => {
                    if x < dx {
                        new[i]
                    } else {
                        old[i]
                    }
                }
                SplitVerticalOut => {
                    let distance = (2 * x + 1).abs_diff(width);
                    if distance as u64 * total <= u64::from(area.width) * at {
                        new[i]
                    } else {
                        old[i]
                    }
                }
                Dissolve => {
                    if threshold(i) < limit {
                        new[i]
                    } else {
                        old[i]
                    }
                }
                Morph(_) => return Err(PreviewError::NeedsObjects),
                Unknown => return Err(PreviewError::UnknownEffect),
            }
        };
        result.extend_from_slice(&pixel);
    }
    if at != 0 && at != total && matches!(transition.effect, CoverLeft | UncoverLeft) {
        let frames = (old, new);
        slide_over(
            transition.effect,
            frames,
            (width, dx),
            &mut result,
            cancelled,
        )?;
    }
    if cancelled() {
        return Err(PreviewError::Cancelled);
    }
    Ok(result)
}
