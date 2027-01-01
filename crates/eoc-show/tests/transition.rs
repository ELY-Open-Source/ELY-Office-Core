use std::num::NonZeroU64;

use eoc_model::{Document, Drawing, Model, Object, Shape, SlideTransition, TransitionEffect};
use eoc_render::{
    CpuTile, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX as PX, Layout, Viewport,
};
use eoc_show::transition::{PreviewError, preview, preview_until};

fn frames(width: u32, height: u32, colors: [&[[u8; 4]]; 2]) -> [DisplayList; 2] {
    let mut model = Model::default();
    let lists = colors.map(|page| {
        model.begin_slide().unwrap();
        assert!(page.len() == 1 || page.len() == (width * height) as usize);
        page.iter()
            .enumerate()
            .map(|(i, &rgba)| {
                let (w, h) = if page.len() == 1 {
                    (width, height)
                } else {
                    (1, 1)
                };
                let id = model
                    .insert(Object::Drawing(Drawing {
                        shape: Shape::Rectangle,
                        left_emu: i64::from(i as u32 % width) * PX,
                        top_emu: i64::from(i as u32 / width) * PX,
                        width_emu: u64::from(w) * PX as u64,
                        height_emu: u64::from(h) * PX as u64,
                    }))
                    .unwrap();
                Draw::Drawing { id, angle: 0, rgba }
            })
            .collect::<Vec<_>>()
    });
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let layout = Layout {
        content_width_emu: NonZeroU64::new(u64::from(width) * PX as u64).unwrap(),
        content_height_emu: NonZeroU64::new(u64::from(height) * PX as u64).unwrap(),
    };
    let viewport = Viewport::new(width, height, 1., 1.).unwrap();
    lists.map(|page| DisplayList::new(&snapshot, 0, layout, viewport, &page).unwrap())
}

fn paint(frame: &DisplayList) -> CpuTile {
    let viewport = frame.key().viewport;
    frame
        .paint(
            DeviceRect {
                x: 0,
                y: 0,
                width: viewport.width(),
                height: viewport.height(),
            },
            usize::MAX,
        )
        .unwrap()
}

fn effect(kind: TransitionEffect) -> SlideTransition {
    SlideTransition {
        effect: kind,
        duration_ms: Some(1000),
        advance_after_ms: Some(0),
        ..Default::default()
    }
}

fn red(r: u8) -> [u8; 4] {
    [r, 0, 0, 255]
}

#[test]
fn all_presets_have_exact_start_end_and_directional_midpoints_on_two_real_pages() {
    use TransitionEffect::*;
    let first = [10, 20, 30, 40, 50, 60, 70, 80].map(red);
    let second = [110, 120, 130, 140, 150, 160, 170, 180].map(red);
    let [before, after] = frames(4, 2, [&first, &second]);
    let old = paint(&before);
    let new = paint(&after);
    assert_eq!(old.pixels(), first.as_flattened());
    assert_eq!(new.pixels(), second.as_flattened());
    for kind in TransitionEffect::PRESETS {
        let transition = effect(kind);
        let initial = if kind == None {
            new.pixels()
        } else {
            old.pixels()
        };
        assert_eq!(preview(&transition, &old, &new, 0).unwrap(), initial);
        for elapsed in [1000, u32::MAX] {
            assert_eq!(
                preview(&transition, &old, &new, elapsed).unwrap(),
                new.pixels()
            );
        }
    }
    let cases = [
        (None, [110, 120, 130, 140, 150, 160, 170, 180]),
        (FadeSmoothly, [60, 70, 80, 90, 100, 110, 120, 130]),
        (FadeThroughBlack, [0; 8]),
        (PushLeft, [30, 40, 110, 120, 70, 80, 150, 160]),
        (PushUp, [50, 60, 70, 80, 110, 120, 130, 140]),
        (CoverLeft, [10, 20, 110, 120, 50, 60, 150, 160]),
        (UncoverLeft, [30, 40, 130, 140, 70, 80, 170, 180]),
        // The soft edge of both is as wide as the page.
        (WipeRight, [106, 89, 61, 44, 146, 129, 101, 84]),
        (SplitVerticalOut, [25, 105, 115, 55, 65, 145, 155, 95]),
    ];
    for (kind, row) in cases {
        assert_eq!(
            preview(&effect(kind), &old, &new, 500).unwrap(),
            row.map(red).as_flattened(),
            "{kind:?}"
        );
    }
    let transition = effect(Dissolve);
    let half = preview(&transition, &old, &new, 500).unwrap();
    assert_ne!(half, old.pixels());
    assert_ne!(half, new.pixels());
    let later = preview(&transition, &old, &new, 750).unwrap();
    for (i, (&mid, &late)) in half
        .as_chunks::<4>()
        .0
        .iter()
        .zip(later.as_chunks::<4>().0)
        .enumerate()
    {
        assert!((first[i][0]..=second[i][0]).contains(&mid[0]));
        assert!((mid[0]..=second[i][0]).contains(&late[0]));
    }
    assert_eq!(preview(&transition, &old, &new, 500).unwrap(), half);
    assert_eq!(old.pixels(), first.as_flattened());
    assert_eq!(new.pixels(), second.as_flattened());
}

#[test]
fn alpha_stays_premultiplied_through_compositing_and_zero_duration_is_immediate() {
    let [a, b] = frames(2, 1, [&[[255, 0, 0, 128]], &[[0, 0, 255, 128]]]);
    let (old, new) = (paint(&a), paint(&b));
    assert_eq!(old.pixels(), [128, 0, 0, 128, 128, 0, 0, 128]);
    assert_eq!(new.pixels(), [0, 0, 128, 128, 0, 0, 128, 128]);
    for (kind, want) in [
        (
            TransitionEffect::CoverLeft,
            [128, 0, 0, 128, 64, 0, 128, 192],
        ),
        (
            TransitionEffect::UncoverLeft,
            [128, 0, 64, 192, 0, 0, 128, 128],
        ),
        (
            TransitionEffect::FadeSmoothly,
            [64, 0, 64, 128, 64, 0, 64, 128],
        ),
        (
            TransitionEffect::FadeThroughBlack,
            [0, 0, 0, 255, 0, 0, 0, 255],
        ),
    ] {
        let mut transition = effect(kind);
        assert_eq!(preview(&transition, &old, &new, 500).unwrap(), want);
        transition.duration_ms = Some(0);
        assert_eq!(preview(&transition, &old, &new, 0).unwrap(), new.pixels());
        transition.duration_ms = Some(u32::MAX);
        assert_eq!(
            preview(&transition, &old, &new, u32::MAX / 2).unwrap(),
            want
        );
    }
}

#[test]
fn wrong_revision_partial_frames_unknown_effects_and_cancellation_produce_no_frame() {
    let [a, b] = frames(100, 100, [&[red(10)], &[red(20)]]);
    let (old, new) = (paint(&a), paint(&b));
    let other = paint(&frames(100, 100, [&[red(10)], &[red(20)]])[1]);
    let partial = b
        .paint(
            DeviceRect {
                x: 0,
                y: 0,
                width: 99,
                height: 100,
            },
            usize::MAX,
        )
        .unwrap();
    let transition = effect(TransitionEffect::PushUp);
    for invalid in [&partial, &other] {
        assert_eq!(
            preview(&transition, &old, invalid, 500),
            Err(PreviewError::IncompatibleFrames)
        );
    }
    assert_eq!(
        preview(&effect(TransitionEffect::Unknown), &old, &new, 0),
        Err(PreviewError::UnknownEffect)
    );
    for stop in [1, 3, 5] {
        let mut polls = 0;
        assert_eq!(
            preview_until(&transition, &old, &new, 500, &mut || {
                polls += 1;
                polls == stop
            }),
            Err(PreviewError::Cancelled)
        );
        assert_eq!(polls, stop);
    }
    let resumed = preview(&transition, &old, &new, 500).unwrap();
    assert_eq!(&resumed[..20_000], &old.pixels()[20_000..]);
    assert_eq!(&resumed[20_000..], &new.pixels()[..20_000]);
}
