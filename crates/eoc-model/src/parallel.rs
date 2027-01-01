//! Independent blocks on the scheduler's free slots, with results in input order for every limit.
use std::cell::Cell;
use std::num::NonZeroUsize;

use crate::tasks::{self, SpreadError, spread};

thread_local! {
    static LIMIT: Cell<Option<NonZeroUsize>> = const { Cell::new(None) };
}

struct Restore(Option<NonZeroUsize>);

impl Drop for Restore {
    fn drop(&mut self) {
        LIMIT.set(self.0);
    }
}

/// Bound the threads of every `map` started by `work`, including the calling thread.
pub fn with_limit<R>(threads: NonZeroUsize, work: impl FnOnce() -> R) -> R {
    let _restore = Restore(LIMIT.replace(Some(threads)));
    work()
}

pub fn limit() -> NonZeroUsize {
    LIMIT.get().unwrap_or_else(tasks::slot_limit)
}

/// Run `run` once per item. Each thread keeps one `S` for the blocks it takes.
/// Inside a task the threads count against its scheduler. Elsewhere the call is its own instance.
/// Helpers charge the caller's memory account and never start threads of their own.
pub fn map<S, T, R, E>(
    items: &[T],
    run: impl Fn(&mut S, &T) -> Result<R, E> + Sync,
) -> Result<Vec<R>, SpreadError<E>>
where
    S: Default + Send,
    T: Sync,
    R: Send,
    E: Send,
{
    let work = || {
        let mut own = (S::default(), Vec::new());
        let blocks = items.iter().enumerate();
        let done = spread(
            limit(),
            blocks,
            &mut own,
            |(state, found), (index, item)| {
                let result = with_limit(NonZeroUsize::MIN, || run(state, item))?;
                found.push((index, result));
                Ok(())
            },
        )?;
        let mut results = own.1;
        results.extend(done.helpers.into_iter().flat_map(|(_, found)| found));
        results.sort_unstable_by_key(|&(index, _)| index);
        Ok(results.into_iter().map(|(_, result)| result).collect())
    };
    tasks::compute(LIMIT.get(), work).map_err(SpreadError::Task)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::{Error, Queue, Scheduler, TaskSpec, mark_interface_thread};
    use std::convert::Infallible;
    use std::sync::Barrier;
    use std::thread;

    fn each<T: Sync, R: Send>(items: &[T], run: impl Fn(&T) -> R + Sync) -> Vec<R> {
        map(items, |(), item| Ok::<_, Infallible>(run(item))).unwrap()
    }

    fn threads(n: usize) -> NonZeroUsize {
        NonZeroUsize::new(n).unwrap()
    }

    #[test]
    fn results_keep_the_input_order_for_every_limit() {
        let items: Vec<u64> = (0..500).collect();
        let expected: Vec<_> = items.iter().map(|n| n * n).collect();
        for n in [1, 2, 7, 64] {
            let found = with_limit(threads(n), || each(&items, |n| n * n));
            assert_eq!(found, expected);
        }
        assert!(each(&[], |n: &u64| *n).is_empty());
    }

    #[test]
    fn blocks_run_together_and_nested_maps_stay_on_their_thread() {
        let both = Barrier::new(2);
        let nested = with_limit(threads(2), || {
            each(&[0, 1], |_| {
                both.wait();
                let here = thread::current().id();
                limit().get() == 1
                    && each(&[0, 1, 2], |_| thread::current().id())
                        .into_iter()
                        .all(|id| id == here)
            })
        });
        assert_eq!(nested, [true, true]);
        let limits = with_limit(threads(3), || {
            with_limit(threads(2), limit);
            limit()
        });
        assert_eq!(limits, threads(3));
    }

    #[test]
    fn a_panic_in_a_block_reaches_the_caller_and_restores_the_limit() {
        let result = std::panic::catch_unwind(|| {
            with_limit(threads(4), || {
                each(&[0, 1, 2, 3], |n| assert_ne!(*n, 2));
            })
        });
        assert!(result.is_err());
        assert!(LIMIT.get().is_none());
    }

    #[test]
    fn blocks_stay_within_the_slots_of_the_task_that_runs_them() {
        let items: Vec<u64> = (0..200).collect();
        for slots in [1, 3] {
            let scheduler = Scheduler::new(threads(slots));
            let found = scheduler
                .enter(TaskSpec::new(Queue::Standard), || {
                    with_limit(threads(64), || each(&items, |n| n + 1))
                })
                .unwrap();
            assert_eq!(found, (1..=200).collect::<Vec<_>>());
            assert_eq!(scheduler.stats().peak, slots);
            assert_eq!(scheduler.stats().running, 0);
        }
    }

    #[test]
    fn the_interface_thread_is_refused_before_any_block_runs() {
        let result = thread::spawn(|| {
            mark_interface_thread();
            map(&[1, 2], |(), _| -> Result<(), Infallible> {
                panic!("a block ran on the interface thread")
            })
        });
        assert_eq!(
            result.join().unwrap(),
            Err(SpreadError::Task(Error::InterfaceThread))
        );
    }
}
