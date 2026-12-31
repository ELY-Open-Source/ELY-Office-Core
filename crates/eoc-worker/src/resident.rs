use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use eoc::model::memory;

use crate::{DocumentApp, Error, Handshake, Start, Worker, local_handshake};

const GIB: u64 = 1 << 30;
const APPS: [DocumentApp; 3] = [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reclaim {
    Logout,
    Upgrade(DocumentApp),
    Uninstall(DocumentApp),
    MemoryPressure,
}

struct Pending {
    request: u64,
    mode: Start,
    offer: Handshake,
    running: bool,
}

#[derive(Default)]
struct Slot {
    installed: bool,
    login_done: bool,
    pending: Option<Pending>,
    ready: Option<Worker>,
}

impl Slot {
    fn live_pid(&mut self) -> Result<Option<u32>, Error> {
        if let Some(worker) = self.ready.as_mut()
            && !worker.exited()?
        {
            return Ok(Some(worker.pid()));
        }
        Ok(None)
    }

    fn owns(&self, request: u64) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|job| job.request == request)
    }
}

struct State {
    memory: u64,
    recent: Option<DocumentApp>,
    pressure: bool,
    issued: u64,
    slots: [Slot; APPS.len()],
}

impl State {
    fn eligible(&self, app: DocumentApp) -> bool {
        self.slots[app as usize].installed
            && !self.pressure
            && (self.memory > 8 * GIB || self.memory >= 4 * GIB && self.recent == Some(app))
    }

    fn withdraw(&mut self) -> [Option<Worker>; APPS.len()] {
        APPS.map(|app| {
            if self.eligible(app) {
                return None;
            }
            let slot = &mut self.slots[app as usize];
            slot.pending = None;
            slot.ready.take()
        })
    }
}

struct Registry {
    program: PathBuf,
    state: Mutex<State>,
    launches: [Mutex<()>; APPS.len()],
}

impl Registry {
    fn lock(&self) -> Result<MutexGuard<'_, State>, Error> {
        self.state.lock().map_err(|_| Error::InternalError)
    }
}

pub struct IdlePool(Arc<Registry>);

impl memory::Reclaim for Registry {
    fn reclaim(self: Arc<Self>) {
        if let Err(error) = IdlePool(self).reclaim(Reclaim::MemoryPressure) {
            eprintln!("stage=idle_pressure error={error:?}");
        }
    }

    fn restore(self: Arc<Self>) {
        if let Err(error) = IdlePool(self).clear_pressure() {
            eprintln!("stage=idle_restore error={error:?}");
        }
    }
}

pub(super) struct Opening {
    pool: Weak<Registry>,
    app: DocumentApp,
    shown: bool,
}

#[must_use]
pub struct IdleStart {
    pool: Weak<Registry>,
    app: DocumentApp,
    request: u64,
}

impl IdleStart {
    pub fn run(self) -> Result<Option<u32>, Error> {
        let Some(pool) = self.pool.upgrade() else {
            return Ok(None);
        };
        let index = self.app as usize;
        // Serialize only actual launches for this app. Opening a file never takes this lock.
        let _launch = pool.launches[index]
            .lock()
            .map_err(|_| Error::InternalError)?;
        let (mode, offer) = {
            let mut state = pool.lock()?;
            let Some(job) = state.slots[index]
                .pending
                .as_mut()
                .filter(|job| job.request == self.request)
            else {
                return Ok(None);
            };
            job.running = true;
            (job.mode, job.offer)
        };
        let worker = Worker::start(&pool.program, mode, offer).inspect_err(|error| {
            eprintln!(
                "stage=idle_start app={:?} mode={:?} error={error:?}",
                self.app, mode
            );
        })?;
        let pid = worker.pid();
        let timings = worker.timings();
        {
            let mut state = pool.lock()?;
            let slot = &mut state.slots[index];
            if slot.owns(self.request) {
                slot.pending = None;
                slot.login_done = true;
                slot.ready = Some(worker);
                drop(state);
                eprintln!(
                    "stage=idle_ready app={:?} mode={:?} pid={pid} launch_ns={} replenish_ns={:?}",
                    self.app,
                    mode,
                    timings.launch.as_nanos(),
                    timings.replenishment.map(|d| d.as_nanos())
                );
                return Ok(Some(pid));
            }
        }
        eprintln!("stage=idle_cancel app={:?} pid={pid}", self.app);
        worker.shutdown()?;
        Ok(None)
    }
}

impl Drop for IdleStart {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.upgrade() {
            let Ok(mut state) = pool.lock() else {
                eprintln!("stage=idle_release app={:?} error=InternalError", self.app);
                return;
            };
            let slot = &mut state.slots[self.app as usize];
            if slot.owns(self.request) {
                slot.pending = None;
            }
        }
    }
}

impl IdlePool {
    /// Retire the idle workers when this host ledger runs short, and allow them again afterwards.
    pub fn follow(&self, ledger: &memory::Ledger) {
        let pool: Arc<dyn memory::Reclaim> = self.0.clone();
        ledger.on_pressure(memory::Stage::IdleProcesses, None, Arc::downgrade(&pool));
    }

    pub fn new(
        program: &Path,
        memory_bytes: u64,
        installed: &[DocumentApp],
        last_used: Option<DocumentApp>,
    ) -> Result<Self, Error> {
        let slots = APPS.map(|app| Slot {
            installed: installed.contains(&app),
            ..Slot::default()
        });
        Ok(Self(Arc::new(Registry {
            program: program.canonicalize()?,
            state: Mutex::new(State {
                memory: memory_bytes,
                recent: last_used.filter(|app| installed.contains(app)),
                pressure: false,
                issued: 0,
                slots,
            }),
            launches: std::array::from_fn(|_| Mutex::new(())),
        })))
    }

    fn reserve(
        &self,
        app: DocumentApp,
        mode: Start,
        offer: Handshake,
    ) -> Result<Option<IdleStart>, Error> {
        let mut state = self.0.lock()?;
        if !state.eligible(app) {
            return Ok(None);
        }
        let slot = &mut state.slots[app as usize];
        if (mode == Start::Idle && slot.login_done) || slot.live_pid()?.is_some() {
            return Ok(None);
        }
        if let Some(job) = &slot.pending {
            let superseded = mode == Start::Replenish
                && job.mode == Start::Idle
                && (!job.running || local_handshake().negotiate(job.offer) != Ok(offer));
            if !superseded {
                return Ok(None);
            }
        }
        let request = state.issued.checked_add(1).ok_or(Error::ResourceLimit)?;
        state.issued = request;
        let slot = &mut state.slots[app as usize];
        let dead = slot.ready.take();
        slot.pending = Some(Pending {
            request,
            mode,
            offer,
            running: false,
        });
        drop(state);
        drop(dead);
        Ok(Some(IdleStart {
            pool: Arc::downgrade(&self.0),
            app,
            request,
        }))
    }

    pub fn login(&self, app: DocumentApp, offer: Handshake) -> Result<Option<IdleStart>, Error> {
        self.reserve(app, Start::Idle, offer)
    }

    pub fn ready_pid(&self, app: DocumentApp) -> Result<Option<u32>, Error> {
        let mut state = self.0.lock()?;
        let slot = &mut state.slots[app as usize];
        if let Some(pid) = slot.live_pid()? {
            return Ok(Some(pid));
        }
        let dead = slot.ready.take();
        drop(state);
        drop(dead);
        Ok(None)
    }

    fn activate(
        &self,
        app: DocumentApp,
        offer: Handshake,
        idle: Option<Worker>,
    ) -> Result<Worker, Error> {
        if let Some(mut worker) = idle
            && !worker.exited()?
        {
            let pid = worker.pid();
            if local_handshake().negotiate(offer) != Ok(worker.handshake()) {
                eprintln!(
                    "stage=idle_mismatch app={app:?} pid={pid} expected={offer:?} actual={:?}",
                    worker.handshake()
                );
                worker.terminate()?;
            } else {
                match worker.takeover() {
                    Ok(()) => return Ok(worker),
                    Err(Error::Io(error))
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::BrokenPipe
                                | std::io::ErrorKind::UnexpectedEof
                                | std::io::ErrorKind::ConnectionReset
                        ) =>
                    {
                        eprintln!(
                            "stage=idle_lost app={app:?} pid={pid} error={:?}",
                            error.kind()
                        );
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        Worker::start(&self.0.program, Start::OnDemand, offer)
    }

    pub fn open(&self, app: DocumentApp, offer: Handshake) -> Result<Worker, Error> {
        let idle = {
            let mut state = self.0.lock()?;
            let slot = &mut state.slots[app as usize];
            if !slot.installed {
                return Err(Error::InvalidHandle);
            }
            slot.ready.take()
        };
        let mut worker = self.activate(app, offer, idle).inspect_err(|error| {
            eprintln!("stage=activate app={app:?} error={error:?}");
        })?;
        let retired = {
            let mut state = self.0.lock()?;
            let slot = &mut state.slots[app as usize];
            if !slot.installed {
                return Err(Error::InvalidHandle);
            }
            slot.login_done = true;
            state.recent = Some(app);
            state.withdraw()
        };
        for mut previous in retired.into_iter().flatten() {
            eprintln!(
                "stage=recent_change app={app:?} retire_pid={}",
                previous.pid()
            );
            previous.terminate()?;
        }
        worker.opening = Some(Opening {
            pool: Arc::downgrade(&self.0),
            app,
            shown: false,
        });
        let costs = worker.timings();
        eprintln!(
            "stage=activate app={app:?} pid={} launch_ns={} takeover_ns={:?}",
            worker.pid(),
            costs.launch.as_nanos(),
            costs.takeover.map(|d| d.as_nanos())
        );
        Ok(worker)
    }

    pub fn first_screen(&self, worker: &mut Worker) -> Result<Option<IdleStart>, Error> {
        let offer = worker.handshake();
        let opening = worker.opening.as_mut().ok_or(Error::InvalidHandle)?;
        if !opening.pool.ptr_eq(&Arc::downgrade(&self.0)) {
            return Err(Error::InvalidHandle);
        }
        if opening.shown {
            return Ok(None);
        }
        let task = self.reserve(opening.app, Start::Replenish, offer)?;
        opening.shown = true;
        Ok(task)
    }

    pub fn reclaim(&self, reason: Reclaim) -> Result<(), Error> {
        let retired = {
            let mut state = self.0.lock()?;
            match reason {
                Reclaim::Logout => {
                    for slot in &mut state.slots {
                        slot.installed = false;
                    }
                    state.recent = None;
                }
                Reclaim::Uninstall(app) | Reclaim::Upgrade(app) => {
                    state.slots[app as usize].installed = false;
                    if state.recent == Some(app) {
                        state.recent = None;
                    }
                }
                Reclaim::MemoryPressure => state.pressure = true,
            }
            state.withdraw()
        };
        eprintln!("stage=idle_reclaim reason={reason:?}");
        let mut outcome = Ok(());
        for (app, worker) in APPS.into_iter().zip(retired) {
            if let Some(worker) = worker {
                let pid = worker.pid();
                outcome = outcome.and(worker.shutdown().inspect_err(|error| {
                    eprintln!("stage=idle_reap app={app:?} pid={pid} error={error:?}");
                }));
            }
            if matches!(reason, Reclaim::Uninstall(id) | Reclaim::Upgrade(id) if id != app) {
                continue;
            }
            // An already running check must discard its child before reclamation returns.
            let _launch = self.0.launches[app as usize]
                .lock()
                .map_err(|_| Error::InternalError)?;
        }
        outcome
    }

    pub fn clear_pressure(&self) -> Result<(), Error> {
        let mut state = self.0.lock()?;
        if state.pressure {
            state.pressure = false;
            for slot in &mut state.slots {
                slot.login_done = false;
            }
        }
        Ok(())
    }
}
