#[path = "operations/content.rs"]
mod content;
#[path = "operations/memory.rs"]
mod memory;
#[path = "operations/paste.rs"]
mod paste;
#[path = "operations/playback.rs"]
mod playback;
#[path = "operations/repaint.rs"]
mod repaint;
#[path = "operations/reuse.rs"]
mod reuse;
#[path = "operations/runtime.rs"]
mod runtime;
#[path = "operations/schedule.rs"]
mod schedule;
#[path = "operations/view.rs"]
mod view;

use std::num::{NonZeroU64, NonZeroUsize};
use std::path::PathBuf;

use eoc::model::{Drawing, Object, Shape};
use eoc::render::EMU_PER_LOGICAL_PX;
use eoc::{Engine, FontSource, Layout, Limits, Queue};

const PX: u64 = EMU_PER_LOGICAL_PX as u64;

fn layout(width: u64, height: u64) -> Layout {
    Layout {
        content_width_emu: NonZeroU64::new(width * PX).unwrap(),
        content_height_emu: NonZeroU64::new(height * PX).unwrap(),
    }
}

fn engine(parallelism: usize) -> Engine {
    Engine::new(Limits {
        parallelism: NonZeroUsize::new(parallelism).unwrap(),
        ..Limits::default()
    })
    .unwrap()
}

fn latin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/fonts/Latn/font.ttf")
}

fn load_latin(engine: &Engine) {
    let task = engine
        .load_fonts(Queue::Standard, FontSource::File(latin()))
        .unwrap();
    assert!(!task.wait().unwrap().faces.is_empty());
}

fn rectangle(left: i64, top: i64) -> Object {
    Object::Drawing(Drawing {
        left_emu: left * EMU_PER_LOGICAL_PX,
        top_emu: top * EMU_PER_LOGICAL_PX,
        width_emu: 20 * PX,
        height_emu: 10 * PX,
        shape: Shape::Rectangle,
    })
}
