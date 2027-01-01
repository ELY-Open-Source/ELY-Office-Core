//! Independent blocks on several threads, with results in input order whatever the number of threads.
use std::cell::Cell;
use std::num::NonZeroUsize;
use std::panic::resume_unwind;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use crate::memory;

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
    static AVAILABLE: OnceLock<NonZeroUsize> = OnceLock::new();
    LIMIT.get().unwrap_or_else(|| {
        *AVAILABLE.get_or_init(|| thread::available_parallelism().unwrap_or(NonZeroUsize::MIN))
    })
}

/// Run `run` once per item. Each thread keeps one `S` for the blocks it takes.
/// Helpers charge the caller's memory account and never start threads of their own.
pub fn map<S, T, R>(items: &[T], run: impl Fn(&mut S, &T) -> R + Sync) -> Vec<R>
where
    S: Default,
    T: Sync,
    R: Send,
{
    let threads = limit().get().min(items.len());
    if threads < 2 {
        let mut state = S::default();
        return items.iter().map(|item| run(&mut state, item)).collect();
    }
    let next = AtomicUsize::new(0);
    let account = memory::current();
    let work = || {
        let mut state = S::default();
        let mut done = Vec::new();
        while let index = next.fetch_add(1, Ordering::Relaxed)
            && let Some(item) = items.get(index)
        {
            done.push((index, run(&mut state, item)));
        }
        done
    };
    let mut results = thread::scope(|scope| {
        // The calling thread takes every block that helpers do not, so a missing helper only costs time.
        let helpers: Vec<_> = (1..threads)
            .map_while(|_| {
                let (work, account) = (&work, account.as_ref());
                thread::Builder::new()
                    .name("eoc-block".into())
                    .spawn_scoped(scope, move || {
                        with_limit(NonZeroUsize::MIN, || memory::on_behalf(account, work))
                    })
                    .ok()
            })
            .collect();
        let mut results = with_limit(NonZeroUsize::MIN, work);
        for helper in helpers {
            match helper.join() {
                Ok(part) => results.extend(part),
                Err(panic) => resume_unwind(panic),
            }
        }
        results
    });
    results.sort_unstable_by_key(|&(index, _)| index);
    results.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    fn threads(n: usize) -> NonZeroUsize {
        NonZeroUsize::new(n).unwrap()
    }

    #[test]
    fn results_keep_the_input_order_for_every_limit() {
        let items: Vec<u64> = (0..500).collect();
        let expected: Vec<_> = items.iter().map(|n| n * n).collect();
        for n in [1, 2, 7, 64] {
            let found = with_limit(threads(n), || map(&items, |(), n| n * n));
            assert_eq!(found, expected);
        }
        assert!(map(&[], |(), n: &u64| *n).is_empty());
    }

    #[test]
    fn blocks_run_together_and_nested_maps_stay_on_their_thread() {
        let both = Barrier::new(2);
        let nested = with_limit(threads(2), || {
            map(&[0, 1], |(), _| {
                both.wait();
                let here = thread::current().id();
                limit().get() == 1
                    && map(&[0, 1, 2], |(), _| thread::current().id())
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
                map(&[0, 1, 2, 3], |(), n| assert_ne!(*n, 2));
            })
        });
        assert!(result.is_err());
        assert!(LIMIT.get().is_none());
    }
}
