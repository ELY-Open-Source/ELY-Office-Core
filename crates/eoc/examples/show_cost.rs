//! Time and result digest of every presentation stage: show_cost <file> <rounds> <font>...
//! For an instruction counter, show_cost <file> open|save|reopen runs only the stages up to that one, once.
use std::error::Error;
use std::fmt::Debug;
use std::num::NonZeroU64;
use std::time::Instant;

use eoc::export::PageSelection;
use eoc::export::image::{Format, ImageOptions, PageSet};
use eoc::export::show::{Options, Output};
use eoc::model::{BatchEdit, Drawing, EditTarget, Object, Shape, SlideId, Snapshot};
use eoc::render::{
    CpuTile, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, Layout, Viewport, decode_picture,
    layout_slide_text, picture_data,
};
use eoc::show::preview::{Layer, compose};
use eoc::show::timeline::{Timeline, Trigger};
use eoc::text::Fonts;
use eoc::{SavePlan, SaveTarget, Session};
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

fn fail(error: impl Debug) -> Box<dyn Error> {
    format!("{error:?}")
        .chars()
        .take(200)
        .collect::<String>()
        .into()
}

fn digest(hash: Sha256) -> String {
    let bytes = hash.finalize();
    bytes.iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Runs one stage `rounds` times. Every round must give the same bytes.
fn stage<T>(
    name: &str,
    rounds: usize,
    mut run: impl FnMut() -> Result<T>,
    mut seen: impl FnMut(&T, &mut Sha256),
) -> Result<T> {
    let mut times = Vec::new();
    let mut found: Option<String> = None;
    loop {
        let start = Instant::now();
        let value = run().map_err(|error| format!("{name}: {error}"))?;
        times.push(start.elapsed().as_secs_f64() * 1000.);
        let mut hash = Sha256::new();
        seen(&value, &mut hash);
        let now = digest(hash);
        if found.get_or_insert_with(|| now.clone()) != &now {
            return Err(format!("{name}: rounds differ").into());
        }
        if times.len() == rounds {
            let first = times[0];
            times.sort_by(f64::total_cmp);
            let at = |q: usize| times[(times.len() * q).div_ceil(100).max(1) - 1];
            println!(
                "{name:<28} n={rounds:<4} first={first:9.3} P50={:9.3} P95={:9.3} {now}",
                at(50),
                at(95),
            );
            return Ok(value);
        }
    }
}

fn silent<T>(_: &T, _: &mut Sha256) {}

fn dpi(snapshot: &Snapshot, width: u64) -> Result<u32> {
    let size = snapshot.model().slide_size().ok_or("size")?;
    Ok(((width * 914_400 + size.width_emu / 2) / size.width_emu) as u32)
}

fn picture(snapshot: &Snapshot, fonts: &mut Fonts, page: SlideId, dpi: u32) -> Result<Vec<u8>> {
    let options = Options {
        hidden: true,
        ..Options::default()
    };
    let mut output = Output::new(snapshot, &[page], fonts, &options).map_err(fail)?;
    let image = output
        .image(0, dpi, [255; 4], &mut || false)
        .map_err(fail)?;
    Ok(image.rgba)
}

fn draws(snapshot: &Snapshot, page: SlideId) -> Result<Vec<Draw>> {
    let model = snapshot.model();
    let layers = model.slide_layers_by_page().map_err(fail)?;
    let mut found = Vec::new();
    for layer in &layers[&page] {
        let drawing = matches!(model.object(layer.id).map_err(fail)?, Object::Drawing(_));
        if layer.parent.is_none() && drawing {
            found.push(Draw::Drawing {
                id: layer.id,
                angle: 0,
                rgba: [0, 0, 0, 255],
            });
        }
    }
    Ok(found)
}

fn viewport(snapshot: &Snapshot, width: u32) -> Result<(Layout, Viewport)> {
    let size = snapshot.model().slide_size().ok_or("size")?;
    let height = (u64::from(width) * size.height_emu / size.width_emu) as u32;
    let zoom = f64::from(width) * EMU_PER_LOGICAL_PX as f64 / size.width_emu as f64;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(size.width_emu).ok_or("width")?,
        content_height_emu: NonZeroU64::new(size.height_emu).ok_or("height")?,
    };
    Ok((
        layout,
        Viewport::new(width, height, zoom, 1.).map_err(fail)?,
    ))
}

fn whole(view: Viewport) -> DeviceRect {
    DeviceRect {
        x: 0,
        y: 0,
        width: view.width(),
        height: view.height(),
    }
}

/// The parts of the first picture of one page.
fn split(snapshot: &Snapshot, fonts: &mut Fonts, page: SlideId, rounds: usize) -> Result<()> {
    let model = snapshot.model();
    let (layout, view) = viewport(snapshot, 1920)?;
    let draws = draws(snapshot, page)?;
    let mut boxes = Vec::new();
    let mut pictures = Vec::new();
    for draw in &draws {
        let Draw::Drawing { id, .. } = *draw else {
            continue;
        };
        if let Object::Drawing(Drawing { shape, .. }) = model.object(id).map_err(fail)? {
            match shape {
                Shape::TextBox(_) => boxes.push(id),
                Shape::Picture(picture) => pictures.push(picture),
                _ => {}
            }
        }
    }
    stage(
        "page.inheritance",
        rounds,
        || {
            let boxes = boxes.iter().map(|&id| model.presented_box(id));
            boxes
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(fail)
        },
        silent,
    )?;
    stage(
        "page.text_layout",
        rounds,
        || {
            for &id in &boxes {
                let content = model.presented_box(id).map_err(fail)?;
                layout_slide_text(fonts, &content).map_err(fail)?;
            }
            Ok(())
        },
        silent,
    )?;
    stage(
        "page.decode",
        rounds,
        || {
            for picture in &pictures {
                decode_picture(&picture.data).map_err(fail)?;
            }
            Ok(())
        },
        silent,
    )?;
    stage(
        "page.scene",
        rounds,
        || {
            let options = Options::default();
            Output::new(snapshot, &[page], fonts, &options)
                .map(drop)
                .map_err(fail)
        },
        silent,
    )?;
    let list = stage(
        "page.display_list",
        rounds,
        || DisplayList::with_fonts(snapshot, 0, layout, view, &draws, fonts).map_err(fail),
        silent,
    )?;
    stage(
        "page.paint_tiles",
        rounds,
        || list.paint(whole(view), usize::MAX).map_err(fail),
        |tile: &CpuTile, hash| hash.update(tile.pixels()),
    )?;
    Ok(())
}

fn motion(
    snapshot: &Snapshot,
    fonts: &mut Fonts,
    page: SlideId,
    rounds: usize,
    width: u32,
) -> Result<()> {
    let mut timeline = Timeline::new(snapshot, page).map_err(fail)?;
    timeline.trigger(Trigger::Advance, 0).map_err(fail)?;
    let frame = stage(
        "motion.sample",
        rounds * 10,
        || timeline.sample(1000).map_err(fail),
        silent,
    )?;
    let model = snapshot.model();
    let (layout, view) = viewport(snapshot, width)?;
    let (moving, still): (Vec<_>, Vec<_>) = draws(snapshot, page)?.into_iter().partition(
        |draw| matches!(draw, Draw::Drawing { id, .. } if frame.layers.keys().any(|k| k.0 == *id)),
    );
    let mut paint = |draws: &[Draw], tight: bool| -> Result<CpuTile> {
        let list =
            DisplayList::with_fonts(snapshot, 0, layout, view, draws, fonts).map_err(fail)?;
        let area = match list.commands() {
            [only] if tight => only.device_bounds(view).ok_or("outside")?,
            _ => whole(view),
        };
        list.paint(area, usize::MAX).map_err(fail)
    };
    let below = paint(&still, false)?;
    let mut tiles = Vec::new();
    for draw in &moving {
        let Draw::Drawing { id, .. } = *draw else {
            continue;
        };
        let Some(key) = frame.layers.keys().find(|key| key.0 == id) else {
            continue;
        };
        let shape = model.slide_geometry(id).map_err(fail)?;
        let bounds = shape.visible_bounds.unwrap_or(shape.bounds);
        tiles.push((paint(std::slice::from_ref(draw), true)?, *key, bounds));
    }
    let mut count = tiles.len();
    let mut best = 0;
    while count > 0 && count <= 4096 {
        let mut layers = vec![Layer::Static(&below)];
        layers.extend(
            tiles
                .iter()
                .cycle()
                .take(count)
                .map(|(tile, target, bounds)| Layer::Animated {
                    tile,
                    target: *target,
                    bounds: *bounds,
                }),
        );
        let start = Instant::now();
        stage(
            &format!("motion.compose.{width}.{count}"),
            rounds,
            || compose(&frame, &layers).map_err(fail),
            |pixels: &Vec<u8>, hash| hash.update(pixels),
        )?;
        // The digest adds to this, so the step only decides when to stop climbing.
        if start.elapsed().as_secs_f64() * 1000. / rounds as f64 > 60. {
            break;
        }
        best = count;
        count *= 2;
    }
    println!("motion.climbed.{width} objects={best}");
    let options = ImageOptions {
        dpi: dpi(snapshot, u64::from(width))?,
        ..ImageOptions::default()
    };
    let settings = Options::default();
    let mut output = Output::new(snapshot, &[page], fonts, &settings).map_err(fail)?;
    stage(
        &format!("motion.frame_image.{width}"),
        rounds,
        || {
            output
                .frame_image(&frame, None, &options, &mut || false)
                .map_err(fail)
        },
        |image, hash| hash.update(&image.pixels),
    )?;
    Ok(())
}

fn edit_text(session: &Session<'_>, snapshot: &Snapshot) -> Result<Snapshot> {
    let model = snapshot.model();
    let first = model.order().iter().copied().find(|&id| {
        matches!(
            model.object(id),
            Ok(Object::Drawing(Drawing { shape: Shape::TextBox(text), .. })) if text.len() > 8
        )
    });
    let edit = BatchEdit::Text {
        target: EditTarget::Object(first.ok_or("no text")?),
        bytes: 0..0,
        value: "i",
    };
    session
        .document(snapshot.version().document)
        .map_err(fail)?
        .edit_batch(snapshot.version(), &[edit])
        .map_err(fail)
}

fn save(session: &Session<'_>, snapshot: &Snapshot) -> Result<Vec<u8>> {
    match session
        .prepare_save(snapshot, SaveTarget::NewFile)
        .map_err(fail)?
    {
        SavePlan::Write(data) => Ok(data),
        SavePlan::Unchanged => Err("unchanged".into()),
    }
}

fn once(bytes: &[u8], last: &str) -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).map_err(fail)?;
    if last != "open" {
        let snapshot = session.document(id).map_err(fail)?.snapshot();
        let edited = edit_text(&session, &snapshot.map_err(fail)?)?;
        let saved = save(&session, &edited)?;
        println!("saved {}", saved.len());
        if last == "reopen" {
            session.open_bytes(&saved).map_err(fail)?;
        }
    }
    println!("ledger peak={}", session.ledger().usage().peak);
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [file, rounds, paths @ ..] = args.as_slice() else {
        return Err("show_cost <file> <rounds> <font>...".into());
    };
    let bytes = std::fs::read(file)?;
    if matches!(rounds.as_str(), "open" | "save" | "reopen") {
        return once(&bytes, rounds);
    }
    let rounds: usize = rounds.parse()?;
    let few = rounds.div_ceil(5);
    stage(
        "open",
        few,
        || {
            let mut session = Session::default();
            session.open_bytes(&bytes).map_err(fail)?;
            Ok(session)
        },
        silent,
    )?;
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).map_err(fail)?;
    let media: Vec<String> = session
        .parts(id)
        .map_err(fail)?
        .filter(|part| part.name.ends_with(".jpg") || part.name.ends_with(".png"))
        .map(|part| part.name.to_owned())
        .collect();
    stage(
        "open.pictures",
        few,
        || {
            for name in &media {
                picture_data(session.part(id, name).map_err(fail)?.into()).map_err(fail)?;
            }
            Ok(())
        },
        silent,
    )?;
    let mut fonts = stage(
        "fonts.load",
        few,
        || {
            let mut fonts = session.document_fonts(id).map_err(fail)?;
            for path in paths {
                fonts.load_file(path.as_ref()).map_err(fail)?;
            }
            Ok(fonts)
        },
        silent,
    )?;
    let snapshot = session
        .document(id)
        .map_err(fail)?
        .snapshot()
        .map_err(fail)?;
    let full = dpi(&snapshot, 1920)?;
    let slides = snapshot.model().slides().to_vec();
    let mut drawable = Vec::new();
    for &page in &slides {
        match Output::new(&snapshot, &[page], &mut fonts, &Options::default()) {
            Ok(_) => drawable.push(page),
            Err(error) => println!("refused page={page:?} {error:?}"),
        }
    }
    println!("pages={} drawable={}", slides.len(), drawable.len());
    split(
        &snapshot,
        &mut fonts,
        drawable[drawable.len().min(3) - 1],
        rounds,
    )?;
    for (name, dpi) in [("1080p", full), ("2160p", full * 2)] {
        stage(
            &format!("page.picture.{name}"),
            rounds,
            || {
                picture(
                    &snapshot,
                    &mut fonts,
                    drawable[drawable.len().min(3) - 1],
                    dpi,
                )
            },
            |pixels: &Vec<u8>, hash| hash.update(pixels),
        )?;
    }
    let far = drawable[drawable.len().saturating_sub(2)];
    for name in ["jump.first", "jump.repeated"] {
        let rounds = if name == "jump.first" { 1 } else { rounds };
        stage(
            name,
            rounds,
            || picture(&snapshot, &mut fonts, far, full),
            |pixels: &Vec<u8>, hash| hash.update(pixels),
        )?;
    }
    for (name, dpi) in [("pages.turn", full), ("pages.thumbnails", full / 6)] {
        stage(
            name,
            few,
            || {
                let mut all = Vec::new();
                for &page in &drawable {
                    all.push(picture(&snapshot, &mut fonts, page, dpi)?);
                }
                Ok(all)
            },
            |all: &Vec<Vec<u8>>, hash| all.iter().for_each(|pixels| hash.update(pixels)),
        )?;
    }
    let selection = PageSelection::default();
    stage(
        "export.images",
        few,
        || {
            let output = Output::new(&snapshot, &drawable, &mut fonts, &Options::default());
            let mut pages = PageSet::slides(output.map_err(fail)?, &selection).map_err(fail)?;
            let options = ImageOptions {
                dpi: full,
                ..ImageOptions::default()
            };
            let mut all = Vec::new();
            for index in 0..drawable.len() {
                let image = pages.image(index, &options, &mut || false).map_err(fail)?;
                let mut data = Vec::new();
                image
                    .encode(Format::Png, &mut data, &mut || false)
                    .map_err(fail)?;
                all.push(data);
            }
            Ok(all)
        },
        |all: &Vec<Vec<u8>>, hash| all.iter().for_each(|data| hash.update(data)),
    )?;
    stage(
        "export.pdf",
        few,
        || {
            Output::new(&snapshot, &drawable, &mut fonts, &Options::default())
                .map_err(fail)?
                .pdf(&mut || false)
                .map_err(fail)
        },
        |data: &Vec<u8>, hash| hash.update(data),
    )?;
    let moving = drawable
        .iter()
        .find(|&&page| {
            let steps = snapshot.model().slide_animations(page);
            steps.is_ok_and(|steps| steps.len() > 1)
        })
        .copied();
    if let Some(page) = moving {
        for width in [1920, 3840] {
            motion(&snapshot, &mut fonts, page, rounds, width)?;
        }
    }
    let edit = Instant::now();
    let edited = edit_text(&session, &snapshot)?;
    println!("edit.text {:.3} ms", edit.elapsed().as_secs_f64() * 1000.);
    stage(
        "save.edited",
        few,
        || save(&session, &edited),
        |data: &Vec<u8>, hash| hash.update(data),
    )?;
    let usage = session.ledger().usage();
    println!("ledger bytes={} peak={}", usage.bytes, usage.peak);
    Ok(())
}
