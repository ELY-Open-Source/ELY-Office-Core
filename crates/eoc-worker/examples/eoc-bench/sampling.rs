use std::collections::BTreeMap;
use std::io;
use std::time::Instant;

use crate::random::Random;
use crate::stats::{FileSample, Pair};

pub const MAX_RERUNS: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Candidate,
    Baseline,
}

impl Side {
    pub fn key(self) -> &'static str {
        match self {
            Self::Candidate => "candidate",
            Self::Baseline => "baseline",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The measuring equipment or script is proven at fault, which voids the whole pair.
    Instrument(String),
    Timeout(&'static str),
    Crashed(Option<i32>),
    Refused(String),
    WrongResult(String),
    Unknown(String),
    /// The task had finished before its cancellation, so the pair holds no sample.
    Raced,
}

impl Failure {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Instrument(_) => "instrument",
            Self::Timeout(_) => "timeout",
            Self::Crashed(_) => "crashed",
            Self::Refused(_) => "refused",
            Self::WrongResult(_) => "wrong_result",
            Self::Unknown(_) => "unknown",
            Self::Raced => "raced",
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::Instrument(text)
            | Self::Refused(text)
            | Self::WrongResult(text)
            | Self::Unknown(text) => text.clone(),
            Self::Timeout(phase) => (*phase).into(),
            Self::Raced => String::new(),
            Self::Crashed(code) => code.map_or_else(String::new, |c| c.to_string()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub file: usize,
    pub round: usize,
    pub first: Side,
}

#[derive(Clone, Debug)]
pub struct Design {
    pub seed: u64,
    /// Family and file names in manifest order.
    pub files: Vec<(String, String)>,
    pub pairs_per_file: usize,
}

impl Design {
    /// Files and rounds interleave at random. Each side goes first in half of a file's pairs.
    pub fn order(&self) -> Vec<Slot> {
        let mut random = Random::stream(self.seed, &[2]);
        let mut slots = Vec::new();
        for file in 0..self.files.len() {
            let odd = random.below(2);
            let mut sides: Vec<_> = (0..self.pairs_per_file)
                .map(|n| {
                    if (n + odd).is_multiple_of(2) {
                        Side::Candidate
                    } else {
                        Side::Baseline
                    }
                })
                .collect();
            random.shuffle(&mut sides);
            slots.extend(sides.into_iter().enumerate().map(|(round, first)| Slot {
                file,
                round,
                first,
            }));
        }
        random.shuffle(&mut slots);
        slots
    }
}

pub struct Attempt<'a, T> {
    pub slot: &'a Slot,
    pub attempt: u32,
    pub side: Side,
    pub result: &'a Result<T, Failure>,
}

/// Failures by reason stay in the original counts whatever a rerun returns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Collected {
    pub files: Vec<FileSample>,
    pub original_pairs: usize,
    pub original_valid: usize,
    pub candidate_failures: usize,
    pub baseline_failures: BTreeMap<&'static str, usize>,
    pub voided: usize,
    /// Pairs the deadline prevented. They count as original pairs without a result.
    pub skipped: usize,
    /// Candidate rounds from original pairs only, for absolute budgets.
    pub candidate_rounds: Vec<Vec<Vec<f64>>>,
}

/// Runs a frozen design to its end. No result can extend, shorten or repeat it.
pub fn collect<T: AsRef<[f64]>>(
    design: &Design,
    deadline: Option<Instant>,
    mut run: impl FnMut(&Slot, Side, u32) -> Result<T, Failure>,
    mut record: impl FnMut(Attempt<'_, T>) -> io::Result<()>,
) -> io::Result<Collected> {
    let mut result = Collected {
        files: design
            .files
            .iter()
            .map(|(family, file)| FileSample {
                family: family.clone(),
                file: file.clone(),
                pairs: Vec::new(),
            })
            .collect(),
        candidate_rounds: vec![Vec::new(); design.files.len()],
        ..Collected::default()
    };
    for slot in design.order() {
        result.original_pairs += 1;
        if deadline.is_some_and(|end| Instant::now() >= end) {
            result.skipped += 1;
            continue;
        }
        let mut original = true;
        for attempt in 0..=MAX_RERUNS {
            let sides = match slot.first {
                Side::Candidate => [Side::Candidate, Side::Baseline],
                Side::Baseline => [Side::Baseline, Side::Candidate],
            };
            // Both sides always run, so a rerun can never favour one of them.
            let mut candidate = None;
            let mut baseline = None;
            for side in sides {
                let outcome = run(&slot, side, attempt);
                record(Attempt {
                    slot: &slot,
                    attempt,
                    side,
                    result: &outcome,
                })?;
                match side {
                    Side::Candidate => candidate = Some(outcome),
                    Side::Baseline => baseline = Some(outcome),
                }
            }
            let (Some(a), Some(b)) = (candidate, baseline) else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            if [&a, &b]
                .into_iter()
                .any(|r| matches!(r, Err(Failure::Instrument(_) | Failure::Raced)))
            {
                result.voided += 1;
                continue;
            }
            if original && let Ok(value) = &a {
                result.candidate_rounds[slot.file].push(value.as_ref().to_vec());
            }
            if original && let Err(failure) = &b {
                *result.baseline_failures.entry(failure.key()).or_default() += 1;
            }
            match (a, b) {
                (Ok(a), Ok(b)) => {
                    result.original_valid += usize::from(original);
                    result.files[slot.file].pairs.push(Pair {
                        a: a.as_ref().to_vec(),
                        b: b.as_ref().to_vec(),
                    });
                    break;
                }
                (Err(_), _) => {
                    result.candidate_failures += 1;
                    break;
                }
                (Ok(_), Err(_)) => original = false,
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn design(files: usize, pairs: usize) -> Design {
        Design {
            seed: 9,
            files: (0..files).map(|n| (n.to_string(), n.to_string())).collect(),
            pairs_per_file: pairs,
        }
    }

    type Log = Vec<(Slot, Side, u32, bool)>;

    fn simulate(
        design: &Design,
        mut run: impl FnMut(&Slot, Side, u32) -> Result<Vec<f64>, Failure>,
    ) -> (Collected, Log) {
        let mut log = Vec::new();
        let result = collect(design, None, &mut run, |a| {
            log.push((a.slot.clone(), a.side, a.attempt, a.result.is_ok()));
            Ok(())
        })
        .unwrap();
        (result, log)
    }

    #[test]
    fn the_order_is_fixed_by_the_seed_balanced_and_interleaved() {
        let base = design(10, 10);
        let order = base.order();
        assert_eq!(order, base.order());
        assert_ne!(
            order,
            Design {
                seed: 10,
                ..base.clone()
            }
            .order()
        );
        for file in 0..10 {
            let mine: Vec<_> = order.iter().filter(|s| s.file == file).collect();
            assert_eq!(mine.len(), 10);
            let first = mine.iter().filter(|s| s.first == Side::Candidate).count();
            assert_eq!(first, 5);
        }
        let switches = order.windows(2).filter(|w| w[0].file != w[1].file).count();
        assert!(switches > 70, "{switches}");
        let odd = design(1, 31).order();
        let first = odd.iter().filter(|s| s.first == Side::Candidate).count();
        assert!(first == 15 || first == 16);
    }

    #[test]
    fn slow_rounds_are_kept_and_both_sides_run_adjacent() {
        let (result, log) = simulate(&design(2, 3), |slot, side, _| {
            let slow = slot.round == 1 && side == Side::Baseline;
            Ok(vec![if slow { 1e9 } else { 1. }])
        });
        assert_eq!((result.original_pairs, result.original_valid), (6, 6));
        let slow = result.files.iter().flat_map(|f| &f.pairs);
        assert_eq!(slow.filter(|p| p.b == [1e9]).count(), 2);
        assert_eq!(log.len(), 12);
        for pair in log.as_chunks::<2>().0 {
            assert_eq!(pair[0].0, pair[1].0);
            assert_eq!(pair[0].1, pair[0].0.first);
            assert_ne!(pair[0].1, pair[1].1);
        }
    }

    #[test]
    fn a_failed_baseline_gets_the_first_valid_rerun_without_changing_the_failure_rate() {
        let (result, log) = simulate(&design(1, 10), |slot, side, attempt| {
            if slot.round == 4 && side == Side::Baseline && attempt < 2 {
                return Err(Failure::Timeout("operation"));
            }
            Ok(vec![f64::from(attempt) + 1.])
        });
        assert_eq!((result.original_pairs, result.original_valid), (10, 9));
        assert_eq!(result.candidate_failures, 0);
        assert_eq!(result.baseline_failures, [("timeout", 1)].into());
        assert_eq!(result.files[0].pairs.len(), 10);
        let rerun = &result.files[0].pairs;
        assert_eq!(
            rerun.iter().filter(|p| p.a == [3.] && p.b == [3.]).count(),
            1
        );
        assert_eq!(log.iter().filter(|l| l.2 > 0).count(), 4);
        // Budgets still see the candidate's original round.
        assert_eq!(result.candidate_rounds[0], vec![vec![1.]; 10]);
    }

    #[test]
    fn reruns_stop_after_three() {
        let (result, log) = simulate(&design(1, 1), |_, side, _| match side {
            Side::Candidate => Ok(vec![1.]),
            Side::Baseline => Err(Failure::Unknown(String::new())),
        });
        assert_eq!(log.len(), 8);
        assert_eq!((result.original_pairs, result.original_valid), (1, 0));
        assert!(result.files[0].pairs.is_empty());
    }

    #[test]
    fn a_candidate_failure_is_final() {
        let (result, log) = simulate(&design(1, 2), |slot, side, _| {
            if slot.round == 0 && side == Side::Candidate {
                Err(Failure::Crashed(Some(3)))
            } else {
                Ok(vec![1.])
            }
        });
        assert_eq!(result.candidate_failures, 1);
        assert_eq!(result.original_valid, 1);
        assert_eq!(log.len(), 4);
    }

    #[test]
    fn a_proven_instrument_fault_voids_and_repeats_the_pair() {
        let (result, log) = simulate(&design(1, 1), |_, side, attempt| {
            if attempt == 0 && side == Side::Candidate {
                Err(Failure::Instrument("clock".into()))
            } else {
                Ok(vec![1.])
            }
        });
        assert_eq!((result.voided, result.candidate_failures), (1, 0));
        assert_eq!((result.original_pairs, result.original_valid), (1, 1));
        assert_eq!(log.len(), 4);
        let (broken, log) = simulate(&design(1, 1), |_, _, _| {
            Err(Failure::Instrument("clock".into()))
        });
        assert_eq!((broken.voided, broken.original_valid), (4, 0));
        assert_eq!(log.len(), 8);
    }

    #[test]
    fn the_deadline_leaves_missing_pairs_visible() {
        let result = collect(
            &design(2, 5),
            Some(Instant::now() - Duration::from_millis(1)),
            |_, _, _| Ok(vec![1.]),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!((result.original_pairs, result.skipped), (10, 10));
        assert_eq!(result.original_valid, 0);
    }

    #[test]
    fn a_record_that_cannot_be_kept_stops_the_run() {
        let error = collect(
            &design(1, 1),
            None,
            |_, _, _| Ok(vec![1.]),
            |_| Err(io::ErrorKind::StorageFull.into()),
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::StorageFull);
    }
}
