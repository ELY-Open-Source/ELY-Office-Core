//! Opens a workbook, changes a cell, recalculates on a task thread, draws the sheet and saves a copy.
//!
//! Usage: `workbook <input> <new directory> [font directory]`

use std::error::Error;
use std::ffi::OsString;
use std::fmt::Debug;
use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eoc::export::PageSelection;
use eoc::export::image::{Format, ImageOptions, PageSet};
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::model::{CalculatedValue, CellAddress, CellValue};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::{Engine, Limits, Queue, SavePlan, SaveTarget, Session};

type Outcome<T> = Result<T, Box<dyn Error>>;

/// Time and seed are inputs, so the same workbook gives the same result again.
const CONTEXT: Context = Context {
    now: 46_024.,
    seed: 1,
    cell_limit: 1 << 24,
};

fn failed(error: impl Debug) -> Box<dyn Error> {
    format!("{error:?}").into()
}

pub fn run(input: &Path, folder: &Path, fonts: Option<&Path>) -> Outcome<String> {
    fs::create_dir(folder)?;
    let engine = Engine::new(Limits::default()).map_err(failed)?;
    let mut session: Session<'static> = engine.session();
    let id = session.open_bytes(&fs::read(input)?).map_err(failed)?;
    let document = session.shared_document(id).map_err(failed)?;
    let opened = document.snapshot().map_err(failed)?;
    let sheet = opened.model().sheet_by_name("Data").ok_or("Data")?;
    // Rows and columns start at zero: B2 is (1, 1).
    let cell = |row, column| CellAddress {
        table: sheet,
        row,
        column,
    };
    let edited = document
        .edit(opened.version(), |tx| {
            set_value(tx, cell(1, 1), CellValue::Number(25.))
        })
        .map_err(failed)?;

    // The task owns the document handle, so this thread stays free. Keep one calculator per workbook.
    let calculator = Arc::new(Mutex::new(Calculator::default()));
    let task = engine
        .recalculate(
            Queue::Interactive,
            Arc::clone(&document),
            Arc::clone(&calculator),
            edited.version(),
            (Command::Edit, CONTEXT),
        )
        .map_err(failed)?;
    let mut progress = task.subscribe();
    while let Some(status) = progress.next(Duration::from_secs(60)) {
        if status.state.is_final() {
            break;
        }
    }
    task.wait().map_err(failed)?;
    let current = document.snapshot().map_err(failed)?;
    // Only a confirmed result belongs to this revision. The value stored in the file may be old.
    let Some(CalculatedValue::Number(product)) = current.confirmed_result(cell(1, 2)) else {
        return Err("C2".into());
    };
    let product = *product;

    let mut loaded = session.document_fonts(id).map_err(failed)?;
    match fonts {
        Some(folder) => loaded.discover(folder),
        None => loaded.discover_system(),
    };
    let printed = SheetOutput::new(&current, sheet, Locale::EnUs, &CONTEXT, 100, &mut || false)
        .map_err(failed)?;
    let pages = SheetPages::new(
        &[printed],
        &mut loaded,
        &SheetOptions::default(),
        &PageSelection::default(),
        &mut || false,
    )
    .map_err(failed)?;
    let mut pages = PageSet::sheets(pages).map_err(failed)?;
    let image = pages
        .image(0, &ImageOptions::default(), &mut || false)
        .map_err(failed)?;
    let mut file = fs::File::create_new(folder.join("page-1.png"))?;
    image
        .encode(Format::Png, &mut file, &mut || false)
        .map_err(failed)?;

    let mut calculator = calculator.lock().unwrap_or_else(PoisonError::into_inner);
    let (_, plan) = session
        .prepare_workbook_save(
            current.version(),
            SaveTarget::NewFile,
            &mut calculator,
            CONTEXT,
            Arc::new(AtomicBool::new(false)),
        )
        .map_err(failed)?;
    if let SavePlan::Write(bytes) = plan {
        let mut file = fs::File::create_new(folder.join("saved.xlsx"))?;
        std::io::Write::write_all(&mut file, &bytes)?;
        file.sync_all()?;
        let saved = document.snapshot().map_err(failed)?;
        document.mark_saved(&saved).map_err(failed)?;
    }
    Ok(format!("C2 {product}"))
}

fn main() -> Outcome<()> {
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let (input, folder, fonts) = match arguments.as_slice() {
        [input, folder] => (input, folder, None),
        [input, folder, fonts] => (input, folder, Some(Path::new(fonts))),
        _ => return Err("workbook <input> <new directory> [font directory]".into()),
    };
    println!("{}", run(Path::new(input), Path::new(folder), fonts)?);
    Ok(())
}
