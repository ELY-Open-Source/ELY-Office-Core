use std::cell::RefCell;
use std::time::Instant;

const COUNT: usize = 8;

/// Kept above the memory quota so an accepted write and its report can still finish.
pub const COMMIT_RESERVE: u64 = 256 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Quota {
    /// Sum of the uncompressed part sizes of one container.
    ExpandedBytes,
    /// Relationship steps from a package root, or containers nested inside each other.
    RelationDepth,
    XmlDepth,
    /// Width times height of one decoded picture or page.
    ImagePixels,
    /// Function calls open at the same time in one formula.
    FormulaDepth,
    /// Whole milliseconds since the task began.
    TaskMillis,
    /// Bytes one task may produce as output, in a granted temporary file or a stream.
    ScratchBytes,
    /// Memory one task adds to its process.
    MemoryBytes,
}

impl Quota {
    pub const ALL: [Self; COUNT] = [
        Self::ExpandedBytes,
        Self::RelationDepth,
        Self::XmlDepth,
        Self::ImagePixels,
        Self::FormulaDepth,
        Self::TaskMillis,
        Self::ScratchBytes,
        Self::MemoryBytes,
    ];

    /// The same on all four supported targets.
    pub const fn platform_default(self) -> u64 {
        match self {
            Self::ExpandedBytes => 1 << 30,
            Self::ScratchBytes => 256 << 20,
            Self::RelationDepth => 16,
            Self::XmlDepth => 256,
            Self::ImagePixels => 64 << 20,
            Self::FormulaDepth => 64,
            Self::TaskMillis => 60_000,
            Self::MemoryBytes => 4 << 30,
        }
    }

    /// Structural limits protect fixed stacks and buffers, so only the task time may be raised, up to
    /// the time a host waits for one answer.
    pub const fn ceiling(self) -> u64 {
        match self {
            Self::TaskMillis => 300_000,
            _ => self.platform_default(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exceeded {
    pub quota: Quota,
    pub limit: u64,
    pub requested: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits([u64; COUNT]);

impl Default for Limits {
    fn default() -> Self {
        Self(Quota::ALL.map(Quota::platform_default))
    }
}

impl Limits {
    pub fn get(&self, quota: Quota) -> u64 {
        self.0[quota as usize]
    }

    pub fn set(&mut self, quota: Quota, value: u64) -> Result<(), Exceeded> {
        check(quota, quota.ceiling(), value)?;
        self.0[quota as usize] = value;
        Ok(())
    }
}

/// Highest amounts seen during one task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage([u64; COUNT]);

impl Usage {
    pub fn get(&self, quota: Quota) -> u64 {
        self.0[quota as usize]
    }

    pub fn record(&mut self, quota: Quota, amount: u64) {
        let peak = &mut self.0[quota as usize];
        *peak = amount.max(*peak);
    }
}

/// The first refusal is kept even when a format probe turns it into another error.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub used: Usage,
    pub exceeded: Option<Exceeded>,
}

struct Meter {
    limits: Limits,
    report: Report,
    started: Instant,
    memory: fn() -> u64,
    baseline: u64,
    committing: bool,
}

thread_local! {
    static METER: RefCell<Option<Meter>> = const { RefCell::new(None) };
}

struct Restore(Option<Meter>);

impl Drop for Restore {
    fn drop(&mut self) {
        METER.set(self.0.take());
    }
}

fn check(quota: Quota, limit: u64, requested: u64) -> Result<(), Exceeded> {
    if requested > limit {
        return Err(Exceeded {
            quota,
            limit,
            requested,
        });
    }
    Ok(())
}

impl Meter {
    fn admit(&mut self, quota: Quota, amount: u64) -> Result<(), Exceeded> {
        self.report.used.record(quota, amount);
        if self.committing {
            return Ok(());
        }
        check(quota, self.limits.get(quota), amount).inspect_err(|error| {
            self.report.exceeded.get_or_insert(*error);
        })
    }

    fn poll(&mut self) -> Result<(), Exceeded> {
        if let Some(error) = self.report.exceeded.filter(|_| !self.committing) {
            return Err(error);
        }
        let elapsed = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.admit(Quota::TaskMillis, elapsed)?;
        // u64::MAX reports a failed query, which must not cancel out against the baseline.
        let added = match (self.memory)() {
            u64::MAX => u64::MAX,
            now => now.saturating_sub(self.baseline),
        };
        self.admit(Quota::MemoryBytes, added)
    }
}

/// Runs a task on this thread under its own limits, sampling process memory at each checkpoint.
pub fn measure<T>(limits: Limits, memory: fn() -> u64, task: impl FnOnce() -> T) -> (T, Report) {
    let meter = Meter {
        limits,
        report: Report::default(),
        started: Instant::now(),
        memory,
        baseline: memory(),
        committing: false,
    };
    let _restore = Restore(METER.replace(Some(meter)));
    let result = task();
    let report = METER.with_borrow(|meter| meter.as_ref().expect("task meter").report);
    (result, report)
}

pub fn limit(quota: Quota) -> u64 {
    METER.with_borrow(|meter| match meter {
        Some(meter) if !meter.committing => meter.limits.get(quota),
        _ => quota.platform_default(),
    })
}

/// Outside a measured task the platform default applies and nothing is recorded.
pub fn admit(quota: Quota, amount: u64) -> Result<(), Exceeded> {
    METER.with_borrow_mut(|meter| match meter {
        Some(meter) => meter.admit(quota, amount),
        None => check(quota, quota.platform_default(), amount),
    })
}

/// Notes a refusal that another account made while a task ran.
pub fn refuse(error: Exceeded) {
    METER.with_borrow_mut(|meter| {
        if let Some(meter) = meter {
            meter.report.used.record(error.quota, error.requested);
            meter.report.exceeded.get_or_insert(error);
        }
    });
}

/// Checks time and memory. A task that was refused once stays refused, even if its caller
/// ignored the first error, so that no partial result is published.
pub fn poll() -> Result<(), Exceeded> {
    METER.with_borrow_mut(|meter| meter.as_mut().map_or(Ok(()), Meter::poll))
}

/// Whether the running task was already refused. This only reads a note and measures nothing.
pub fn tripped() -> bool {
    METER.with_borrow(|meter| {
        meter
            .as_ref()
            .is_some_and(|meter| meter.report.exceeded.is_some())
    })
}

/// Checks time and memory once more, then runs a write that no quota can interrupt.
pub fn commit<T>(write: impl FnOnce() -> T) -> Result<T, Exceeded> {
    struct Leave;

    impl Drop for Leave {
        fn drop(&mut self) {
            METER.with_borrow_mut(|meter| {
                if let Some(meter) = meter {
                    meter.committing = false;
                }
            });
        }
    }

    poll()?;
    METER.with_borrow_mut(|meter| {
        if let Some(meter) = meter {
            meter.committing = true;
        }
    });
    let _leave = Leave;
    Ok(write())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::thread;
    use std::time::Duration;

    use super::*;

    thread_local! {
        static MEMORY: Cell<u64> = const { Cell::new(0) };
    }

    fn memory() -> u64 {
        MEMORY.get()
    }

    #[test]
    fn every_quota_accepts_its_limit_and_refuses_one_more() {
        for quota in Quota::ALL {
            let limit = quota.platform_default();
            let mut lowered = Limits::default();
            lowered.set(quota, 9).unwrap();
            for (limits, at) in [(Limits::default(), limit), (lowered, 9)] {
                for amount in [at - 1, at] {
                    let (result, report) = measure(limits, memory, || admit(quota, amount));
                    assert_eq!(result, Ok(()));
                    assert_eq!(report.used.get(quota), amount);
                    assert_eq!(report.exceeded, None);
                }
                let (result, report) = measure(limits, memory, || admit(quota, at + 1));
                let error = Exceeded {
                    quota,
                    limit: at,
                    requested: at + 1,
                };
                assert_eq!(result, Err(error));
                assert_eq!(report.exceeded, Some(error));
                assert_eq!(report.used.get(quota), at + 1);
            }
            assert_eq!(admit(quota, limit), Ok(()));
            assert!(admit(quota, limit + 1).is_err());
        }
    }

    #[test]
    fn hosts_may_lower_limits_but_only_raise_the_task_time() {
        for quota in Quota::ALL {
            let mut limits = Limits::default();
            assert_eq!(limits.set(quota, quota.ceiling()), Ok(()));
            let before = limits;
            assert!(limits.set(quota, quota.ceiling() + 1).is_err());
            assert_eq!(limits, before);
            assert_eq!(
                quota.ceiling() > quota.platform_default(),
                quota == Quota::TaskMillis
            );
        }
    }

    #[test]
    fn sampled_memory_and_elapsed_time_trip_at_the_next_checkpoint() {
        let mut limits = Limits::default();
        limits.set(Quota::MemoryBytes, 100).unwrap();
        for (amount, accepted) in [(99, true), (100, true), (101, false)] {
            MEMORY.set(7);
            let (result, report) = measure(limits, memory, || {
                MEMORY.set(7 + amount);
                poll()
            });
            assert_eq!(result.is_ok(), accepted);
            assert_eq!(report.used.get(Quota::MemoryBytes), amount);
        }
        MEMORY.set(u64::MAX);
        let (result, _) = measure(limits, memory, poll);
        assert_eq!(result.unwrap_err().requested, u64::MAX);
        MEMORY.set(0);
        limits.set(Quota::TaskMillis, 1).unwrap();
        let (result, report) = measure(limits, memory, || {
            thread::sleep(Duration::from_millis(5));
            poll()
        });
        assert_eq!(result.unwrap_err().quota, Quota::TaskMillis);
        assert!(report.used.get(Quota::TaskMillis) >= 5);
    }

    #[test]
    fn an_ignored_refusal_still_stops_the_task_before_it_commits() {
        let mut limits = Limits::default();
        limits.set(Quota::FormulaDepth, 2).unwrap();
        let ((), report) = measure(limits, memory, || {
            let error = admit(Quota::FormulaDepth, 3).unwrap_err();
            assert_eq!(admit(Quota::FormulaDepth, 1), Ok(()));
            assert_eq!(poll(), Err(error));
            assert_eq!(commit(|| panic!("not reached")), Err::<(), _>(error));
        });
        assert_eq!(report.used.get(Quota::FormulaDepth), 3);
    }

    #[test]
    fn a_write_in_its_commit_region_finishes_while_the_next_task_is_refused() {
        let mut limits = Limits::default();
        limits.set(Quota::MemoryBytes, 100).unwrap();
        let ((written, after), report) = measure(limits, memory, || {
            MEMORY.set(100);
            let written = commit(|| {
                MEMORY.set(500);
                poll().and_then(|()| admit(Quota::ScratchBytes, u64::MAX))
            });
            (written, poll())
        });
        assert_eq!(written, Ok(Ok(())));
        assert_eq!(after.unwrap_err().requested, 500);
        assert_eq!(report.used.get(Quota::ScratchBytes), u64::MAX);
        let entered = Cell::new(false);
        let (refused, _) = measure(limits, memory, || {
            MEMORY.set(601);
            commit(|| entered.set(true))
        });
        assert!(refused.is_err() && !entered.get());
        MEMORY.set(0);
    }

    #[test]
    fn a_nested_task_restores_the_outer_limits_and_a_panic_leaves_no_meter() {
        let mut outer = Limits::default();
        outer.set(Quota::XmlDepth, 3).unwrap();
        let ((), report) = measure(outer, memory, || {
            let (result, _) = measure(Limits::default(), memory, || admit(Quota::XmlDepth, 4));
            assert_eq!(result, Ok(()));
            assert_eq!(limit(Quota::XmlDepth), 3);
        });
        assert_eq!(report, Report::default());
        let panicked = std::panic::catch_unwind(|| {
            measure(outer, memory, || std::panic::resume_unwind(Box::new(())))
        });
        assert!(panicked.is_err());
        assert_eq!(limit(Quota::XmlDepth), Quota::XmlDepth.platform_default());
    }
}
