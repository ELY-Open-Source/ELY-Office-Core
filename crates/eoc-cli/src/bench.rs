use std::collections::BTreeSet;
use std::time::Instant;

use eoc::export::batch;
use eoc::model::Snapshot;
use eoc::table::calculation::{Calculator, Command};
use eoc::{DocumentApp, SaveTarget};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::args::Args;
use crate::calc::{self, Settings, describe_report};
use crate::cancel::Cancel;
use crate::edit::commit;
use crate::error::{Code, Failure, Result};
use crate::input::{Opened, Source, credential, read};
use crate::manifest::{Action, actions};
use crate::pages::{self, Prepared};
use crate::playback::{Script, play};
use crate::store::sha256;
use crate::strict;

const TRACE: &str = "trace";
const DESKTOP: &str = "desktop";
const VERSION: u64 = 1;

enum Work {
    Open,
    Edit(Vec<Action>),
    Undo,
    Redo,
    Recalculate(Command),
    ExportPdf,
    Encode,
    Play(Script),
    Close,
}

struct Step {
    id: String,
    name: String,
    work: Work,
    expect: Map<String, Value>,
}

struct Trace {
    sha256: String,
    id: String,
    source_sha256: String,
    steps: Vec<Step>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    id: String,
    source_sha256: String,
    steps: Vec<Map<String, Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Desktop {
    trace_sha256: String,
    /// Host, build, display and sampling details, copied to the result as written.
    capture: Map<String, Value>,
    steps: Vec<DesktopStep>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DesktopStep {
    id: String,
    elapsed_ns: Vec<u64>,
}

fn step(mut map: Map<String, Value>) -> Option<Result<Step>> {
    let id = map.remove("id")?.as_str()?.to_owned();
    let name = map.remove("do")?.as_str()?.to_owned();
    let expect = match map.remove("expect") {
        None => Map::new(),
        Some(Value::Object(expect)) => expect,
        Some(_) => return None,
    };
    let work = match name.as_str() {
        "open" => Work::Open,
        "undo" => Work::Undo,
        "redo" => Work::Redo,
        "export_pdf" => Work::ExportPdf,
        "encode" => Work::Encode,
        "close" => Work::Close,
        "recalculate" => Work::Recalculate(match map.remove("mode")?.as_str()? {
            "edit" => Command::Edit,
            "recalculate" => Command::Recalculate,
            "full" => Command::Full,
            "rebuild" => Command::Rebuild,
            _ => return None,
        }),
        "edit" => {
            let Value::Array(list) = map.remove("actions")? else {
                return None;
            };
            match actions(list, TRACE) {
                Ok(list) if !list.iter().any(|a| a.operation.is_output()) => Work::Edit(list),
                Ok(_) => return None,
                Err(failure) => return Some(Err(failure)),
            }
        }
        "play" => match Script::from_members(std::mem::take(&mut map), TRACE) {
            Ok(script) => Work::Play(script),
            Err(failure) => return Some(Err(failure)),
        },
        _ => return None,
    };
    map.is_empty().then_some(Ok(Step {
        id,
        name,
        work,
        expect,
    }))
}

impl Trace {
    fn read(bytes: &[u8]) -> Result<Self> {
        let header: Header = strict::typed(strict::read(bytes, TRACE, VERSION)?.into(), TRACE)?;
        let mut ids = BTreeSet::new();
        let mut steps = Vec::new();
        for (index, map) in header.steps.into_iter().enumerate() {
            let invalid = || Failure::argument("InvalidStep").with("file_kind", TRACE);
            let step = step(map)
                .unwrap_or_else(|| Err(invalid()))
                .map_err(|failure| failure.with("step", index))?;
            if !ids.insert(step.id.clone()) {
                return Err(invalid().with("step", index));
            }
            steps.push(step);
        }
        if steps.is_empty() {
            return Err(Failure::argument("NoSteps").with("file_kind", TRACE));
        }
        Ok(Self {
            sha256: sha256(bytes),
            id: header.id,
            source_sha256: header.source_sha256.to_ascii_lowercase(),
            steps,
        })
    }
}

/// Measurements the host captured for the same trace. They never mix with kernel timings.
fn desktop(bytes: Option<Vec<u8>>, trace: &Trace) -> Result<Value> {
    let Some(bytes) = bytes else {
        return Ok(json!({ "status": "missing" }));
    };
    let record: Desktop = strict::typed(strict::read(&bytes, DESKTOP, VERSION)?.into(), DESKTOP)?;
    if record.trace_sha256.to_ascii_lowercase() != trace.sha256 {
        return Err(Failure::new(Code::Conflict, "TraceFingerprint")
            .with("expected", trace.sha256.as_str())
            .with("actual", record.trace_sha256));
    }
    let mut steps = Vec::new();
    for found in record.steps {
        if !trace.steps.iter().any(|step| step.id == found.id) {
            return Err(Failure::argument("UnknownStep")
                .with("file_kind", DESKTOP)
                .with("step", found.id));
        }
        steps.push(json!({ "id": found.id, "elapsed_ns": found.elapsed_ns }));
    }
    Ok(json!({ "status": "recorded", "capture": record.capture, "steps": steps }))
}

struct Replay<'a> {
    args: &'a Args,
    cancel: &'a Cancel,
    settings: Settings,
    source: &'a Source,
    key: Option<&'a [u8]>,
    document: Option<(Opened, Calculator)>,
    /// Loaded outside the measured step that lays out and encodes it.
    export: Option<Prepared<()>>,
}

impl Replay<'_> {
    fn opened(&mut self) -> Result<&mut (Opened, Calculator)> {
        self.document
            .as_mut()
            .ok_or_else(|| Failure::argument("DocumentNotOpen"))
    }

    fn revision(snapshot: &Snapshot) -> Value {
        json!({ "revision": snapshot.version().revision })
    }

    fn travel(&mut self, forward: bool) -> Result<Value> {
        let (opened, _) = self.opened()?;
        let version = opened.snapshot()?.version();
        let document = opened.session.document(opened.id)?;
        let next = if forward {
            document.redo(version)?
        } else {
            document.undo(version)?
        };
        Ok(Self::revision(&next))
    }

    /// Fonts are loaded and formulas confirmed outside the measured step.
    fn prepare(&mut self, work: &Work) -> Result<()> {
        if matches!(work, Work::ExportPdf) {
            let (args, cancel, settings) = (self.args, self.cancel, self.settings);
            let (opened, _) = self.opened()?;
            let kind = batch::Target::Pdf(Default::default());
            self.export = Some(pages::prepare(
                args,
                opened,
                &settings,
                &[],
                kind,
                (),
                cancel,
            )?);
        }
        Ok(())
    }

    fn run(&mut self, work: &Work) -> Result<Value> {
        let (cancel, settings) = (self.cancel, self.settings);
        match work {
            Work::Open => {
                let opened = Opened::new(self.source, self.key)?;
                let snapshot = opened.snapshot()?;
                let model = snapshot.model();
                let value = json!({
                    "revision": snapshot.version().revision,
                    "objects": model.order().len(),
                    "slides": model.slides().len(),
                });
                let calculator = settings.calculator(&opened);
                self.document = Some((opened, calculator));
                Ok(value)
            }
            Work::Edit(actions) => {
                let args = self.args;
                let (opened, _) = self.opened()?;
                let revision = opened.snapshot()?.version().revision;
                let next = commit(args, opened, revision, actions, cancel)?;
                Ok(Self::revision(&next))
            }
            Work::Undo => self.travel(false),
            Work::Redo => self.travel(true),
            Work::Recalculate(command) => {
                let (opened, calculator) = self.opened()?;
                let report = calc::calculate(opened, calculator, *command, &settings, cancel)?;
                Ok(describe_report(&report))
            }
            Work::ExportPdf => {
                let export = self
                    .export
                    .take()
                    .ok_or_else(|| Failure::argument("DocumentNotOpen"))?;
                let (bytes, report) = pages::single(export, cancel)?;
                Ok(json!({
                    "pages": report["pages"].as_array().map(Vec::len),
                    "size": bytes.len(),
                    "sha256": sha256(&bytes),
                }))
            }
            Work::Encode => {
                let (opened, calculator) = self.opened()?;
                let bytes = if opened.session.input(opened.id)?.app() == DocumentApp::Table {
                    calc::encode(opened, calculator, &settings, cancel)?
                } else {
                    opened
                        .session
                        .encode(&opened.snapshot()?, SaveTarget::NewFile)?
                };
                Ok(json!({ "size": bytes.len(), "sha256": sha256(&bytes) }))
            }
            Work::Play(script) => {
                let (opened, _) = self.opened()?;
                let moments = play(&opened.snapshot()?, script, cancel)?;
                Ok(json!({ "states": moments.into_iter().map(|m| m.state).collect::<Vec<_>>() }))
            }
            Work::Close => {
                self.opened()?;
                self.document = None;
                Ok(json!({}))
            }
        }
    }
}

pub fn run(args: &Args, cancel: &Cancel) -> Result<(Value, bool)> {
    let settings = Settings::read(args)?;
    let rounds = args
        .read("--repeat", |v| v.parse::<u32>().ok().filter(|n| *n > 0))?
        .unwrap_or(1);
    let path = args.required("--trace", args.all("--trace").first())?;
    let trace = Trace::read(&read(path, cancel)?)?;
    let record = args.all("--desktop").first();
    let desktop = desktop(record.map(|path| read(path, cancel)).transpose()?, &trace)?;
    let key = credential(args, cancel)?;
    let source = Source::read(&args.inputs[0], args, cancel)?;
    if source.sha256 != trace.source_sha256 {
        return Err(Failure::new(Code::Conflict, "SourceFingerprint")
            .with("expected", trace.source_sha256)
            .with("actual", source.sha256));
    }
    let mut times = vec![Vec::new(); trace.steps.len()];
    let mut metrics = vec![Value::Null; trace.steps.len()];
    let mut stable = vec![true; trace.steps.len()];
    for round in 0..rounds {
        let mut replay = Replay {
            args,
            cancel,
            settings,
            source: &source,
            key: key.as_ref().map(|k| k.as_slice()),
            document: None,
            export: None,
        };
        for (index, step) in trace.steps.iter().enumerate() {
            cancel.check()?;
            let blame = |failure: Failure| {
                failure
                    .with("step", json!({ "index": index, "id": step.id }))
                    .with("round", round)
            };
            replay.prepare(&step.work).map_err(blame)?;
            let started = Instant::now();
            let result = replay.run(&step.work);
            let elapsed = started.elapsed().as_nanos();
            let value = result.map_err(blame)?;
            times[index].push(u64::try_from(elapsed).unwrap_or(u64::MAX));
            stable[index] &= round == 0 || metrics[index] == value;
            metrics[index] = value;
        }
    }
    let mut mismatched = Vec::new();
    let steps: Vec<_> = trace
        .steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let wrong: Vec<_> = step
                .expect
                .iter()
                .filter(|(name, value)| metrics[index].get(name) != Some(value))
                .map(|(name, _)| name)
                .collect();
            let ok = wrong.is_empty() && stable[index];
            if !ok {
                mismatched.push(step.id.as_str());
            }
            json!({
                "id": step.id,
                "do": step.name,
                "status": if ok { "ok" } else { "mismatch" },
                "mismatched": wrong,
                "same_every_round": stable[index],
                "elapsed_ns": times[index],
                "metrics": metrics[index],
            })
        })
        .collect();
    let value = json!({
        "trace": { "id": trace.id, "sha256": trace.sha256 },
        "source": { "sha256": source.sha256, "size": source.bytes.len() },
        "settings": settings.describe(),
        "mismatched": mismatched,
        "kernel": { "rounds": rounds, "steps": steps },
        "desktop": desktop,
    });
    Ok((value, mismatched.is_empty()))
}
