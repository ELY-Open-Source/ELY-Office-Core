//! Whole tasks must not depend on the instruction set that runs them.
use std::fmt::Write;
use std::num::NonZeroU64;
use std::time::Instant;

use eoc::delimited::{Dialect, Options};
use eoc::export::show;
use eoc::model::{
    CalculatedValue, CellAddress, CellValue, ColorStop, Document, Drawing, DrawingStyle, Fill,
    Model, Object, Shadow, Shape, SlideSize, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc::render::simd::{Backend, Kernels};
use eoc::render::{DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, Layout, Viewport};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::{eval::Context, workbook};
use eoc::{Conformance, FileFormat, Session};
use eoc_text::Fonts;

const ROWS: u32 = 12_000;
const CONTEXT: Context = Context {
    now: 45_123.75,
    seed: 57,
    cell_limit: 200_000,
};

fn backends() -> Vec<Backend> {
    let found: Vec<_> = Backend::ALL
        .into_iter()
        .filter(|backend| backend.check().is_ok())
        .collect();
    eprintln!("stage=simd_tasks {found:?}");
    found
}

/// Compares every backend with the portable result, then rotates the order of timed runs.
fn compare<T: PartialEq>(name: &str, rounds: usize, mut run: impl FnMut() -> T) {
    let found = backends();
    Kernels::force(Some(Backend::Portable)).unwrap();
    let expected = run();
    let mut times = vec![Vec::new(); found.len()];
    for round in 0..rounds.max(1) {
        for step in 0..found.len() {
            let slot = (round + step) % found.len();
            Kernels::force(Some(found[slot])).unwrap();
            let start = Instant::now();
            let result = run();
            times[slot].push(start.elapsed().as_secs_f64() * 1e3);
            assert!(result == expected, "{name} {:?}", found[slot]);
        }
    }
    Kernels::force(None).unwrap();
    assert!(run() == expected, "{name} automatic");
    if rounds > 1 {
        for (backend, mut times) in found.into_iter().zip(times) {
            times.sort_by(f64::total_cmp);
            let at = |share: usize| times[(times.len() * share / 100).min(times.len() - 1)];
            println!(
                "{name:<14} {backend:?} p50={:.3}ms p95={:.3}ms",
                at(50),
                at(95)
            );
        }
    }
}

fn csv() -> String {
    let mut text = String::from("Region,Amount,Rate,Note\r\n");
    for row in 0..ROWS {
        let amount = u64::from(row) * 7_919_000;
        let rate = row % 97;
        writeln!(
            text,
            "Region {},{amount},{rate}.25,\"Q{}: \"\"net\"\" <R&D>, {} \u{5355}\u{4ef7}\u{ff0c}\u{542b}\u{7a0e}\"\r",
            row % 40,
            row % 4,
            "delivered to the northern warehouse ".repeat(row as usize % 5),
        )
        .unwrap();
    }
    text
}

fn import_and_save(rounds: usize) {
    let source = csv();
    let format = FileFormat::Xlsx(Conformance::Transitional);
    compare("csv_import", rounds, || {
        let preview = Options::new(Dialect::CSV)
            .preview(source.as_bytes())
            .unwrap();
        assert_eq!(preview.dimensions(), (ROWS + 1, 4));
        preview.table().clone()
    });
    let preview = Options::new(Dialect::CSV)
        .preview(source.as_bytes())
        .unwrap();
    let mut session = Session::default();
    let id = session.import_delimited(preview).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    compare("xlsx_encode", rounds, || {
        let plan = session.plan_conversion(&snapshot, format).unwrap();
        plan.encode_confirmed().unwrap()
    });
    let plan = session.plan_conversion(&snapshot, format).unwrap();
    let bytes = plan.encode_confirmed().unwrap();
    compare("xlsx_open", rounds, || {
        let mut session = Session::default();
        let id = session.open_bytes(&bytes).unwrap();
        let state = session.document(id).unwrap().snapshot().unwrap();
        let sheet = state.model().order()[0];
        workbook::table(state.model(), sheet).unwrap().clone()
    });
}

fn aggregate(rounds: usize) {
    let doc = workbook::new_workbook().unwrap();
    let state = doc.snapshot().unwrap();
    let id = state.model().order()[0];
    let mut grid = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    let mut formulas = 0;
    for row in 0..ROWS {
        let key = f64::from(row * 7919 % ROWS);
        let near = if row % 500 == 0 {
            100.0f64.next_up()
        } else {
            key / 4.0
        };
        for (column, value) in [key, f64::from(row) * 4e6, near].into_iter().enumerate() {
            grid.set_value(row, column as u32, CellValue::Number(value))
                .unwrap();
        }
    }
    for step in 0..60 {
        let limit = step * ROWS / 60;
        for source in [
            format!("=SUMIFS(B1:B{ROWS},A1:A{ROWS},\">{limit}\",C1:C{ROWS},\"<>100\")"),
            format!("=COUNTIFS(A1:A{ROWS},\"<={limit}\",C1:C{ROWS},\">=100\")"),
            format!("=AVERAGEIF(A1:A{ROWS},\"<{limit}\",C1:C{ROWS})"),
            format!(
                "=MAXIFS(B1:B{ROWS},C1:C{ROWS},\"<{limit}\")-MINIFS(B1:B{ROWS},A1:A{ROWS},\">{limit}\")"
            ),
        ] {
            grid.set_value(formulas, 7, CellValue::Formula(source))
                .unwrap();
            formulas += 1;
        }
    }
    doc.edit(state.version(), |tx| tx.replace(id, Object::Table(grid)))
        .unwrap();
    let bits = |state: &eoc::model::Snapshot| -> Vec<_> {
        (0..formulas)
            .map(|row| {
                let at = CellAddress {
                    table: id,
                    row,
                    column: 7,
                };
                match state.confirmed_result(at) {
                    Some(CalculatedValue::Number(n)) => Ok(n.to_bits()),
                    other => Err(format!("{other:?}")),
                }
            })
            .collect()
    };
    let total: f64 = (1..ROWS)
        .filter(|row| row * 7919 % ROWS > 0 && row % 500 != 0 && row * 7919 % ROWS != 400)
        .map(|row| f64::from(row) * 4e6)
        .sum();
    assert!(total > f64::from(u32::MAX));
    compare("sheet_filter", rounds, || {
        let report = Calculator::default()
            .calculate(
                &doc,
                doc.snapshot().unwrap().version(),
                Command::Full,
                CONTEXT,
            )
            .unwrap();
        assert!(report.failures.is_empty(), "{:?}", report.failures);
        let found = bits(&doc.snapshot().unwrap());
        assert_eq!(found[0], Ok(total.to_bits()));
        found
    });
}

fn drawings() -> (Model, Vec<eoc::model::ObjectId>) {
    let unit = EMU_PER_LOGICAL_PX as u64;
    let mut model = Model::default();
    let page = model.begin_slide().unwrap();
    model
        .set_slide_size(SlideSize {
            width_emu: 960 * unit,
            height_emu: 720 * unit,
        })
        .unwrap();
    let fills = [
        Fill::Solid([255, 0, 0, 128]),
        Fill::Linear {
            angle: 0,
            stops: vec![
                ColorStop {
                    offset: 0,
                    rgba: [10, 200, 30, 90],
                },
                ColorStop {
                    offset: 100_000,
                    rgba: [250, 20, 230, 255],
                },
            ],
        },
        Fill::Solid([17, 99, 201, 77]),
    ];
    let ids = fills
        .into_iter()
        .enumerate()
        .map(|(index, fill)| {
            let shape = if index == 2 {
                Shape::Ellipse
            } else {
                Shape::Rectangle
            };
            let drawing = Drawing {
                left_emu: 20 * EMU_PER_LOGICAL_PX * index as i64,
                top_emu: 30 * EMU_PER_LOGICAL_PX * index as i64,
                width_emu: 880 * unit,
                height_emu: 640 * unit,
                shape,
            };
            let id = model.insert_on_slide(page, drawing).unwrap();
            let shadow = (index == 0).then_some(Shadow {
                rgba: [0, 0, 0, 120],
                offset_emu: [6 * EMU_PER_LOGICAL_PX; 2],
                blur_emu: 4 * unit,
                ..Shadow::default()
            });
            let style = DrawingStyle {
                fill: Some(fill),
                shadow,
                ..Default::default()
            };
            model.set_drawing_style(id, style).unwrap();
            id
        })
        .collect();
    (model, ids)
}

fn paint(rounds: usize) {
    let (model, ids) = drawings();
    let page = model.slides()[0];
    let state = Document::new(model).unwrap().snapshot().unwrap();
    let unit = EMU_PER_LOGICAL_PX as u64;
    let layout = Layout {
        content_width_emu: NonZeroU64::new(960 * unit).unwrap(),
        content_height_emu: NonZeroU64::new(720 * unit).unwrap(),
    };
    let viewport = Viewport::new(1279, 961, 4.0 / 3.0, 1.0).unwrap();
    let draws: Vec<_> = ids
        .into_iter()
        .map(|id| Draw::Drawing {
            id,
            angle: 0,
            rgba: [0, 0, 0, 200],
        })
        .collect();
    let list = DisplayList::new(&state, 0, layout, viewport, &draws).unwrap();
    let area = DeviceRect {
        x: 3,
        y: 5,
        width: 1271,
        height: 953,
    };
    compare("tile_paint", rounds, || {
        list.paint(area, usize::MAX).unwrap().pixels().to_vec()
    });
    let mut fonts = Fonts::default();
    let mut output = show::Output::new(&state, &[page], &mut fonts, &Default::default()).unwrap();
    compare("slide_image", rounds, || {
        output
            .image(0, 96, [255, 255, 255, 0], &mut || false)
            .unwrap()
            .rgba
    });
}

#[test]
fn every_available_path_gives_the_portable_result_for_real_tasks() {
    import_and_save(0);
    aggregate(0);
    paint(0);
}

#[test]
#[ignore = "timing on an idle release build"]
fn measure_tasks() {
    import_and_save(31);
    aggregate(31);
    paint(31);
}
