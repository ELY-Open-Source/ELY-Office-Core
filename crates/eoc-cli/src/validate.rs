use eoc::model::{SlideOverflowTarget, Snapshot};
use eoc::show::preflight::{Boundary, Cause, Finding, inspect_visibility};
use eoc::{CheckProgress, DocumentApp, Repair, repair_copy};
use serde_json::{Value, json};

use crate::args::Args;
use crate::cancel::Cancel;
use crate::error::{Code, Failure, Result, variant};
use crate::input::{Opened, Source, credential};
use crate::inspect::{format, summary};
use crate::pages::Typeface;
use crate::places::{Places, bytes};
use crate::store::{Output, describe, publish};

fn repair(item: &Repair) -> Value {
    match item {
        Repair::RestoreOfficeDocumentRelationship {
            part,
            created_part,
            id,
            target,
            conformance,
        } => json!({
            "kind": "RestoreOfficeDocumentRelationship",
            "part": part,
            "created_part": created_part,
            "id": id,
            "target": target,
            "conformance": format!("{conformance:?}"),
        }),
        Repair::RestoreMimetype { part, media_type } => json!({
            "kind": "RestoreMimetype", "part": part, "media_type": media_type,
        }),
    }
}

fn hidden(places: &Places<'_>, found: &Finding) -> Value {
    let (field, object) = match found.target {
        SlideOverflowTarget::Object(id) => (None, Some(id)),
        SlideOverflowTarget::Field(kind) => (Some(format!("{kind:?}")), None),
    };
    let mut value = json!({
        "cause": variant(&found.cause),
        "slide": places.slide(found.slide),
        "object": object.map(|id| places.object(id)),
        "field": field,
        "text": found.text.as_ref().map(|text| json!({
            "bytes": bytes(&text.bytes), "marker": text.marker,
        })),
        "hidden": found.hidden.map(|extent| format!("{extent:?}")),
    });
    match &found.cause {
        Cause::Covered { by, animated } => {
            value["by"] = places.object(*by);
            value["animated"] = (*animated).into();
        }
        Cause::OutsideSlide { animated } => value["animated"] = (*animated).into(),
        Cause::EngineTruncation {
            boundary: Boundary::Group(id),
            ..
        } => value["group"] = places.object(*id),
        Cause::UnreadableCover { error } => value["reason"] = variant(error).into(),
        Cause::EngineTruncation { .. } | Cause::SourceClip | Cause::ReferenceOverflow { .. } => {}
    }
    value
}

/// Cut, off-slide and covered content of a presentation. It informs and never makes a file invalid.
fn visibility(args: &Args, opened: &Opened, snapshot: &Snapshot) -> Result<Value> {
    if opened.session.input(opened.id)?.app() != DocumentApp::Show {
        return Ok(Value::Null);
    }
    let places = Places::new(snapshot);
    let mut typeface = Typeface::load(args, opened)?;
    Ok(
        match inspect_visibility(snapshot, &mut typeface.fonts, &[]) {
            Ok(found) => json!({
                "status": "ok",
                "findings": found.iter().map(|f| hidden(&places, f)).collect::<Vec<_>>(),
            }),
            Err(error) => json!({
                "status": "error", "error": places.locate(error.into()).json(),
            }),
        },
    )
}

/// Check that a file opens completely and that the kernel can write it back.
pub fn run(args: &Args, cancel: &Cancel) -> Result<(Value, bool)> {
    let key = credential(args, cancel)?;
    let key = key.as_ref().map(|k| k.as_slice());
    let source = Source::read(&args.inputs[0], args, cancel)?;
    let origin = json!({ "sha256": source.sha256, "size": source.bytes.len() });
    if let Some(path) = args.path("--repair") {
        let fixed = repair_copy(&source.bytes)?;
        let output = Output {
            path,
            bytes: fixed.bytes,
        };
        publish(std::slice::from_ref(&output), cancel)?;
        let value = json!({
            "source": origin,
            "valid": false,
            "repairs": fixed.repairs.iter().map(repair).collect::<Vec<_>>(),
            "missing": fixed.missing,
            "outputs": [describe(&output)],
        });
        return Ok((value, true));
    }
    let opened = Opened::new(&source, key)?;
    let snapshot = opened.snapshot()?;
    let places = Places::new(&snapshot);
    let load = opened.session.load_progress(opened.id)?;
    let complete = snapshot.model().check_complete().is_ok()
        && !matches!(load.compatibility, CheckProgress::Loading(_));
    cancel.check()?;
    let written = match writes_back(&opened, key) {
        Err(failure) if matches!(failure.code, Code::ResourceLimit | Code::InternalError) => {
            return Err(failure);
        }
        other => other,
    };
    let blocking = snapshot.model().diagnostics().any(|d| d.blocks_save);
    let conflict = source.probe().is_ok_and(|probe| probe.extension_conflict);
    let valid = complete && !blocking && written.is_ok();
    let visibility = visibility(args, &opened, &snapshot)?;
    let value = json!({
        "source": origin,
        "valid": valid,
        "format": format(opened.session.input(opened.id)?),
        "extension_conflict": conflict,
        "complete": complete,
        "blocks_save": blocking,
        "round_trip": match written {
            Ok(()) => json!({ "status": "ok" }),
            Err(failure) => json!({
                "status": "error", "error": places.locate(failure).json(),
            }),
        },
        "document": summary(&opened, &snapshot)?,
        "diagnostics": places.diagnostics(),
        "visibility": visibility,
    });
    Ok((value, valid))
}

fn writes_back(opened: &Opened, key: Option<&[u8]>) -> Result<()> {
    let snapshot = opened.snapshot()?;
    let bytes = opened.session.encode(&snapshot, eoc::SaveTarget::NewFile)?;
    let mut again = eoc::Session::default();
    let id = match key {
        Some(key) => again.open_encrypted_bytes(&bytes, key)?,
        None => again.open_bytes(&bytes)?,
    };
    let copy = again.document(id)?.snapshot()?;
    let count = |snapshot: &eoc::model::Snapshot| {
        let model = snapshot.model();
        (model.order().len(), model.slides().len())
    };
    if count(&copy) != count(&snapshot) {
        return Err(Failure::new(Code::Unsupported, "RoundTripMismatch"));
    }
    Ok(())
}
