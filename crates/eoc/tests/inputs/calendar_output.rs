use super::*;
use eoc::delimited::Dialect;
use eoc::export::{
    PageSelection,
    sheet::{FormulaOutput, SheetOutput, TextOptions, export_text},
};
use eoc::model::{
    CalculatedValue::Number, CalculationSettings, CellAddress, CellValue, DateSystem, Document,
    EMU_PER_LOGICAL_PX,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    format::{Locale, ValueKind},
    grid::GridView,
};
use eoc::text::{Fonts, TextStyle};

const MARCH: DateSystem = DateSystem::Odf {
    year: 2000,
    month: 3,
    day: 1,
};
const CONTEXT: Context = Context {
    now: 60.5,
    seed: 17,
    cell_limit: 128,
};

fn cell(table: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table,
        row: 0,
        column,
    }
}

fn calculate(doc: &Document, snapshot: &Snapshot, calc: &mut Calculator) -> Snapshot {
    let report = calc
        .calculate(doc, snapshot.version(), Command::Edit, CONTEXT)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    assert_eq!(report.evaluated.len(), 2);
    report.snapshot
}

fn source(format: FileFormat, system: DateSystem) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let initial = doc.snapshot()?;
    let sheet = initial.model().order()[0];
    let edited = doc.edit(initial.version(), |tx| {
        tx.set_calculation_settings(CalculationSettings {
            date_system: system,
            ..initial.model().calculation_settings()
        })?;
        for (column, value) in [
            CellValue::Number(60.5),
            CellValue::Formula("=A1-1".into()),
            CellValue::Formula("=DATE(2024,2,29)".into()),
        ]
        .into_iter()
        .enumerate()
        {
            let at = cell(sheet, column as u32);
            edit::set_value(tx, at, value)?;
            edit::set_number_format(tx, at, Some("dd mmmm yyyy hh:mm".into()))?;
        }
        Ok(())
    })?;
    let calculated = calculate(doc, &edited, &mut Calculator::default());
    session.encode(&calculated, SaveTarget::NewFile)
}

// Fixed serials change calendar labels. A fixed civil date changes serial instead.
fn labels(system: DateSystem, locale: Locale) -> ([String; 3], u32) {
    let (feb, mar, apr) = match locale {
        Locale::EnUs => ("February", "March", "April"),
        Locale::EsEs => ("febrero", "marzo", "abril"),
        _ => unreachable!(),
    };
    let (first, second, serial) = match system {
        DateSystem::Excel1904 => (format!("01 {mar} 1904"), format!("29 {feb} 1904"), 43889),
        DateSystem::Excel1900 => (format!("29 {feb} 1900"), format!("28 {feb} 1900"), 45351),
        MARCH => (format!("30 {apr} 2000"), format!("29 {apr} 2000"), 8765),
        DateSystem::ODF => (format!("28 {feb} 1900"), format!("27 {feb} 1900"), 45351),
        _ => unreachable!(),
    };
    (
        [
            format!("{first} 12:00"),
            format!("{second} 12:00"),
            format!("29 {feb} 2024 00:00"),
        ],
        serial,
    )
}

fn grid(snapshot: &Snapshot, view: &GridView, fonts: &mut Fonts, expected: &[String; 3]) {
    let sheet = snapshot.model().order()[0];
    let layout = view.layout(snapshot, sheet).unwrap();
    assert_eq!(layout.version(), snapshot.version());
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        size_emu: 12 * EMU_PER_LOGICAL_PX,
        ..TextStyle::default()
    };
    for (column, label) in expected.iter().enumerate() {
        let address = cell(sheet, column as u32);
        let i = layout
            .visible()
            .iter()
            .position(|c| c.address == address)
            .unwrap();
        let value = layout.formatted(i).unwrap();
        assert_eq!(value.kind, ValueKind::Number);
        assert_eq!(&value.text, label);
        let (drawn, lines) = layout.formatted_text(i, fonts, &style).unwrap().unwrap();
        assert_eq!(&drawn.text, label);
        assert_eq!(lines.lines.len(), 1);
        assert_eq!(lines.lines[0].bytes, 0..label.len());
        assert!(lines.lines[0].advance > 0);
    }
}

fn output(snapshot: &Snapshot, view: &GridView, fonts: &mut Fonts, system: DateSystem) {
    assert_eq!(snapshot.model().calculation_settings().date_system, system);
    let sheet = snapshot.model().order()[0];
    let (expected, serial) = labels(system, view.locale);
    assert_eq!(
        snapshot.confirmed_result(cell(sheet, 1)),
        Some(&Number(59.5))
    );
    assert_eq!(
        snapshot.confirmed_result(cell(sheet, 2)),
        Some(&Number(f64::from(serial)))
    );
    grid(snapshot, view, fonts, &expected);

    let print = SheetOutput::new(snapshot, sheet, view.locale, &CONTEXT, 1, &mut || false).unwrap();
    assert_eq!(print.snapshot().version(), snapshot.version());
    let pages = print.select(&PageSelection::default()).unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0], &print.preview()[0]);
    assert_eq!(pages[0].cells.len(), 3);
    for (column, printed) in pages[0].cells.iter().enumerate() {
        assert_eq!(printed.address, cell(sheet, column as u32));
        assert_eq!(printed.value.kind, ValueKind::Number);
        assert_eq!(printed.value.text, expected[column]);
    }

    let raw = match view.locale {
        Locale::EnUs => format!("60.5\t59.5\t{serial}\r\n"),
        Locale::EsEs => format!("60,5\t59,5\t{serial}\r\n"),
        _ => unreachable!(),
    };
    for (mode, text) in [
        (FormulaOutput::Values, raw),
        (
            FormulaOutput::Formatted,
            format!("{}\r\n", expected.join("\t")),
        ),
    ] {
        let mut options = TextOptions::new(Dialect::TSV, mode);
        options.locale = view.locale;
        let exported = export_text(snapshot, sheet, &options, 1024, &mut || false).unwrap();
        assert_eq!(exported.report.version, snapshot.version());
        assert_eq!(exported.report.formula_cells, 2);
        assert_eq!(exported.bytes, text.as_bytes());
    }
}

#[test]
fn grid_print_and_tsv_read_the_calendar_from_each_snapshot_in_both_locales() -> Result<()> {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    let mut view = GridView::new(840, 48, 1., 1.).unwrap();
    view.column_width_emu = 240 * EMU_PER_LOGICAL_PX as u64;
    assert_eq!(view.date_system_override, None);
    for format in formats().filter(|f| f.app() == Table) {
        let (original, next) = match format {
            Xlsx(_) => (DateSystem::Excel1904, DateSystem::Excel1900),
            Ods(_) => (MARCH, DateSystem::ODF),
            _ => unreachable!(),
        };
        let mut session = Session::default();
        let id = session.open_bytes(&source(format, original)?)?;
        assert_eq!(session.input(id)?, Input::Document(format));
        let doc = session.document(id)?;
        let opened = doc.snapshot()?;
        assert_eq!(opened.model().calculation_settings().date_system, original);
        let formula = cell(opened.model().order()[0], 2);
        assert!(opened.confirmed_result(formula).is_none());
        view.locale = Locale::EnUs;
        grid(&opened, &view, &mut fonts, &labels(original, view.locale).0);

        let mut calc = Calculator::default();
        let old = calculate(doc, &opened, &mut calc);
        let changed = doc.edit(old.version(), |tx| {
            tx.set_calculation_settings(CalculationSettings {
                date_system: next,
                ..old.model().calculation_settings()
            })
        })?;
        assert!(changed.confirmed_result(formula).is_none());
        let current = calculate(doc, &changed, &mut calc);
        for locale in [Locale::EnUs, Locale::EsEs] {
            view.locale = locale;
            output(&current, &view, &mut fonts, next);
            output(&old, &view, &mut fonts, original);
        }
        assert_eq!(doc.snapshot()?.version(), current.version());
    }
    Ok(())
}
