use std::collections::{HashMap, HashSet};
use std::mem;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};

use crate::buffer::Buffer;
use crate::document::DocumentCell;
use crate::engine::{Engine, Subscription};
use crate::failure::Failure;
use crate::find::Matches;
use crate::snapshot::SnapshotCell;
use crate::task::Task;
use crate::view::{FrameCell, ViewCell};
use crate::worker::WorkerCell;

const COUNTER_BITS: u32 = 40;

/// A type that has handles.
pub(crate) trait Shared: Sized {
    fn wrap(value: Arc<Self>) -> Object;
    fn select(object: &Object) -> Option<&Arc<Self>>;
}

macro_rules! objects {
    ($($name:ident($type:ty),)*) => {
        #[derive(Clone)]
        pub(crate) enum Object {
            $($name(Arc<$type>),)*
        }
        $(impl Shared for $type {
            fn wrap(value: Arc<Self>) -> Object {
                Object::$name(value)
            }
            fn select(object: &Object) -> Option<&Arc<Self>> {
                match object {
                    Object::$name(value) => Some(value),
                    _ => None,
                }
            }
        })*
    };
}

objects! {
    Engine(Engine),
    Subscription(Subscription),
    Buffer(Buffer),
    Document(DocumentCell),
    Snapshot(SnapshotCell),
    Task(Task),
    View(ViewCell),
    Frame(FrameCell),
    Worker(WorkerCell),
    Matches(Matches),
}

struct Entry {
    engine: u64,
    parent: u64,
    object: Object,
}

#[derive(Default)]
struct Table {
    origin: Option<u64>,
    issued: u64,
    open: HashSet<u64>,
    entries: HashMap<u64, Entry>,
}

static TABLE: LazyLock<Mutex<Table>> = LazyLock::new(Mutex::default);

fn table() -> Result<MutexGuard<'static, Table>, Failure> {
    TABLE.lock().map_err(Failure::poisoned)
}

impl Table {
    /// The high bits tell apart the copies of this library in a process. The counter never repeats.
    fn issue(&mut self) -> Result<u64, Failure> {
        let origin = match self.origin {
            Some(origin) => origin,
            None => {
                let mut random = [0; 4];
                getrandom::fill(&mut random).map_err(|_| Failure::internal("abi.random"))?;
                *self
                    .origin
                    .insert(u64::from(u32::from_le_bytes(random)) << COUNTER_BITS)
            }
        };
        if self.issued + 1 >= 1 << COUNTER_BITS {
            return Err(Failure::new(crate::abi::EOC_RESOURCE_LIMIT, "abi.handles"));
        }
        self.issued += 1;
        Ok(origin | self.issued)
    }

    fn insert(&mut self, engine: u64, parent: u64, object: Object) -> Result<u64, Failure> {
        self.entries.try_reserve(1).map_err(Failure::memory)?;
        let handle = self.issue()?;
        self.entries.insert(
            handle,
            Entry {
                engine,
                parent,
                object,
            },
        );
        Ok(handle)
    }

    fn drain(&mut self, belongs: impl Fn(&Entry) -> bool) -> Vec<Object> {
        self.entries
            .extract_if(|_, entry| belongs(entry))
            .map(|(_, entry)| entry.object)
            .collect()
    }
}

pub(crate) fn insert_engine(engine: Arc<Engine>) -> Result<u64, Failure> {
    let mut table = table()?;
    let handle = table.insert(0, 0, Object::Engine(engine))?;
    table.open.insert(handle);
    Ok(handle)
}

/// Buffers belong to no engine.
pub(crate) fn insert_buffer(buffer: Buffer) -> Result<u64, Failure> {
    table()?.insert(0, 0, Object::Buffer(Arc::new(buffer)))
}

/// Fails once the engine closes or the parent document is closed, so nothing outlives them unseen.
pub(crate) fn insert<T: Shared>(engine: u64, parent: u64, value: Arc<T>) -> Result<u64, Failure> {
    let mut table = table()?;
    if !table.open.contains(&engine) {
        return Err(Failure::new(crate::abi::EOC_CANCELLED, "engine.closing"));
    }
    if parent != 0 && !table.entries.contains_key(&parent) {
        return Err(Failure::handle());
    }
    table.insert(engine, parent, T::wrap(value))
}

pub(crate) fn get<T: Shared>(handle: u64) -> Result<Arc<T>, Failure> {
    let table = table()?;
    table
        .entries
        .get(&handle)
        .and_then(|entry| T::select(&entry.object))
        .cloned()
        .ok_or_else(Failure::handle)
}

/// Exactly one caller receives the value. Its children come along so they drop outside the lock.
pub(crate) fn remove<T: Shared>(handle: u64) -> Result<(Arc<T>, Vec<Object>), Failure> {
    let mut table = table()?;
    let value = table
        .entries
        .get(&handle)
        .and_then(|entry| T::select(&entry.object))
        .cloned()
        .ok_or_else(Failure::handle)?;
    let released = table.entries.remove(&handle).map(|entry| entry.object);
    let mut children = table.drain(|entry| entry.parent == handle);
    children.extend(released);
    drop(table);
    Ok((value, children))
}

/// Refuse new handles of this engine and take away the existing ones.
pub(crate) fn retire(engine: u64) -> Result<Vec<Object>, Failure> {
    let mut table = table()?;
    if !table.open.remove(&engine) {
        return Ok(Vec::new());
    }
    let children = table.drain(|entry| entry.engine == engine);
    mem::drop(table);
    Ok(children)
}

pub(crate) fn count(engine: u64, matches: impl Fn(&Object) -> bool) -> Result<u32, Failure> {
    Ok(table()?
        .entries
        .values()
        .filter(|entry| entry.engine == engine && matches(&entry.object))
        .count() as u32)
}
