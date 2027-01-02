use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::PathBuf;

use eoc::delimited::Dialect;
use eoc::export::batch;
use eoc::export::sheet::{FormulaOutput, PrefixPolicy, TextOptions, export_text};
use eoc::export::{PdfOptions, PdfPictures};
use eoc::model::{Location, ObjectId, Snapshot};
use eoc::{
    Conformance, ConversionDifference, ConversionSubject, DocumentApp, FileFormat, Input,
    OdfVersion, ShowConflict, ShowConflictKind,
};
use serde_json::{Value, json};

use crate::args::{Args, ranges};
use crate::calc::{Settings, evaluate};
use crate::cancel::Cancel;
use crate::edit::save_copy;
use crate::error::{Code, Failure, Result, Site, variant};
use crate::input::{Opened, Source, credential};
use crate::pages;
use crate::places::Places;
use crate::store::{Output, describe, publish, sha256};

const TEXT_LIMIT: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Document(FileFormat),
    Pdf,
    Text(Dialect),
}

impl Target {
    fn read(args: &Args) -> Result<Self> {
        let class = if args.has("--strict") {
            Conformance::Strict
        } else {
            Conformance::Transitional
        };
        let version = args
            .read("--odf-version", |v| match v {
                "1.2" => Some(OdfVersion::V1_2),
                "1.3" => Some(OdfVersion::V1_3),
                "1.4" => Some(OdfVersion::V1_4),
                "1.4-extended" => Some(OdfVersion::V1_4Extended),
                _ => None,
            })?
            .unwrap_or_default();
        let target = args.read("--to", |v| {
            Some(match v {
                "docx" => Self::Document(FileFormat::Docx(class)),
                "xlsx" => Self::Document(FileFormat::Xlsx(class)),
                "pptx" => Self::Document(FileFormat::Pptx(class)),
                "odt" => Self::Document(FileFormat::Odt(version)),
                "ods" => Self::Document(FileFormat::Ods(version)),
                "odp" => Self::Document(FileFormat::Odp(version)),
                "pdf" => Self::Pdf,
                "csv" => Self::Text(Dialect::CSV),
                "tsv" => Self::Text(Dialect::TSV),
                _ => return None,
            })
        })?;
        args.required("--to", target)
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Document(format) => Input::Document(format).extension(),
            Self::Pdf => "pdf",
            Self::Text(dialect) => Input::Import(dialect.format).extension(),
        }
    }
}

/// The new file named by `--out`, or the source's name inside `--out-dir`.
pub fn destination(args: &Args, stem: &str, extension: &str) -> Result<PathBuf> {
    match (args.path("--out"), args.path("--out-dir")) {
        (Some(_), Some(_)) => Err(Failure::argument("OutputGivenTwice")),
        (None, None) => Err(Failure::argument("MissingOption").with("option", "--out")),
        (None, Some(directory)) => Ok(directory.join(format!("{stem}.{extension}"))),
        (Some(path), None) => {
            if !path
                .extension()
                .is_some_and(|found| found.eq_ignore_ascii_case(extension))
            {
                return Err(Failure::argument("ExtensionMismatch").with("expected", extension));
            }
            Ok(path)
        }
    }
}

fn difference(places: &Places<'_>, change: &ConversionDifference) -> Value {
    use ConversionSubject::*;
    let detail = match &change.subject {
        Format | Theme | Recalculation => json!({}),
        Part(name) => json!({ "part": name }),
        Markup { part, bytes, name } => json!({
            "part": part, "source_bytes": [bytes.start, bytes.end], "name": name,
        }),
        Diagnostic(location) => places.location(location),
        ContentControl { object, bytes } => {
            let mut value = places.object(*object);
            value["bytes"] = json!([bytes.start, bytes.end]);
            value
        }
        ManualBreak { object, byte } => {
            let mut value = places.object(*object);
            value["bytes"] = json!([byte, byte]);
            value
        }
        SheetVisibility(id) | SheetPermissions(id) | PreferredWidths(id) => places.object(*id),
        PivotCache(at) | Sparkline(at) | Note(at) | HalfCharacter(at) => places.cell(*at),
        CellLook(range) => places.location(&Location::Cells(*range)),
        SheetBanners(id) | AutomaticTitle(id) | HiddenSeries(id) | SeriesNames(id)
        | ChartWorkbook(id) | GroupFrame(id) => places.object(*id),
        ChartDetail { chart, detail } => {
            let mut value = places.object(*chart);
            value["detail"] = json!(format!("{detail:?}"));
            value
        }
        Transition(slide) => json!({ "slide": places.slide(*slide) }),
        TextProperty { object, property } => {
            let mut value = object.map_or_else(|| json!({}), |id| places.object(id));
            value["property"] = json!(format!("{property:?}"));
            value
        }
        Layout { object, setting } => {
            let mut value = object.map_or_else(|| json!({}), |id| places.object(id));
            value["setting"] = json!(setting);
            value
        }
        Show(found) => conflict(places, found),
        CalculationSetting(name) => json!({ "name": name }),
    };
    json!({
        "subject": variant(&change.subject),
        "effect": format!("{:?}", change.effect),
        "at": detail,
    })
}

/// Refuse a lossy conversion unless the caller names the exact list of losses it accepts.
fn confirm(args: &Args, source: &Source, target: Target, losses: &[Value]) -> Result<()> {
    if losses.is_empty() {
        return Ok(());
    }
    let plan = sha256(
        json!([source.sha256, format!("{target:?}"), losses])
            .to_string()
            .as_bytes(),
    );
    let given = args.text("--confirm-loss")?;
    if given == Some(plan.as_str()) {
        return Ok(());
    }
    let reason = if given.is_some() {
        "DifferentLosses"
    } else {
        "ConfirmationRequired"
    };
    Err(Failure::new(Code::LossySave, reason)
        .with("count", losses.len())
        .with("differences", losses)
        .with("plan", plan))
}

/// PDF and text cannot carry the source's encryption.
fn confirm_plain(args: &Args, opened: &Opened, source: &Source, target: Target) -> Result<()> {
    if opened.session.encryption(opened.id)?.is_none() {
        return Ok(());
    }
    let loss = json!({ "subject": "Encryption", "effect": "Discard", "at": {} });
    confirm(args, source, target, &[loss])
}

/// Playback that the target cannot store.
fn conflict(places: &Places<'_>, found: &ShowConflict) -> Value {
    json!({
        "kind": variant(&found.kind),
        "slide": found.slide.and_then(|id| places.slide(id)),
        "object": found.object.map(|id| places.object(id)),
        "source": found.source.as_ref().map(|at| places.location(at)),
        "animation": match found.kind {
            ShowConflictKind::Animation(index) => Some(index),
            _ => None,
        },
    })
}

fn sheet(args: &Args, snapshot: &Snapshot) -> Result<ObjectId> {
    let model = snapshot.model();
    if let Some(name) = args.text("--sheet")? {
        return model
            .sheet_by_name(name)
            .ok_or_else(|| Failure::argument("MissingSheet"));
    }
    let names: Vec<_> = model
        .order()
        .iter()
        .filter_map(|&id| Some((id, model.sheet(id)?.name.as_str())))
        .collect();
    match names.as_slice() {
        [(id, _)] => Ok(*id),
        _ => Err(Failure::argument("SheetRequired").with(
            "sheets",
            names.iter().map(|(_, name)| *name).collect::<Vec<_>>(),
        )),
    }
}

fn delimited(
    args: &Args,
    opened: &Opened,
    settings: &Settings,
    dialect: Dialect,
    cancel: &Cancel,
) -> Result<(Vec<u8>, Value)> {
    let formulas = args
        .read("--formulas", |v| match v {
            "values" => Some(FormulaOutput::Values),
            "formatted" => Some(FormulaOutput::Formatted),
            "source" => Some(FormulaOutput::Source),
            _ => None,
        })?
        .unwrap_or(FormulaOutput::Formatted);
    let prefix = args
        .read("--prefix", |v| match v {
            "reject" => Some(PrefixPolicy::Reject),
            "apostrophe" => Some(PrefixPolicy::Apostrophe),
            "preserve" => Some(PrefixPolicy::Preserve),
            _ => None,
        })?
        .unwrap_or_default();
    let failures = if formulas == FormulaOutput::Source {
        BTreeMap::new()
    } else {
        evaluate(opened, settings, cancel)?
    };
    let snapshot = opened.snapshot()?;
    let id = sheet(args, &snapshot)?;
    let options = TextOptions {
        prefix,
        ..TextOptions::new(dialect, formulas)
    };
    let done = export_text(&snapshot, id, &options, TEXT_LIMIT, &mut || {
        cancel.requested()
    })
    .map_err(|error| {
        let failure = Failure::from(error);
        match failure.site {
            Some(Site::Cell(at)) if failures.contains_key(&at) => {
                failure.with("cause", variant(&failures[&at]))
            }
            _ => failure,
        }
    })?;
    let report = json!({
        "sheet": done.report.name,
        "omitted_sheets": done.report.omitted_sheets,
        "rows": done.report.rows,
        "columns": done.report.columns,
        "hidden_rows": done.report.hidden_rows,
        "hidden_columns": done.report.hidden_columns,
        "formula_cells": done.report.formula_cells,
        "styled_cells": done.report.styled_cells,
        "merged_cells": done.report.merged_cells,
        "dangerous_fields": done.report.dangerous_fields,
    });
    Ok((done.bytes, report))
}

fn encode(
    args: &Args,
    opened: &Opened,
    source: &Source,
    target: Target,
    settings: &Settings,
    key: Option<&[u8]>,
    cancel: &Cancel,
) -> Result<(Vec<u8>, Value)> {
    let snapshot = opened.snapshot()?;
    let places = Places::new(&snapshot);
    match target {
        Target::Document(format) => {
            let input = opened.session.input(opened.id)?;
            if input == Input::Document(format) || input == Input::Template(format) {
                let bytes = save_copy(opened, &snapshot, settings, key, cancel)?;
                return Ok((bytes, json!({ "differences": [] })));
            }
            let plan = opened.session.plan_conversion(&snapshot, format)?;
            let differences: Vec<_> = plan
                .differences()
                .iter()
                .map(|change| difference(&places, change))
                .collect();
            if plan.requires_confirmation() {
                confirm(args, source, target, &differences)?;
            }
            cancel.check()?;
            Ok((
                plan.encode_confirmed()?,
                json!({ "differences": differences }),
            ))
        }
        Target::Pdf => Err(Failure::new(Code::InternalError, "UnroutedTarget")),
        Target::Text(dialect) => {
            confirm_plain(args, opened, source, target)?;
            if opened.session.input(opened.id)?.app() != DocumentApp::Table {
                return Err(Failure::new(Code::Unsupported, "NotAWorkbook"));
            }
            delimited(args, opened, settings, dialect, cancel)
        }
    }
}

/// What stays known about an input after its document has been released.
struct Job {
    path: PathBuf,
    source: Value,
    from: Value,
}

fn job(args: &Args, source: &Source, opened: &Opened, target: Target) -> Result<Job> {
    Ok(Job {
        path: destination(args, &source.stem, target.extension())?,
        source: json!({ "sha256": source.sha256, "size": source.bytes.len() }),
        from: crate::inspect::format(opened.session.input(opened.id)?),
    })
}

fn result(job: Job, settings: &Settings, report: Value, output: Value) -> Value {
    json!({
        "source": job.source,
        "from": job.from,
        "settings": settings.describe(),
        "report": report,
        "outputs": [output],
    })
}

fn one(
    args: &Args,
    input: &OsStr,
    target: Target,
    settings: &Settings,
    key: Option<&[u8]>,
    cancel: &Cancel,
) -> Result<Value> {
    let source = Source::read(input, args, cancel)?;
    let opened = Opened::new(&source, key)?;
    let job = job(args, &source, &opened, target)?;
    cancel.check()?;
    let (bytes, report) = encode(args, &opened, &source, target, settings, key, cancel)
        .map_err(|failure| opened.locate(failure))?;
    let output = Output {
        path: job.path.clone(),
        bytes,
    };
    publish(std::slice::from_ref(&output), cancel)?;
    Ok(result(job, settings, report, describe(&output)))
}

fn documents(
    args: &Args,
    settings: &Settings,
    key: Option<&[u8]>,
    cancel: &Cancel,
) -> Result<Vec<Result<Value>>> {
    let target = Target::Pdf;
    let ranges = args.read("--pages", ranges)?.unwrap_or_default();
    let options = PdfOptions {
        pictures: args
            .read("--pictures", |mode| match mode {
                "lossless" => Some(PdfPictures::Lossless),
                "reduced" => Some(PdfPictures::Reduced),
                _ => None,
            })?
            .unwrap_or_default(),
        ..PdfOptions::default()
    };
    let load = |index: usize| {
        let source = Source::read(&args.inputs[index], args, cancel)?;
        let opened = Opened::new(&source, key)?;
        let job = job(args, &source, &opened, target)?;
        confirm_plain(args, &opened, &source, target)?;
        let kind = batch::Target::Pdf(options.clone());
        pages::prepare(args, &opened, settings, &ranges, kind, job, cancel)
            .map_err(|failure| opened.locate(failure))
    };
    let mut store = |job: &Job, mut files: Vec<pages::Page>| {
        let file = files
            .pop()
            .ok_or_else(|| Failure::new(Code::InternalError, "NothingEncoded"))?;
        let output = Output {
            path: job.path.clone(),
            bytes: file.bytes,
        };
        publish(std::slice::from_ref(&output), cancel)?;
        Ok(describe(&output))
    };
    let finished = pages::run(args.inputs.len(), load, &mut store, cancel);
    Ok(finished
        .into_iter()
        .map(|item| item.map(|(job, report, output)| result(job, settings, report, output)))
        .collect())
}

/// Several inputs are independent files. Each succeeds or fails alone and all are reported.
pub fn run(args: &Args, cancel: &Cancel) -> Result<Value> {
    let target = Target::read(args)?;
    let settings = Settings::read(args)?;
    let key = credential(args, cancel)?;
    let key = key.as_ref().map(|k| k.as_slice());
    if args.inputs.len() > 1 && !args.has("--out-dir") {
        return Err(Failure::argument("MissingOption").with("option", "--out-dir"));
    }
    let mut results = if target == Target::Pdf {
        documents(args, &settings, key, cancel)?
    } else {
        let inputs = args.inputs.iter();
        inputs
            .map(|input| one(args, input, target, &settings, key, cancel))
            .collect()
    };
    if results.len() == 1 {
        return results.remove(0);
    }
    let first = results
        .iter()
        .find_map(|r| r.as_ref().err())
        .map(|f| f.code);
    let failed = results.iter().filter(|r| r.is_err()).count();
    let total = results.len();
    let items: Vec<_> = results
        .into_iter()
        .enumerate()
        .map(|(index, result)| match result {
            Ok(result) => json!({ "index": index, "status": "ok", "result": result }),
            Err(failure) => json!({ "index": index, "status": "error", "error": failure.json() }),
        })
        .collect();
    let Some(code) = first else {
        return Ok(json!({ "items": items }));
    };
    let commit = if failed < total { "partial" } else { "none" };
    Err(Failure::new(code, "BatchFailed")
        .with("commit", commit)
        .with("failed", failed)
        .with("items", items))
}
