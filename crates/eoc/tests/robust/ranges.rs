use std::sync::OnceLock;

use eoc::model::{CellRange, Object, SlideId, SlideThemeMode, Snapshot};
use eoc::{
    Conformance, DocumentApp, DocumentContent, DocumentPart, DocumentRangeOptions,
    DocumentSelection, Engine, FileError, FileFormat, Input, OdfVersion, OpenOptions, Queue,
    SectionPages, Session, SheetRangeOptions, SlidePasteTarget, SlideRangeOptions,
};
use eoc_io::Package;

use super::observe;
use super::rng::{Rng, digest};
use super::run::Case;

/// Reads the bytes on a worker thread, as a host with several documents does.
pub fn on_engine(bytes: &[u8]) -> Result<String, FileError> {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    let engine = ENGINE.get_or_init(|| Engine::new(Default::default()).unwrap());
    let task = engine
        .open_bytes(Queue::Standard, bytes.into(), OpenOptions::default())
        .unwrap();
    let opened = task.wait().map_err(|error| match error {
        eoc::TaskError::Failed(error) => error,
        error => panic!("{error:?}"),
    })?;
    let mut session = Session::default();
    let id = session.attach_opened(opened, None)?;
    Ok(observe::content(&session.document(id)?.snapshot()?))
}

fn text_of(snapshot: &Snapshot, keep: impl Fn(eoc::model::ObjectId) -> bool) -> Vec<String> {
    let model = snapshot.model();
    let mut out = Vec::new();
    let top = |mut id| {
        while let Some(cell) = model.cell_of(id) {
            id = cell.table;
        }
        id
    };
    for id in model.walk().filter(|&id| keep(top(id))) {
        match model.object(id).unwrap() {
            Object::Paragraph(text) => out.push(text.clone()),
            Object::Drawing(drawing) => {
                if let eoc::model::Shape::TextBox(text) = &drawing.shape {
                    out.push(text.clone());
                }
            }
            // The other format may hold the lines of a cell as paragraphs of their own.
            Object::Table(table) => {
                for (_, cell) in table.cells() {
                    out.extend(cell.text.split('\n').map(str::to_owned));
                }
            }
            _ => {}
        }
    }
    out.retain(|text| !text.is_empty());
    out
}

fn written(case: &Case, result: Result<Vec<u8>, FileError>, target: FileFormat, expect: &[String]) {
    let bytes = match result {
        Ok(bytes) => bytes,
        Err(error) => return assert!(!case.valid, "no range as {target:?}: {error:?}"),
    };
    let (package, document) = Package::open(&bytes)
        .unwrap_or_else(|error| panic!("the written range does not open: {error:?}"));
    assert_eq!(package.input(), Input::Document(target));
    let text = observe::text(&document.snapshot().unwrap());
    observe::contains(&text, expect).unwrap_or_else(|error| panic!("{target:?} range: {error}"));
}

fn slides(case: &Case, package: &Package, snapshot: &Snapshot, target: FileFormat, rng: &mut Rng) {
    let model = snapshot.model();
    let mut chosen: Vec<SlideId> = model.slides().to_vec();
    if chosen.is_empty() {
        return;
    }
    let kept = rng.below(chosen.len());
    let kept = chosen[kept];
    chosen.retain(|&id| id == kept || rng.one_in(2));
    let options = SlideRangeOptions {
        hidden: true,
        notes: true,
        comments: true,
        captions: true,
    };
    let result = package
        .plan_slide_range(snapshot, &chosen, target, options)
        .and_then(|plan| plan.encode_flattened());
    let expect = text_of(
        snapshot,
        |id| matches!(model.slide_of(id), Ok(Some(slide)) if chosen.contains(&slide)),
    );
    written(case, result, target, &expect);
    paste(case, chosen.len(), rng);
}

/// Pasting is one edit: it adds the copies at one place and undo removes them again.
fn paste(case: &Case, copies: usize, rng: &mut Rng) {
    let (package, document) = Package::open(&case.bytes).unwrap();
    let before = document.snapshot().unwrap();
    let first = observe::content(&before);
    let count = before.model().slides().len();
    let at = rng.below(count + 1);
    let source: Vec<_> = before.model().slides()[..copies].to_vec();
    let target = SlidePasteTarget::Slides { slides: source, at };
    let theme = [SlideThemeMode::KeepSource, SlideThemeMode::UseDestination][rng.below(2)];
    let result = package.paste_slides(
        &document,
        before.version(),
        Some(&package),
        &before,
        &target,
        theme,
    );
    let now = document.snapshot().unwrap();
    let (after, report) = match result {
        Ok(done) => done,
        Err(error) => {
            assert!(!case.valid || error == FileError::NeedsNewFile, "{error:?}");
            assert_eq!(now.version(), before.version());
            return;
        }
    };
    assert_eq!(now.version(), after.version());
    let pages = after.model().slides();
    assert_eq!(pages.len(), count + copies);
    assert_eq!(pages[at..at + copies], report.slides[..]);
    let saved = package.encode(&after).unwrap();
    let (_, copy) = Package::open(&saved).unwrap();
    let copy = copy.snapshot().unwrap();
    assert_eq!(observe::text(&copy), observe::text(&after));
    let back = document.undo(after.version()).unwrap();
    assert!(
        observe::content(&back) == first,
        "undo keeps a part of the paste"
    );
}

fn sheets(case: &Case, package: &Package, snapshot: &Snapshot, target: FileFormat, rng: &mut Rng) {
    let model = snapshot.model();
    // The sheet that repeats a name has none, so no range can name it.
    let named: Vec<_> = model
        .order()
        .iter()
        .filter(|&&id| model.sheet(id).is_some())
        .collect();
    let id = *named[rng.below(named.len())];
    let Object::Table(table) = model.object(id).unwrap() else {
        return;
    };
    let mut side = |limit: u32| {
        let first = rng.below(limit.min(12) as usize) as u32;
        (first, 1 + rng.below((limit - first).min(8) as usize) as u32)
    };
    let (rows, columns) = (side(table.rows()), side(table.columns()));
    let range = CellRange {
        table: id,
        first_row: rows.0,
        first_column: columns.0,
        row_count: rows.1,
        column_count: columns.1,
    };
    let options = SheetRangeOptions {
        hidden: true,
        comments: true,
    };
    let result = package
        .plan_sheet_range(snapshot, &[range], target, options)
        .and_then(|plan| plan.encode_flattened());
    let expect: Vec<_> = table
        .cells()
        .filter(|&((row, column), _)| {
            matches!(table.value(row, column), eoc::model::CellValue::Text(_))
                && (rows.0..rows.0 + rows.1).contains(&row)
                && (columns.0..columns.0 + columns.1).contains(&column)
        })
        .map(|(_, cell)| cell.text.clone())
        .collect();
    written(case, result, target, &expect);
}

fn pages(case: &Case, package: &Package, snapshot: &Snapshot, target: FileFormat, rng: &mut Rng) {
    let model = snapshot.model();
    let first = rng.below(model.order().len());
    let count = 1 + rng.below(model.order().len() - first);
    let chosen = &model.order()[first..first + count];
    let parts = chosen
        .iter()
        .map(|&object| DocumentPart {
            object,
            content: match model.object(object).unwrap() {
                Object::Paragraph(text) => DocumentContent::Paragraph(0..text.len()),
                Object::Table(table) => DocumentContent::Rows {
                    rows: (0..table.rows()).collect(),
                    split: Vec::new(),
                },
                _ => DocumentContent::Whole,
            },
            after_gap: false,
        })
        .collect();
    let page = SectionPages {
        odd: true,
        even: true,
        first: true,
        number: 1,
    };
    let selection = DocumentSelection {
        version: snapshot.version(),
        parts,
        sections: [(None, page)].into(),
        notes: Vec::new(),
        labels: Default::default(),
    };
    let options = DocumentRangeOptions {
        hidden: true,
        comments: true,
    };
    let result = package
        .plan_document_range(snapshot, selection, target, options)
        .and_then(|plan| plan.encode_flattened());
    written(
        case,
        result,
        target,
        &text_of(snapshot, |id| chosen.contains(&id)),
    );
}

/// Exports a part of the document as a file of its own.
pub fn share(case: &Case, package: &Package, snapshot: &Snapshot) {
    let mut rng = Rng::new(digest(&case.bytes));
    let app = package.input().app();
    let target = if rng.one_in(2) {
        app.odf(OdfVersion::V1_4)
    } else {
        app.ooxml(Conformance::Transitional)
    };
    if snapshot.model().order().is_empty() {
        return;
    }
    let export = match app {
        DocumentApp::Show => slides,
        DocumentApp::Table => sheets,
        DocumentApp::Doc => pages,
    };
    export(case, package, snapshot, target, &mut rng);
}
