use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

use eoc_model::memory::{self, Category, Charge, MemoryError, Reclaim, Scope, Stage};

#[cfg(windows)]
use super::d3d11::D3d11Link;
use super::engine::Engine;
use super::ring::{Frame, Link, Ring};
use super::{Gpu, GpuError, Payer, Resource};
use crate::{
    CpuTiles, Fill, FrameKey, PixelFormat, PlacedTile, RenderError, Scene, TileFormat, TileFrame,
};

/// This many finished GPU frames end a series of restarts.
const STABLE_FRAMES: u32 = 600;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub frames_in_flight: usize,
    pub surfaces: usize,
    pub upload_bytes: u64,
    pub tile_bytes: u64,
    pub ink_bytes: u64,
    /// Tiles held by the host while EOC draws on the CPU.
    pub cpu_tile_bytes: usize,
    pub prefetch: usize,
    /// Unfinished work older than this moves the drawing to the CPU until the work completes.
    pub stall: Duration,
    pub restarts: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            frames_in_flight: 2,
            surfaces: 3,
            upload_bytes: 256 << 20,
            tile_bytes: 128 << 20,
            ink_bytes: 256 << 20,
            cpu_tile_bytes: 128 << 20,
            prefetch: 2,
            stall: Duration::from_secs(5),
            restarts: 3,
        }
    }
}

impl Limits {
    /// For a screen with an audience, which must not stand still as long as an editing view.
    pub fn show() -> Self {
        Self {
            stall: Duration::from_secs(1),
            ..Self::default()
        }
    }
}

/// How the host's compositor receives GPU frames.
#[derive(Clone, Debug)]
pub enum Host {
    /// The host samples the texture on the device passed to EOC.
    SameDevice,
    #[cfg(windows)]
    D3d11(Arc<D3d11Link>),
}

/// The path that draws documents. The host's compositor is reported separately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Drawing {
    Cpu,
    Gpu {
        backend: wgpu::Backend,
        adapter: String,
        software: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Composition {
    Tiles,
    SameDevice,
    D3d11,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub drawing: Drawing,
    pub host: Composition,
    /// Why the GPU path is not in use.
    pub reason: Option<GpuError>,
    pub restarts: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub tile_bytes: u64,
    pub ink_bytes: u64,
    /// Host pictures and the held pages of a transition.
    pub picture_bytes: u64,
    pub surface_bytes: u64,
    pub upload_bytes_in_flight: u64,
    pub frames_in_flight: usize,
    /// Requests replaced by a newer one before they were drawn.
    pub replaced: u64,
    pub skipped_prefetches: u64,
}

#[derive(Debug)]
pub enum Delivery {
    Frame(Box<Frame>),
    /// Changed tiles for the host to upload.
    Tiles(Box<TileFrame>),
    /// The last delivery already shows this scene.
    Unchanged(FrameKey),
}

struct Flight {
    done: Arc<AtomicBool>,
    bytes: u64,
    started: Instant,
    shown: bool,
    _room: Charge,
}

struct Textures {
    engine: Engine,
    ring: Ring,
}

impl Textures {
    fn release(&mut self) {
        self.engine.release();
        self.ring.trim();
    }
}

/// Everything a window keeps on the GPU. Memory pressure empties it from any thread.
struct Cache {
    gpu: Gpu,
    payer: Payer,
    textures: Mutex<Textures>,
    /// Pressure arrived while a frame was being drawn.
    wanted: AtomicBool,
}

impl Cache {
    fn lock(&self) -> MutexGuard<'_, Textures> {
        self.textures.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn release(&self, textures: &mut Textures) {
        textures.release();
        // Idle textures return their bytes at once. A lost device is reported by the next frame.
        let _ = self.gpu.pump();
    }
}

impl Reclaim for Cache {
    fn reclaim(self: Arc<Self>) {
        match self.textures.try_lock() {
            Ok(mut textures) => self.release(&mut textures),
            Err(TryLockError::Poisoned(broken)) => self.release(&mut broken.into_inner()),
            Err(TryLockError::WouldBlock) => self.wanted.store(true, Ordering::Release),
        }
    }
}

struct Active {
    gpu: Gpu,
    cache: Arc<Cache>,
    flights: Vec<Flight>,
    composition: Composition,
    finished: u32,
}

impl Active {
    fn new(
        gpu: Gpu,
        format: PixelFormat,
        host: Host,
        limits: &Limits,
        scope: Option<Scope>,
    ) -> Result<Self, GpuError> {
        let (link, composition) = match host {
            Host::SameDevice => (Link::SameDevice, Composition::SameDevice),
            #[cfg(windows)]
            Host::D3d11(link) => (Link::D3d11(link), Composition::D3d11),
        };
        let payer = Payer {
            scope,
            optional: false,
        };
        let (tiles, inks) = (limits.tile_bytes, limits.ink_bytes);
        let cache = Arc::new(Cache {
            textures: Mutex::new(Textures {
                engine: Engine::new(gpu.clone(), payer.clone(), format, tiles, inks)?,
                ring: Ring::new(limits.surfaces, format, link),
            }),
            gpu: gpu.clone(),
            payer,
            wanted: AtomicBool::new(false),
        });
        if let Some(scope) = &cache.payer.scope {
            let target: Arc<dyn Reclaim> = cache.clone();
            scope.on_pressure(Stage::OffscreenTextures, Arc::downgrade(&target));
        }
        Ok(Self {
            gpu,
            cache,
            flights: Vec::new(),
            composition,
            finished: 0,
        })
    }

    fn pump(&mut self, stall: Duration) -> Result<(), GpuError> {
        self.gpu.pump()?;
        if self.cache.wanted.swap(false, Ordering::AcqRel) {
            self.cache.release(&mut self.cache.lock());
        }
        let mut finished = 0;
        self.flights.retain(|f| {
            let done = f.done.load(Ordering::Acquire);
            finished += u32::from(done && f.shown);
            !done
        });
        self.finished = self.finished.saturating_add(finished);
        if self.flights.iter().any(|f| f.started.elapsed() > stall) {
            return Err(GpuError::Stalled);
        }
        Ok(())
    }

    fn uploading(&self) -> u64 {
        self.flights.iter().map(|f| f.bytes).sum()
    }

    /// `None` means that the limits leave no room until earlier work finishes.
    fn draw(&mut self, scene: &Scene, limits: &Limits) -> Result<Option<Delivery>, GpuError> {
        let cache = self.cache.clone();
        let mut textures = cache.lock();
        let Textures { engine, ring } = &mut *textures;
        if !engine.is_changed(scene)? {
            return Ok(Some(Delivery::Unchanged(scene.key())));
        }
        if self.flights.len() >= limits.frames_in_flight {
            return Ok(None);
        }
        let viewport = scene.key().viewport;
        let size = [viewport.width(), viewport.height()];
        let Some(index) = ring.acquire(&self.gpu, &cache.payer, size)? else {
            return Ok(None);
        };
        let budget = limits.upload_bytes.saturating_sub(self.uploading());
        let drawn = match engine.draw(scene, Some(ring.surface(index)), budget) {
            Err(error) if !self.flights.is_empty() && is_upload(&error) => return Ok(None),
            result => result?,
        };
        let frame = ring.publish(index, &self.gpu, scene.key(), &drawn);
        self.track(drawn, true);
        Ok(Some(Delivery::Frame(Box::new(frame))))
    }

    fn prefetch(&mut self, scene: &Scene, limits: &Limits) -> Result<(), GpuError> {
        let budget = limits.upload_bytes.saturating_sub(self.uploading());
        let drawn = self.cache.lock().engine.draw(scene, None, budget)?;
        self.track(drawn, false);
        Ok(())
    }

    fn track(&mut self, drawn: super::engine::Drawn, shown: bool) {
        self.flights.push(Flight {
            done: drawn.done,
            bytes: drawn.uploaded,
            started: Instant::now(),
            shown,
            _room: drawn.room,
        });
    }
}

/// Uploads fit again once earlier work has returned its staging memory.
fn is_upload(error: &GpuError) -> bool {
    match error {
        GpuError::Limit(resource) => *resource == Resource::Upload,
        GpuError::Render(RenderError::Memory(MemoryError::Limit(limit))) => {
            limit.category == Category::Upload
        }
        _ => false,
    }
}

/// Draws one window and falls back to CPU tiles when the GPU cannot.
///
/// The presenter reads scenes only, so losing a device never touches a document or its input.
pub struct Presenter {
    active: Option<Active>,
    /// A path whose work takes too long. It comes back with its textures when the work is done.
    stalled: Option<Active>,
    /// An abandoned path whose last work has not finished.
    closing: Closing,
    cpu: CpuTiles,
    limits: Limits,
    scope: Option<Scope>,
    reason: Option<GpuError>,
    wanted: Option<Scene>,
    last: Option<Scene>,
    ahead: VecDeque<Scene>,
    layout: Option<(Vec<PlacedTile>, Vec<Fill>)>,
    newest: u64,
    paused: bool,
    restarts: u32,
    replaced: u64,
    skipped: u64,
}

impl Presenter {
    /// Compiles pipelines, so create it away from the interface thread.
    ///
    /// Create it inside the document's memory scope. That document then pays for textures and
    /// uploads, and its ledger can reclaim the ones that are off screen.
    pub fn new(
        gpu: Gpu,
        format: PixelFormat,
        host: Host,
        tiles: TileFormat,
        limits: Limits,
    ) -> Result<Self, GpuError> {
        let mut presenter = Self::cpu(None, tiles, limits)?;
        let scope = presenter.scope.clone();
        presenter.active = Some(Active::new(gpu, format, host, &limits, scope)?);
        Ok(presenter)
    }

    /// Draws on the CPU only, for example without an adapter or in a remote session.
    pub fn cpu(
        reason: Option<GpuError>,
        tiles: TileFormat,
        limits: Limits,
    ) -> Result<Self, GpuError> {
        Ok(Self {
            active: None,
            stalled: None,
            closing: Closing::default(),
            cpu: CpuTiles::new(tiles, limits.cpu_tile_bytes)?,
            limits,
            scope: memory::current().map(|scope| scope.for_document()),
            reason,
            wanted: None,
            last: None,
            ahead: VecDeque::new(),
            layout: None,
            newest: 0,
            paused: false,
            restarts: 0,
            replaced: 0,
            skipped: 0,
        })
    }

    /// Queues a screen. A waiting older request is dropped.
    pub fn request(&mut self, scene: Scene) -> Result<(), GpuError> {
        if scene.order() < self.newest {
            return Err(RenderError::StaleFrame.into());
        }
        self.newest = scene.order();
        self.replaced += u64::from(self.wanted.replace(scene).is_some());
        Ok(())
    }

    /// Prepares tiles for a likely next screen. Returns false when the limits are reached.
    pub fn prefetch(&mut self, scene: Scene) -> bool {
        let room = self.active.as_ref().is_some_and(|a| {
            a.flights.len() < self.limits.frames_in_flight
                && self.ahead.len() < self.limits.prefetch
                && a.cache.payer.allows_prefetch()
        });
        if room {
            self.ahead.push_back(scene);
        } else {
            self.skipped += 1;
        }
        room
    }

    /// Drops prepared requests after a jump.
    pub fn cancel_prefetch(&mut self) {
        self.skipped += self.ahead.len() as u64;
        self.ahead.clear();
    }

    /// Pauses an occluded window. Requests still merge and completions are still handled.
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Handles completions, then draws at most one screen. It never waits for the GPU.
    ///
    /// `None` means that nothing is due yet. Call again after the next completion or request.
    pub fn advance(&mut self) -> Result<Option<Delivery>, GpuError> {
        self.closing.is_finished();
        self.retry();
        if let Some(active) = &mut self.active {
            if let Err(error) = active.pump(self.limits.stall) {
                self.fall_back(error);
            } else if active.finished >= STABLE_FRAMES {
                active.finished = 0;
                self.restarts = 0;
            }
        }
        if self.paused {
            return Ok(None);
        }
        let Some(scene) = self.wanted.take() else {
            self.advance_prefetch();
            return Ok(None);
        };
        if let Some(active) = &mut self.active {
            match active.draw(&scene, &self.limits) {
                Ok(Some(delivery)) => {
                    self.last = Some(scene);
                    return Ok(Some(delivery));
                }
                Ok(None) => {
                    self.wanted = Some(scene);
                    return Ok(None);
                }
                Err(error) => self.fall_back(error),
            }
        }
        let frame = self
            .cpu
            .update(&scene)
            .map_err(|cpu| GpuError::NoPresentation {
                gpu: self.reason.clone().map(Box::new),
                cpu,
            })?;
        self.wanted = None;
        self.last = Some(scene);
        let layout = Some((frame.placed.clone(), frame.interaction.clone()));
        if self.layout == layout {
            return Ok(Some(Delivery::Unchanged(frame.key)));
        }
        self.layout = layout;
        Ok(Some(Delivery::Tiles(Box::new(frame))))
    }

    fn advance_prefetch(&mut self) {
        let Some(active) = &mut self.active else {
            return;
        };
        if active.flights.len() >= self.limits.frames_in_flight {
            return;
        }
        let Some(scene) = self.ahead.pop_front() else {
            return;
        };
        if !active.cache.payer.allows_prefetch() {
            self.skipped += 1;
            return;
        }
        match active.prefetch(&scene, &self.limits) {
            Ok(()) => {}
            Err(GpuError::Limit(_) | GpuError::Render(_)) => self.skipped += 1,
            Err(error) => self.fall_back(error),
        }
    }

    /// Returns to a path that stalled once all of its work has completed.
    fn retry(&mut self) {
        let Some(mut path) = self.stalled.take() else {
            return;
        };
        match path.pump(Duration::MAX) {
            Err(error) => self.reason = Some(error),
            Ok(()) if !path.flights.is_empty() => self.stalled = Some(path),
            Ok(()) if self.restarts < self.limits.restarts => {
                self.restarts += 1;
                path.finished = 0;
                path.cache.lock().engine.forget_screen();
                self.resume(path);
            }
            Ok(()) => {}
        }
    }

    fn resume(&mut self, path: Active) {
        self.active = Some(path);
        self.reason = None;
        self.cpu.reset();
        self.layout = None;
        if self.wanted.is_none() {
            self.wanted = self.last.clone();
        }
    }

    /// Leaves the GPU without waiting for it and shows the last scene again.
    fn fall_back(&mut self, reason: GpuError) {
        let path = self.active.take();
        if reason == GpuError::Stalled {
            self.stalled = path;
        } else {
            self.closing.0.extend(path);
        }
        self.closing.is_finished();
        self.reason = Some(reason);
        self.skipped += self.ahead.len() as u64;
        self.ahead.clear();
        self.cpu.reset();
        self.layout = None;
        if self.wanted.is_none() {
            self.wanted = self.last.clone();
        }
    }

    /// Returns to the GPU with a new device. A limited number of attempts prevents a loop.
    pub fn restore(&mut self, gpu: Gpu, format: PixelFormat, host: Host) -> Result<(), GpuError> {
        if self.restarts >= self.limits.restarts {
            return Err(GpuError::RestartLimit);
        }
        self.restarts += 1;
        let scope = self.scope.clone();
        let path = Active::new(gpu, format, host, &self.limits, scope)?;
        self.closing.0.extend(self.stalled.take());
        self.resume(path);
        Ok(())
    }

    /// Delivers the whole last screen again, for a host whose own surface or cache was lost.
    pub fn redeliver(&mut self) {
        if let Some(active) = &mut self.active {
            active.cache.lock().engine.forget_screen();
        }
        self.cpu.reset();
        self.layout = None;
        if self.wanted.is_none() {
            self.wanted = self.last.clone();
        }
    }

    /// Frees caches that no visible content needs, after memory pressure.
    pub fn reclaim(&mut self) {
        self.cancel_prefetch();
        for path in self.active.iter().chain(&self.stalled) {
            path.cache.release(&mut path.cache.lock());
        }
    }

    pub fn status(&self) -> Status {
        let (drawing, host) = match &self.active {
            None => (Drawing::Cpu, Composition::Tiles),
            Some(active) => {
                let info = active.gpu.info();
                let drawing = Drawing::Gpu {
                    backend: info.backend,
                    adapter: info.name.clone(),
                    software: info.device_type == wgpu::DeviceType::Cpu,
                };
                (drawing, active.composition)
            }
        };
        Status {
            drawing,
            host,
            reason: self.reason.clone(),
            restarts: self.restarts,
        }
    }

    pub fn usage(&self) -> Usage {
        let mut usage = Usage {
            replaced: self.replaced,
            skipped_prefetches: self.skipped,
            ..Usage::default()
        };
        if let Some(active) = &self.active {
            let textures = active.cache.lock();
            usage.tile_bytes = textures.engine.tile_bytes();
            usage.ink_bytes = textures.engine.ink_bytes();
            usage.picture_bytes = textures.engine.picture_bytes();
            usage.surface_bytes = textures.ring.bytes();
            usage.upload_bytes_in_flight = active.uploading();
            usage.frames_in_flight = active.flights.len();
        }
        usage
    }

    /// Closes the window. Poll the result until its last work has finished.
    pub fn close(mut self) -> Closing {
        self.closing.0.extend(self.active);
        self.closing.0.extend(self.stalled);
        self.closing
    }
}

/// Resources of a closed window that the GPU may still use.
#[derive(Default)]
pub struct Closing(Vec<Active>);

impl Closing {
    /// Handles completions without waiting and reports whether everything is released.
    pub fn is_finished(&mut self) -> bool {
        self.0
            .retain_mut(|active| active.pump(Duration::MAX).is_ok() && !active.flights.is_empty());
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::super::Options;
    use super::*;

    const TILES: TileFormat = TileFormat {
        pixels: PixelFormat::Rgba8,
        row_alignment: 1,
    };

    /// Work that the device has not finished for so long.
    fn work(age: Duration) -> Flight {
        Flight {
            done: Arc::default(),
            bytes: 0,
            started: Instant::now() - age,
            shown: true,
            _room: Charge::default(),
        }
    }

    fn give(presenter: &mut Presenter, flight: Flight) -> Arc<AtomicBool> {
        let done = flight.done.clone();
        presenter.active.as_mut().unwrap().flights.push(flight);
        done
    }

    #[test]
    fn a_show_waits_shorter_than_an_editing_view() {
        assert_eq!(Limits::default().stall, Duration::from_secs(5));
        let show = Limits::show();
        assert_eq!(show.stall, Duration::from_secs(1));
        let stall = Limits::default().stall;
        assert_eq!(Limits { stall, ..show }, Limits::default());
    }

    #[test]
    fn a_stalled_device_hands_over_to_the_cpu_and_returns_when_its_work_completes() {
        let gpu = match Gpu::open(&Options::default()) {
            Ok(gpu) => gpu,
            Err(GpuError::NoAdapter | GpuError::SoftwareAdapter) => {
                println!("NOT RUN: no graphics adapter");
                return;
            }
            Err(error) => panic!("{error}"),
        };
        let limits = Limits::show();
        let format = PixelFormat::Rgba8;
        let mut presenter =
            Presenter::new(gpu.clone(), format, Host::SameDevice, TILES, limits).unwrap();
        let on_gpu = |presenter: &Presenter| presenter.status().drawing != Drawing::Cpu;

        // Work within the limit changes nothing.
        let quick = give(&mut presenter, work(Duration::from_millis(500)));
        presenter.advance().unwrap();
        assert!(on_gpu(&presenter));
        quick.store(true, Ordering::Release);

        for restarts in 1..=limits.restarts {
            let slow = give(&mut presenter, work(Duration::from_millis(1100)));
            for _ in 0..3 {
                presenter.advance().unwrap();
                assert!(!on_gpu(&presenter));
                assert_eq!(presenter.status().reason, Some(GpuError::Stalled));
            }
            slow.store(true, Ordering::Release);
            presenter.advance().unwrap();
            assert!(on_gpu(&presenter));
            let status = presenter.status();
            assert_eq!((status.reason, status.restarts), (None, restarts));
        }
        // A device that stalls again and again stays away.
        let slow = give(&mut presenter, work(Duration::from_secs(2)));
        presenter.advance().unwrap();
        slow.store(true, Ordering::Release);
        presenter.advance().unwrap();
        assert!(!on_gpu(&presenter));
        assert_eq!(presenter.status().reason, Some(GpuError::Stalled));

        // A device that is lost while it stalls does not come back.
        let mut presenter =
            Presenter::new(gpu.clone(), format, Host::SameDevice, TILES, limits).unwrap();
        let slow = give(&mut presenter, work(Duration::from_secs(2)));
        presenter.advance().unwrap();
        gpu.loss().report();
        slow.store(true, Ordering::Release);
        presenter.advance().unwrap();
        assert!(!on_gpu(&presenter));
        assert_eq!(presenter.status().reason, Some(GpuError::DeviceLost));
    }
}
