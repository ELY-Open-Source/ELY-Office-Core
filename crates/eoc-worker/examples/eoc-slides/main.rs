//! eoc-slides <out-dir> [NAME=FAMILY...] <file...>: text lines in slide points as JSON and every slide as an
//! editing view draws it at 144 DPI. NAME=FAMILY draws an absent font with an installed one.
use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;

use eoc::export::image::{Format, PageImage, PixelLayout};
use eoc::export::screen::Stage;
use eoc::export::show::{Options, Output};
use eoc::model::memory::Room;
use eoc::model::{Drawing, Model, Object, ObjectId, Shape, Snapshot};
use eoc::render::layout_slide_text;
use eoc::text::{Fonts, LineBox};
use eoc::{DocumentApp, Session};
use serde_json::{Value, json};

const POINT: f64 = 12_700.;
const DPI: u32 = 144;
/// Pixels per EMU.
const SCALE: f64 = DPI as f64 / 914_400.;

fn debug(error: impl std::fmt::Debug) -> String {
    format!("{error:?}")
}

fn points([x, y]: [f64; 2]) -> [f64; 2] {
    [x / POINT, y / POINT]
}

/// The families that draw a line, in alphabetical order.
fn families(fonts: &Fonts, line: &LineBox) -> BTreeSet<String> {
    let faces = line.clusters.iter().filter(|c| !c.glyphs.is_empty());
    faces
        .filter_map(|c| fonts.info(c.font).ok()?.names.first().cloned())
        .collect()
}

fn text(model: &Model, fonts: &mut Fonts, id: ObjectId) -> Result<Value, String> {
    let mut content = model.presented_box(id).map_err(debug)?;
    if content.text().is_empty() {
        return Ok(Value::Null);
    }
    let zoom = model.slide_zoom(id).map_err(debug)?;
    content.width = (content.width as f64 * zoom[0]).round().max(1.) as u64;
    content.height = (content.height as f64 * zoom[1]).round().max(1.) as u64;
    let layout = layout_slide_text(fonts, &content).map_err(debug)?;
    let frame = model.slide_transform(id).map_err(debug)?;
    let lines: Vec<_> = layout
        .lines
        .iter()
        .map(|line| {
            let (left, top) = (line.x as f64, line.y as f64);
            let (right, bottom) = (left + line.width as f64, top + line.height as f64);
            let corners = [[left, top], [right, top], [right, bottom], [left, bottom]]
                .map(|[x, y]| points(frame.apply([x / zoom[0], y / zoom[1]])));
            json!({
                "text": &content.text()[line.bytes.clone()],
                "paragraph": line.paragraph,
                "corners": corners,
                "fonts": families(fonts, &line.payload.line),
                "overflow": line.overflow,
            })
        })
        .collect();
    Ok(json!({
        "size": points([layout.width as f64, layout.height as f64]),
        "scale": layout.scale,
        "lines": lines,
    }))
}

fn slides(snapshot: &Snapshot, fonts: &mut Fonts) -> Result<Vec<Value>, String> {
    let model = snapshot.model();
    let mut pages = Vec::new();
    for &page in model.slides() {
        let mut shapes = Vec::new();
        for layer in model.slide_layers(page).map_err(debug)? {
            let id = layer.id;
            // The data sheet of a chart belongs to the slide but has no place on it.
            if matches!(model.object(id), Ok(Object::Table(_)))
                && model.slide_frame(id).map_err(debug)?.is_none()
            {
                continue;
            }
            let geometry = model.slide_geometry(id).map_err(debug)?;
            let written = matches!(
                model.object(id),
                Ok(Object::Drawing(Drawing {
                    shape: Shape::TextBox(_),
                    ..
                }))
            );
            shapes.push(json!({
                "name": model.slide_object_settings(id).map_err(debug)?.name,
                "depth": layer.depth,
                "corners": geometry.corners_emu.map(points),
                "text": if written { text(model, fonts, id).unwrap_or_else(|error| json!({ "error": error })) } else { Value::Null },
            }));
        }
        pages.push(json!({ "shapes": shapes }));
    }
    Ok(pages)
}

fn write(file: &Path, out: &Path, aliases: &[(&str, &str)]) -> Result<(), String> {
    let data = std::fs::read(file).map_err(debug)?;
    let mut session = Session::default();
    let id = session.open_bytes(&data).map_err(debug)?;
    if session.input(id).map_err(debug)?.app() != DocumentApp::Show {
        return Err("not a presentation".into());
    }
    let document = session.document(id).map_err(debug)?;
    let snapshot = document.snapshot().map_err(debug)?;
    let mut fonts = session.document_fonts(id).map_err(debug)?;
    fonts.discover_system();
    for (name, family) in aliases {
        fonts.alias(name, family).map_err(debug)?;
    }
    let stem = file.file_stem().ok_or("no file name")?.to_string_lossy();
    let folder = out.join(stem.as_ref());
    std::fs::create_dir_all(&folder).map_err(debug)?;
    let mut never = || false;
    let pages = snapshot.model().slides();
    let options = Options {
        hidden: true,
        ..Options::default()
    };
    // An export refuses the whole deck for one object, so its reason is a fact of its own.
    let export = Output::new_until(&snapshot, pages, &mut fonts, &options, &mut never)
        .map(drop)
        .map_err(debug);
    let mut refused = Vec::new();
    for (index, &slide) in pages.iter().enumerate() {
        let drawn = Stage::new(&snapshot, slide, &mut fonts, SCALE, None, &mut never);
        let image = match drawn {
            Ok(stage) => stage.into_image(),
            Err(error) => {
                refused.push(json!([index + 1, debug(error)]));
                continue;
            }
        };
        let image = PageImage {
            width: image.width,
            height: image.height,
            dpi: DPI,
            background: [255; 4],
            layout: PixelLayout::Rgba,
            pixels: image.rgba,
            room: Room::default(),
        };
        let mut bytes = Vec::new();
        image
            .encode(Format::Png, &mut bytes, &mut never)
            .map_err(debug)?;
        let name = folder.join(format!("{:03}.png", index + 1));
        std::fs::write(name, bytes).map_err(debug)?;
    }
    let record = json!({
        "slides": slides(&snapshot, &mut fonts)?,
        "export_refused": export.err(),
        "not_drawn": refused,
    });
    std::fs::write(out.join(format!("{stem}.json")), record.to_string()).map_err(debug)?;
    println!("{stem} {} slides", pages.len());
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some((out, rest)) = args.split_first() else {
        return ExitCode::from(2);
    };
    let (aliases, files): (Vec<_>, Vec<_>) = rest.iter().partition(|arg| arg.contains('='));
    let aliases: Vec<_> = aliases
        .iter()
        .filter_map(|arg| arg.split_once('='))
        .collect();
    if files.is_empty() {
        return ExitCode::from(2);
    }
    let mut failed = false;
    for file in files {
        if let Err(error) = write(Path::new(file), Path::new(out), &aliases) {
            eprintln!("{file}: {error}");
            failed = true;
        }
    }
    ExitCode::from(u8::from(failed))
}
