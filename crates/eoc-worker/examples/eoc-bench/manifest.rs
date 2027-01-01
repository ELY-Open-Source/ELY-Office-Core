use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Map, Value};

use crate::engine;
use crate::operation::{Endpoint, Keyed, Operation, Pass, State, parse};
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
    /// Positions differ between files, so these keys override those of the scenario.
    pub target: Map<String, Value>,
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
    /// The task scenario whose operator this one measures alone.
    pub accelerates: Option<String>,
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

impl Entry {
    /// Why this driver cannot run the scenario at all.
    pub fn obstacle(&self) -> Option<String> {
        let s = &self.scenario;
        if matches!(s.state, State::AfterInstall | State::AfterRestart) {
            return Some("operator_reset".into());
        }
        let Some(app) = engine::format(&s.format).map(|f| f.app()) else {
            return Some("format".into());
        };
        if !s.operation.runs_in(app) {
            return Some("operation".into());
        }
        let varied = self.vary.iter();
        self.settings
            .iter()
            .chain(varied.clone().map(|v| (&v.key, &v.candidate)))
            .chain(varied.map(|v| (&v.key, &v.baseline)))
            .find(|(key, value)| !engine::accepts(app, key, value))
            .map(|(key, _)| format!("setting:{key}"))
    }
}

#[derive(Clone, Debug)]
pub struct Manifest {
    pub seed: u64,
    pub entries: Vec<Entry>,
    /// Desktop scenarios need the external recorder and are not run here.
    pub desktop: Vec<(String, Endpoint)>,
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

fn input(
    value: &Value,
    path: String,
    target: &Map<String, Value>,
    expect: &Map<String, Value>,
) -> Result<Input> {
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
    let merge = |shared: &Map<String, Value>, key: &str| -> Result<_> {
        let mut all = shared.clone();
        all.extend(f.object(key)?);
        Ok(all)
    };
    let expect = merge(expect, "expect")?;
    // A round whose result is not checked cannot count as completed work.
    if expect.is_empty() {
        return Err(f.error("expect"));
    }
    Ok(Input {
        family: f.text("family")?.into(),
        name: f.text("name")?.into(),
        paths: paths.into_iter().map(PathBuf::from).collect(),
        sha256,
        target: merge(target, "target")?,
        expect,
    })
}

fn entry(value: &Value, index: usize, site: &Site) -> Result<Entry> {
    let f = Fields {
        value,
        path: format!("scenarios[{index}]"),
    };
    let expect = f.object("expect")?;
    let target = f.object("target")?;
    let inputs = f
        .list("inputs")?
        .iter()
        .enumerate()
        .map(|(i, v)| input(v, format!("{}.inputs[{i}]", f.path), &target, &expect))
        .collect::<Result<Vec<_>>>()?;
    if inputs.is_empty() {
        return Err(f.error("inputs"));
    }
    let operation: Operation = f.named("operation")?;
    if f.get("endpoint").is_some() && f.named::<Endpoint>("endpoint")? != operation.endpoint() {
        return Err(f.error("endpoint"));
    }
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
    if operation == Operation::ScanText && vary.is_none() {
        return Err(f.error("vary"));
    }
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
        accelerates: target
            .get("accelerates")
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| f.error("target"))
            })
            .transpose()?,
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
    let mut desktop = Vec::new();
    for (index, item) in f.list("scenarios")?.iter().enumerate() {
        match item.get("layer").and_then(Value::as_str) {
            Some("kernel") => entries.push(entry(item, index, site)?),
            Some("desktop") => {
                let f = Fields {
                    value: item,
                    path: format!("scenarios[{index}]"),
                };
                desktop.push((f.text("id")?.into(), f.named("endpoint")?));
            }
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
        }, {"layer": "desktop", "id": "2", "endpoint": "media"}]})
    }

    fn changed(change: impl Fn(&mut Value)) -> Result<Manifest> {
        let mut value = sample();
        change(&mut value["scenarios"][0]);
        read(&value, &site())
    }

    #[test]
    fn reads_scenarios_and_counts_the_desktop_ones() {
        let manifest = read(&sample(), &site()).unwrap();
        assert_eq!(manifest.seed, 4);
        assert_eq!(manifest.desktop, [("2".to_owned(), Endpoint::Media)]);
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
        let cases: [(&str, Change); 13] = [
            ("endpoint", |s| s["endpoint"] = json!("save")),
            ("vary", |s| s["operation"] = json!("scan_text")),
            ("inputs[0].target", |s| s["inputs"][0]["target"] = json!(1)),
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

    #[test]
    fn input_targets_and_expectations_extend_those_of_the_scenario() {
        let entry = changed(|s| {
            s["target"] = json!({"cell": 1, "read": 2, "accelerates": "9"});
            s["inputs"][0]["target"] = json!({"read": 3});
            s["inputs"][0]["expect"] = json!({"evaluated": 4});
        })
        .unwrap()
        .entries
        .remove(0);
        let input = &entry.inputs[0];
        assert_eq!(
            (&input.target["cell"], &input.target["read"]),
            (&json!(1), &json!(3))
        );
        assert_eq!(input.expect["values"], json!([2]));
        assert_eq!(input.expect["evaluated"], json!(4));
        assert_eq!(entry.accelerates.as_deref(), Some("9"));
    }

    #[test]
    fn what_the_driver_cannot_run_has_a_reason() {
        let reason = |change: fn(&mut Value)| changed(change).unwrap().entries[0].obstacle();
        assert_eq!(reason(|_| ()), None);
        assert_eq!(reason(|s| s["format"] = json!("csv")).unwrap(), "format");
        assert_eq!(
            reason(|s| s["format"] = json!("docx")).unwrap(),
            "operation"
        );
        let gpu = reason(|s| s["settings"] = json!({"gpu": true}));
        assert_eq!(gpu.unwrap(), "setting:gpu");
        let simd = |s: &mut Value| {
            s["vary"] = json!({"key": "simd", "candidate": "1", "baseline": "portable"});
        };
        assert_eq!(reason(simd).unwrap(), "setting:simd");
        let reset = reason(|s| {
            s["operation"] = json!("open");
            s["state"] = json!("after_restart");
        });
        assert_eq!(reset.unwrap(), "operator_reset");
    }

    #[test]
    fn the_shipped_manifest_resolves_to_known_operations() {
        let text = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../bench/manifest.json"
        ));
        let value: Value = serde_json::from_str(text).unwrap();
        let manifest = read(&value, &site()).unwrap();
        let total = value["scenarios"].as_array().unwrap().len();
        assert_eq!(manifest.entries.len() + manifest.desktop.len(), total);
        assert!(!manifest.entries.is_empty() && !manifest.desktop.is_empty());
        for (id, endpoint) in &manifest.desktop {
            eprintln!("{id} endpoint={} reason=external_recorder", endpoint.key());
        }
        let blocked: Vec<_> = manifest
            .entries
            .iter()
            .filter_map(|e| Some((e.scenario.id.as_str(), e.obstacle()?)))
            .collect();
        for (id, reason) in &blocked {
            eprintln!("{id} reason={reason}");
        }
        // A new entry here is a gap in the driver and has to be accepted by name.
        assert_eq!(blocked, []);
        let edit = manifest
            .entries
            .iter()
            .find(|e| e.scenario.id == "kernel/T2/calculate.edit")
            .unwrap();
        assert!(edit.inputs.iter().all(|i| i.target["edits"].is_array()));
        assert_ne!(
            edit.inputs[0].target["edits"],
            edit.inputs[1].target["edits"]
        );
    }
}
