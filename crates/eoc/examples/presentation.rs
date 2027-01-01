//! Opens a presentation, replaces text, plays it on a caller's clock, draws the slides and saves a copy.
//!
//! Usage: `presentation <input> <new directory> [font directory]`

use std::error::Error;
use std::ffi::OsString;
use std::fmt::Debug;
use std::fs;
use std::path::Path;

use eoc::export::PageSelection;
use eoc::export::image::{Format, ImageOptions, PageSet};
use eoc::export::show::{Options, Output};
use eoc::show::session::{Command, Mode, Show, Start, Targets};
use eoc::{Engine, FindScope, Limits, SaveTarget, Search, SearchOptions, Session};

type Outcome<T> = Result<T, Box<dyn Error>>;

fn failed(error: impl Debug) -> Box<dyn Error> {
    format!("{error:?}").into()
}

pub fn run(input: &Path, folder: &Path, fonts: Option<&Path>) -> Outcome<String> {
    fs::create_dir(folder)?;
    let engine = Engine::new(Limits::default()).map_err(failed)?;
    let mut session: Session<'static> = engine.session();
    let id = session.open_bytes(&fs::read(input)?).map_err(failed)?;
    let document = session.document(id).map_err(failed)?;
    let opened = document.snapshot().map_err(failed)?;
    let search = Search::new("R-17", SearchOptions::default()).map_err(failed)?;
    let (edited, count) = session
        .replace_all(
            opened.version(),
            &search,
            FindScope::Document,
            "R-18",
            || false,
        )
        .map_err(failed)?;

    // A show keeps its snapshot. Later edits do not reach the audience. Time comes from the caller.
    let screens = Targets {
        audience: 1,
        presenter: None,
    };
    let mut show =
        Show::new(&edited, Start::Beginning, Mode::Fullscreen, screens, 0).map_err(failed)?;
    let mut shown = 0;
    let mut now_ms = 0;
    while show.current().map_err(failed)?.is_some() {
        shown += 1;
        now_ms += 1000;
        show.command(Command::NextPage, now_ms).map_err(failed)?;
    }
    show.command(Command::Exit, now_ms).map_err(failed)?;

    let mut loaded = session.document_fonts(id).map_err(failed)?;
    match fonts {
        Some(folder) => loaded.discover(folder),
        None => loaded.discover_system(),
    };
    let slides = edited.model().slides();
    let output = Output::new(&edited, slides, &mut loaded, &Options::default()).map_err(failed)?;
    let mut pages = PageSet::slides(output, &PageSelection::default()).map_err(failed)?;
    for index in 0..pages.pages().len() {
        let image = pages
            .image(index, &ImageOptions::default(), &mut || false)
            .map_err(failed)?;
        let mut file = fs::File::create_new(folder.join(format!("slide-{}.png", index + 1)))?;
        image
            .encode(Format::Png, &mut file, &mut || false)
            .map_err(failed)?;
    }

    let bytes = session
        .encode(&edited, SaveTarget::NewFile)
        .map_err(failed)?;
    let mut file = fs::File::create_new(folder.join("saved.pptx"))?;
    std::io::Write::write_all(&mut file, &bytes)?;
    file.sync_all()?;
    document.mark_saved(&edited).map_err(failed)?;
    Ok(format!("replaced {count} shown {shown}"))
}

fn main() -> Outcome<()> {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (input, folder, fonts) = match arguments.as_slice() {
        [input, folder] => (input, folder, None),
        [input, folder, fonts] => (input, folder, Some(Path::new(fonts))),
        _ => return Err("presentation <input> <new directory> [font directory]".into()),
    };
    println!("{}", run(Path::new(input), Path::new(folder), fonts)?);
    Ok(())
}
