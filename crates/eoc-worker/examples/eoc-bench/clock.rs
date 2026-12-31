use std::time::Instant;

const READINGS: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockError {
    Backwards,
    /// The readings never advanced, so the clock cannot measure anything this short.
    Stalled,
}

/// Properties of the monotonic clock behind every elapsed time, in nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calibration {
    /// Smallest step ever observed between two readings.
    pub resolution: u64,
    /// Median and P95 cost of one reading.
    pub overhead: u64,
    pub overhead_tail: u64,
}

impl Calibration {
    /// An interval has one reading at each end and is rounded to the clock's step.
    pub fn error(self) -> u64 {
        self.resolution + self.overhead_tail
    }
}

fn analyze(readings: &[u64]) -> Result<Calibration, ClockError> {
    let mut resolution = None;
    for pair in readings.windows(2) {
        let step = pair[1].checked_sub(pair[0]).ok_or(ClockError::Backwards)?;
        if step > 0 {
            resolution = Some(resolution.map_or(step, |r: u64| r.min(step)));
        }
    }
    let resolution = resolution.ok_or(ClockError::Stalled)?;
    // A coarse clock hides the cost of single readings, so runs of 100 spread it out.
    let mut costs: Vec<_> = readings
        .as_chunks::<101>()
        .0
        .iter()
        .map(|run| (run[100] - run[0]).div_ceil(100))
        .collect();
    costs.sort_unstable();
    let pick = |percent: usize| {
        costs
            .get((costs.len() * percent).div_ceil(100).saturating_sub(1))
            .copied()
            .ok_or(ClockError::Stalled)
    };
    Ok(Calibration {
        resolution,
        overhead: pick(50)?,
        overhead_tail: pick(95)?,
    })
}

pub fn calibrate() -> Result<Calibration, ClockError> {
    let start = Instant::now();
    let mut readings = Vec::with_capacity(READINGS);
    for _ in 0..READINGS {
        readings.push(std::hint::black_box(Instant::now()));
    }
    let elapsed: Vec<_> = readings
        .into_iter()
        .map(|at| at.duration_since(start).as_nanos() as u64)
        .collect();
    analyze(&elapsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_costs_follow_from_the_readings() {
        // Three readings per 100 ns tick cost 33.3 ns each, so runs of 100 give 33 or 34.
        let coarse: Vec<_> = (0..1010).map(|n| n / 3 * 100).collect();
        let result = analyze(&coarse).unwrap();
        assert_eq!(
            result,
            Calibration {
                resolution: 100,
                overhead: 33,
                overhead_tail: 34,
            }
        );
        assert_eq!(result.error(), 134);
        let even: Vec<_> = (0..1010).map(|n| n * 25).collect();
        assert_eq!(
            analyze(&even),
            Ok(Calibration {
                resolution: 25,
                overhead: 25,
                overhead_tail: 25,
            })
        );
    }

    #[test]
    fn a_clock_that_stops_or_reverses_is_rejected() {
        assert_eq!(analyze(&[5; 500]), Err(ClockError::Stalled));
        assert_eq!(analyze(&[]), Err(ClockError::Stalled));
        assert_eq!(analyze(&[1, 2]), Err(ClockError::Stalled));
        let mut readings: Vec<_> = (0..500).collect();
        readings[250] = 3;
        assert_eq!(analyze(&readings), Err(ClockError::Backwards));
    }

    #[test]
    fn the_local_clock_calibrates() {
        let result = calibrate().unwrap();
        assert!(result.resolution > 0 && result.overhead <= result.overhead_tail);
    }
}
