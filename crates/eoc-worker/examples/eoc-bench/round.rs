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
use crate::memory::{Measured, Sampler, Trace};
use crate::operation::{Artifact, Keyed, Operation, State};
use crate::sampling::{Failure, Side};
use crate::verdict::Metric;

/// Time allowed for starting, preparing and checking. The scenario's own limit covers the operation.
pub const SERVICE: Duration = Duration::from_secs(600);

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

/// Numbers are safe to record. Text may be document content, so only its size is.
fn brief(value: &Value) -> String {
    match value {
        Value::String(text) => format!("text({})", text.len()),
        Value::Array(list) => format!("list({})", list.len()),
        Value::Object(_) => "object".into(),
        plain => plain.to_string(),
    }
}

fn difference(expected: &Value, found: &Value, tolerance: f64) -> Option<String> {
    if same(expected, found, tolerance) {
        return None;
    }
    if let (Value::Array(a), Value::Array(b)) = (expected, found)
        && a.len() == b.len()
    {
        let mut items = a.iter().zip(b).enumerate();
        return items
            .find_map(|(i, (x, y))| Some(format!("[{i}]{}", difference(x, y, tolerance)?)));
    }
    Some(format!(
        " expected={} found={}",
        brief(expected),
        brief(found)
    ))
}

/// The first expectation that is missing or different.
pub fn mismatch(
    expect: &Map<String, Value>,
    found: &Map<String, Value>,
    tolerance: f64,
) -> Option<String> {
    expect.iter().find_map(|(key, value)| match found.get(key) {
        Some(other) => Some(format!("{key}{}", difference(value, other, tolerance)?)),
        None => Some(format!("{key} missing")),
    })
}

/// The interval that a program measured around its calls into another application.
fn own_interval(reply: &Reply) -> Result<Duration, Failure> {
    let nanos = reply.path.get("elapsed_ns").and_then(Value::as_u64);
    nanos
        .filter(|&n| n > 0)
        .map(Duration::from_nanos)
        .ok_or(Failure::Instrument("elapsed_ns".into()))
}

fn instrument(error: &io::Error) -> Failure {
    Failure::Instrument(format!("{:?}", error.kind()))
}

/// The engine runs inside this folder, so a relative record must not lead to relative input paths.
pub fn workspace(record: &Path) -> io::Result<PathBuf> {
    std::path::absolute(record.with_extension("work"))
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
        input: &Input,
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
            "fonts": fonts, "target": input.target, "settings": settings,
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
        let message = Self::message(entry, input, side, &files, &output, self.fonts);
        let run = json!({"do": "run"});
        let scenario = &entry.scenario;

        // The driver itself belongs to the measured group.
        let sampler = (scenario.metric == Metric::Memory)
            .then(|| {
                let measured = if program.processes.is_empty() {
                    Measured::Tree(std::process::id())
                } else {
                    Measured::Programs(program.processes.clone())
                };
                Sampler::start(measured, entry.interval)
            })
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
            elapsed.push(if program.processes.is_empty() {
                done.duration_since(from)
            } else {
                own_interval(&reply)?
            });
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
        let mut expect = input.expect.clone();
        expect.retain(|key, _| !program.unreported.contains(key));
        if let Some(key) = mismatch(&expect, &facts, entry.tolerance) {
            return Err(Failure::WrongResult(key));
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
    fn an_application_must_report_its_interval() {
        let reply = |path: Value| Reply {
            path: path.as_object().unwrap().clone(),
            ..Reply::default()
        };
        let found = own_interval(&reply(json!({"elapsed_ns": 1500})));
        assert_eq!(found.unwrap(), Duration::from_nanos(1500));
        for path in [
            json!({}),
            json!({"elapsed_ns": 0}),
            json!({"elapsed_ns": "1"}),
        ] {
            assert!(own_interval(&reply(path)).is_err());
        }
    }

    #[test]
    fn a_relative_record_still_gives_the_engine_absolute_paths() {
        let folder = workspace(Path::new("a/record.jsonl")).unwrap();
        assert!(folder.is_absolute() && folder.ends_with("a/record.work"));
    }

    #[test]
    fn expectations_compare_numbers_within_the_tolerance_only() {
        let map = |v: Value| v.as_object().unwrap().clone();
        let expect = map(json!({"pages": 3, "values": [1.0, "a", null]}));
        let found = map(json!({"pages": 3, "values": [1.4, "a", null], "other": 1}));
        assert_eq!(mismatch(&expect, &found, 0.5), None);
        let differs = |found, tolerance| mismatch(&expect, found, tolerance).unwrap();
        assert_eq!(differs(&found, 0.1), "values[0] expected=1.0 found=1.4");
        let short = map(json!({"pages": 3, "values": [1.0, "a"]}));
        assert_eq!(differs(&short, 1.), "values expected=list(3) found=list(2)");
        let missing = map(json!({"values": [1.0, "a", null]}));
        assert_eq!(differs(&missing, 1.), "pages missing");
        let text = map(json!({"pages": 3, "values": [1.0, "private", null]}));
        assert_eq!(
            differs(&text, 1.),
            "values[1] expected=text(1) found=text(7)"
        );
        assert!(!same(&json!(1), &json!("1"), 1.));
    }
}
