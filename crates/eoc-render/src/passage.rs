use eoc_model::TransitionEffect;

use crate::simd::Kernels;

/// The weights stay inside 32-bit shader arithmetic up to this duration.
const MAX_TOTAL: u32 = (1 << 24) - 1;
const CANCEL_BATCH: usize = 4096;
const BLACK: [u8; 4] = [0, 0, 0, 255];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub(crate) enum Motion {
    Old,
    New,
    Fade,
    FadeThroughBlack,
    PushLeft,
    PushUp,
    CoverLeft,
    UncoverLeft,
    WipeRight,
    SplitVerticalOut,
    Dissolve,
}

/// One moment of a transition between two finished pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Passage {
    pub(crate) motion: Motion,
    pub(crate) at: u32,
    pub(crate) total: u32,
}

/// Whole pixel distances of one moment, shared by the CPU painter and the shader.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Steps {
    pub(crate) across: u32,
    pub(crate) down: u32,
    /// Dissolve shows the new page where the pixel's fixed threshold is lower.
    pub(crate) limit: u32,
    /// Split shows the new page up to this doubled distance from the middle.
    pub(crate) reach: u32,
}

/// Mixes premultiplied pixels as `a` to `b` at `at` of `total`, rounded once.
pub fn blend(a: [u8; 4], b: [u8; 4], at: u64, total: u64) -> [u8; 4] {
    std::array::from_fn(|i| {
        ((u64::from(a[i]) * (total - at) + u64::from(b[i]) * at + total / 2) / total) as u8
    })
}

fn threshold(index: usize) -> u32 {
    // A stable permutation makes a dissolve independent of frame cadence and playback order.
    let mut state = (index as u32).wrapping_add(0x9e37_79b9);
    state = (state ^ (state >> 16)).wrapping_mul(0x7feb_352d);
    state = (state ^ (state >> 15)).wrapping_mul(0x846c_a68b);
    state ^ (state >> 16)
}

impl Passage {
    /// `None` for Morph, which moves objects instead of pages, and for unknown effects.
    pub fn new(effect: TransitionEffect, elapsed_ms: u32, duration_ms: u32) -> Option<Self> {
        use TransitionEffect as Effect;
        let motion = match effect {
            Effect::None => Motion::New,
            Effect::FadeSmoothly => Motion::Fade,
            Effect::FadeThroughBlack => Motion::FadeThroughBlack,
            Effect::PushLeft => Motion::PushLeft,
            Effect::PushUp => Motion::PushUp,
            Effect::CoverLeft => Motion::CoverLeft,
            Effect::UncoverLeft => Motion::UncoverLeft,
            Effect::WipeRight => Motion::WipeRight,
            Effect::SplitVerticalOut => Motion::SplitVerticalOut,
            Effect::Dissolve => Motion::Dissolve,
            Effect::Morph(_) | Effect::Unknown => return None,
        };
        let shift = if duration_ms > MAX_TOTAL { 8 } else { 0 };
        let total = duration_ms >> shift;
        let at = elapsed_ms.min(duration_ms) >> shift;
        let motion = if at == total {
            Motion::New
        } else if at == 0 {
            Motion::Old
        } else {
            motion
        };
        Some(Self { motion, at, total })
    }

    pub(crate) fn steps(&self, [width, height]: [u32; 2]) -> Steps {
        let (at, total) = (u64::from(self.at), u64::from(self.total.max(1)));
        let count = |extent: u32| ((u64::from(extent) * at + total / 2) / total) as u32;
        Steps {
            across: count(width),
            down: count(height),
            limit: ((at << 32) / total).min(u64::from(u32::MAX)) as u32,
            reach: (u64::from(width) * at / total) as u32,
        }
    }

    /// Appends the mixed page of premultiplied pixels. False means the callback cancelled it.
    pub fn paint(
        &self,
        old: &[[u8; 4]],
        new: &[[u8; 4]],
        width: usize,
        out: &mut Vec<[u8; 4]>,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> bool {
        let count = old.len().min(new.len());
        let Steps {
            across,
            down,
            limit,
            reach,
        } = self.steps([width as u32, (count / width) as u32]);
        let (dx, dy) = (across as usize, down as usize);
        let (at, total) = (u64::from(self.at), u64::from(self.total));
        let first = out.len();
        for i in 0..count {
            if i.is_multiple_of(CANCEL_BATCH) && cancelled() {
                return false;
            }
            let x = i % width;
            let pick = |arrived: bool| if arrived { new[i] } else { old[i] };
            out.push(match self.motion {
                Motion::Old | Motion::CoverLeft => old[i],
                Motion::New | Motion::UncoverLeft => new[i],
                Motion::Fade => blend(old[i], new[i], at, total),
                Motion::FadeThroughBlack if 2 * at <= total => blend(old[i], BLACK, 2 * at, total),
                Motion::FadeThroughBlack => blend(BLACK, new[i], 2 * at - total, total),
                Motion::PushLeft if x + dx >= width => new[i + dx - width],
                Motion::PushLeft => old[i + dx],
                Motion::PushUp if i + dy * width >= count => new[i + dy * width - count],
                Motion::PushUp => old[i + dy * width],
                Motion::WipeRight => pick(x < dx),
                Motion::SplitVerticalOut => pick((2 * x + 1).abs_diff(width) <= reach as usize),
                Motion::Dissolve => pick(threshold(i) < limit),
            });
        }
        // One page slides over the other, which is already in the result.
        let kernels = Kernels::active();
        if matches!(self.motion, Motion::CoverLeft | Motion::UncoverLeft) {
            for (y, row) in out[first..].chunks_exact_mut(width).enumerate() {
                if y.is_multiple_of(64) && cancelled() {
                    return false;
                }
                let line = y * width..(y + 1) * width;
                let (back, front) = if self.motion == Motion::CoverLeft {
                    (&mut row[width - dx..], &new[line][..dx])
                } else {
                    (&mut row[..width - dx], &old[line][dx..])
                };
                kernels.blend(back.as_flattened_mut(), front.as_flattened());
            }
        }
        !cancelled()
    }
}
