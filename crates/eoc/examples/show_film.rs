//! Plays every page of a deck from its start and writes the frames, to lay beside a film of the same
//! deck from bench/office/powerpoint_video.ps1. bench/office/powerpoint_film.py compares both.
//!
//! Usage: `show_film <deck> <new file> <frames a page> [first page]`
//!
//! The file holds 480 by 270 pixels of RGB for each frame. Pages that cannot be painted are listed.

use std::error::Error;
use std::fmt::Debug;
use std::fs::{self, File};
use std::io::{BufWriter, Write};

use eoc::Session;
use eoc::export::image::{ColorMode, ImageOptions};
use eoc::export::show::{Options, Output};
use eoc::model::SlideSize;
use eoc::show::timeline::Timeline;

type Outcome<T> = Result<T, Box<dyn Error>>;

const WIDTH: u64 = 480;
const EMU_PER_INCH: u64 = 914_400;
/// PowerPoint exports thirty frames a second in steps of 33 ms.
const STEP_MS: u64 = 33;

fn failed(error: impl Debug) -> Box<dyn Error> {
    format!("{error:?}").into()
}

fn main() -> Outcome<()> {
    let arguments: Vec<_> = std::env::args().skip(1).collect();
    let [deck, target, frames, rest @ ..] = arguments.as_slice() else {
        return Err("show_film <deck> <new file> <frames a page> [first page]".into());
    };
    let frames: u64 = frames.parse()?;
    let first: usize = rest.first().map_or(Ok(1), |page| page.parse())?;
    let mut session = Session::default();
    let id = session.open_bytes(&fs::read(deck)?).map_err(failed)?;
    let state = session
        .document(id)
        .and_then(|document| document.snapshot())
        .map_err(failed)?;
    let model = state.model();
    let SlideSize { width_emu, .. } = model.slide_size().ok_or("no page size")?;
    let options = ImageOptions {
        dpi: u32::try_from(WIDTH * EMU_PER_INCH / width_emu)?,
        background: [255; 4],
        color: ColorMode::Color,
    };
    let mut fonts = session.document_fonts(id).map_err(failed)?;
    fonts.discover_system();
    let mut out = BufWriter::new(File::create_new(target)?);
    for (index, &slide) in model.slides().iter().enumerate().skip(first - 1) {
        let list = Options::default();
        let timeline = Timeline::new(&state, slide).map_err(failed)?;
        let mut painted = 0;
        let mut paint = || -> Outcome<()> {
            let mut output = Output::new(&state, &[slide], &mut fonts, &list).map_err(failed)?;
            while painted < frames {
                let frame = timeline.sample(painted * STEP_MS).map_err(failed)?;
                let image = output
                    .frame_image(&frame, None, &options, &mut || false)
                    .map_err(failed)?;
                out.write_all(&image.pixels)?;
                painted += 1;
            }
            Ok(())
        };
        if let Err(error) = paint() {
            println!("page {} {error}", index + 1);
            for _ in painted..frames {
                out.write_all(&vec![0; (WIDTH * WIDTH * 9 / 16 * 3) as usize])?;
            }
        }
    }
    out.flush()?;
    Ok(())
}
