//! One round of one side: fresh copies, one engine process, one measured trajectory, then the checks.
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::adapter::{Engine, Program, Reply};
use crate::clock::Calibration;
use crate::engine::numbered;
use crate::manifest::{Entry, Input};
use crate::memory::{Sampler, Trace};
use crate::operation::{Artifact, Keyed, Operation, State};
use crate::sampling::{Failure, Side};
use crate::verdict::Metric;

/// Time allowed for starting, preparing and checking. The scenario's own limit covers the operation.
const SERVICE: Duration = Duration::from_secs(600);

#[derive(Clone, Debug)]
pub struct Observation {
    /// Nanoseconds, bytes or completed items per second.
    pub values: Vec<f64>,
    /// Largest measurement error of any value, in the same unit.
    pub error: f64,
    pub artifacts: BTreeSet<Artifact>,
    pub path: Map<String, Value>,
    pub trace: Option<Trace>,
}

impl AsRef<[f64]> for Observation {
    fn as_ref(&self) -> &[f64] {
        &self.values
    }
}

fn same(expected: &Value, found: &Value, tolerance: f64) -> bool {
    match (expected, found) {
        (Value::Number(a), Value::Number(b)) => match (a.as_f64(), b.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() <= tolerance,
            _ => false,
        },
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y, tolerance))
        }
        _ => expected == found,
    }
}

/// The first expectation that is missing or different, by name only.
pub fn mismatch<'a>(
    expect: &'a Map<String, Value>,
    found: &Map<String, Value>,
    tolerance: f64,
) -> Option<&'a str> {
    expect
        .iter()
        .find(|(key, value)| {
            found
                .get(*key)
                .is_none_or(|other| !same(value, other, tolerance))
        })
        .map(|(key, _)| key.as_str())
}

fn instrument(error: &io::Error) -> Failure {
    Failure::Instrument(format!("{:?}", error.kind()))
}

/// A file still held by a dying process, or by a file server, can outlast the first attempts.
pub fn clear(folder: &Path) -> io::Result<()> {
    let mut result = fs::remove_dir_all(folder);
    for _ in 0..100 {
        if !folder.exists() {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(20));
        result = fs::remove_dir_all(folder);
    }
    result
}

pub struct Bench<'a> {
    pub programs: [&'a Program; 2],
    pub folder: &'a Path,
    pub fonts: &'a [PathBuf],
    pub clock: Calibration,
}

impl Bench<'_> {
    fn message(
        entry: &Entry,
        side: Side,
        files: &[PathBuf],
        output: &Path,
        fonts: &[PathBuf],
    ) -> Value {
        let mut settings = entry.settings.clone();
        if let Some(vary) = &entry.vary {
            let value = match side {
                Side::Candidate => &vary.candidate,
                Side::Baseline => &vary.baseline,
            };
            settings.insert(vary.key.clone(), value.clone());
        }
        let s = &entry.scenario;
        json!({
            "do": "prepare", "app": s.scope.app, "format": s.format, "operation": s.operation.key(),
            "state": s.state.key(), "pass": s.pass.key(), "inputs": files, "output": output,
            "fonts": fonts, "target": entry.target, "settings": settings,
        })
    }

    fn values(
        &self,
        entry: &Entry,
        elapsed: &[Duration],
        reply: &Reply,
        trace: Option<&Trace>,
    ) -> Result<(Vec<f64>, f64), Failure> {
        let error = self.clock.error() as f64;
        match entry.scenario.metric {
            Metric::Time if entry.scenario.operation == Operation::CancelCalculation => {
                // Cancellation starts inside the engine, which reads the same system clock.
                let latency = reply.path.get("elapsed_ns").and_then(Value::as_f64);
                let latency = latency.ok_or(Failure::WrongResult("elapsed_ns".into()))?;
                Ok((vec![latency], error))
            }
            Metric::Time => Ok((elapsed.iter().map(|d| d.as_nanos() as f64).collect(), error)),
            Metric::Throughput => {
                let done = reply.facts.get("completed").and_then(Value::as_f64);
                let done = done.ok_or(Failure::WrongResult("completed".into()))?;
                let nanos: f64 = elapsed.iter().map(|d| d.as_nanos() as f64).sum();
                let rate = done * 1e9 / nanos;
                Ok((vec![rate], rate * error / nanos))
            }
            Metric::Memory => {
                let trace = trace.filter(|t| t.sound());
                let found = trace.and_then(|t| t.peak().zip(t.peak_error()));
                let (peak, error) = found.ok_or(Failure::Instrument("sampling".into()))?;
                Ok((vec![peak.total.charged() as f64], error as f64))
            }
        }
    }

    fn measure(
        &self,
        entry: &Entry,
        input: &Input,
        side: Side,
        folder: &Path,
    ) -> Result<Observation, Failure> {
        let mut files = Vec::new();
        for (index, path) in input.paths.iter().enumerate() {
            let extension = path.extension().unwrap_or_default();
            let copy = folder.join(format!("in{index}")).with_extension(extension);
            fs::copy(path, &copy).map_err(|e| instrument(&e))?;
            files.push(copy);
        }
        let output = folder.join("out");
        let program = self.programs[usize::from(side == Side::Baseline)];
        let message = Self::message(entry, side, &files, &output, self.fonts);
        let run = json!({"do": "run"});
        let scenario = &entry.scenario;

        // The driver itself belongs to the measured group.
        let sampler = (scenario.metric == Metric::Memory)
            .then(|| Sampler::start(std::process::id(), entry.interval))
            .transpose()
            .map_err(|e| instrument(&e))?;
        let begun = Instant::now();
        let mut engine = Engine::spawn(program, folder).map_err(|e| instrument(&e))?;
        let cold = scenario.state == State::ProcessCold;
        if !cold {
            engine.request(&json!({"do": "ping"}), SERVICE, "start")?;
            // An idle engine has already served a document, a prelaunched one has not.
            if scenario.state == State::Hot {
                let warm = json!({"do": "warm", "format": scenario.format});
                engine.request(&warm, SERVICE, "start")?;
            }
        }
        let limit = if cold { entry.timeout } else { SERVICE };
        engine.request(&message, limit, "prepare")?;

        let mut elapsed = Vec::new();
        let mut artifacts = BTreeSet::new();
        let mut last = Reply::default();
        for _ in 0..scenario.events {
            let left = if cold {
                entry.timeout.saturating_sub(begun.elapsed())
            } else {
                entry.timeout
            };
            let (reply, sent, done) = engine.request(&run, left, "operation")?;
            let from = if cold { begun } else { sent };
            elapsed.push(done.duration_since(from));
            artifacts.extend(reply.artifact);
            last = reply;
        }
        let trace = match sampler {
            Some(sampler) => {
                thread::sleep(entry.settle);
                Some(sampler.finish().map_err(|e| instrument(&e))?)
            }
            None => None,
        };
        let (values, error) = self.values(entry, &elapsed, &last, trace.as_ref())?;

        let batch = scenario.operation == Operation::BatchSave;
        let complete = !artifacts.contains(&Artifact::File)
            || (0..if batch { files.len() } else { 1 }).all(|i| {
                let path = if batch {
                    numbered(&output, i)
                } else {
                    output.clone()
                };
                fs::metadata(path).is_ok_and(|m| m.len() > 0)
            });
        if !complete {
            return Err(Failure::WrongResult("output".into()));
        }
        let (checked, _, _) = engine.request(&json!({"do": "check"}), SERVICE, "check")?;
        let mut facts = last.facts;
        facts.extend(checked.facts);
        if let Some(key) = mismatch(&input.expect, &facts, entry.tolerance) {
            return Err(Failure::WrongResult(key.into()));
        }
        Ok(Observation {
            values,
            error,
            artifacts,
            path: last.path,
            trace,
        })
    }

    pub fn round(&self, entry: &Entry, input: &Input, side: Side) -> Result<Observation, Failure> {
        let folder = self.folder.join("round");
        fs::create_dir(&folder).map_err(|e| instrument(&e))?;
        let result = self.measure(entry, input, side, &folder);
        match clear(&folder) {
            Ok(()) => result,
            Err(error) => result.and(Err(instrument(&error))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expectations_compare_numbers_within_the_tolerance_only() {
        let map = |v: Value| v.as_object().unwrap().clone();
        let expect = map(json!({"pages": 3, "values": [1.0, "a", null]}));
        let found = map(json!({"pages": 3, "values": [1.4, "a", null], "other": 1}));
        assert_eq!(mismatch(&expect, &found, 0.5), None);
        assert_eq!(mismatch(&expect, &found, 0.1), Some("values"));
        let short = map(json!({"pages": 3, "values": [1.0, "a"]}));
        assert_eq!(mismatch(&expect, &short, 1.), Some("values"));
        let missing = map(json!({"values": [1.0, "a", null]}));
        assert_eq!(mismatch(&expect, &missing, 1.), Some("pages"));
        assert!(!same(&json!(1), &json!("1"), 1.));
    }
}
