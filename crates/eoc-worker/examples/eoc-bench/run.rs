//! Runs a frozen plan and appends every attempt to a record that is never rewritten.
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::adapter::Program;
use crate::clock::{self, Calibration};
use crate::manifest::{self, Entry, Input, Manifest, Site};
use crate::memory::Trace;
use crate::operation::{Endpoint, Keyed};
use crate::round::{Bench, Observation, clear, workspace};
use crate::sampling::{Attempt, Collected, Design, Side, collect};
use crate::single::{Paths, accelerates};
use crate::stats::{Bound, Quantiles, fingerprint};
use crate::verdict::{
    Evidence, Finding, Group, Judgement, Metric, Scenario, Status, application, budget, judge,
};

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Json(serde_json::Error),
    Field(manifest::FieldError),
    Clock(clock::ClockError),
    /// An input or a program differs from the frozen one.
    Changed(PathBuf),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "code=io kind={:?}", error.kind()),
            Self::Json(e) => write!(f, "code=json line={} column={}", e.line(), e.column()),
            Self::Field(error) => write!(f, "code=field path={}", error.0),
            Self::Clock(error) => write!(f, "code=clock reason={error:?}"),
            Self::Changed(path) => write!(f, "code=changed path={}", path.display()),
        }
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<manifest::FieldError> for Error {
    fn from(error: manifest::FieldError) -> Self {
        Self::Field(error)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn sha256(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut block = vec![0; 1 << 20];
    loop {
        match file.read(&mut block)? {
            0 => return Ok(hex(hash)),
            size => hash.update(&block[..size]),
        }
    }
}

fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The machine-specific part of a run, beside the shared manifest.
pub struct Plan {
    site: Site,
    candidate: Program,
    baseline: Program,
    programs: [String; 2],
    fonts: Vec<PathBuf>,
    limit: Option<Duration>,
    trial: Option<Trial>,
    pub manifest: Manifest,
    /// Digest over the manifest, the plan, both programs and the fonts.
    pub digest: String,
    /// Only a plan whose recorded digest still matches can support a conclusion.
    pub frozen: bool,
}

fn strings(value: &Value) -> Option<Vec<String>> {
    let list = value.as_array().map_or(&[][..], Vec::as_slice);
    list.iter().map(|v| v.as_str().map(str::to_owned)).collect()
}

fn program(value: &Value, folder: &Path, key: &str) -> Result<Program> {
    let missing = || manifest::FieldError(format!("plan.{key}"));
    let path = folder.join(value["path"].as_str().ok_or_else(missing)?);
    Ok(Program {
        path: path.canonicalize()?,
        args: strings(&value["args"]).ok_or_else(missing)?,
        processes: strings(&value["processes"]).ok_or_else(missing)?,
        unreported: strings(&value["unreported"]).ok_or_else(missing)?,
    })
}

/// A smaller development run. It describes what it measured and never counts as frozen.
struct Trial {
    scenarios: Vec<String>,
    files: usize,
    rounds: usize,
    settle: Option<Duration>,
    interval: Option<Duration>,
}

impl Trial {
    fn read(value: &Value) -> Result<Option<Self>> {
        if value.is_null() {
            return Ok(None);
        }
        let error = |key: &str| manifest::FieldError(format!("plan.trial.{key}"));
        let count = |key: &str| {
            let n = value[key].as_u64().filter(|&n| n > 0);
            n.map(|n| n as usize).ok_or_else(|| error(key))
        };
        let millis = |key: &str| value[key].as_u64().map(Duration::from_millis);
        Ok(Some(Self {
            scenarios: strings(&value["scenarios"])
                .filter(|s| !s.is_empty())
                .ok_or_else(|| error("scenarios"))?,
            files: count("files")?,
            rounds: count("rounds")?,
            settle: millis("settle_ms"),
            interval: millis("interval_ms"),
        }))
    }

    fn apply(&self, manifest: &mut Manifest) {
        let chosen = |id: &str| self.scenarios.iter().any(|s| s == id);
        manifest.entries.retain(|e| chosen(&e.scenario.id));
        manifest.desktop.retain(|(id, _)| chosen(id));
        for entry in &mut manifest.entries {
            entry.inputs.truncate(self.files);
            entry.scenario.files = entry.inputs.len();
            entry.settle = self.settle.unwrap_or(entry.settle);
            entry.interval = self.interval.unwrap_or(entry.interval);
        }
    }
}

pub fn platform() -> String {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        other => other,
    };
    format!("{}-{arch}", std::env::consts::OS)
}

/// Input paths are relative to the manifest.
pub fn load(path: &Path, site: &Site) -> Result<Manifest> {
    let mut read = manifest::read(&serde_json::from_slice(&fs::read(path)?)?, site)?;
    let root = path.parent().unwrap_or(Path::new("."));
    let inputs = read.entries.iter_mut().flat_map(|e| &mut e.inputs);
    for path in inputs.flat_map(|i| &mut i.paths) {
        *path = root.join(&*path);
    }
    Ok(read)
}

/// Scenarios share large inputs, so each file is read once.
#[derive(Default)]
pub struct Digests(BTreeMap<PathBuf, String>);

impl Digests {
    pub fn check(&mut self, input: &Input) -> Result<()> {
        for (path, expected) in input.paths.iter().zip(&input.sha256) {
            if !self.0.contains_key(path) {
                self.0.insert(path.clone(), sha256(path)?);
            }
            if !self.0[path].eq_ignore_ascii_case(expected) {
                return Err(Error::Changed(path.clone()));
            }
        }
        Ok(())
    }
}

/// The desktop part needs the external recorder and stays unverified here.
pub fn desktop(id: &str, endpoint: Endpoint) -> Value {
    json!({
        "scenario": id, "status": "unavailable", "detail": "external_recorder",
        "endpoint": endpoint.key(),
    })
}

impl Plan {
    pub fn read(manifest: &Path, plan: &Path) -> Result<Self> {
        let manifest_bytes = fs::read(manifest)?;
        let mut value: Value = serde_json::from_slice(&fs::read(plan)?)?;
        let recorded = value.as_object_mut().and_then(|o| o.remove("frozen"));
        let text = |key: &str| {
            let found = value[key].as_str().filter(|s| !s.is_empty());
            found
                .map(str::to_owned)
                .ok_or(manifest::FieldError(format!("plan.{key}")))
        };
        let site = Site {
            baseline: text("label")?,
            platform: platform(),
            machine: text("machine")?,
        };
        let folder = plan.parent().unwrap_or(Path::new("."));
        let candidate = program(&value["candidate"], folder, "candidate")?;
        let baseline = program(&value["baseline"], folder, "baseline")?;
        let programs = [sha256(&candidate.path)?, sha256(&baseline.path)?];
        let mut fonts = Vec::new();
        for item in value["fonts"].as_array().into_iter().flatten() {
            let name = item
                .as_str()
                .ok_or(manifest::FieldError("plan.fonts".into()))?;
            fonts.push(folder.join(name).canonicalize()?);
        }
        let mut hash = Sha256::new();
        hash.update(Sha256::digest(&manifest_bytes));
        // Object keys are sorted, so formatting changes leave the digest alone.
        hash.update(Sha256::digest(value.to_string()));
        for digest in &programs {
            hash.update(digest);
        }
        for path in &fonts {
            hash.update(sha256(path)?);
        }
        let digest = hex(hash);
        let mut read = load(manifest, &site)?;
        let trial = Trial::read(&value["trial"])?;
        if let Some(trial) = &trial {
            trial.apply(&mut read);
        }
        Ok(Self {
            frozen: trial.is_none() && recorded.as_ref().and_then(Value::as_str) == Some(&digest),
            limit: value["limit_s"].as_u64().map(Duration::from_secs),
            trial,
            site,
            candidate,
            baseline,
            programs,
            fonts,
            manifest: read,
            digest,
        })
    }

    fn check_inputs(&self) -> Result<()> {
        let mut digests = Digests::default();
        for input in self.manifest.entries.iter().flat_map(|e| &e.inputs) {
            digests.check(input)?;
        }
        Ok(())
    }
}

pub struct Record<W: Write>(pub W);

impl<W: Write> Record<W> {
    /// Flushed line by line so that an interrupted run keeps what it measured.
    pub fn line(&mut self, value: &Value) -> io::Result<()> {
        writeln!(self.0, "{value}")?;
        self.0.flush()
    }
}

fn resources(trace: &Trace) -> Value {
    let sweep = |s: &crate::memory::Sweep| {
        let t = &s.total;
        json!({
            "at_ms": s.at.as_millis() as u64, "taken_ns": s.taken.as_nanos() as u64,
            "processes": s.processes, "charged": t.charged(), "private": t.private,
            "shared": t.shared, "shared_error": t.shared_error, "resident": t.resident,
            "swap_share": t.swap_share, "huge": t.huge, "commit": t.commit,
            "compressed": t.compressed,
        })
    };
    json!({
        "interval_ms": trace.interval.as_millis() as u64, "sweeps": trace.sweeps.len(),
        "peak": trace.peak().map(sweep), "stable": trace.last().map(sweep),
        "vanished": trace.vanished, "brief": trace.brief, "cpu_ns": trace.cpu_nanos,
        "page_ins": trace.page_ins, "largest_gap_ms": trace.largest_gap.as_millis() as u64,
        // No portable interface reports these per process group here.
        "missing": ["decode_buffers", "video_memory", "file_cache", "scratch_disk", "energy"],
    })
}

fn attempt(entry: &Entry, a: &Attempt<'_, Observation>) -> Value {
    let input = &entry.inputs[a.slot.file];
    let mut line = json!({
        "kind": "attempt", "scenario": entry.scenario.id, "file": input.name,
        "family": input.family, "round": a.slot.round, "attempt": a.attempt,
        "side": a.side.key(), "first": a.slot.first == a.side,
    });
    let result = match a.result {
        Ok(o) => json!({
            "status": "ok", "values": o.values, "error": o.error, "path": o.path,
            "artifacts": o.artifacts.iter().map(|v| v.key()).collect::<Vec<_>>(),
            "resources": o.trace.as_ref().map(resources),
        }),
        Err(f) => json!({"status": f.key(), "detail": f.detail()}),
    };
    if let (Value::Object(line), Value::Object(result)) = (&mut line, result) {
        line.extend(result);
    }
    line
}

struct Scenarios<'a> {
    bench: Bench<'a>,
    seed: u64,
    deadline: Option<Instant>,
    /// Pairs per file of a development run.
    rounds: Option<usize>,
}

impl Scenarios<'_> {
    fn measure(
        &self,
        entry: &Entry,
        record: &mut Record<impl Write>,
    ) -> io::Result<(Judgement, Collected, f64)> {
        let seed = self.seed ^ fingerprint([entry.scenario.id.as_str()]);
        let design = Design {
            seed,
            files: entry
                .inputs
                .iter()
                .map(|i| (i.family.clone(), i.name.clone()))
                .collect(),
            pairs_per_file: self
                .rounds
                .unwrap_or_else(|| entry.scenario.pairs_per_file()),
        };
        let mut error = [0_f64; 2];
        let mut artifacts = std::collections::BTreeSet::new();
        let mut paths = Paths::default();
        let collected = collect(
            &design,
            self.deadline,
            |slot, side, _| self.bench.round(entry, &entry.inputs[slot.file], side),
            |a| {
                if let Ok(o) = a.result {
                    let index = usize::from(a.side == Side::Baseline);
                    error[index] = error[index].max(o.error);
                    artifacts.extend(&o.artifacts);
                    if let Some(vary) = &entry.vary {
                        paths.add(a.side, vary, &o.path);
                    }
                }
                record.line(&attempt(entry, &a))
            },
        )?;
        let evidence = Evidence {
            files: collected.files.clone(),
            original_pairs: collected.original_pairs,
            original_valid: collected.original_valid,
            candidate_failures: collected.candidate_failures,
            artifacts,
            error,
            frames: None,
        };
        let mut judgement = judge(&entry.scenario, &evidence, self.seed);
        if entry.vary.is_some() {
            judgement.finding = paths.confirm(judgement.finding);
        }
        Ok((judgement, collected, error[0]))
    }
}

fn bound(b: Bound) -> Value {
    json!({"ratio": b.ratio, "upper": b.upper})
}

/// In nanoseconds, bytes or items per second.
fn quantiles(q: Quantiles) -> Value {
    json!({"p50": q.p50, "p95": q.p95})
}

fn word(status: Status, frozen: bool) -> String {
    // A rehearsal can show a failure but never prove a result.
    if status == Status::Pass && !frozen {
        Status::Unverified.to_string()
    } else {
        status.to_string()
    }
}

fn verdict(entry: &Entry, j: &Judgement, c: &Collected, error: f64, frozen: bool) -> Value {
    let gap = match j.finding {
        Finding::Insufficient(gap) => Some(gap.key()),
        _ => None,
    };
    let limit = entry.budget.map(|limit| {
        let scale = if entry.scenario.metric == Metric::Time {
            1e6
        } else {
            1.
        };
        let (status, p95) = budget(
            &c.candidate_rounds,
            c.candidate_failures,
            limit * scale,
            error,
        );
        json!({"status": word(status, frozen), "p95": p95, "limit": limit * scale})
    });
    json!({
        "kind": "scenario", "scenario": entry.scenario.id, "finding": j.finding.key(), "gap": gap,
        "status": j.finding.status().map(|s| word(s, frozen)),
        "candidate": j.comparison.as_ref().map(|c| quantiles(c.a)),
        "baseline": j.comparison.as_ref().map(|c| quantiles(c.b)),
        "p50": j.comparison.as_ref().map(|c| bound(c.p50)),
        "p95": j.comparison.as_ref().map(|c| bound(c.p95)),
        "original_pairs": c.original_pairs, "original_valid": c.original_valid,
        "candidate_failures": c.candidate_failures, "baseline_failures": c.baseline_failures,
        "voided": c.voided, "skipped": c.skipped, "budget": limit,
    })
}

fn group(g: &Group, frozen: bool) -> Value {
    json!({"status": word(g.status, frozen), "bound": g.bound.map(bound)})
}

fn reports(
    entries: &[Entry],
    judged: &BTreeMap<String, Judgement>,
    frozen: bool,
    record: &mut Record<impl Write>,
) -> io::Result<Status> {
    let mut scopes = BTreeMap::<_, Vec<Scenario>>::new();
    for entry in entries.iter().filter(|e| e.vary.is_none()) {
        let s = &entry.scenario;
        scopes.entry(&s.scope).or_default().push(s.clone());
    }
    let mut worst = Status::Pass;
    for (scope, required) in scopes {
        let mine = required
            .iter()
            .filter_map(|s| Some((s.id.clone(), judged.get(&s.id)?.clone())))
            .collect();
        let report = application(&required, &mine)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{e:?}")))?;
        worst = worst.max(report.status);
        let named = |g: &Option<Group>| g.as_ref().map(|g| group(g, frozen));
        let categories: BTreeMap<_, _> = report
            .categories
            .iter()
            .map(|(k, g)| (k.key(), group(g, frozen)))
            .collect();
        let throughput: BTreeMap<_, _> = report
            .throughput
            .iter()
            .map(|(k, g)| (k, group(g, frozen)))
            .collect();
        record.line(&json!({
            "kind": "application", "baseline": scope.baseline, "app": scope.app,
            "platform": scope.platform, "machine": scope.machine,
            "status": word(report.status, frozen), "categories": categories,
            "overall": named(&report.overall), "first_screen": named(&report.first_screen),
            "memory": named(&report.memory), "throughput": throughput,
            "pairs_covered": report.pairs_covered,
            "every_scenario_leads": report.every_scenario_leads && frozen,
        }))?;
    }
    Ok(worst)
}

/// Operator and task scenarios of one candidate are linked by target.accelerates.
fn accelerations(
    entries: &[Entry],
    judged: &BTreeMap<String, Judgement>,
    frozen: bool,
    record: &mut Record<impl Write>,
) -> io::Result<Status> {
    let mut worst = Status::Pass;
    for entry in entries.iter().filter(|e| e.vary.is_some()) {
        let Some(task) = entry.accelerates.as_deref() else {
            continue;
        };
        let usable = |id: &str| {
            let j = judged.get(id)?;
            matches!(
                j.finding,
                Finding::Leads | Finding::NotWorse | Finding::Regressed
            )
            .then_some(j.comparison.as_ref())?
        };
        let status = accelerates(usable(&entry.scenario.id), usable(task));
        worst = worst.max(status);
        record.line(&json!({
            "kind": "acceleration", "operator": entry.scenario.id, "task": task,
            "status": word(status, frozen),
        }))?;
    }
    Ok(worst)
}

fn header(plan: &Plan, clock: Calibration) -> Value {
    json!({
        "kind": "run", "digest": plan.digest, "frozen": plan.frozen, "trial": plan.trial.is_some(),
        "seed": plan.manifest.seed,
        "platform": plan.site.platform, "machine": plan.site.machine, "label": plan.site.baseline,
        "candidate_sha256": plan.programs[0], "baseline_sha256": plan.programs[1],
        "clock_ns": {"resolution": clock.resolution, "overhead": clock.overhead,
            "overhead_tail": clock.overhead_tail},
        "scenarios": plan.manifest.entries.len(), "desktop_unverified": plan.manifest.desktop.len(),
    })
}

/// Pass only when a frozen plan passes completely.
pub fn run(plan: &Plan, record: &Path) -> Result<Status> {
    plan.check_inputs()?;
    let clock = clock::calibrate().map_err(Error::Clock)?;
    let mut out = Record(BufWriter::new(File::create_new(record)?));
    out.line(&header(plan, clock))?;
    // The record is new, so the work folder beside it belongs to this run alone.
    let folder = workspace(record)?;
    fs::create_dir(&folder)?;
    let deadline = plan.limit.map(|limit| Instant::now() + limit);
    let mut judged = BTreeMap::new();
    let mut worst = Status::Pass;
    for (id, endpoint) in &plan.manifest.desktop {
        out.line(&desktop(id, *endpoint))?;
    }
    for entry in &plan.manifest.entries {
        // The missing judgement keeps its application unverified.
        if let Some(reason) = entry.obstacle() {
            worst = worst.max(Status::Unverified);
            out.line(&json!({
                "scenario": entry.scenario.id, "status": "unavailable", "detail": reason,
            }))?;
            continue;
        }
        let baseline = if entry.vary.is_some() {
            &plan.candidate
        } else {
            &plan.baseline
        };
        let scenarios = Scenarios {
            bench: Bench {
                programs: [&plan.candidate, baseline],
                folder: &folder,
                fonts: &plan.fonts,
                clock,
            },
            seed: plan.manifest.seed,
            deadline,
            rounds: plan.trial.as_ref().map(|t| t.rounds),
        };
        let (judgement, collected, error) = scenarios.measure(entry, &mut out)?;
        out.line(&verdict(entry, &judgement, &collected, error, plan.frozen))?;
        if entry.vary.is_some() {
            worst = worst.max(judgement.finding.status().unwrap_or(Status::Unverified));
        }
        judged.insert(entry.scenario.id.clone(), judgement);
    }
    clear(&folder)?;
    worst = worst
        .max(reports(
            &plan.manifest.entries,
            &judged,
            plan.frozen,
            &mut out,
        )?)
        .max(accelerations(
            &plan.manifest.entries,
            &judged,
            plan.frozen,
            &mut out,
        )?);
    for (program, digest) in [&plan.candidate, &plan.baseline].iter().zip(&plan.programs) {
        if sha256(&program.path)? != *digest {
            return Err(Error::Changed(program.path.clone()));
        }
    }
    if !plan.frozen || !plan.manifest.desktop.is_empty() || judged.is_empty() {
        worst = worst.max(Status::Unverified);
    }
    out.line(&json!({"kind": "end", "status": worst.to_string()}))?;
    Ok(worst)
}

#[cfg(test)]
mod tests;
