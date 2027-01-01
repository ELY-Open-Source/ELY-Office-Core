#![cfg(feature = "gpu")]

#[cfg(windows)]
#[path = "gpu/d3d11.rs"]
mod d3d11;
#[path = "gpu/device.rs"]
mod device;
mod screen;

use std::sync::Arc;
use std::time::{Duration, Instant};

use device::*;
use eoc_model::memory::{self, Category, Ledger, MemoryError, Priority, Quota};
use eoc_model::{AnimationDirection as Side, PageMove, RevealPattern as Shape, TransitionEffect};
use eoc_render::gpu::{
    Composition, Delivery, Drawing, Frame, Gpu, GpuError, Host, Limits, Options, Presenter,
    Resource, SurfaceAction, wgpu,
};
use eoc_render::{
    Alpha, CpuTiles, Image, ImageFrame, Passage, PixelFormat, Placement, Reason, RenderError,
    Scene, SceneLayer, Source, TILE, Viewport,
};
use screen::{HEIGHT, Page, WIDTH, list, reference, scrolled, slide, view, views};

fn show(presenter: &mut Presenter, scene: &Scene) -> Frame {
    presenter.request(scene.clone()).unwrap();
    match next(presenter) {
        Delivery::Frame(frame) => *frame,
        other => panic!("{other:?} {:?}", presenter.status()),
    }
}

fn plain(page: Page, view: Viewport) -> (Scene, Vec<u8>) {
    let list = list(page, view);
    let pixels = reference(&list);
    (Scene::new(vec![list.into()]).unwrap(), pixels)
}

#[test]
fn every_view_matches_the_cpu_reference_in_both_formats() {
    for gpu in gpus() {
        for format in [PixelFormat::Rgba8, PixelFormat::Bgra8] {
            let mut presenter = presenter(&gpu, format, Limits::default());
            for (name, view) in views() {
                let page = Page {
                    caret: Some(250),
                    ..Page::default()
                };
                let (scene, expected) = plain(page, view);
                let frame = show(&mut presenter, &scene);
                assert_eq!(frame.key, scene.key());
                let label = format!("{:?} {format:?} {name}", gpu.info().backend);
                compare(&label, &read(&gpu, &frame), &expected, 2, 8);
            }
        }
    }
}

#[test]
fn slide_groups_match_the_cpu_reference() {
    for gpu in gpus() {
        let mut presenter = presenter(&gpu, PixelFormat::Bgra8, Limits::default());
        for (name, view) in views() {
            for moved in [0, 170] {
                let list = slide(moved, view);
                let expected = reference(&list);
                presenter
                    .request(Scene::new(vec![list.into()]).unwrap())
                    .unwrap();
                let frame = match next(&mut presenter) {
                    Delivery::Frame(frame) => frame,
                    // The scrolled view lies below the last group in both positions.
                    Delivery::Unchanged(_) if name == "scroll" && moved > 0 => continue,
                    other => panic!("{other:?}"),
                };
                let label = format!("{:?} slide {name} {moved}", gpu.info().backend);
                compare(&label, &read(&gpu, &frame), &expected, 2, 8);
            }
        }
    }
}

#[test]
fn local_changes_redraw_little_and_equal_a_full_redraw() {
    for gpu in gpus() {
        let mut kept = presenter(&gpu, PixelFormat::Bgra8, Limits::default());
        let (scene, _) = plain(Page::default(), view(1.));
        let first = show(&mut kept, &scene);
        assert!(first.redraws.iter().all(|r| r.reason == Reason::NewStore));
        let all = first.redraws.len();
        drop(first);

        let moved = Page {
            moved: 140,
            ..Page::default()
        };
        let steps = [
            (
                Page::default(),
                scrolled(view(1.), 0., 300.),
                Reason::Exposed,
            ),
            (Page::default(), view(1.), Reason::Content),
            (moved, view(1.), Reason::Content),
        ];
        for (index, (page, view, reason)) in steps.into_iter().enumerate() {
            let (scene, _) = plain(page, view);
            let frame = show(&mut kept, &scene);
            assert!(frame.redraws.len() < all, "{index}");
            assert!(frame.redraws.iter().all(|r| r.reason == reason));
            assert_eq!(frame.redraws.is_empty(), index == 1);
            assert!(frame.uploaded_bytes < u64::from(WIDTH * HEIGHT * 4) / 4);
            let mut fresh = presenter(&gpu, PixelFormat::Bgra8, Limits::default());
            let full = show(&mut fresh, &scene);
            assert!(read(&gpu, &frame) == read(&gpu, &full), "{index}");
        }

        let caret = Page {
            caret: Some(222),
            ..moved
        };
        let (scene, expected) = plain(caret, view(1.));
        let frame = show(&mut kept, &scene);
        assert_eq!(frame.redraws, []);
        assert_eq!(frame.damage.len(), 1);
        assert_eq!([frame.damage[0].x, frame.damage[0].width], [222, 2]);
        compare("caret", &read(&gpu, &frame), &expected, 2, 8);
        drop(frame);
        kept.request(scene).unwrap();
        assert!(matches!(next(&mut kept), Delivery::Unchanged(_)));
    }
}

fn video(revision: u64) -> Arc<Image> {
    let (width, height, stride) = (20u32, 10u32, 96u32);
    let mut bytes = vec![0x5a; (stride * height) as usize];
    for y in 0..height {
        for x in 0..width {
            let at = (y * stride + x * 4) as usize;
            let level = (x * 6 + y * 4 + revision as u32) as u8;
            bytes[at..at + 4].copy_from_slice(&[level, 20, 255 - level, 128 + level / 2]);
        }
    }
    let format = PixelFormat::Bgra8;
    let size = [width, height];
    Arc::new(
        Image::new(
            7,
            revision,
            size,
            stride,
            format,
            Alpha::Straight,
            bytes.into(),
        )
        .unwrap(),
    )
}

#[test]
fn playback_layers_match_the_cpu_and_upload_only_the_new_picture() {
    let base = list(Page::default(), view(1.));
    let scene = |step: u32| {
        let at = f64::from(step);
        let moving = Placement {
            scale: 0.6 + at * 0.13,
            offset: [30.3 + at * 17.7, 12.9],
            clip: [40., 20., 520.5, 400.],
            opacity: 0.75,
        };
        Scene::new(vec![
            base.clone().into(),
            SceneLayer {
                source: Source::Image(video(step.into()), [50., 40., 253.5, 170.25].into()),
                placement: Placement::default(),
            },
            SceneLayer {
                source: Source::List(base.clone()),
                placement: moving,
            },
        ])
        .unwrap()
    };
    for gpu in gpus() {
        let mut presenter = presenter(&gpu, PixelFormat::Rgba8, Limits::default());
        for step in 0..5 {
            let scene = scene(step);
            let frame = show(&mut presenter, &scene);
            let mut tiles = CpuTiles::new(FORMAT, 64 << 20).unwrap();
            let shown = tiles.update(&scene).unwrap();
            let expected = shown
                .compose(|id| shown.changed.iter().find(|t| t.id == id))
                .unwrap();
            let name = format!("{:?} step {step}", gpu.info().backend);
            compare(&name, &read(&gpu, &frame), &expected, 3, 8);
            if step > 0 {
                assert_eq!(frame.redraws, []);
                assert!(frame.uploaded_bytes < 8192, "{}", frame.uploaded_bytes);
            }
        }
    }
}

#[test]
fn held_frames_stay_intact_while_requests_merge() {
    for gpu in gpus() {
        let limits = Limits {
            surfaces: 2,
            ..Limits::default()
        };
        let mut presenter = presenter(&gpu, PixelFormat::Rgba8, limits);
        let scene = |n: u8| {
            let page = Page {
                tint: n,
                ..Page::default()
            };
            plain(page, view(1.)).0
        };
        let first = show(&mut presenter, &scene(1));
        let before = read(&gpu, &first);
        let second = show(&mut presenter, &scene(60));
        presenter.request(scene(90)).unwrap();
        for _ in 0..50 {
            gpu.device().poll(wgpu::PollType::Poll).unwrap();
            assert!(presenter.advance().unwrap().is_none());
        }
        let stale = scene(100);
        let newest = scene(120);
        presenter.request(newest.clone()).unwrap();
        assert_eq!(presenter.usage().replaced, 1);
        let refused = presenter.request(stale);
        assert_eq!(refused, Err(GpuError::Render(RenderError::StaleFrame)));
        assert!(before == read(&gpu, &first));
        drop(second);
        let Delivery::Frame(third) = next(&mut presenter) else {
            panic!("the released surface was not reused");
        };
        assert_eq!(third.key, newest.key());
        assert!(before == read(&gpu, &first));
        assert_eq!(
            presenter.usage().surface_bytes,
            u64::from(WIDTH * HEIGHT * 4) * 2
        );

        presenter.set_paused(true);
        presenter.request(scene(130)).unwrap();
        assert!(presenter.advance().unwrap().is_none());
        drop(first);
        presenter.set_paused(false);
        assert!(matches!(next(&mut presenter), Delivery::Frame(_)));
        let mut closing = presenter.close();
        let start = Instant::now();
        while !closing.is_finished() {
            assert!(start.elapsed() < WAIT);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn prefetched_tiles_are_ready_and_the_queue_is_bounded() {
    for gpu in gpus() {
        let mut presenter = presenter(&gpu, PixelFormat::Rgba8, Limits::default());
        drop(show(&mut presenter, &plain(Page::default(), view(1.)).0));
        let (ahead, expected) = plain(Page::default(), scrolled(view(1.), 0., 768.));
        let start = Instant::now();
        while presenter.usage().frames_in_flight > 0 && start.elapsed() < WAIT {
            assert!(presenter.advance().unwrap().is_none());
        }
        assert!(presenter.prefetch(ahead.clone()));
        assert!(presenter.prefetch(ahead.clone()));
        assert!(!presenter.prefetch(ahead.clone()));
        assert_eq!(presenter.usage().skipped_prefetches, 1);
        assert!(presenter.advance().unwrap().is_none());
        presenter.cancel_prefetch();
        let (again, _) = plain(Page::default(), scrolled(view(1.), 0., 768.));
        let frame = show(&mut presenter, &again);
        assert_eq!(frame.redraws, []);
        compare("prefetch", &read(&gpu, &frame), &expected, 2, 8);
    }
}

fn tiles(delivery: Delivery) -> Vec<u8> {
    let Delivery::Tiles(frame) = delivery else {
        panic!("{delivery:?}");
    };
    frame
        .compose(|id| frame.changed.iter().find(|t| t.id == id))
        .unwrap()
}

#[test]
fn a_lost_device_falls_back_to_cpu_tiles_and_returns_a_limited_number_of_times() {
    for gpu in gpus() {
        let options = Options {
            backends: gpu.info().backend.into(),
            ..Options::default()
        };
        let limits = Limits {
            restarts: 1,
            ..Limits::default()
        };
        let own = Gpu::open(&options).unwrap();
        let mut presenter = presenter(&own, PixelFormat::Rgba8, limits);
        let (scene, expected) = plain(Page::default(), view(1.));
        let old = show(&mut presenter, &scene);
        own.device().destroy();
        // No new request is needed: the last screen is delivered again from the CPU.
        assert!(tiles(next(&mut presenter)) == expected);
        assert!(own.loss().is_reported());
        let status = presenter.status();
        assert_eq!(status.drawing, Drawing::Cpu);
        assert_eq!(status.host, Composition::Tiles);
        assert_eq!(status.reason, Some(GpuError::DeviceLost));
        drop(old);

        let fresh = Gpu::open(&options).unwrap();
        assert_ne!(fresh.generation(), own.generation());
        let restored = presenter.restore(fresh.clone(), PixelFormat::Rgba8, Host::SameDevice);
        assert_eq!(restored, Ok(()));
        let Delivery::Frame(frame) = next(&mut presenter) else {
            panic!("the GPU path did not return");
        };
        assert_eq!(frame.device_generation(), fresh.generation());
        assert!(frame.redraws.iter().all(|r| r.reason == Reason::NewStore));
        compare("restored", &read(&fresh, &frame), &expected, 2, 8);
        fresh.loss().report();
        assert!(tiles(next(&mut presenter)) == expected);
        let again = presenter.restore(gpu.clone(), PixelFormat::Rgba8, Host::SameDevice);
        assert_eq!(again, Err(GpuError::RestartLimit));
    }
}

/// wgpu reports a destroyed device after its queue has run empty, which a busy card delays.
/// Here the report never comes, so only the refused work tells that the device is gone.
#[test]
fn a_frame_that_a_lost_device_refuses_is_drawn_on_the_cpu_at_once() {
    let (first, still) = plain(Page::default(), view(1.));
    for gpu in gpus() {
        let options = Options {
            backends: gpu.info().backend.into(),
            ..Options::default()
        };
        let own = Gpu::open(&options).unwrap();
        own.device().set_device_lost_callback(|_, _| {});
        let mut windows = [PixelFormat::Rgba8, PixelFormat::Bgra8]
            .map(|format| presenter(&own, format, Limits::default()));
        for window in &mut windows {
            show(window, &first);
        }
        own.device().destroy();
        let (second, expected) = plain(Page::default(), scrolled(view(1.), 0., 300.));
        let [one, other] = &mut windows;
        one.request(second).unwrap();
        assert!(tiles(next(one)) == expected);
        assert_eq!(one.status().reason, Some(GpuError::DeviceLost));
        assert!(own.loss().is_reported());
        // Every window of the same device learns of it without a request of its own.
        assert!(tiles(next(other)) == still);
        assert_eq!(other.status().drawing, Drawing::Cpu);
    }
}

#[test]
fn exhausted_limits_use_the_cpu_and_name_the_resource() {
    let (scene, expected) = plain(Page::default(), view(1.));
    for gpu in gpus() {
        for (limits, resource) in [
            (
                Limits {
                    tile_bytes: 0,
                    ..Limits::default()
                },
                Resource::Tiles,
            ),
            (
                Limits {
                    upload_bytes: 4096,
                    ..Limits::default()
                },
                Resource::Upload,
            ),
        ] {
            let mut presenter = presenter(&gpu, PixelFormat::Rgba8, limits);
            presenter.request(scene.clone()).unwrap();
            assert!(tiles(next(&mut presenter)) == expected);
            assert_eq!(presenter.status().reason, Some(GpuError::Limit(resource)));
        }
    }
}

#[test]
fn a_cpu_only_presenter_works_and_reports_when_nothing_can_be_shown() {
    let (scene, expected) = plain(Page::default(), view(1.));
    let reason = Some(GpuError::NoAdapter);
    let mut remote = Presenter::cpu(reason.clone(), FORMAT, Limits::default()).unwrap();
    remote.request(scene.clone()).unwrap();
    assert!(tiles(next(&mut remote)) == expected);
    assert_eq!(remote.status().reason, reason);
    remote.request(scene.clone()).unwrap();
    assert!(matches!(next(&mut remote), Delivery::Unchanged(_)));

    let limits = Limits {
        cpu_tile_bytes: (TILE * TILE * 4) as usize,
        ..Limits::default()
    };
    let mut blocked = Presenter::cpu(reason, FORMAT, limits).unwrap();
    blocked.request(scene).unwrap();
    assert_eq!(
        blocked.advance().err(),
        Some(GpuError::NoPresentation {
            gpu: Some(Box::new(GpuError::NoAdapter)),
            cpu: RenderError::ResourceLimit,
        })
    );
    assert!(blocked.advance().unwrap().is_none());
}

#[test]
fn a_host_device_is_shared_and_an_unusable_one_is_refused() {
    for gpu in gpus() {
        let shared = Gpu::from_host(gpu.device().clone()).unwrap();
        let mut presenter = presenter(&shared, PixelFormat::Bgra8, Limits::default());
        let (scene, expected) = plain(Page::default(), view(1.));
        let frame = show(&mut presenter, &scene);
        assert_eq!(presenter.status().host, Composition::SameDevice);
        compare("host device", &read(&gpu, &frame), &expected, 2, 8);
    }
    let none = Options {
        backends: wgpu::Backends::empty(),
        ..Options::default()
    };
    assert_eq!(Gpu::open(&none).err(), Some(GpuError::NoAdapter));
}

#[test]
fn a_failed_acquire_affects_only_its_own_window() {
    use wgpu::CurrentSurfaceTexture::{Lost, Occluded, Outdated, Timeout, Validation};
    for (state, action) in [
        (Timeout, SurfaceAction::Pause),
        (Occluded, SurfaceAction::Pause),
        (Outdated, SurfaceAction::Configure),
        (Lost, SurfaceAction::Recreate),
        (Validation, SurfaceAction::Fail),
    ] {
        assert_eq!(SurfaceAction::from(&state), action);
    }
}

fn cpu(scene: &Scene) -> Vec<u8> {
    let mut tiles = CpuTiles::new(FORMAT, 64 << 20).unwrap();
    let shown = tiles.update(scene).unwrap();
    shown
        .compose(|id| shown.changed.iter().find(|t| t.id == id))
        .unwrap()
}

/// One transition for each way in which the shader orders, flips and moves pixels.
const MORE: [TransitionEffect; 20] = {
    use TransitionEffect::{CutThroughBlack, Move, Reveal};
    [
        CutThroughBlack,
        Move(PageMove::Push, Side::Down),
        Move(PageMove::Cover, Side::UpRight),
        Move(PageMove::Cover, Side::Down),
        Move(PageMove::Uncover, Side::DownLeft),
        Reveal(Shape::Wipe(Side::Right)),
        Reveal(Shape::Wipe(Side::Down)),
        Reveal(Shape::Barn {
            vertical: false,
            out: false,
        }),
        Reveal(Shape::Strips(Side::DownLeft)),
        Reveal(Shape::Strips(Side::UpRight)),
        Reveal(Shape::Circle { out: true }),
        Reveal(Shape::Circle { out: false }),
        Reveal(Shape::Diamond { out: true }),
        Reveal(Shape::Plus { out: false }),
        Reveal(Shape::Box { out: true }),
        Reveal(Shape::Box { out: false }),
        Reveal(Shape::Wedge),
        Reveal(Shape::Wheel { spokes: 3 }),
        Reveal(Shape::RandomBars { vertical: false }),
        Reveal(Shape::RandomBars { vertical: true }),
    ]
};

#[test]
fn page_transitions_are_exact_and_cost_one_quad_per_frame() {
    let view = view(1.);
    let base = list(Page::default(), view);
    let first = || Scene::new(vec![base.clone().into()]).unwrap();
    let old = first();
    let moved = SceneLayer {
        source: Source::List(base.clone()),
        placement: Placement {
            scale: 0.8,
            offset: [90., 40.],
            opacity: 0.7,
            ..Placement::default()
        },
    };
    let picture = SceneLayer {
        source: Source::Image(video(3), [350., 150., 640., 420.].into()),
        placement: Placement::default(),
    };
    let new = Scene::new(vec![moved, picture]).unwrap();
    let gpus = gpus();
    let mut targets = Vec::new();
    for gpu in &gpus {
        for format in [PixelFormat::Rgba8, PixelFormat::Bgra8] {
            let mut presenter = presenter(gpu, format, Limits::default());
            let pages = [&old, &new].map(|page| {
                let frame = show(&mut presenter, page);
                read(gpu, &frame)
            });
            targets.push((gpu, presenter, pages));
        }
    }
    for effect in TransitionEffect::PRESETS.into_iter().chain(MORE) {
        for (step, at) in [0, 1, 333, 500, 501, 999, 1000].into_iter().enumerate() {
            let passage = Passage::new(effect, at, 1000).unwrap();
            let scene = Scene::between(old.clone(), new.clone(), passage).unwrap();
            // The CPU picture is the same for every card and format.
            let mut drawn = None;
            for (gpu, presenter, pages) in &mut targets {
                let mut expected = Vec::new();
                let [a, b] = [0, 1].map(|i: usize| pages[i].as_chunks::<4>().0);
                let width = WIDTH as usize;
                assert!(passage.paint(a, b, width, &mut expected, &mut || false));
                presenter.request(scene.clone()).unwrap();
                let Delivery::Frame(frame) = next(presenter) else {
                    // Effect None and the last moment of the previous effect look the same.
                    continue;
                };
                let pixels = read(gpu, &frame);
                assert!(pixels == expected.as_flattened(), "{effect:?} {at}");
                if step > 0 && effect != TransitionEffect::None {
                    assert_eq!(frame.redraws, [], "{effect:?} {at}");
                    assert!(frame.uploaded_bytes < 1024, "{}", frame.uploaded_bytes);
                }
                let drawn = drawn.get_or_insert_with(|| cpu(&scene));
                compare("cpu tiles", &pixels, drawn, 2, 8);
            }
        }
    }
    for (_, presenter, _) in &mut targets {
        assert!(presenter.usage().picture_bytes > 0);
        drop(show(presenter, &first()));
        assert_eq!(presenter.usage().picture_bytes, 0);
    }
}

#[test]
fn turned_and_cropped_pictures_match_the_cpu() {
    let base = list(Page::default(), view(1.));
    let (sin, cos) = 0.5f64.sin_cos();
    let frames = [
        ([[60.5, 30.25], [300.5, 30.25], [60.5, 210.25]], true),
        ([[300., 40.], [80., 40.], [300., 220.]], false),
        ([[400., 60.], [400., 300.], [260., 60.]], false),
        (
            [
                [200., 100.],
                [200. + 240. * cos, 100. + 240. * sin],
                [200. - 160. * sin, 100. + 160. * cos],
            ],
            true,
        ),
        (
            [
                [220., 90.],
                [220. + 240. * cos, 90. + 240. * sin],
                [220. - 160. * sin, 90. + 160. * cos],
            ],
            false,
        ),
    ];
    for gpu in gpus() {
        let mut presenter = presenter(&gpu, PixelFormat::Rgba8, Limits::default());
        for (index, (corners, smooth)) in frames.into_iter().enumerate() {
            let frame = ImageFrame {
                corners,
                crop: [0.1, 0.25, 0.7, 0.5],
                smooth,
            };
            let picture = SceneLayer {
                source: Source::Image(video(index as u64), frame),
                placement: Placement {
                    opacity: 0.8,
                    ..Placement::default()
                },
            };
            let scene = Scene::new(vec![base.clone().into(), picture]).unwrap();
            let shown = show(&mut presenter, &scene);
            let name = format!("{:?} picture {index}", gpu.info().backend);
            compare(&name, &read(&gpu, &shown), &cpu(&scene), 3, 8);
        }
    }
}

fn settle(presenter: &mut Presenter) {
    let start = Instant::now();
    while presenter.usage().frames_in_flight > 0 {
        assert!(presenter.advance().unwrap().is_none());
        assert!(start.elapsed() < WAIT);
    }
}

#[test]
fn textures_are_charged_and_pressure_frees_those_off_screen() {
    for gpu in gpus() {
        let ledger = Ledger::default();
        let account = ledger.document();
        let scope = account.scope(Priority::Ordinary);
        let used = |category| account.usage().unwrap().category(category);
        let mut presenter = scope.enter(|| presenter(&gpu, PixelFormat::Rgba8, Limits::default()));
        let place = |y| scope.enter(|| plain(Page::default(), scrolled(view(1.), 0., y)));
        for y in [0., 600., 1200., 1.] {
            drop(show(&mut presenter, &place(y).0));
        }
        assert!(used(Category::Upload) > 0 || presenter.usage().frames_in_flight == 0);
        settle(&mut presenter);
        assert_eq!(used(Category::Upload), 0);
        let usage = presenter.usage();
        let textures =
            usage.tile_bytes + usage.ink_bytes + usage.picture_bytes + usage.surface_bytes;
        let before = used(Category::Gpu);
        // The rest is the buffer of drawing commands.
        assert!((textures..textures + (1 << 20)).contains(&before));

        let host = ledger.clone();
        std::thread::spawn(move || host.set_system_pressure(true))
            .join()
            .unwrap();
        let after = used(Category::Gpu);
        println!("{:?} {before} -> {after}", gpu.info().backend);
        assert!(after < before);
        assert!(presenter.usage().tile_bytes > 0);
        assert!(!presenter.prefetch(place(600.).0));
        // The visible tiles survived, and what was dropped is drawn again when it returns.
        let (caret, expected) = scope.enter(|| {
            let page = Page {
                caret: Some(240),
                ..Page::default()
            };
            plain(page, scrolled(view(1.), 0., 1.))
        });
        let frame = show(&mut presenter, &caret);
        assert_eq!(frame.redraws, []);
        compare("kept", &read(&gpu, &frame), &expected, 2, 8);
        drop(frame);
        let (scene, expected) = place(1200.);
        let frame = show(&mut presenter, &scene);
        assert!(!frame.redraws.is_empty());
        compare("returned", &read(&gpu, &frame), &expected, 2, 8);
        drop((frame, scene, caret));

        let mut closing = presenter.close();
        let start = Instant::now();
        while !closing.is_finished() || used(Category::Gpu) > 0 {
            assert!(start.elapsed() < WAIT, "{} bytes left", used(Category::Gpu));
            gpu.device().poll(wgpu::PollType::Poll).unwrap();
        }
        assert_eq!(used(Category::Upload), 0);
    }
}

#[test]
fn a_full_ledger_names_its_limit_and_leaves_the_cpu_path_working() {
    for gpu in gpus() {
        let limit = 9 << 20;
        let ledger = Ledger::new(memory::Limits {
            process: limit,
            high: limit,
            low: limit,
            ..memory::Limits::default()
        })
        .unwrap();
        let account = ledger.document();
        let scope = account.scope(Priority::Ordinary);
        // The page itself is not charged here, so only the presenter meets the limit.
        let (scene, expected) = plain(Page::default(), view(1.));
        let mut presenter = scope.enter(|| presenter(&gpu, PixelFormat::Rgba8, Limits::default()));
        presenter.request(scene).unwrap();
        assert!(tiles(next(&mut presenter)) == expected);
        let reason = presenter.status().reason;
        assert!(
            matches!(
                reason,
                Some(GpuError::Render(RenderError::Memory(MemoryError::Limit(limit))))
                    if limit.quota == Quota::Process
            ),
            "{reason:?}"
        );
        assert_eq!(account.usage().unwrap().category(Category::Gpu), 0);
    }
}
