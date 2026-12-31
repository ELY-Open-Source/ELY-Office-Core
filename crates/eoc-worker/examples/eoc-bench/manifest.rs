use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Map, Value};

use crate::operation::{Keyed, Operation, Pass, parse};
use crate::verdict::{Metric, Rule, Scenario, Scope};

/// The path of the missing or malformed field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldError(pub String);

type Result<T> = std::result::Result<T, FieldError>;

/// Where a run takes place. The manifest itself does not depend on it.
#[derive(Clone, Debug)]
pub struct Site {
    pub baseline: String,
    pub platform: String,
    pub machine: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub family: String,
    pub name: String,
    /// No path for a new document, several for a multiple document load.
    pub paths: Vec<PathBuf>,
    pub sha256: Vec<String>,
    pub expect: Map<String, Value>,
}

/// One setting that differs between the two sides of the same build.
#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub key: String,
    pub candidate: Value,
    pub baseline: Value,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub scenario: Scenario,
    pub inputs: Vec<Input>,
    pub target: Value,
    pub settings: Map<String, Value>,
    pub vary: Option<Variable>,
    /// Largest accepted difference of any expected number.
    pub tolerance: f64,
    pub timeout: Duration,
    pub interval: Duration,
    pub settle: Duration,
    /// Absolute P95 limit in milliseconds or bytes.
    pub budget: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Manifest {
    pub seed: u64,
    pub entries: Vec<Entry>,
    /// Desktop scenarios need the external recorder and are not run here.
    pub desktop: usize,
}

struct Fields<'a> {
    value: &'a Value,
    path: String,
}

impl<'a> Fields<'a> {
    fn error(&self, key: &str) -> FieldError {
        FieldError(format!("{}.{key}", self.path))
    }

    fn get(&self, key: &str) -> Option<&'a Value> {
        self.value.get(key).filter(|v| !v.is_null())
    }

    fn text(&self, key: &str) -> Result<&'a str> {
        self.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| self.error(key))
    }

    fn named<T: Keyed>(&self, key: &str) -> Result<T> {
        parse(self.text(key)?).ok_or_else(|| self.error(key))
    }

    fn optional<T>(&self, key: &str, read: fn(&'a Value) -> Option<T>) -> Result<Option<T>> {
        self.get(key)
            .map(|v| read(v).ok_or_else(|| self.error(key)))
            .transpose()
    }

    fn list(&self, key: &str) -> Result<&'a [Value]> {
        Ok(self
            .get(key)
            .and_then(Value::as_array)
            .ok_or_else(|| self.error(key))?)
    }

    fn millis(&self, key: &str) -> Result<Option<Duration>> {
        Ok(self
            .optional(key, Value::as_u64)?
            .map(Duration::from_millis))
    }

    fn object(&self, key: &str) -> Result<Map<String, Value>> {
        Ok(self
            .optional(key, Value::as_object)?
            .cloned()
            .unwrap_or_default())
    }
}

fn input(value: &Value, path: String, shared: &Map<String, Value>) -> Result<Input> {
    let f = Fields { value, path };
    let strings = |key: &str| -> Result<Vec<String>> {
        match f.get(key) {
            None => Ok(Vec::new()),
            Some(Value::String(one)) => Ok(vec![one.clone()]),
            Some(Value::Array(many)) => many
                .iter()
                .map(|v| v.as_str().map(str::to_owned).ok_or_else(|| f.error(key)))
                .collect(),
            Some(_) => Err(f.error(key)),
        }
    };
    let paths = strings("path")?;
    let sha256 = strings("sha256")?;
    let digest = |s: &String| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    if sha256.len() != paths.len() || !sha256.iter().all(digest) {
        return Err(f.error("sha256"));
    }
    let mut expect = shared.clone();
    expect.extend(f.object("expect")?);
    // A round whose result is not checked cannot count as completed work.
    if expect.is_empty() {
        return Err(f.error("expect"));
    }
    Ok(Input {
        family: f.text("family")?.into(),
        name: f.text("name")?.into(),
        paths: paths.into_iter().map(PathBuf::from).collect(),
        sha256,
        expect,
    })
}

fn entry(value: &Value, index: usize, site: &Site) -> Result<Entry> {
    let f = Fields {
        value,
        path: format!("scenarios[{index}]"),
    };
    let expect = f.object("expect")?;
    let inputs = f
        .list("inputs")?
        .iter()
        .enumerate()
        .map(|(i, v)| input(v, format!("{}.inputs[{i}]", f.path), &expect))
        .collect::<Result<Vec<_>>>()?;
    if inputs.is_empty() {
        return Err(f.error("inputs"));
    }
    let operation: Operation = f.named("operation")?;
    let opens = operation != Operation::New;
    if inputs.iter().any(|i| i.paths.is_empty() == opens) {
        return Err(f.error("inputs"));
    }
    let state = f.named("state")?;
    let pass = f.named("pass")?;
    if !operation.accepts(state) || operation.opens() && pass != Pass::First {
        return Err(f.error("state"));
    }
    let events = f.optional("events", Value::as_u64)?.unwrap_or(1) as usize;
    if events == 0 || events > 1 && operation != Operation::Type {
        return Err(f.error("events"));
    }
    let settings = f.object("settings")?;
    let vary = f
        .get("vary")
        .map(|value| {
            let v = Fields {
                value,
                path: format!("{}.vary", f.path),
            };
            let key = v.text("key")?.to_owned();
            let side = |name: &str| value.get(name).cloned().ok_or_else(|| v.error(name));
            let (candidate, baseline) = (side("candidate")?, side("baseline")?);
            if candidate == baseline || settings.contains_key(&key) {
                return Err(v.error("key"));
            }
            Ok(Variable {
                key,
                candidate,
                baseline,
            })
        })
        .transpose()?;
    let metric: Metric = f.named("metric")?;
    let scenario = Scenario {
        id: f.text("id")?.into(),
        scope: Scope {
            baseline: if vary.is_some() {
                "same_build".into()
            } else {
                site.baseline.clone()
            },
            layer: f.text("layer")?.into(),
            app: f.text("app")?.into(),
            platform: site.platform.clone(),
            machine: site.machine.clone(),
        },
        format: f.text("format")?.into(),
        load: f.text("load")?.into(),
        operation,
        state,
        pass,
        metric,
        rule: f
            .optional("rule", |v| parse::<Rule>(v.as_str()?))?
            .unwrap_or(Rule::General),
        first_screen: f.optional("first_screen", Value::as_bool)?.unwrap_or(false),
        files: inputs.len(),
        events,
        not_applicable: f
            .optional("not_applicable", Value::as_str)?
            .map(str::to_owned),
    };
    let tolerance = f.optional("tolerance", Value::as_f64)?.unwrap_or(0.);
    if !tolerance.is_finite() || tolerance < 0. {
        return Err(f.error("tolerance"));
    }
    let timeout = f
        .millis("timeout_ms")?
        .ok_or_else(|| f.error("timeout_ms"))?;
    let interval = f.millis("interval_ms")?;
    if metric == Metric::Memory && interval.is_none_or(|i| i.is_zero()) {
        return Err(f.error("interval_ms"));
    }
    let settle = if operation.settles() { 30 } else { 0 };
    Ok(Entry {
        settle: f
            .millis("settle_ms")?
            .unwrap_or(Duration::from_secs(settle)),
        interval: interval.unwrap_or_default(),
        target: f.get("target").cloned().unwrap_or(Value::Null),
        budget: f.optional("budget", Value::as_f64)?,
        scenario,
        inputs,
        settings,
        vary,
        tolerance,
        timeout,
    })
}

pub fn read(value: &Value, site: &Site) -> Result<Manifest> {
    let f = Fields {
        value,
        path: "manifest".into(),
    };
    let mut entries = Vec::new();
    let mut desktop = 0;
    for (index, item) in f.list("scenarios")?.iter().enumerate() {
        match item.get("layer").and_then(Value::as_str) {
            Some("kernel") => entries.push(entry(item, index, site)?),
            Some("desktop") => desktop += 1,
            _ => return Err(FieldError(format!("scenarios[{index}].layer"))),
        }
    }
    Ok(Manifest {
        seed: f
            .optional("seed", Value::as_u64)?
            .ok_or_else(|| f.error("seed"))?,
        entries,
        desktop,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::State;
    use serde_json::json;

    fn site() -> Site {
        Site {
            baseline: "B".into(),
            platform: "linux-x86_64".into(),
            machine: "1".into(),
        }
    }

    fn sample() -> Value {
        json!({"seed": 4, "scenarios": [{
            "id": "1", "layer": "kernel", "app": "table", "format": "xlsx", "load": "T1",
            "operation": "calculate_edit", "state": "prepared", "pass": "first", "metric": "time",
            "timeout_ms": 500, "expect": {"values": [2]},
            "inputs": [{"name": "1", "family": "1", "path": "1.xlsx", "sha256": "0".repeat(64)}],
        }, {"layer": "desktop"}]})
    }

    fn changed(change: impl Fn(&mut Value)) -> Result<Manifest> {
        let mut value = sample();
        change(&mut value["scenarios"][0]);
        read(&value, &site())
    }

    #[test]
    fn reads_scenarios_and_counts_the_desktop_ones() {
        let manifest = read(&sample(), &site()).unwrap();
        assert_eq!((manifest.seed, manifest.desktop), (4, 1));
        let [entry] = manifest.entries.as_slice() else {
            panic!()
        };
        assert_eq!(entry.scenario.operation, Operation::CalculateEdit);
        assert_eq!(entry.scenario.state, State::Prepared);
        assert_eq!(entry.scenario.files, 1);
        assert_eq!(entry.inputs[0].expect["values"], json!([2]));
        assert_eq!(entry.timeout, Duration::from_millis(500));
        assert_eq!(entry.settle, Duration::ZERO);
    }

    #[test]
    fn rejects_incomplete_or_contradictory_scenarios() {
        type Change = fn(&mut Value);
        let cases: [(&str, Change); 10] = [
            ("timeout_ms", |s| s["timeout_ms"] = Value::Null),
            ("operation", |s| s["operation"] = json!("1")),
            ("state", |s| s["state"] = json!("hot")),
            ("events", |s| s["events"] = json!(1000)),
            ("interval_ms", |s| s["metric"] = json!("memory")),
            ("inputs", |s| s["inputs"] = json!([])),
            ("inputs[0].expect", |s| s["expect"] = json!({})),
            ("inputs[0].sha256", |s| {
                s["inputs"][0]["sha256"] = json!("1")
            }),
            ("rule", |s| s["rule"] = json!("1")),
            ("tolerance", |s| s["tolerance"] = json!(-1)),
        ];
        for (path, change) in cases {
            let error = changed(change).unwrap_err();
            assert_eq!(error.0, format!("scenarios[0].{path}"));
        }
    }

    #[test]
    fn a_variable_must_differ_and_be_the_only_change() {
        let vary = json!({"key": "parallelism", "candidate": null, "baseline": 1});
        let entry = changed(|s| s["vary"] = vary.clone())
            .unwrap()
            .entries
            .remove(0);
        assert_eq!(entry.scenario.scope.baseline, "same_build");
        assert_eq!(entry.vary.unwrap().baseline, json!(1));
        assert!(
            changed(|s| s["vary"] = json!({"key": "1", "candidate": 1, "baseline": 1})).is_err()
        );
        assert!(changed(|s| s["vary"] = json!({"key": "1", "candidate": 1})).is_err());
        let fixed = changed(|s| {
            s["vary"] = vary.clone();
            s["settings"] = json!({"parallelism": 2});
        });
        assert!(fixed.is_err());
    }
}
