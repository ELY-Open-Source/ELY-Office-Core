use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
#[path = "memory/linux.rs"]
#[allow(unsafe_code)]
mod system;
#[cfg(target_os = "macos")]
#[path = "memory/macos.rs"]
#[allow(unsafe_code)]
mod system;
#[cfg(windows)]
#[path = "memory/windows.rs"]
#[allow(unsafe_code)]
mod system;

#[cfg(windows)]
use system::named;

#[cfg(not(windows))]
fn named(_: &[String]) -> io::Result<Vec<u32>> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Whose memory counts. The system starts some applications outside the driver's process tree.
#[derive(Clone, Debug)]
pub enum Measured {
    Tree(u32),
    Programs(Vec<String>),
}

impl Measured {
    fn members(&self) -> io::Result<Vec<Process>> {
        let names = match self {
            Self::Tree(root) => return group(*root),
            Self::Programs(names) => names,
        };
        let mut found = Vec::new();
        for pid in named(names)? {
            match group(pid) {
                Ok(members) => found.extend(members),
                // It ended after it was listed.
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        found.sort_unstable();
        found.dedup();
        Ok(found)
    }
}

/// The start time tells a process from a later one that reuses its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Process {
    pub pid: u32,
    pub started: u64,
}

/// Bytes of one process. Values the system does not expose stay None and are reported as missing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    /// Private working set, private resident size or physical footprint.
    pub private: u64,
    /// This process's proportional share of pages it shares.
    pub shared: u64,
    /// The share may be overstated by up to this much because the count saturates.
    pub shared_error: u64,
    pub resident: u64,
    pub swap_share: Option<u64>,
    pub huge: Option<u64>,
    pub commit: Option<u64>,
    pub compressed: Option<u64>,
    pub cpu_nanos: u64,
    pub page_ins: u64,
}

impl Usage {
    pub fn charged(&self) -> u64 {
        self.private + self.shared
    }

    fn add(&mut self, other: &Self) {
        let both = |a: Option<u64>, b: Option<u64>| a.zip(b).map(|(a, b)| a + b);
        self.private += other.private;
        self.shared += other.shared;
        self.shared_error += other.shared_error;
        self.resident += other.resident;
        self.swap_share = both(self.swap_share, other.swap_share);
        self.huge = both(self.huge, other.huge);
        self.commit = both(self.commit, other.commit);
        self.compressed = both(self.compressed, other.compressed);
        self.cpu_nanos += other.cpu_nanos;
        self.page_ins += other.page_ins;
    }
}

/// One pass over the whole group. The peak is the largest pass, never a sum of process peaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sweep {
    pub at: Duration,
    /// Time between reading the first and the last process.
    pub taken: Duration,
    pub processes: usize,
    pub total: Usage,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trace {
    pub sweeps: Vec<Sweep>,
    pub interval: Duration,
    /// Processes that ended between being listed and being read.
    pub vanished: usize,
    /// Processes seen in only one sweep, whose own peak was probably missed.
    pub brief: usize,
    pub largest_gap: Duration,
    /// Increase over the first sweep that included each process.
    pub cpu_nanos: u64,
    pub page_ins: u64,
}

impl Trace {
    pub fn peak(&self) -> Option<&Sweep> {
        self.sweeps.iter().max_by_key(|s| s.total.charged())
    }

    pub fn last(&self) -> Option<&Sweep> {
        self.sweeps.last()
    }

    /// How far the peak stands above its nearer neighbour. A spike one sweep wide was barely caught.
    pub fn peak_error(&self) -> Option<u64> {
        let peak = self.peak()?;
        let at = self.sweeps.iter().position(|s| s == peak)?;
        let height = [at.checked_sub(1), Some(at + 1)]
            .into_iter()
            .flatten()
            .filter_map(|i| self.sweeps.get(i))
            .map(|s| peak.total.charged() - s.total.charged())
            .min()
            .unwrap_or(peak.total.charged());
        Some(height.max(peak.total.shared_error).max(1))
    }

    /// Sampling is unusable when the group was missed or the sampler stalled.
    pub fn sound(&self) -> bool {
        self.sweeps.len() > 1 && self.vanished == 0 && self.largest_gap <= self.interval * 4
    }
}

/// The root and every living descendant. A child cannot be older than its parent.
fn descendants(all: &[(Process, u32)], root: u32) -> Vec<Process> {
    let mut found: Vec<Process> = all
        .iter()
        .filter(|(p, _)| p.pid == root)
        .map(|&(p, _)| p)
        .collect();
    let mut next = 0;
    while let Some(&parent) = found.get(next) {
        next += 1;
        for &(process, owner) in all {
            if owner == parent.pid && process.started >= parent.started && !found.contains(&process)
            {
                found.push(process);
            }
        }
    }
    found
}

pub fn group(root: u32) -> io::Result<Vec<Process>> {
    let found = descendants(&system::processes(root)?, root);
    if found.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(found)
}

/// None when the process has ended.
pub fn usage(process: Process) -> io::Result<Option<Usage>> {
    system::usage(process)
}

#[derive(Default)]
struct Observed {
    seen: BTreeMap<Process, (usize, Usage, Usage)>,
    vanished: BTreeSet<Process>,
}

fn sweep(measured: &Measured, start: Instant, observed: &mut Observed) -> io::Result<Sweep> {
    let members = measured.members()?;
    let at = start.elapsed();
    let mut total = None::<Usage>;
    let mut processes = 0;
    for process in members {
        let Some(value) = usage(process)? else {
            observed.vanished.insert(process);
            continue;
        };
        processes += 1;
        match &mut total {
            Some(total) => total.add(&value),
            None => total = Some(value),
        }
        let entry = observed.seen.entry(process).or_insert((0, value, value));
        entry.0 += 1;
        entry.2 = value;
    }
    Ok(Sweep {
        at,
        taken: start.elapsed() - at,
        processes,
        total: match (total, measured) {
            (Some(total), _) => total,
            // The application is not running before a cold start.
            (None, Measured::Programs(_)) => Usage::default(),
            (None, Measured::Tree(_)) => return Err(io::ErrorKind::NotFound.into()),
        },
    })
}

pub struct Sampler {
    stop: Sender<()>,
    thread: JoinHandle<io::Result<Trace>>,
}

impl Sampler {
    /// The first sweep finishes before this returns, so it precedes the measured operation.
    pub fn start(measured: Measured, interval: Duration) -> io::Result<Self> {
        if interval.is_zero() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let start = Instant::now();
        let mut observed = Observed::default();
        let mut sweeps = vec![sweep(&measured, start, &mut observed)?];
        let (stop, stopped) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("memory".into())
            .spawn(move || {
                let mut due = start + interval;
                loop {
                    let wait = due.saturating_duration_since(Instant::now());
                    let ended = match stopped.recv_timeout(wait) {
                        Err(RecvTimeoutError::Timeout) => false,
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => true,
                    };
                    sweeps.push(sweep(&measured, start, &mut observed)?);
                    if ended {
                        break;
                    }
                    due = (due + interval).max(Instant::now());
                }
                let gaps = sweeps.windows(2).map(|w| w[1].at - w[0].at);
                Ok(Trace {
                    largest_gap: gaps.max().unwrap_or_default(),
                    interval,
                    vanished: observed.vanished.len(),
                    brief: observed.seen.values().filter(|v| v.0 == 1).count(),
                    cpu_nanos: observed
                        .seen
                        .values()
                        .map(|(_, first, last)| last.cpu_nanos.saturating_sub(first.cpu_nanos))
                        .sum(),
                    page_ins: observed
                        .seen
                        .values()
                        .map(|(_, first, last)| last.page_ins.saturating_sub(first.page_ins))
                        .sum(),
                    sweeps,
                })
            })?;
        Ok(Self { stop, thread })
    }

    /// Takes one final sweep and returns the trace.
    pub fn finish(self) -> io::Result<Trace> {
        drop(self.stop);
        self.thread
            .join()
            .map_err(|_| io::Error::other("sampler panicked"))?
    }
}

/// Linux text formats, parsed on every platform so that their tests run everywhere.
#[cfg(any(target_os = "linux", test))]
mod proc_text {
    use super::Usage;

    /// Sizes from smaps_rollup. PSS excludes huge pages, so they are reported beside it.
    pub fn rollup(text: &str) -> Option<Usage> {
        let field = |name: &str| -> Option<u64> {
            let line = text
                .lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))?;
            let value = line.trim().strip_suffix("kB")?;
            value.trim().parse::<u64>().ok()?.checked_mul(1024)
        };
        let private = field("Private_Clean")? + field("Private_Dirty")?;
        Some(Usage {
            private,
            shared: field("Pss")?.checked_sub(private)?,
            resident: field("Rss")?,
            swap_share: Some(field("SwapPss")?),
            huge: Some(field("Private_Hugetlb")? + field("Shared_Hugetlb")?),
            ..Usage::default()
        })
    }

    #[derive(Debug, PartialEq, Eq)]
    pub struct Stat {
        pub parent: u32,
        pub major_faults: u64,
        pub cpu_ticks: u64,
        pub started: u64,
        pub zombie: bool,
    }

    /// The command name may itself contain spaces and parentheses.
    pub fn stat(text: &str) -> Option<Stat> {
        let fields: Vec<_> = text.rsplit_once(')')?.1.split_whitespace().collect();
        let number = |n: usize| fields.get(n - 3)?.parse::<u64>().ok();
        Some(Stat {
            parent: u32::try_from(number(4)?).ok()?,
            major_faults: number(12)?,
            cpu_ticks: number(14)? + number(15)?,
            started: number(22)?,
            zombie: matches!(*fields.first()?, "Z" | "X"),
        })
    }
}

#[cfg(test)]
#[path = "memory/tests.rs"]
mod tests;
