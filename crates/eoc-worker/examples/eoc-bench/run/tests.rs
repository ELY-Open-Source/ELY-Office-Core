use super::*;
use crate::engine::tests::{Samples, font};
use crate::operation::Operation;
use crate::sampling::Failure;

/// Serves the protocol when a test starts this binary as its engine process.
#[test]
#[ignore = "engine process of the other tests"]
fn engine_process() {
    crate::engine::serve(io::stdin().lock(), io::stdout().lock()).unwrap();
}

#[test]
#[ignore = "engine process of the other tests"]
fn silent_process() {
    std::thread::sleep(Duration::from_secs(120));
}

#[test]
#[ignore = "engine process of the other tests"]
fn dying_process() {
    std::process::exit(7);
}

fn engine(name: &str) -> Value {
    let name = format!("run::tests::{name}");
    json!({
        "path": std::env::current_exe().unwrap(),
        "args": [name, "--exact", "--ignored", "-q", "--nocapture"],
    })
}

fn write(samples: &Samples, scenarios: Value, plan: Value) -> (PathBuf, PathBuf) {
    let paths = (samples.path("manifest.json"), samples.path("plan.json"));
    let manifest = json!({"seed": 3, "scenarios": scenarios});
    fs::write(&paths.0, manifest.to_string()).unwrap();
    fs::write(&paths.1, plan.to_string()).unwrap();
    paths
}

fn plan() -> Value {
    json!({
        "label": "B", "machine": "1", "candidate": engine("engine_process"),
        "baseline": engine("engine_process"), "fonts": [font()],
    })
}

fn scenario(samples: &Samples, id: &str, operation: Operation, file: &str) -> Value {
    let (_, format) = file.rsplit_once('.').unwrap();
    let state = if operation.opens() { "hot" } else { "prepared" };
    json!({
        "id": id, "layer": "kernel", "app": format, "format": format, "load": "E0",
        "operation": operation.key(), "state": state, "pass": "first", "metric": "time",
        "timeout_ms": 120_000,
        "target": {"text": "Q", "paragraph": 1, "family": "Noto Sans"},
        "inputs": [{
            "name": file, "family": "1", "path": file, "expect": {"page": 1},
            "sha256": sha256(&samples.path(file)).unwrap(),
        }],
    })
}

fn bench<T>(samples: &Samples, plan: &Plan, act: impl FnOnce(&Bench<'_>) -> T) -> T {
    let clock = clock::calibrate().unwrap();
    act(&Bench {
        programs: [&plan.candidate, &plan.baseline],
        folder: &samples.0,
        fonts: &plan.fonts,
        clock,
    })
}

#[test]
fn rounds_cross_a_real_process_and_check_their_result() {
    let samples = Samples::new("bench-round");
    let mut open = scenario(&samples, "1", Operation::Open, "a.docx");
    let mut cold = open.clone();
    cold["id"] = json!("2");
    cold["state"] = json!("process_cold");
    let mut events = scenario(&samples, "3", Operation::Type, "a.docx");
    events["events"] = json!(4);
    events["inputs"][0]["expect"] = json!({"byte": 4});
    let mut memory = open.clone();
    memory["id"] = json!("4");
    memory["metric"] = json!("memory");
    memory["interval_ms"] = json!(100);
    memory["settle_ms"] = json!(300);
    open["inputs"][0]["expect"] = json!({"page": 1, "objects": 1});
    let mut save = scenario(&samples, "5", Operation::Save, "a.docx");
    save["inputs"][0]["expect"] = json!({"reopened_matches": true});
    let mut book = scenario(&samples, "6", Operation::Save, "a.xlsx");
    book["inputs"][0]["expect"] = json!({"reopened_matches": true});
    book["target"] = json!({"edits": [[samples.sheet(), 1, 0, 11]]});
    let all = json!([open, cold, events, memory, save, book]);
    let paths = write(&samples, all, plan());
    let plan = Plan::read(&paths.0, &paths.1).unwrap();
    let [open, cold, events, memory, save, book] = plan.manifest.entries.as_slice() else {
        panic!()
    };
    bench(&samples, &plan, |bench| {
        let run = |entry: &Entry| bench.round(entry, &entry.inputs[0], Side::Candidate);
        assert_eq!(
            run(open).unwrap_err(),
            Failure::WrongResult("objects".into())
        );
        let first = run(cold).unwrap();
        assert!(first.values.len() == 1 && first.values[0] > first.error);
        assert!(first.trace.is_none());
        assert_eq!(run(events).unwrap().values.len(), 4);
        for entry in [save, book] {
            let saved = run(entry).unwrap();
            assert_eq!(saved.artifacts, [crate::operation::Artifact::File].into());
        }
        // A loaded machine may stall the sampler, which voids the round instead of passing it.
        match run(memory) {
            Ok(o) => {
                let trace = o.trace.unwrap();
                assert_eq!(o.values, [trace.peak().unwrap().total.charged() as f64]);
                assert!(trace.sweeps.iter().any(|s| s.processes >= 2));
            }
            Err(failure) => assert_eq!(failure, Failure::Instrument("sampling".into())),
        }
    });
    assert!(!samples.path("round").exists());
}

#[test]
fn the_measured_group_includes_the_engine_process() {
    let samples = Samples::new("bench-group");
    let paths = write(&samples, json!([]), plan());
    let plan = Plan::read(&paths.0, &paths.1).unwrap();
    let mut engine = crate::adapter::Engine::spawn(&plan.candidate, &samples.0).unwrap();
    let ping = json!({"do": "ping"});
    engine
        .request(&ping, Duration::from_secs(120), "start")
        .unwrap();
    let driver = std::process::id();
    let used: Vec<_> = crate::memory::group(driver)
        .unwrap()
        .into_iter()
        .filter(|p| p.pid != driver)
        .filter_map(|p| crate::memory::usage(p).unwrap())
        .collect();
    assert!(used.iter().any(|u| u.private > 0 && u.resident > 0));
}

#[test]
fn a_same_build_comparison_changes_one_setting_and_records_both_paths() {
    let samples = Samples::new("bench-vary");
    let mut entry = scenario(&samples, "1", Operation::EditReflow, "a.docx");
    entry["target"]["paragraph"] = json!(119);
    entry["inputs"][0]["expect"] = json!({"pages": 3});
    entry["vary"] = json!({"key": "layout_cache", "candidate": true, "baseline": false});
    let paths = write(&samples, json!([entry]), plan());
    let plan = Plan::read(&paths.0, &paths.1).unwrap();
    let entry = &plan.manifest.entries[0];
    let mut used = Paths::default();
    bench(&samples, &plan, |bench| {
        for side in [Side::Candidate, Side::Baseline] {
            let round = bench.round(entry, &entry.inputs[0], side).unwrap();
            used.add(side, entry.vary.as_ref().unwrap(), &round.path);
        }
    });
    assert!(used.distinct());
}

#[test]
fn hanging_and_dying_engines_are_told_apart() {
    let samples = Samples::new("bench-failure");
    let mut entry = scenario(&samples, "1", Operation::Open, "a.docx");
    entry["state"] = json!("process_cold");
    entry["timeout_ms"] = json!(1500);
    let mut plan = plan();
    plan["candidate"] = engine("silent_process");
    plan["baseline"] = engine("dying_process");
    let paths = write(&samples, json!([entry]), plan);
    let plan = Plan::read(&paths.0, &paths.1).unwrap();
    let entry = &plan.manifest.entries[0];
    bench(&samples, &plan, |bench| {
        let run = |side| bench.round(entry, &entry.inputs[0], side).unwrap_err();
        assert_eq!(run(Side::Candidate), Failure::Timeout("prepare"));
        let dead = run(Side::Baseline);
        // A slow start can exhaust the limit before the exit is seen.
        assert!(
            matches!(dead, Failure::Crashed(Some(7)) | Failure::Timeout(_)),
            "{dead:?}"
        );
    });
}

fn lines(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn a_run_records_every_attempt_and_a_rehearsal_never_passes() {
    let samples = Samples::new("bench-run");
    let mut batch = scenario(&samples, "1", Operation::BatchSave, "a.xlsx");
    batch["metric"] = json!("throughput");
    batch["inputs"][0]["expect"] = json!({"completed": 1, "readable": 1});
    let paths = write(&samples, json!([batch]), plan());
    let plan = Plan::read(&paths.0, &paths.1).unwrap();
    assert!(!plan.frozen);
    let record = samples.path("record.jsonl");
    let status = run(&plan, &record).unwrap();
    assert!(status >= Status::Unverified);
    let lines = lines(&record);
    assert_eq!(lines[0]["frozen"], json!(false));
    let attempts = lines.iter().filter(|l| l["kind"] == "attempt").count();
    assert_eq!(attempts, 60);
    let result = lines.iter().find(|l| l["kind"] == "scenario").unwrap();
    assert_eq!(result["original_valid"], json!(30));
    assert!(result["p50"]["ratio"].is_number());
    // The same program on both sides must never be reported as a proven win.
    let report = lines.iter().find(|l| l["kind"] == "application").unwrap();
    assert_ne!(report["status"], json!("\u{901a}\u{8fc7}"));
    // A record is never overwritten.
    assert!(matches!(run(&plan, &record), Err(Error::Io(_))));
}

#[test]
fn an_expired_limit_leaves_the_result_unverified() {
    let samples = Samples::new("bench-limit");
    let mut plan = plan();
    plan["limit_s"] = json!(0);
    let mut entry = scenario(&samples, "1", Operation::Open, "a.docx");
    entry["budget"] = json!(1e9);
    let paths = write(&samples, json!([entry]), plan.clone());
    let digest = Plan::read(&paths.0, &paths.1).unwrap().digest;
    plan["frozen"] = json!(digest);
    fs::write(&paths.1, plan.to_string()).unwrap();
    let plan = Plan::read(&paths.0, &paths.1).unwrap();
    assert!(plan.frozen && plan.digest == digest);
    let record = samples.path("record.jsonl");
    assert_eq!(run(&plan, &record).unwrap(), Status::Unverified);
    let lines = lines(&record);
    let result = lines.iter().find(|l| l["kind"] == "scenario").unwrap();
    assert_eq!(result["skipped"], json!(100));
    assert_eq!(result["gap"], json!("coverage"));
    assert_eq!(result["status"], json!("\u{672a}\u{9a8c}\u{8bc1}"));
    assert_eq!(
        result["budget"]["status"],
        json!("\u{672a}\u{9a8c}\u{8bc1}")
    );
}

#[test]
fn a_changed_manifest_or_input_breaks_the_freeze() {
    let samples = Samples::new("bench-freeze");
    let entry = scenario(&samples, "1", Operation::Open, "a.docx");
    let paths = write(&samples, json!([entry]), plan());
    let read = || Plan::read(&paths.0, &paths.1).unwrap();
    let mut frozen = plan();
    frozen["frozen"] = json!(read().digest);
    fs::write(&paths.1, frozen.to_string()).unwrap();
    assert!(read().frozen);
    let mut changed = entry.clone();
    changed["timeout_ms"] = json!(1);
    write(&samples, json!([changed]), frozen);
    assert!(!read().frozen);
    fs::write(samples.path("a.docx"), "1").unwrap();
    let record = samples.path("record.jsonl");
    assert!(matches!(run(&read(), &record), Err(Error::Changed(_))));
    assert!(!record.exists());
}
