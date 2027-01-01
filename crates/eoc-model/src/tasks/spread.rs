use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;

use super::hold::{self, Hold, Pushed};
use super::{Error, Work, checkpoint};
use crate::{ModelError, memory};

/// How a set of blocks was carried out. `helpers` holds the state of every helper thread.
#[derive(Debug)]
pub struct Spread<S> {
    pub threads: usize,
    pub helpers: Vec<S>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SpreadError<E> {
    /// The error of the first failing block in input order, whatever the number of threads.
    Step(E),
    /// Cancelled, refused on the interface thread, or unable to start a thread.
    Task(Error),
    Panicked,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A slot borrowed for one helper thread.
struct Seat<'a> {
    hold: Hold,
    taken: &'a AtomicUsize,
    released: bool,
}

impl Seat<'_> {
    fn give_back(&mut self) {
        self.released = true;
        self.taken.fetch_sub(1, Ordering::AcqRel);
    }

    /// Return the slot when the limit fell or other work needs it.
    fn leave(&mut self) -> bool {
        let shared = self.hold.shared.clone();
        if !shared.pressed(Work::Compute) {
            return false;
        }
        let mut state = shared.lock();
        if !state.must_yield(&self.hold) {
            return false;
        }
        state.release(Work::Compute);
        shared.settle(state);
        self.give_back();
        true
    }
}

impl Drop for Seat<'_> {
    fn drop(&mut self) {
        if !self.released {
            let shared = self.hold.shared.clone();
            shared.change(|state| state.release(Work::Compute));
            self.give_back();
        }
    }
}

struct Blocks<I, E> {
    source: Mutex<std::iter::Enumerate<I>>,
    failure: Mutex<Option<(usize, E)>>,
    stop: AtomicBool,
}

impl<I: ExactSizeIterator, E> Blocks<I, E> {
    fn left(&self) -> usize {
        if self.stop.load(Ordering::Acquire) {
            0
        } else {
            lock(&self.source).len()
        }
    }

    // Blocks are drawn in order and always finished, so the lowest failure is the serial one.
    fn step<S>(&self, local: &mut S, run: &impl Fn(&mut S, I::Item) -> Result<(), E>) -> bool {
        if self.stop.load(Ordering::Acquire) {
            return false;
        }
        let Some((index, item)) = lock(&self.source).next() else {
            return false;
        };
        let outer = hold::set_block(true);
        let result = run(local, item);
        hold::set_block(outer);
        let Err(error) = result else {
            return true;
        };
        self.stop.store(true, Ordering::Release);
        let mut first = lock(&self.failure);
        if first.as_ref().is_none_or(|(at, _)| index < *at) {
            *first = Some((index, error));
        }
        false
    }
}

/// Run `run` once per item on the current compute slot and on slots nobody else needs,
/// up to `width` threads. Helpers join when slots become free and leave between items.
/// Outside a compute slot the items run on the calling thread alone.
/// An item may not wait for tasks or I/O: both are refused with [`super::Error::HoldsSlot`].
pub fn spread<I, S, E, F>(
    width: NonZeroUsize,
    items: I,
    local: &mut S,
    run: F,
) -> Result<Spread<S>, SpreadError<E>>
where
    I: ExactSizeIterator + Send,
    I::Item: Send,
    S: Default + Send,
    E: Send,
    F: Fn(&mut S, I::Item) -> Result<(), E> + Sync,
{
    let blocks = Blocks {
        source: Mutex::new(items.enumerate()),
        failure: Mutex::new(None),
        stop: AtomicBool::new(false),
    };
    let taken = AtomicUsize::new(0);
    let base = hold::top().filter(|hold| hold.lane == Work::Compute && !hold.helper);
    let account = memory::current();
    let mut threads = 1;
    let mut helpers = Vec::new();
    let outcome = thread::scope(|scope| {
        let mut handles = Vec::new();
        let mut outcome = Ok(());
        loop {
            if let Some(base) = &base
                && base.shared.spare(Work::Compute)
            {
                // Helpers that have not drawn a block yet still count against the blocks left.
                let useful = (width.get() - 1).min(blocks.left().saturating_sub(1));
                let wanted = useful.saturating_sub(taken.load(Ordering::Acquire));
                let count = if wanted == 0 {
                    0
                } else {
                    base.shared.borrow_seats(wanted)
                };
                threads = threads.max(1 + taken.fetch_add(count, Ordering::AcqRel) + count);
                let seats: Vec<_> = (0..count)
                    .map(|_| Seat {
                        hold: Hold {
                            helper: true,
                            steps: 0,
                            ..base.clone()
                        },
                        taken: &taken,
                        released: false,
                    })
                    .collect();
                for mut seat in seats {
                    let (blocks, run, account) = (&blocks, &run, account.as_ref());
                    let helper = thread::Builder::new()
                        .name("eoc-helper".into())
                        .spawn_scoped(scope, move || {
                            let _hold = Pushed::new(seat.hold.clone());
                            memory::on_behalf(account, || {
                                let mut state = S::default();
                                while !seat.leave()
                                    && checkpoint().is_ok()
                                    && blocks.step(&mut state, run)
                                {
                                }
                                state
                            })
                        });
                    match helper {
                        Ok(handle) => handles.push(handle),
                        Err(error) => {
                            blocks.stop.store(true, Ordering::Release);
                            outcome = Err(SpreadError::Task(Error::Thread(error.kind())));
                            break;
                        }
                    }
                }
            }
            if let Err(error) = checkpoint() {
                blocks.stop.store(true, Ordering::Release);
                outcome = Err(SpreadError::Task(match error {
                    ModelError::Task(error) => error,
                    _ => Error::Cancelled,
                }));
            }
            if !blocks.step(local, &run) {
                break;
            }
        }
        for handle in handles {
            match handle.join() {
                Ok(state) => helpers.push(state),
                Err(_) => outcome = Err(SpreadError::Panicked),
            }
        }
        outcome
    });
    outcome?;
    match blocks
        .failure
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
    {
        Some((_, error)) => Err(SpreadError::Step(error)),
        None => Ok(Spread { threads, helpers }),
    }
}
