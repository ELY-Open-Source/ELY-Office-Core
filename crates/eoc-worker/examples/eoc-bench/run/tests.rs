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
            Failure::WrongResult("objects expected=1 found=123".into())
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
fn assembly_and_the_automatic_path_are_told_apart_across_processes() {
    let samples = Samples::new("bench-simd");
    let mut entry = scenario(&samples, "1", Operation::Type, "a.docx");
    entry["vary"] = json!({"key": "simd", "candidate": "assembly", "baseline": null});
    let paths = write(&samples, json!([entry]), plan());
    let plan = Plan::read(&paths.0, &paths.1).unwrap();
    let entry = &plan.manifest.entries[0];
    assert_eq!(entry.obstacle(), None);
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
fn a_replay_lists_every_scenario_once_without_measurements() {
    let samples = Samples::new("bench-replay");
    let good = scenario(&samples, "a/1", Operation::Open, "a.docx");
    let named = |id: &str, change: &dyn Fn(&mut Value)| {
        let mut entry = good.clone();
        entry["id"] = json!(id);
        change(&mut entry);
        entry
    };
    let all = json!([
        good,
        named("a/2", &|s| s["inputs"][0]["expect"] = json!({"page": 9})),
        named("a/3", &|s| s["inputs"][0]["path"] = json!("absent.docx")),
        named("a/4", &|s| s["settings"] = json!({"gpu": true})),
        named("b/5", &|_| ()),
        named("a/7", &|s| {
            let mut again = s["inputs"][0].clone();
            again["name"] = json!("again");
            s["inputs"].as_array_mut().unwrap().extend([again.clone(), again]);
        }),
        {"id": "a/6", "layer": "desktop", "endpoint": "media"},
    ]);
    let (manifest, _) = write(&samples, all, plan());
    let program = program(&engine("engine_process"), Path::new("."), "candidate").unwrap();
    let record = samples.path("replay.jsonl");
    let status = crate::replay::replay(&manifest, &record, 2, &["a/"], &program).unwrap();
    assert_eq!(status, Status::Fail);
    let lines = lines(&record);
    let found: Vec<_> = lines
        .iter()
        .map(|l| {
            (
                l["scenario"].as_str().unwrap(),
                l["status"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("a/1", "ok"),
            ("a/2", "wrong_result"),
            ("a/3", "missing_input"),
            ("a/4", "unavailable"),
            ("a/7", "ok"),
            ("a/7", "ok"),
            ("a/6", "unavailable"),
        ]
    );
    assert_eq!(lines[1]["detail"], json!("page expected=9 found=1"));
    assert_eq!(lines[3]["detail"], json!("setting:gpu"));
    assert_eq!(lines[5]["file"], json!("again"));
    assert!(lines.iter().all(|l| l.get("values").is_none()));
}

#[test]
fn a_trial_selects_scenarios_and_files_and_is_never_frozen() {
    let samples = Samples::new("bench-trial");
    let one = scenario(&samples, "1", Operation::Open, "a.docx");
    let mut two = scenario(&samples, "2", Operation::Open, "a.docx");
    let mut other = two["inputs"][0].clone();
    other["name"] = json!("b");
    two["inputs"].as_array_mut().unwrap().push(other);
    let mut value = plan();
    value["baseline"]["processes"] = json!(["A.EXE"]);
    value["baseline"]["unreported"] = json!(["width"]);
    value["trial"] = json!({"scenarios": ["2"], "files": 1, "rounds": 3, "settle_ms": 7});
    let paths = write(&samples, json!([one, two]), value.clone());
    let read = Plan::read(&paths.0, &paths.1).unwrap();
    assert_eq!(read.baseline.processes, ["A.EXE"]);
    assert_eq!(read.baseline.unreported, ["width"]);
    let [entry] = read.manifest.entries.as_slice() else {
        panic!()
    };
    assert_eq!((entry.scenario.id.as_str(), entry.inputs.len()), ("2", 1));
    assert_eq!(
        (entry.scenario.files, entry.settle),
        (1, Duration::from_millis(7))
    );
    value["frozen"] = json!(read.digest);
    fs::write(&paths.1, value.to_string()).unwrap();
    assert!(!Plan::read(&paths.0, &paths.1).unwrap().frozen);
    for key in ["scenarios", "files", "rounds"] {
        let mut broken = value.clone();
        broken["trial"][key] = Value::Null;
        fs::write(&paths.1, broken.to_string()).unwrap();
        assert!(matches!(
            Plan::read(&paths.0, &paths.1),
            Err(Error::Field(_))
        ));
    }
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
