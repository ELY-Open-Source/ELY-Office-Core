//! Shows every scene of a test on each real device and compares it with the CPU picture.
use eoc_render::gpu::{Delivery, Drawing, Gpu, Limits, Presenter};
use eoc_render::{PixelFormat, Scene};

use super::device::{compare, gpus, next, presenter, read};

struct Screen {
    gpu: Gpu,
    presenter: Presenter,
    shown: Vec<u8>,
}

/// The devices of one test, opened with its first scene.
///
/// The test owns them. Metal objects must not outlive the thread locals of the thread that drops
/// them, so they cannot live in one.
#[derive(Default)]
pub struct Screens(Option<Vec<Screen>>);

impl Screens {
    pub fn check(&mut self, scene: &Scene, expected: &[u8]) {
        let screens = self.0.get_or_insert_with(|| {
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
    }
}
