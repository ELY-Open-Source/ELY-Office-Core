#![deny(unsafe_code)]

mod access;
mod authoring;
mod behaviors;
mod commands;
#[allow(unsafe_code)]
#[path = "../../tests/common/mod.rs"]
mod common;
mod editing;
mod fonts;
mod functions;
mod history;
mod instance;
#[path = "../../../eoc-export/tests/support/places.rs"]
mod places;
#[path = "../../../eoc-export/tests/support/plain.rs"]
mod plain;
// The probes reuse the worker's own frames and only part of what these modules offer.
#[allow(dead_code)]
#[path = "../../src/launch.rs"]
mod launch;
mod panes;
#[allow(dead_code)]
#[path = "../../tests/common/paper.rs"]
mod paper;
mod precision;
mod process;
mod refusal;
mod resident;
mod sdk;
mod show_design;
mod show_motion;
mod show_session;
mod show_structure;
#[cfg(windows)]
#[allow(unsafe_code, dead_code)]
#[path = "../../src/spawn.rs"]
mod spawn;
mod table;
mod table_arrays;
mod table_calculation;
mod table_collaboration;
mod table_exchange;
mod table_organization;
mod table_parallel;
mod table_save;
mod table_sparse;
mod tiles;
#[cfg(unix)]
#[allow(unsafe_code, dead_code)]
#[path = "../../src/unix.rs"]
mod unix;
#[cfg(windows)]
#[allow(unsafe_code, dead_code)]
#[path = "../../src/windows.rs"]
mod windows;
#[allow(dead_code)]
#[path = "../../src/wire.rs"]
mod wire;
mod word;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use eoc::model::{ModelError, TableError};
use eoc_worker::{Error, Handshake};
use serde_json::Value;

const INVALID: &str = "内置用例清单格式无效或缺少必填字段";
const HEADER: &str = "id\tline\trequirements\twire\tmethods\tbefore\tinput\tobserve\tfailure";
const ACTIVE: &str = include_str!("../../../../tests/replay/active.tsv");
/// Pending cases that do not run yet, each with what it needs and why.
const UNVERIFIED: &str = include_str!("../../../../tests/replay/unverified.tsv");
const PENDING: [(&str, &str); 4] = [
    (
        "host.",
        include_str!("../../../../tests/replay/behaviors.tsv"),
    ),
    ("op.", include_str!("../../../../tests/replay/document.tsv")),
    (
        "op.",
        include_str!("../../../../tests/replay/sheets_slides.tsv"),
    ),
    (
        "authoring.",
        include_str!("../../../../tests/replay/authoring.tsv"),
    ),
];

type Outcome = Result<(), Failure>;
type Replay = fn(&Path, &Case) -> Outcome;

const RUNS: &[(&str, Replay)] = &[
    ("process.handshake", |path, _| process::handshake(path)),
    ("process.conflicts", |path, _| process::conflicts(path)),
    ("process.takeover", |path, _| process::takeover(path)),
    ("process.resident_policy", resident::policy),
    ("process.resident_adoption", resident::adoption),
    ("process.resident_retirement", resident::retirement),
    ("process.sessions", |path, _| process::sessions(path)),
    ("process.generations", |path, _| process::generations(path)),
    ("process.instance_queues", instance::queues),
    ("process.instance_recovery", instance::recovery),
    ("process.instance_isolation", instance::isolation),
    ("process.instance_batch", instance::batch),
    ("process.reject_run_macro", refusal::run),
    ("process.reject_delete_read", refusal::run),
    ("process.reject_timed_waits", refusal::run),
    ("sdk.object_order", |_, case| sdk::object_order(case)),
    ("sdk.view_versions", |_, case| sdk::view_versions(case)),
    ("sdk.cpu_tiles", |_, case| tiles::cpu_tiles(case)),
    ("sdk.frozen_rtl", |_, case| panes::frozen_rtl(case)),
    ("sdk.composition", |_, case| sdk::composition(case)),
    ("sdk.grapheme_paste", |_, case| {
        editing::grapheme_paste(case)
    }),
    ("sdk.pointer_ime", |_, case| editing::pointer_ime(case)),
    ("sdk.paint_drag", |_, case| editing::paint_drag(case)),
    ("sdk.typing_history", |_, case| {
        history::typing_history(case)
    }),
    ("sdk.atomic_batch", |_, case| history::atomic_batch(case)),
    ("sdk.regex_batch", |_, case| access::regex_batch(case)),
    ("sdk.accessibility", |_, case| access::accessibility(case)),
    ("sdk.picture_crop", |_, case| access::picture_crop(case)),
    ("sdk.font_pick", |_, case| fonts::font_pick(case)),
    ("sdk.vertical_hit", |_, case| fonts::vertical_hit(case)),
    ("sdk.word_fields", |_, case| word::fields::run(case)),
    ("sdk.word_incremental", |_, case| {
        word::incremental::run(case)
    }),
    ("sdk.word_layout", |_, case| word::layout::run(case)),
    ("sdk.word_pagination", |_, case| word::pagination::run(case)),
    ("sdk.word_merge", |_, case| word::merge::run(case)),
    ("sdk.word_report", |_, case| word::report(case)),
    ("sdk.word_review", |_, case| word::review::run(case)),
    ("sdk.word_spelling", |_, case| word::spelling::run(case)),
    ("sdk.table_workbook", |_, case| table::run(case)),
    ("sdk.table_functions", |_, case| functions::run(case)),
    ("sdk.table_arrays", |_, case| table_arrays::run(case)),
    ("sdk.table_sparse", |_, case| table_sparse::run(case)),
    ("sdk.table_parallel", |_, case| table_parallel::run(case)),
    ("sdk.table_save", |_, case| table_save::run(case)),
    ("sdk.show_structure", |_, case| show_structure::run(case)),
    ("sdk.show_motion", |_, case| show_motion::run(case)),
    ("sdk.show_session", |_, case| show_session::run(case)),
    ("sdk.show_design", |_, case| show_design::run(case)),
    ("sdk.table_precision", |_, case| precision::run(case)),
    ("sdk.table_exchange", |_, case| table_exchange::run(case)),
    ("sdk.table_comments", |_, case| {
        table_collaboration::comments(case)
    }),
    ("sdk.table_script", |_, case| {
        table_collaboration::script(case)
    }),
    ("sdk.table_calculation", |_, case| {
        table_calculation::run(case)
    }),
    ("sdk.table_organization", |_, case| {
        table_organization::run(case)
    }),
    ("sdk.selection", |_, _| sdk::selection()),
    ("sdk.style_history", |_, case| sdk::style_history(case)),
    ("sdk.clipboard", |_, case| sdk::clipboard(case)),
    ("sdk.chart_query", |_, case| sdk::chart_query(case)),
    ("sdk.save_point", |_, case| sdk::save_point(case)),
    ("sdk.snapshot", |_, _| sdk::snapshot()),
    ("sdk.batch", |_, case| sdk::batch(case)),
    ("sdk.conditional_edit", |_, case| {
        sdk::conditional_edit(case)
    }),
];

#[derive(Debug)]
struct Failure {
    stage: &'static str,
    code: String,
}

impl Failure {
    fn assertion(stage: &'static str, code: &'static str) -> Self {
        Self {
            stage,
            code: code.into(),
        }
    }
}

impl From<ModelError> for Failure {
    fn from(error: ModelError) -> Self {
        Self {
            stage: "model",
            code: format!("{error:?}"),
        }
    }
}

impl From<TableError> for Failure {
    fn from(error: TableError) -> Self {
        Self {
            stage: "table",
            code: format!("{error:?}"),
        }
    }
}

impl From<eoc::render::RenderError> for Failure {
    fn from(error: eoc::render::RenderError) -> Self {
        Self {
            stage: "render",
            code: format!("{error:?}"),
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::from(Error::Io(error))
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        let code = match error {
            Error::Io(io) => format!("Io({:?},{:?})", io.kind(), io.raw_os_error()),
            Error::Random(random) => format!("Random({:?})", random.raw_os_error()),
            _ => format!("{error:?}"),
        };
        Self {
            stage: "worker",
            code,
        }
    }
}

impl From<eoc_worker::Failure> for Failure {
    fn from(failure: eoc_worker::Failure) -> Self {
        Self {
            stage: "worker",
            code: format!("{:?}", failure.code),
        }
    }
}

impl From<eoc_worker::KeepError> for Failure {
    fn from(error: eoc_worker::KeepError) -> Self {
        Error::from(error).into()
    }
}

fn check(condition: bool, stage: &'static str, code: &'static str) -> Outcome {
    if condition {
        Ok(())
    } else {
        Err(Failure::assertion(stage, code))
    }
}

struct Case<'a> {
    id: &'a str,
    record: &'a str,
    run: Option<Replay>,
    need: Option<&'static str>,
    before: Value,
    input: Value,
    observe: Value,
    failure: Value,
}

fn invalid() -> Failure {
    Failure::assertion("manifest", "invalid_field")
}

fn object(field: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(field)
        .map_err(|error| {
            eprintln!(
                "stage=manifest category={:?} column={}",
                error.classify(),
                error.column()
            );
        })
        .ok()?;
    if value.as_object()?.is_empty() {
        return None;
    }
    Some(value)
}

/// The needs that the ledger may name.
const NEEDS: [&str; 5] = ["argument", "desktop", "device", "host", "kernel"];

fn ledger(source: &str) -> Option<BTreeMap<&str, &str>> {
    let mut lines = source.lines();
    if lines.next()? != "id\tneed\treason" {
        return None;
    }
    let mut open = BTreeMap::new();
    for line in lines {
        let mut fields = line.split('\t');
        let (id, need, reason) = (fields.next()?, fields.next()?, fields.next()?);
        if fields.next().is_some()
            || !NEEDS.contains(&need)
            || reason.trim().is_empty()
            || open.insert(id, need).is_some()
        {
            return None;
        }
    }
    Some(open)
}

fn catalog<'a>(active: &'a str, pending: &[(&str, &'a str)]) -> Option<Vec<Case<'a>>> {
    let mut ids = BTreeSet::new();
    let open = ledger(UNVERIFIED)?;
    let mut cases = Vec::new();
    for (prefix, table) in std::iter::once(("", active)).chain(pending.iter().copied()) {
        let mut lines = table.lines();
        if lines.next()? != HEADER {
            return None;
        }
        let start = cases.len();
        for record in lines {
            let mut fields = record.split('\t');
            let id = fields.next()?;
            let line = fields.next()?.parse::<u16>().ok()?;
            let source = if prefix == "authoring." {
                line == 114
            } else if prefix.is_empty() && id.starts_with("process.reject_") {
                line == 110
            } else {
                (97..=108).contains(&line)
            };
            if !source
                || !ids.insert(id)
                || !id.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'.')
                })
                || id.split('.').any(str::is_empty)
            {
                return None;
            }
            for index in 0..3 {
                let value = fields.next()?;
                if (index == 0 && value == "-")
                    || value.split('|').any(|part| part.trim().is_empty())
                {
                    return None;
                }
            }
            let before = object(fields.next()?)?;
            let input = object(fields.next()?)?;
            let observe = object(fields.next()?)?;
            let failure = object(fields.next()?)?;
            let branches: &[&str] = match prefix {
                "host." | "authoring." => &["input", "observe"],
                "op." => &["reject", "keep"],
                _ => &["reject"],
            };
            if fields.next().is_some() || branches.iter().any(|k| failure[*k].is_null()) {
                return None;
            }
            let run = if prefix.is_empty() {
                Some(RUNS.iter().find(|(key, _)| *key == id)?.1)
            } else if id.starts_with(prefix) || (prefix == "op." && id.starts_with("delta.")) {
                match (open.get(id), commands::runner(id)) {
                    (Some(_), _) => None,
                    (None, Some(run)) => Some(run),
                    (None, None) => return None,
                }
            } else {
                return None;
            };
            cases.push(Case {
                id,
                record,
                run,
                need: open.get(id).copied(),
                before,
                input,
                observe,
                failure,
            });
        }
        if start == cases.len() || (prefix.is_empty() && cases.len() != RUNS.len()) {
            return None;
        }
    }
    Some(cases)
}

fn replay(worker: &Path, selected: Option<&str>, out: &mut impl Write) -> io::Result<u8> {
    let Some(cases) = catalog(ACTIVE, &PENDING) else {
        eprintln!("{INVALID}");
        return Ok(2);
    };
    if let Some(id) = selected
        && !cases.iter().any(|case| case.id == id)
    {
        eprintln!("指定的用例编号不存在");
        return Ok(2);
    }
    writeln!(out, "{HEADER}\tstatus\tstage\tcode")?;
    let mut failed = false;
    let mut unverified = false;
    for row in &cases {
        let case = row.id;
        let record = row.record;
        if selected.is_some_and(|id| id != case) {
            continue;
        }
        match row.run.map(|action| action(worker, row)) {
            Some(Err(Failure {
                stage: "manifest",
                code,
            })) => {
                eprintln!("case={case} stage=manifest code={code}");
                eprintln!("{INVALID}");
                return Ok(2);
            }
            Some(Ok(())) => writeln!(out, "{record}\tpassed\tcomplete\t0")?,
            Some(Err(Failure { stage, code })) => {
                writeln!(out, "{record}\tfailed\t{stage}\t{code}")?;
                eprintln!("用例 {case} 实测失败，请查看阶段与错误码记录");
                failed = true;
            }
            None => {
                writeln!(
                    out,
                    "{record}\tunverified\tbinding\t{}",
                    row.need.unwrap_or("missing")
                )?;
                unverified = true;
            }
        }
    }
    out.flush()?;
    if unverified {
        eprintln!("存在尚未接入的基线行为，对应项目仍处于未验证状态");
    }
    Ok(u8::from(failed || unverified))
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let worker = args.next();
    let selected = args.next();
    let usage = || {
        eprintln!("参数错误，请按 eoc-test-host <eoc-worker> [case-id] 格式调用");
        ExitCode::from(2)
    };
    let Some(path) = worker.filter(|arg| !arg.is_empty()) else {
        return usage();
    };
    if args.next().is_some()
        || selected
            .as_ref()
            .is_some_and(|s| s.is_empty() || s.to_str().is_none())
    {
        return usage();
    }
    match replay(
        Path::new(&path),
        selected.as_ref().and_then(|s| s.to_str()),
        &mut io::stdout().lock(),
    ) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!(
                "stage=output kind={:?} os={:?}",
                error.kind(),
                error.raw_os_error()
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_implementation_has_one_case_and_every_other_row_names_its_need() {
        let cases = catalog(ACTIVE, &PENDING).unwrap();
        for &(id, _) in RUNS {
            assert_eq!(
                cases
                    .iter()
                    .filter(|c| c.id == id && c.run.is_some())
                    .count(),
                1
            );
        }
        let open = ledger(UNVERIFIED).unwrap();
        let ids: BTreeSet<_> = cases.iter().map(|c| c.id).collect();
        assert!(open.keys().all(|id| ids.contains(id)));
        for case in &cases {
            assert_eq!(
                case.run.is_none(),
                open.contains_key(case.id),
                "{}",
                case.id
            );
        }
    }

    #[test]
    fn replay_compares_actual_edits_to_the_recorded_assertions() {
        let mut cases = catalog(ACTIVE, &PENDING).unwrap();
        let row = cases
            .iter_mut()
            .find(|c| c.id == "sdk.conditional_edit")
            .unwrap();
        row.observe["changed_cells"] = Value::from(1);
        assert!(matches!(
            sdk::conditional_edit(row),
            Err(Failure { stage: "apply", .. })
        ));
        row.observe["changed_cells"] = Value::from(2);
        row.input["proposed"] = serde_json::json!([12, 22]);
        assert!(matches!(
            sdk::conditional_edit(row),
            Err(Failure { stage: "apply", .. })
        ));
        row.input["proposed"] = serde_json::json!([12]);
        assert!(matches!(
            sdk::conditional_edit(row),
            Err(Failure {
                stage: "manifest",
                ..
            })
        ));
    }

    #[test]
    fn duplicate_id_wrong_source_and_incomplete_manifests_are_invalid() {
        let (prefix, table) = PENDING[0];
        let row = table.lines().nth(1).unwrap();
        let duplicate = format!("{HEADER}\n{row}\n{row}\n");
        assert!(catalog(ACTIVE, &[(prefix, &duplicate)]).is_none());
        assert!(catalog(ACTIVE, &[("op.", table)]).is_none());
        assert!(catalog(ACTIVE, &[(prefix, HEADER)]).is_none());
        assert!(
            catalog(
                &ACTIVE.replace("process.sessions", "process.unknown"),
                &PENDING
            )
            .is_none()
        );
        for malformed in ["{}", "[]", r#"{"key":}"#, r#"{"key":1"#, "null"] {
            let mut cells: Vec<_> = row.split('\t').collect();
            cells[5] = malformed;
            let broken = format!("{HEADER}\n{}", cells.join("\t"));
            assert!(
                catalog(ACTIVE, &[(prefix, &broken)]).is_none(),
                "{malformed}"
            );
        }
        for index in 0..9 {
            let mut cells: Vec<_> = row.split('\t').collect();
            cells[index] = "";
            let broken = format!("{HEADER}\n{}", cells.join("\t"));
            assert!(catalog(ACTIVE, &[(prefix, &broken)]).is_none(), "{index}");
        }
    }
}
