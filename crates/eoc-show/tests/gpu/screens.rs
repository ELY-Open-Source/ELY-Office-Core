//! Shows every scene of a test on each real device and compares it with the CPU picture.
use std::cell::RefCell;

use eoc_render::gpu::{Delivery, Drawing, Gpu, Limits, Presenter};
use eoc_render::{PixelFormat, Scene};

use super::device::{compare, gpus, next, presenter, read};

struct Screen {
    gpu: Gpu,
    presenter: Presenter,
    shown: Vec<u8>,
}

thread_local! {
    static SCREENS: RefCell<Option<Vec<Screen>>> = const { RefCell::new(None) };
}

pub fn check(scene: &Scene, expected: &[u8]) {
    SCREENS.with_borrow_mut(|screens| {
        let screens = screens.get_or_insert_with(|| {
            let open = |gpu: Gpu| Screen {
                presenter: presenter(&gpu, PixelFormat::Bgra8, Limits::default()),
                gpu,
                shown: Vec::new(),
            };
            gpus().into_iter().map(open).collect()
        });
        for screen in screens {
            screen.presenter.request(scene.clone()).unwrap();
            match next(&mut screen.presenter) {
                Delivery::Frame(frame) => screen.shown = read(&screen.gpu, &frame),
                Delivery::Unchanged(_) => {}
                Delivery::Tiles(_) => panic!("{:?}", screen.presenter.status()),
            }
            assert_ne!(screen.presenter.status().drawing, Drawing::Cpu);
            let name = format!("{:?}", screen.gpu.info().backend);
            compare(&name, &screen.shown, expected, 2, 8);
        }
    });
}
