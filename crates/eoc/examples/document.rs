//! Opens a text document, replaces text, lays out its pages, draws them and saves a copy.
//!
//! Usage: `document <input> <new directory> [font directory]`

use std::error::Error;
use std::ffi::OsString;
use std::fmt::Debug;
use std::fs;
use std::path::Path;

use eoc::doc::PrintOptions;
use eoc::export::image::{Format, ImageOptions, PageSet};
use eoc::export::{DocumentOutput, PageSelection};
use eoc::{Engine, FindScope, Limits, SaveTarget, Search, SearchOptions, Session};

type Outcome<T> = Result<T, Box<dyn Error>>;

/// Kernel errors are values to match on. An example only prints them.
fn failed(error: impl Debug) -> Box<dyn Error> {
    format!("{error:?}").into()
}

pub fn run(input: &Path, folder: &Path, fonts: Option<&Path>) -> Outcome<String> {
    fs::create_dir(folder)?;
    // One engine holds the limits. Documents of its sessions are charged to them.
    let engine = Engine::new(Limits {
        memory_bytes: 512 << 20,
        ..Limits::default()
    })
    .map_err(failed)?;
    let mut session: Session<'static> = engine.session();
    let id = session.open_bytes(&fs::read(input)?).map_err(failed)?;
    let opened = session
        .document(id)
        .map_err(failed)?
        .snapshot()
        .map_err(failed)?;

    // An edit names the version it starts from. It is one undo step.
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
    let document = session.document(id).map_err(failed)?;
    // `opened` still shows the old text, and a second edit from its version is refused.
    let stale = session.replace_all(opened.version(), &search, FindScope::Document, "", || false);
    assert!(stale.is_err());

    let mut loaded = session.document_fonts(id).map_err(failed)?;
    match fonts {
        Some(folder) => loaded.discover(folder),
        None => loaded.discover_system(),
    };
    let options = PrintOptions {
        date: "2026-01-02".into(),
        ..PrintOptions::default()
    };
    // Preview, images, print and PDF read the same pages. The closures return true to cancel.
    // A font that forbids embedding is replaced before the pages are laid out.
    let (output, replaced) =
        DocumentOutput::with_embeddable_fonts(&edited, &mut loaded, &options).map_err(failed)?;
    for font in &replaced.replaced {
        println!("{:?} became {:?}", font.names, font.replacements);
    }
    let mut pages = PageSet::document(&output, &PageSelection::default()).map_err(failed)?;
    for index in 0..pages.pages().len() {
        let image = pages
            .image(index, &ImageOptions::default(), &mut || false)
            .map_err(failed)?;
        let mut file = fs::File::create_new(folder.join(format!("page-{}.png", index + 1)))?;
        image
            .encode(Format::Png, &mut file, &mut || false)
            .map_err(failed)?;
    }
    fs::write(
        folder.join("pages.pdf"),
        pages.pdf(&mut || false).map_err(failed)?,
    )?;

    // The kernel encodes. The caller writes, and only then confirms the save point.
    let bytes = session
        .encode(&edited, SaveTarget::NewFile)
        .map_err(failed)?;
    let mut file = fs::File::create_new(folder.join("saved.docx"))?;
    std::io::Write::write_all(&mut file, &bytes)?;
    file.sync_all()?;
    document.mark_saved(&edited).map_err(failed)?;
    Ok(format!("replaced {count} pages {}", pages.pages().len()))
}

fn main() -> Outcome<()> {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (input, folder, fonts) = match arguments.as_slice() {
        [input, folder] => (input, folder, None),
        [input, folder, fonts] => (input, folder, Some(Path::new(fonts))),
        _ => return Err("document <input> <new directory> [font directory]".into()),
    };
    println!("{}", run(Path::new(input), Path::new(folder), fonts)?);
    Ok(())
}
