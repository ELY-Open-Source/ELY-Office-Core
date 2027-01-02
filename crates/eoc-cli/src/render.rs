use std::path::PathBuf;

use eoc::DocumentApp;
use eoc::export::batch::Target;
use eoc::export::image::{Format, ImageOptions};
use eoc::export::show::{Entrance, FrameError, Options, Output as Slides};
use eoc::model::Snapshot;
use serde_json::{Value, json};

use crate::args::{Args, ranges};
use crate::calc::Settings;
use crate::cancel::Cancel;
use crate::error::{Code, Failure, Result, Site};
use crate::input::{Opened, Source, credential, read};
use crate::pages::{self, Typeface};
use crate::places::Places;
use crate::playback::{Moment, Script, play};
use crate::store::{Output, describe, publish};

const DPI: u32 = 96;
const QUALITY: u8 = 90;
const WHITE: [u8; 4] = [255; 4];

impl From<FrameError> for Failure {
    fn from(error: FrameError) -> Self {
        match error {
            FrameError::Output(source) => source.into(),
            FrameError::Compose(source) => source.into(),
            FrameError::Transition(source) => source.into(),
            FrameError::Morph(source) => source.into(),
            FrameError::UnsupportedPart(id) => {
                Self::new(Code::Unsupported, "UnsupportedPart").at(Site::Object(id))
            }
        }
    }
}

fn rgba(text: &str) -> Option<[u8; 4]> {
    if text == "transparent" {
        return Some([0; 4]);
    }
    if text.len() != 8 {
        return None;
    }
    Some(u32::from_str_radix(text, 16).ok()?.to_be_bytes())
}

/// Draw every sampled slide. Black, ended and closed shows have a state but no picture.
fn frames(
    snapshot: &Snapshot,
    moments: &[Moment],
    typeface: &mut Typeface,
    picture: &ImageOptions,
    format: Format,
    cancel: &Cancel,
) -> Result<Vec<Option<Vec<u8>>>> {
    let mut shown = Vec::new();
    for moment in moments {
        let from = moment.entrance.as_ref().map(|(frame, ..)| frame.slide);
        for id in moment.frame.iter().map(|frame| frame.slide).chain(from) {
            if !shown.contains(&id) {
                shown.push(id);
            }
        }
    }
    if shown.is_empty() {
        return Ok(moments.iter().map(|_| None).collect());
    }
    let options = Options {
        hidden: true,
        ..Options::default()
    };
    let mut hook = || cancel.requested();
    let mut output = Slides::new_until(snapshot, &shown, &mut typeface.fonts, &options, &mut hook)?;
    let places = Places::new(snapshot);
    moments
        .iter()
        .map(|moment| {
            let Some(frame) = &moment.frame else {
                return Ok(None);
            };
            let entrance = moment
                .entrance
                .as_ref()
                .map(|(from, transition, elapsed_ms)| Entrance {
                    from,
                    transition,
                    elapsed_ms: *elapsed_ms,
                });
            let image = output
                .frame_image(frame, entrance, picture, &mut hook)
                .map_err(|error| places.locate(error.into()).with("at_ms", moment.at_ms))?;
            let mut bytes = Vec::new();
            image.encode(format, &mut bytes, &mut hook)?;
            Ok(Some(bytes))
        })
        .collect()
}

pub fn run(args: &Args, cancel: &Cancel) -> Result<Value> {
    let directory: PathBuf = args.required("--out-dir", args.path("--out-dir"))?;
    let quality = args
        .read("--quality", |v| {
            v.parse().ok().filter(|v| (1..=100).contains(v))
        })?
        .unwrap_or(QUALITY);
    let format = args
        .read("--as", |v| match v {
            "png" => Some(Some(Format::Png)),
            "jpeg" => Some(Some(Format::Jpeg(quality))),
            "pdf" => Some(None),
            _ => None,
        })?
        .unwrap_or(Some(Format::Png));
    let picture = ImageOptions {
        dpi: args
            .read("--dpi", |v| v.parse().ok().filter(|v| *v > 0))?
            .unwrap_or(DPI),
        background: args.read("--background", rgba)?.unwrap_or(WHITE),
        ..ImageOptions::default()
    };
    let ranges = args.read("--pages", ranges)?;
    let samples = args.read("--at", |v| v.split(',').map(|v| v.parse().ok()).collect())?;
    let script = match (args.all("--script").first(), samples) {
        (Some(_), Some(_)) => return Err(Failure::argument("SamplesGivenTwice")),
        (Some(path), None) => Some(Script::read(&read(path, cancel)?)?),
        (None, Some(samples)) => Some(Script::at(samples)?),
        (None, None) => None,
    };
    if script.is_some() && (ranges.is_some() || format.is_none()) {
        return Err(Failure::argument("PagesWithSamples"));
    }
    let key = credential(args, cancel)?;
    let source = Source::read(&args.inputs[0], args, cancel)?;
    let opened = Opened::new(&source, key.as_ref().map(|k| k.as_slice()))?;
    let app = opened.session.input(opened.id)?.app();
    let mut outputs = Vec::new();
    let mut items = Vec::new();
    let mut add = |name: String, bytes, detail: Value| {
        let output = Output {
            path: directory.join(name),
            bytes,
        };
        let mut item = describe(&output);
        if let (Value::Object(item), Value::Object(detail)) = (&mut item, detail) {
            item.extend(detail);
        }
        items.push(item);
        outputs.push(output);
    };
    let stem = &source.stem;
    let mut states = Vec::new();
    let report = if let (Some(script), Some(format)) = (&script, format) {
        if app != DocumentApp::Show {
            return Err(Failure::new(Code::Unsupported, "NotAPresentation"));
        }
        let snapshot = opened.snapshot()?;
        let mut typeface = Typeface::load(args, &opened)?;
        let moments = play(&snapshot, script, cancel)?;
        let images = frames(&snapshot, &moments, &mut typeface, &picture, format, cancel)?;
        for (moment, image) in moments.into_iter().zip(images) {
            if let Some(bytes) = image {
                let name = format!("{stem}-{:08}ms.{}", moment.at_ms, format.extension());
                add(name, bytes, json!({ "at_ms": moment.at_ms }));
            }
            states.push(moment.state);
        }
        json!({
            "font_versions": typeface.versions(),
            "font_failures": typeface.failures,
        })
    } else {
        let settings = Settings::read(args)?;
        let ranges = ranges.unwrap_or_default();
        let target = match format {
            Some(format) => Target::Images {
                options: picture,
                format,
            },
            None => Target::Pdf(Default::default()),
        };
        let prepared = pages::prepare(args, &opened, &settings, &ranges, target, (), cancel);
        let (files, report) = pages::encode(prepared.map_err(|f| opened.locate(f))?, cancel)?;
        let extension = format.map_or("pdf", Format::extension);
        for page in files {
            let (name, detail) = match page.number {
                Some(n) => (format!("{stem}-{n:04}.{extension}"), json!({ "page": n })),
                None => (format!("{stem}.{extension}"), json!({})),
            };
            add(name, page.bytes, detail);
        }
        report
    };
    publish(&outputs, cancel)?;
    Ok(json!({
        "source": { "sha256": source.sha256, "size": source.bytes.len() },
        "revision": opened.snapshot()?.version().revision,
        "dpi": picture.dpi,
        "states": states,
        "layout": report,
        "outputs": items,
    }))
}
