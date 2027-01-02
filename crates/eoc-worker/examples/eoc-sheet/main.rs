//! eoc-sheet <out-dir> <file...>: what EOC holds of a workbook, as bench/office/excel_read.ps1 writes it for Excel,
//! its printed pages as PDF, and the workbook saved after one edit.
mod facts;

use std::fmt::Debug;
use std::fs::File;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eoc::export::PageSelection;
use eoc::export::image::PageSet;
use eoc::export::sheet::{BannerValues, SheetOptions, SheetOutput, SheetPages};
use eoc::model::{CalculatedValue, CellAddress, CellValue, SheetVisibility, Snapshot};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::ColumnMetrics;
use eoc::table::print::Ruler;
use eoc::text::ChartWord;
use eoc::{DocumentApp, SavePlan, SaveTarget, Session, Source};
use serde_json::{Value, json};

fn debug(error: impl Debug) -> String {
    let text = format!("{error:?}");
    text.chars().take(300).collect()
}

/// The step that failed and EOC's own reason.
fn at<E: Debug>(step: &'static str) -> impl Fn(E) -> String {
    move |error| format!("{step}: {}", debug(error))
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

fn show(value: &CalculatedValue) -> String {
    match value {
        CalculatedValue::Number(n) => format!("n:{n:?}"),
        CalculatedValue::Boolean(b) => format!("b:{}", if *b { "TRUE" } else { "FALSE" }),
        CalculatedValue::Error(e) => format!("e:{e}"),
        CalculatedValue::Text(t) => format!("t:{}", escape(t)),
        CalculatedValue::Blank => "-".into(),
    }
}

/// Values, formulas and the cells whose formula has no result of this round.
fn cells(snapshot: &Snapshot) -> Result<[String; 3], String> {
    let model = snapshot.model();
    let [mut values, mut formulas, mut open] = [const { String::new() }; 3];
    for &id in model.order() {
        let Some(sheet) = model.sheet(id) else {
            continue;
        };
        let grid = eoc::table::workbook::table(model, id).map_err(debug)?;
        let mut places: std::collections::BTreeSet<_> = grid.cells().map(|(at, _)| at).collect();
        let whole = (
            0..eoc::model::WORKSHEET_ROWS,
            0..eoc::model::WORKSHEET_COLUMNS,
        );
        let results = snapshot.results_in(id, whole.0, whole.1);
        places.extend(results.map(|(at, _)| (at.row, at.column)));
        for (row, column) in places {
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            let head = format!("{}\t{}\t{}\t", sheet.name, row + 1, column + 1);
            if let Some(formula) = grid.formula(row, column) {
                formulas.push_str(&format!("{head}{}\n", escape(formula)));
            }
            let value = match snapshot.confirmed_result(at) {
                Some(value) => Some(value.clone()),
                None => match grid.value(row, column) {
                    CellValue::Number(n) => Some(CalculatedValue::Number(n)),
                    CellValue::Boolean(b) => Some(CalculatedValue::Boolean(b)),
                    CellValue::Text(t) => Some(CalculatedValue::Text(t)),
                    CellValue::Error(e) => Some(CalculatedValue::Error(e)),
                    CellValue::Formula(_) => {
                        open.push_str(&format!("{head}-\n"));
                        None
                    }
                    CellValue::Blank => None,
                },
            };
            if let Some(value) = value.filter(|value| *value != CalculatedValue::Blank) {
                values.push_str(&format!("{head}{}\n", show(&value)));
            }
        }
    }
    Ok([values, formulas, open])
}

fn pdf(
    session: &Session<'_>,
    snapshot: &Snapshot,
    context: &Context,
) -> Result<(Vec<u8>, Value), String> {
    let model = snapshot.model();
    let mut fonts = session
        .document_fonts(snapshot.version().document)
        .map_err(debug)?;
    fonts.discover_system();
    // Excel takes these words from the language of its user, and its answers are English.
    for (word, text) in [
        (ChartWord::Title, "Chart Title"),
        (ChartWord::AxisTitle, "Axis Title"),
        (ChartWord::Increase, "Increase"),
        (ChartWord::Decrease, "Decrease"),
        (ChartWord::Total, "Total"),
    ] {
        fonts.set_chart_word(word, text);
    }
    let options = SheetOptions {
        allow_omissions: true,
        // The answers in bench/out come from a screen of 144 pixels per inch.
        screen: 144,
        values: BannerValues {
            now: Some(context.now),
            ..BannerValues::default()
        },
        ..SheetOptions::default()
    };
    let metrics =
        ColumnMetrics::paper(model, &mut fonts, &options.style, options.screen).map_err(debug)?;
    let mut ruler = Ruler {
        metrics: &metrics,
        fonts: &mut fonts,
        style: &options.style,
    };
    let mut printed = Vec::new();
    for &id in model.order() {
        let shown = model
            .sheet(id)
            .is_some_and(|sheet| sheet.visibility == SheetVisibility::Visible);
        if shown {
            let sheet = SheetOutput::measured(
                snapshot,
                id,
                Locale::EnUs,
                context,
                &mut ruler,
                1000,
                &mut || false,
            )
            .map_err(debug)?;
            printed.push(sheet);
        }
    }
    let pages = SheetPages::new(
        &printed,
        &mut fonts,
        &options,
        &PageSelection::default(),
        &mut || false,
    )
    .map_err(debug)?;
    let omitted: Vec<_> = pages.omissions().iter().map(debug).collect();
    let set = PageSet::sheets(pages).map_err(debug)?;
    let record = json!({ "pages": set.pages().len(), "omitted": omitted });
    Ok((set.pdf(&mut || false).map_err(debug)?, record))
}

fn write(file: &Path, out: &Path, now: f64) -> Result<Value, String> {
    let context = Context {
        now,
        seed: 1,
        cell_limit: 1 << 24,
    };
    let stem = file.file_stem().ok_or("no file name")?.to_string_lossy();
    let put = |end: &str, data: &[u8]| std::fs::write(out.join(format!("{stem}{end}")), data);
    let source: &'static File = Box::leak(Box::new(File::open(file).map_err(debug)?));
    let mut session = Session::default();
    // Saving over the original needs the file itself, which has to outlive the session.
    let source = Source {
        file: source,
        credential: None,
    };
    let id = session.open(source).map_err(at("open"))?;
    if session.input(id).map_err(debug)?.app() != DocumentApp::Table {
        return Err("not a workbook".into());
    }
    let document = session.document(id).map_err(debug)?;
    let opened = document.snapshot().map_err(debug)?;
    let mut calculator = Calculator::default();
    // Values that stay uncalculated are compared as they are, so a refused calculation costs no other point.
    let calculated =
        match calculator.calculate(document, opened.version(), Command::Rebuild, context) {
            Ok(report) => report.failures.iter().map(debug).collect::<Vec<_>>(),
            Err(error) => vec![at("calculate")(error)],
        };
    let current = document.snapshot().map_err(debug)?;
    let [values, formulas, open] = cells(&current)?;
    put(".after.tsv", values.as_bytes()).map_err(debug)?;
    put(".formulas.tsv", formulas.as_bytes()).map_err(debug)?;
    put(".open.tsv", open.as_bytes()).map_err(debug)?;
    let content = facts::read(&current).map_err(at("facts"))?;
    let mut shown = String::new();
    let mut hidden = Vec::new();
    for &id in current.model().order() {
        match facts::displayed(&current, id) {
            Ok(text) => shown.push_str(&text),
            Err(error) => hidden.push(error),
        }
    }
    put(".shown.tsv", shown.as_bytes()).map_err(debug)?;
    // Each later step may fail alone and is then named in the record.
    let printed = match pdf(&session, &current, &context) {
        Ok((bytes, pages)) => {
            put(".pdf", &bytes).map_err(debug)?;
            pages
        }
        Err(error) => json!({ "error": error }),
    };
    // The row below everything else, so that the edit forces a real save and touches nothing.
    let first = current.model().order()[0];
    let grid = eoc::table::workbook::table(current.model(), first).map_err(debug)?;
    let results = current.results_in(
        first,
        0..eoc::model::WORKSHEET_ROWS,
        0..eoc::model::WORKSHEET_COLUMNS,
    );
    let used = grid.cells().map(|((row, _), cell)| row + cell.row_span);
    let edit = CellAddress {
        table: first,
        row: used
            .chain(results.map(|(at, _)| at.row + 1))
            .max()
            .unwrap_or(0),
        column: 0,
    };
    let saved = document
        .edit(current.version(), |tx| {
            set_value(tx, edit, CellValue::Number(1.))
        })
        .map_err(debug)
        .and_then(|next| {
            let stop = Arc::new(AtomicBool::new(false));
            session
                .prepare_workbook_save(
                    next.version(),
                    SaveTarget::Original,
                    &mut calculator,
                    context,
                    stop,
                )
                .map_err(debug)
        });
    let saved = match saved {
        Ok((_, SavePlan::Write(bytes))) => {
            put(".xlsx", &bytes).map_err(debug)?;
            json!({ "bytes": bytes.len() })
        }
        Ok((_, SavePlan::Unchanged)) => json!({ "error": "unchanged" }),
        Err(error) => json!({ "error": error }),
    };
    Ok(json!({
        "content": content,
        "not_shown": hidden,
        "calculation_failures": calculated,
        "print": printed,
        "save": saved,
        "edited_row": edit.row + 1,
    }))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, now, files @ ..] = args.as_slice() else {
        return ExitCode::from(2);
    };
    let Ok(now) = now.parse::<f64>() else {
        return ExitCode::from(2);
    };
    let out = Path::new(out);
    for file in files {
        let path = Path::new(file);
        let record = write(path, out, now).unwrap_or_else(|error| json!({ "error": error }));
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        if let Err(error) = std::fs::write(out.join(format!("{name}.json")), record.to_string()) {
            eprintln!("{name}: {error}");
            return ExitCode::FAILURE;
        }
        println!("{name} {}", record["error"].as_str().unwrap_or("read"));
    }
    ExitCode::SUCCESS
}
