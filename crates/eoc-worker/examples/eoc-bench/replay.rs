//! Runs every scenario once to compare its result with the manifest. It records no measurement.
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;

use serde_json::{Value, json};

use crate::adapter::Program;
use crate::clock;
use crate::manifest::{Entry, Site};
use crate::round::{Bench, SERVICE, clear, workspace};
use crate::run::{Digests, Error, Record, Result, load, platform};
use crate::sampling::Side;
use crate::single::Paths;
use crate::verdict::{Metric, Status};

fn once(entry: &Entry, bench: &Bench<'_>, digests: &mut Digests) -> Result<Value> {
    let present = |paths: &[std::path::PathBuf]| paths.iter().all(|p| p.is_file());
    let Some(input) = entry.inputs.iter().find(|i| present(&i.paths)) else {
        return Ok(json!({"status": "missing_input"}));
    };
    digests.check(input)?;
    let sides: &[Side] = if entry.vary.is_some() {
        &[Side::Candidate, Side::Baseline]
    } else {
        &[Side::Candidate]
    };
    let mut used = Paths::default();
    for &side in sides {
        match bench.round(entry, input, side) {
            Ok(round) => {
                if let Some(vary) = &entry.vary {
                    used.add(side, vary, &round.path);
                }
            }
            Err(failure) => {
                return Ok(json!({
                    "status": failure.key(), "detail": failure.detail(), "file": input.name,
                    "side": side.key(),
                }));
            }
        }
    }
    let status = if entry.vary.is_some() && !used.distinct() {
        "same_path"
    } else {
        "ok"
    };
    Ok(json!({"status": status, "file": input.name}))
}

/// Without a prefix every scenario is replayed. Missing inputs and obstacles are listed, not skipped.
pub fn replay(
    manifest: &Path,
    record: &Path,
    prefixes: &[&str],
    program: &Program,
) -> Result<Status> {
    let site = Site {
        baseline: "replay".into(),
        platform: platform(),
        machine: "replay".into(),
    };
    let manifest = load(manifest, &site)?;
    let chosen = |id: &str| prefixes.is_empty() || prefixes.iter().any(|p| id.starts_with(p));
    let mut out = Record(BufWriter::new(File::create_new(record)?));
    let folder = workspace(record)?;
    fs::create_dir(&folder)?;
    let bench = Bench {
        programs: [program, program],
        folder: &folder,
        fonts: &[],
        clock: clock::calibrate().map_err(Error::Clock)?,
    };
    let mut digests = Digests::default();
    let mut worst = Status::Unverified;
    for entry in manifest.entries {
        let id = entry.scenario.id.clone();
        if !chosen(&id) {
            continue;
        }
        let mut line = match entry.obstacle() {
            Some(reason) => json!({"status": "unavailable", "detail": reason}),
            None => {
                let mut entry = entry;
                // Speed and memory are not judged here, so a loaded machine must not fail a scenario.
                entry.scenario.metric = Metric::Time;
                entry.timeout = SERVICE;
                once(&entry, &bench, &mut digests)?
            }
        };
        if line["status"] != "ok" {
            worst = Status::Fail;
        }
        line["scenario"] = json!(id);
        out.line(&line)?;
    }
    for (id, endpoint) in manifest.desktop.iter().filter(|(id, _)| chosen(id)) {
        out.line(&crate::run::desktop(id, *endpoint))?;
    }
    clear(&folder)?;
    Ok(worst)
}
