//! Frame cost of slide animations, transitions and a morph with and without a graphics card:
//! show_gpu <file> <first page> <font>...
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt::Debug;
use std::num::NonZeroU64;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eoc::Session;
use eoc::model::{MorphMode, Object, SlideId, Snapshot, TransitionEffect};
use eoc::render::gpu::{Delivery, Gpu, Host, Limits, Options, Presenter, wgpu};
use eoc::render::{
    Canvas, DisplayList, Draw, EMU_PER_LOGICAL_PX, Layout, Passage, PixelFormat, Scene, TileFormat,
    Viewport,
};
use eoc::show::morph::{Morph, Stage};
use eoc::show::preview::{Element, scene};
use eoc::show::timeline::{Frame, Timeline, Trigger};
use eoc::text::Fonts;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const FORMAT: TileFormat = TileFormat {
    pixels: PixelFormat::Bgra8,
    row_alignment: 256,
};
const RATE: u32 = 60;
const WAIT: Duration = Duration::from_secs(20);

fn fail(error: impl Debug) -> Box<dyn Error> {
    format!("{error:?}")
        .chars()
        .take(200)
        .collect::<String>()
        .into()
}

/// The display lists of one page, split where a moving object interrupts the resting ones.
struct Page {
    timeline: Timeline,
    lists: Vec<(Arc<DisplayList>, Option<eoc::model::ObjectId>)>,
}

impl Page {
    fn new(snapshot: &Snapshot, fonts: &mut Fonts, slide: SlideId, canvas: Canvas) -> Result<Self> {
        let mut timeline = Timeline::new(snapshot, slide).map_err(fail)?;
        timeline.trigger(Trigger::Advance, 0).map_err(fail)?;
        let frame = timeline.sample(0).map_err(fail)?;
        let model = snapshot.model();
        let mut runs: Vec<(Vec<Draw>, Option<eoc::model::ObjectId>)> = Vec::new();
        for layer in model.slide_layers(slide).map_err(fail)? {
            let id = layer.id;
            if layer.parent.is_some()
                || !matches!(model.object(id).map_err(fail)?, Object::Drawing(_))
            {
                continue;
            }
            let draw = Draw::Drawing {
                id,
                angle: 0,
                rgba: [0, 0, 0, 255],
            };
            let moves = frame.layers.keys().any(|key| key.0 == id);
            match runs.last_mut() {
                Some((draws, None)) if !moves => draws.push(draw),
                _ => runs.push((vec![draw], moves.then_some(id))),
            }
        }
        let mut lists = Vec::new();
        for (draws, id) in runs {
            let list = DisplayList::with_fonts(
                snapshot,
                canvas.resources,
                canvas.layout,
                canvas.viewport,
                &draws,
                fonts,
            );
            lists.push((Arc::new(list.map_err(fail)?), id));
        }
        Ok(Self { timeline, lists })
    }

    fn scene(&self, snapshot: &Snapshot, frame: &Frame, canvas: Canvas) -> Result<Scene> {
        let mut elements = Vec::new();
        for (list, id) in &self.lists {
            let Some(id) = *id else {
                elements.push(Element::Static(list.clone()));
                continue;
            };
            let shape = snapshot.model().slide_geometry(id).map_err(fail)?;
            let part = frame.steps.parts(id).next().ok_or("part")?;
            elements.push(Element::Animated {
                list: list.clone(),
                target: (id, part),
                bounds: shape.visible_bounds.unwrap_or(shape.bounds),
            });
        }
        scene(frame, canvas, &elements).map_err(fail)
    }
}

#[derive(Default)]
struct Costs {
    times: Vec<f64>,
    uploads: Vec<u64>,
    quads: Vec<u32>,
}

impl Costs {
    fn print(mut self, name: &str) {
        let first = (self.times[0], self.uploads[0]);
        let count = self.times.len();
        let largest = self.uploads[1..].iter().max().copied().unwrap_or(0);
        let mean = self.uploads[1..].iter().sum::<u64>() / (count as u64 - 1).max(1);
        let quads = self.quads.iter().max().copied().unwrap_or(0);
        self.times.remove(0);
        self.times.sort_by(f64::total_cmp);
        let at = |q: usize| self.times[(self.times.len() * q).div_ceil(100).max(1) - 1];
        println!(
            "{name:<44} frames={count:<4} first={:8.2}ms/{:>10}B P50={:7.2} P95={:7.2} max={:7.2}ms upload mean={mean:>9}B max={largest:>9}B quads={quads}",
            first.0,
            first.1,
            at(50),
            at(95),
            at(100),
        );
    }
}

enum Path {
    Gpu(Box<Gpu>, Box<Presenter>),
    Cpu(Box<Presenter>),
}

impl Path {
    /// Until the picture is complete: drawn on the graphics card, or in tiles for the host.
    fn show(&mut self, build: impl FnOnce() -> Result<Scene>, costs: &mut Costs) -> Result<()> {
        let start = Instant::now();
        let scene = build()?;
        let (presenter, gpu) = match self {
            Self::Gpu(gpu, presenter) => (presenter, Some(&**gpu)),
            Self::Cpu(presenter) => (presenter, None),
        };
        presenter.request(scene).map_err(fail)?;
        let delivery = loop {
            if let Some(delivery) = presenter.advance().map_err(fail)? {
                break delivery;
            }
            if start.elapsed() > WAIT {
                return Err("no delivery".into());
            }
        };
        let (bytes, quads) = match (&delivery, gpu) {
            (Delivery::Frame(frame), Some(gpu)) => {
                gpu.device().poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(WAIT),
                })?;
                (frame.uploaded_bytes, frame.quads)
            }
            (Delivery::Tiles(frame), None) => {
                let bytes = frame.changed.iter().map(|tile| tile.bytes.len() as u64);
                (bytes.sum(), frame.placed.len() as u32)
            }
            (Delivery::Unchanged(_), _) => (0, 0),
            _ => return Err(format!("wrong path: {:?}", presenter.status()).into()),
        };
        costs.times.push(start.elapsed().as_secs_f64() * 1000.);
        costs.uploads.push(bytes);
        costs.quads.push(quads);
        Ok(())
    }
}

fn paths() -> Result<Vec<(String, Path)>> {
    let limits = Limits::default();
    let mut found: Vec<(String, Path)> = Vec::new();
    for backends in [
        wgpu::Backends::DX12,
        wgpu::Backends::VULKAN,
        wgpu::Backends::METAL,
    ] {
        for power in [
            wgpu::PowerPreference::LowPower,
            wgpu::PowerPreference::HighPerformance,
        ] {
            let options = Options {
                backends,
                power,
                software: false,
            };
            let Ok(gpu) = Gpu::open(&options) else {
                continue;
            };
            let name = format!("{:?} {}", gpu.info().backend, gpu.info().name);
            if found.iter().any(|(other, _)| *other == name) {
                continue;
            }
            let start = Instant::now();
            let presenter =
                Presenter::new(gpu.clone(), FORMAT.pixels, Host::SameDevice, FORMAT, limits)?;
            println!(
                "{name}: pipelines {:.1} ms",
                start.elapsed().as_secs_f64() * 1000.
            );
            found.push((name, Path::Gpu(Box::new(gpu), Box::new(presenter))));
        }
    }
    let presenter = Presenter::cpu(None, FORMAT, limits)?;
    found.push(("CPU tiles".into(), Path::Cpu(Box::new(presenter))));
    Ok(found)
}

fn canvas(snapshot: &Snapshot, width: u32) -> Result<Canvas> {
    let size = snapshot.model().slide_size().ok_or("size")?;
    let height = (u64::from(width) * size.height_emu / size.width_emu) as u32;
    let zoom = f64::from(width) * EMU_PER_LOGICAL_PX as f64 / size.width_emu as f64;
    Ok(Canvas {
        version: snapshot.version(),
        resources: 0,
        layout: Layout {
            content_width_emu: NonZeroU64::new(size.width_emu).ok_or("width")?,
            content_height_emu: NonZeroU64::new(size.height_emu).ok_or("height")?,
        },
        viewport: Viewport::new(width, height, zoom, 1.).map_err(fail)?,
    })
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [file, first, faces @ ..] = args.as_slice() else {
        return Err("show_gpu <file> <first page> <font>...".into());
    };
    let first: usize = first.parse()?;
    let mut session = Session::default();
    let id = session.open_bytes(&std::fs::read(file)?).map_err(fail)?;
    let mut fonts = session.document_fonts(id).map_err(fail)?;
    for path in faces {
        fonts.load_file(path.as_ref()).map_err(fail)?;
    }
    let snapshot = session
        .document(id)
        .map_err(fail)?
        .snapshot()
        .map_err(fail)?;
    let slides = snapshot.model().slides();
    let pair = [first, first + 1].map(|n| slides.get(n.wrapping_sub(1)).copied());
    let [Some(from), Some(to)] = pair else {
        return Err("page".into());
    };
    for width in [1920, 3840] {
        let canvas = canvas(&snapshot, width)?;
        let pages = [from, to].map(|slide| Page::new(&snapshot, &mut fonts, slide, canvas));
        let [old, new] = pages;
        let (old, new) = (old?, new?);
        let moving = old.lists.iter().filter(|(_, id)| id.is_some()).count();
        println!("{width} moving={moving} lists={}", old.lists.len());
        let last = old.timeline.sample(60_000).map_err(fail)?;
        let opening = new.timeline.opening().map_err(fail)?;
        let plan = Morph::new(&snapshot, &mut fonts, &last, &opening, MorphMode::Object);
        let plan = Arc::new(plan.map_err(fail)?);
        println!(
            "morph pairs={} issues={}",
            plan.pairs().len(),
            plan.issues().len()
        );
        for (name, mut path) in paths()? {
            let name = format!("{width} {name}");
            let mut costs = Costs::default();
            for step in 0..2 * RATE {
                let ms = u64::from(step) * 1000 / u64::from(RATE);
                path.show(
                    || {
                        let frame = old.timeline.sample(ms).map_err(fail)?;
                        old.scene(&snapshot, &frame, canvas)
                    },
                    &mut costs,
                )?;
            }
            costs.print(&format!("{name} animation"));
            let effects = [
                ("fade", TransitionEffect::FadeSmoothly),
                ("push", TransitionEffect::PushLeft),
                ("wipe", TransitionEffect::WipeRight),
            ];
            for (label, effect) in effects {
                let mut costs = Costs::default();
                for step in 0..RATE / 2 {
                    let passage = Passage::new(effect, step * 1000 / RATE, 500).ok_or("effect")?;
                    path.show(
                        || {
                            let left = old.scene(&snapshot, &last, canvas)?;
                            let right = new.scene(&snapshot, &opening, canvas)?;
                            Scene::between(left, right, passage).map_err(fail)
                        },
                        &mut costs,
                    )?;
                }
                costs.print(&format!("{name} {label}"));
            }
            let mut stage =
                Stage::new(plan.clone(), canvas.viewport, &BTreeMap::new()).map_err(fail)?;
            let mut costs = Costs::default();
            let mut repaints = 0;
            for step in 0..RATE {
                let progress = f64::from(step) / f64::from(RATE - 1);
                path.show(
                    || {
                        let moment = stage.moment(&mut fonts, progress).map_err(fail)?;
                        repaints += moment.repaints().len();
                        Scene::page(canvas, moment.layers().to_vec()).map_err(fail)
                    },
                    &mut costs,
                )?;
            }
            costs.print(&format!("{name} morph repaints={repaints}"));
        }
        let mut times = Vec::new();
        for step in 0..10 {
            let start = Instant::now();
            let progress = f64::from(step) / 9.;
            plan.frame(&mut fonts, canvas.viewport, progress, &BTreeMap::new())
                .map_err(fail)?;
            times.push(start.elapsed().as_secs_f64() * 1000.);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "{width} Morph::frame P50={:.2} max={:.2} ms",
            times[4], times[9]
        );
    }
    Ok(())
}
