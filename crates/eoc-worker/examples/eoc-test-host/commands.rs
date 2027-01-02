//! Replays host commands on the public API. A key that a stage cannot read fails its case.

pub mod doc;
pub mod sheet;
pub mod show;

use std::fmt::Debug;

use eoc::model::{Document, ModelError, TableError, Version};
use serde_json::Value;

use super::{Case, Failure, Outcome, Replay, invalid};

/// Why an action ended early. Only an answer of the kernel counts as a refusal.
#[derive(Debug)]
pub enum Stop {
    Refused(String),
    Broken(Failure),
}

pub type Step<T = ()> = Result<T, Stop>;

macro_rules! refusals {
    ($($error:ty),+ $(,)?) => {$(
        impl From<$error> for Stop {
            fn from(error: $error) -> Self {
                Self::Refused(format!("{error:?}"))
            }
        }
    )+};
}

refusals!(
    ModelError,
    TableError,
    eoc::FileError,
    eoc::render::RenderError,
    eoc::table::calculation::Error,
    eoc::table::formula::FormulaError,
    eoc::table::pivot::Error,
    eoc::table::rules::RuleError,
);

/// The recorded case asks for something the stage does not cover.
pub fn broken(code: impl Debug) -> Stop {
    Stop::Broken(Failure {
        stage: "command",
        code: format!("{code:?}"),
    })
}

/// The kernel looked something up and does not have it.
pub fn missing(what: &str) -> Stop {
    Stop::Refused(format!("Missing({what})"))
}

pub trait Stage: Sized {
    /// Whether a key of `before` only describes the setup, so that it is not read back.
    fn given(name: &str, key: &str) -> bool;

    fn open(before: &Value, read_only: bool) -> Step<Self>;
    fn document(&self) -> &Document;
    /// Runs the command. `expected` is the version the host believes to be current.
    fn act(&mut self, name: &str, args: &[Value], expected: Version) -> Step;
    /// The current value of a key in the shape of `like`, or None when it cannot be read.
    fn read(&mut self, name: &str, key: &str, like: &Value) -> Step<Option<Value>>;
}

pub fn int<T: TryFrom<i64>>(value: &Value) -> Step<T> {
    value
        .as_i64()
        .and_then(|n| T::try_from(n).ok())
        .ok_or_else(|| broken(("integer", value)))
}

pub fn text(value: &Value) -> Step<&str> {
    value.as_str().ok_or_else(|| broken(("text", value)))
}

pub fn list(value: &Value) -> Step<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| broken(("list", value)))
}

/// Hundredths of a millimetre, the unit of the host commands.
pub const MM100: i64 = 360;

fn number_matches(seen: f64, want: &Value, tolerance: f64) -> bool {
    match want {
        Value::Number(n) => n.as_f64().is_some_and(|n| (seen - n).abs() <= tolerance),
        Value::Object(rule) => {
            !rule.is_empty()
                && rule
                    .iter()
                    .all(|(key, limit)| match (key.as_str(), limit.as_f64()) {
                        ("gt", Some(n)) => seen > n,
                        ("lt", Some(n)) => seen < n,
                        ("near", Some(n)) => rule
                            .get("tolerance")
                            .and_then(Value::as_f64)
                            .is_some_and(|t| (seen - n).abs() <= t),
                        ("tolerance", Some(_)) => rule.contains_key("near"),
                        _ => false,
                    })
        }
        _ => false,
    }
}

pub fn matches(seen: &Value, want: &Value, tolerance: f64) -> bool {
    match (seen, want) {
        (Value::Number(n), _) => n
            .as_f64()
            .is_some_and(|n| number_matches(n, want, tolerance)),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(a, b)| matches(a, b, tolerance))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && b.iter()
                    .all(|(key, b)| a.get(key).is_some_and(|a| matches(a, b, tolerance)))
        }
        _ => seen == want,
    }
}

fn stop(at: &'static str, stop: Stop) -> Failure {
    match stop {
        Stop::Refused(code) => Failure { stage: at, code },
        Stop::Broken(failure) => failure,
    }
}

fn compare<S: Stage>(
    stage: &mut S,
    at: &'static str,
    name: &str,
    fields: &Value,
    skip: impl Fn(&str) -> bool,
) -> Outcome {
    let fields = fields.as_object().ok_or_else(invalid)?;
    let tolerance = fields
        .iter()
        .find(|(key, _)| key.starts_with("tolerance"))
        .map_or(Some(0.), |(_, value)| value.as_f64())
        .ok_or_else(invalid)?;
    for (key, want) in fields {
        if skip(key) || key.starts_with("tolerance") {
            continue;
        }
        let seen = stage
            .read(name, key, want)
            .map_err(|error| stop(at, error))?;
        if !seen
            .as_ref()
            .is_some_and(|seen| matches(seen, want, tolerance))
        {
            return Err(Failure {
                stage: at,
                code: format!("{key}: {seen:?}, expected {want}"),
            });
        }
    }
    Ok(())
}

/// The version after which the host has fallen behind: the content is the same, the revision is not.
fn outdate(document: &Document) -> Result<Version, Failure> {
    let old = document.snapshot()?.version();
    let changed = document.edit(old, |tx| {
        tx.insert_style(eoc::model::Style::default()).map(drop)
    })?;
    document.undo(changed.version())?;
    Ok(old)
}

/// The refusal has to be the one that the changed condition calls for.
fn refusal_fits(reject: &Value, code: &str) -> bool {
    if reject["read_only"] == true {
        return code.contains("ReadOnly");
    }
    if !reject["expected_revision"].is_null() {
        return code.contains("StaleRevision");
    }
    if !reject["protection"].is_null() || !reject["protected_range"].is_null() {
        return code.contains("Restricted") || code.contains("Protected");
    }
    true
}

pub fn replay<S: Stage>(case: &Case) -> Outcome {
    let name = case.id;
    let given = |key: &str| S::given(name, key);
    let run = |stage: &mut S, args: &Value, expected| {
        let args = args.as_array().ok_or_else(|| broken("args"))?;
        stage.act(name, args, expected)
    };

    let mut stage = S::open(&case.before, false).map_err(|error| stop("setup", error))?;
    compare(&mut stage, "before", name, &case.before, given)?;
    let start = stage.document().snapshot()?;
    run(&mut stage, &case.input["args"], start.version())
        .map_err(|error| stop("command", error))?;
    compare(&mut stage, "observe", name, &case.observe, |key| {
        matches!(key, "check" | "undo_steps")
    })?;
    let kind = case.observe["check"].as_str().unwrap_or_default();
    let steps = &case.observe["undo_steps"];
    if matches!(kind, "Undoable" | "Changed" | "Offered" | "Listed") || !steps.is_null() {
        if !steps.is_null() && *steps != 1 {
            return Err(invalid());
        }
        let after = stage.document().snapshot()?;
        let undone = stage.document().undo(after.version())?;
        if undone.content_id() != start.content_id() {
            return Err(Failure::assertion("undo", "content"));
        }
        compare(&mut stage, "undo", name, &case.before, given)?;
    }

    let reject = case.failure["reject"].as_object().ok_or_else(invalid)?;
    let mut before = case.before.clone();
    for (key, value) in reject {
        if key != "args" {
            before[key] = value.clone();
        }
    }
    let read_only = reject.get("read_only").is_some_and(|v| *v == true);
    let mut stage = S::open(&before, read_only).map_err(|error| stop("setup", error))?;
    let expected = if reject.contains_key("expected_revision") {
        Some(outdate(stage.document())?)
    } else {
        None
    };
    let start = stage.document().snapshot()?;
    let could_undo = stage.document().can_undo(start.version())?;
    let args = reject.get("args").unwrap_or(&case.input["args"]);
    let mut accepted = false;
    match run(&mut stage, args, expected.unwrap_or(start.version())) {
        Err(Stop::Refused(code)) => {
            eprintln!("case={name} stage=refusal code={code}");
            if !refusal_fits(&case.failure["reject"], &code) {
                return Err(Failure {
                    stage: "refusal",
                    code,
                });
            }
        }
        Err(Stop::Broken(failure)) => return Err(failure),
        // These kinds may also succeed without changing anything.
        Ok(()) if matches!(kind, "Changed" | "Offered" | "Answered") => accepted = true,
        Ok(()) => return Err(Failure::assertion("refusal", "accepted")),
    }
    let end = stage.document().snapshot()?;
    if !accepted && end.version() != start.version()
        || end.content_id() != start.content_id()
        || stage.document().can_undo(end.version())? != could_undo
    {
        return Err(Failure::assertion("keep", "history"));
    }
    compare(&mut stage, "keep", name, &case.failure["keep"], |_| false)
}

const SHEET: [&str; 24] = [
    "sheet.",
    "cell.",
    "range.",
    "structure",
    "rows.",
    "columns.",
    "cells.",
    "view.freeze",
    "view.formulas",
    "view.gridlines",
    "select.",
    "fill.",
    "macro.",
    "calc.",
    "names.",
    "trace.",
    "number.",
    "align.",
    "data.",
    "paste.",
    "rules.",
    "outline.",
    "pivot.",
    "print.",
];

const SHOW: [&str; 11] = [
    "slide.",
    "master.",
    "show.",
    "animation.",
    "media.",
    "notes.",
    "remark.",
    "draw.",
    "object.",
    "view.snap",
    "guide.",
];

/// The stage that can replay a command, if there is one.
pub fn runner(id: &str) -> Option<Replay> {
    if id.starts_with("authoring.sdk.") {
        return Some(|_, case| super::authoring::sdk(case));
    }
    match id {
        "host.policy.stale" => return Some(|_, case| super::behaviors::stale(case)),
        "host.policy.completion" => return Some(|_, case| super::behaviors::completion(case)),
        "host.output.sheet" => return Some(|_, case| super::behaviors::sheet_text(case)),
        _ if id.starts_with("host.") => return None,
        _ => {}
    }
    if id.starts_with("authoring.desktop.") {
        return Some(|_, case| super::authoring::desktop(case));
    }
    let Some(name) = id.strip_prefix("op.") else {
        return id
            .starts_with("delta.")
            .then_some(|_, case| replay::<doc::Doc>(case));
    };
    let sheet = SHEET.iter().any(|family| name.starts_with(family))
        || matches!(
            name,
            "note.delete"
                | "note.show"
                | "note.hide"
                | "table.rename"
                | "table.style"
                | "chart.insert"
                | "chart.change"
                | "sparkline"
                | "link.remove"
                | "page.setup"
                | "break.row"
                | "break.row_remove"
                | "break.column"
                | "break.column_remove"
        );
    if sheet {
        return Some(|_, case| replay::<sheet::Sheet>(case));
    }
    let show = SHOW.iter().any(|family| name.starts_with(family))
        || matches!(
            name,
            "page.fill" | "page.follow" | "text.fit" | "image.replace"
        );
    if show {
        return Some(|_, case| replay::<show::Show>(case));
    }
    Some(|_, case| replay::<doc::Doc>(case))
}
