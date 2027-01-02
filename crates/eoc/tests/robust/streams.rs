use eoc::model::{CalculationMode, CellAddress, CellValue, ModelError, Snapshot};
use eoc::table::edit::set_value;
use eoc::{DocumentApp, FileError};
use eoc_io::Package;
use eoc_io::recovery::RecoveryContent;

use super::container::{Parts, unzip, zip};
use super::ooxml::{self, Kind};
use super::rng::{Rng, digest};
use super::run::Case;
use super::targets::Verdict;
use super::{observe, odf};

fn parts(content: &RecoveryContent) -> Parts {
    let streams = content.streams().unwrap();
    streams
        .into_iter()
        .map(|stream| (stream.name, stream.bytes.to_vec()))
        .collect()
}

/// The edited document, or nothing where the whole file only allows reading, as one with a repeated
/// sheet name does.
fn edited(result: Result<Snapshot, ModelError>) -> Option<Snapshot> {
    match result {
        Err(ModelError::Restricted { object: None, .. }) => None,
        result => Some(result.unwrap()),
    }
}

/// The streams of one recovery point, packed as a ZIP so that each can be damaged on its own.
pub fn point(rng: &mut Rng) -> Case {
    let (source, package, document) = loop {
        let source = match rng.below(6) {
            0 => ooxml::word(rng, Kind::Document),
            1 => ooxml::deck(rng, Kind::Document),
            2 => odf::text(rng, false),
            3 => odf::sheet(rng, false),
            _ => ooxml::workbook(rng, Kind::Document),
        };
        let (package, document) = Package::open(&source.bytes).unwrap();
        if !document.is_read_only() {
            break (source, package, document);
        }
    };
    let mut snapshot = document.snapshot().unwrap();
    let mut earlier = None;
    if package.input().app() == DocumentApp::Table {
        if rng.one_in(2) {
            snapshot = edited(document.edit(snapshot.version(), |tx| {
                let mut settings = tx.model().calculation_settings();
                settings.mode = CalculationMode::Manual;
                tx.set_calculation_settings(settings)
            }))
            .unwrap_or(snapshot);
        }
        earlier = Some(package.capture_recovery(&snapshot, None).unwrap());
        let table = snapshot.model().order()[0];
        let values = [
            CellValue::Text("robust 文".into()),
            CellValue::Number(-7.5),
            CellValue::Formula("=1+A1".into()),
            CellValue::Boolean(true),
        ];
        let at = CellAddress {
            table,
            row: 700,
            column: rng.below(9) as u32,
        };
        let value = values[rng.below(4)].clone();
        snapshot = edited(document.edit(snapshot.version(), |tx| set_value(tx, at, value)))
            .unwrap_or(snapshot);
    }
    let content = package
        .capture_recovery(&snapshot, earlier.as_ref())
        .unwrap();
    let mut expect = source.expect;
    expect.push(format!("\u{1}{}", observe::content(&snapshot)));
    Case::valid(zip(&parts(&content), rng.one_in(2)), expect)
}

pub fn streams(case: &Case) -> Verdict {
    let Some(streams) = unzip(&case.bytes) else {
        assert!(!case.valid);
        return Err("no streams".into());
    };
    let restored = Package::restore_recovery(streams.into_iter().map(Ok::<_, FileError>), None);
    let restored = match restored {
        Ok(restored) => restored,
        Err(error) => {
            assert!(!case.valid, "a recovery point is refused: {error:?}");
            return Err(format!("{error:?}"));
        }
    };
    let (package, document) = (restored.package, restored.document);
    let snapshot = document.snapshot().unwrap();
    assert!(
        document.is_modified().unwrap(),
        "recovered content counts as saved"
    );
    let content = observe::content(&snapshot);
    if let Some(expected) = case
        .expect
        .last()
        .and_then(|text| text.strip_prefix('\u{1}'))
    {
        assert_eq!(expected, content);
        assert_eq!(restored.skipped_results, 0);
    }
    // A recovered document starts its own recovery points.
    match package.capture_recovery(&snapshot, None) {
        Ok(next) => {
            let next = parts(&next).into_iter().map(Ok::<_, FileError>);
            let again = Package::restore_recovery(next, None).unwrap();
            let again = observe::content(&again.document.snapshot().unwrap());
            assert_eq!(content, again, "a second recovery differs");
        }
        Err(error) => assert!(!case.valid, "{error:?}"),
    }
    Ok(digest(content.as_bytes()))
}
