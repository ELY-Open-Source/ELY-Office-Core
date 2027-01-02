//! Acceptance flow A39: typing, a forced recalculation loop and a slide timeline share one limit.
//!
//! The limit drops to one slot while everything runs. `EOC_A39_ROWS` and `EOC_A39_INPUTS` enlarge
//! the workbook and the trace. The time limits of PRD 12.7 belong to the reference machine.

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use eoc::doc::{PrintOptions, paginate};
use eoc::model::{
    AnimationEffect, CalculatedValue, CellAddress, CellValue, Object, Shape, SlideAnimation,
    SlideSize, Snapshot,
};
use eoc::show::timeline::{Frame, Timeline, Trigger};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::text::{Fonts, TextStyle};
use eoc::{
    Conformance::Transitional,
    Engine,
    FileFormat::{Docx, Pptx, Xlsx},
    Limits as EngineLimits, OutputTarget, Queue, SavePlan, Session,
};

use super::common::*;

const CONTEXT: Context = Context {
    now: 46_022.5,
    seed: 1,
    cell_limit: 1 << 24,
};

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name).map_or(default, |n| n.parse().unwrap())
}

fn letter(session: &mut Session<'_>) -> Result<eoc::model::DocumentId> {
    let id = session.create(Docx(Transitional))?;
    let doc = session.document(id)?;
    doc.edit(doc.snapshot()?.version(), |tx| {
        for n in 0..200 {
            tx.insert(Object::Paragraph(format!("Line {n} ").repeat(12)))?;
        }
        Ok(())
    })?;
    Ok(id)
}

/// Two columns in which each row depends on the row above, and one total.
fn book(session: &mut Session<'_>, rows: u32) -> Result<eoc::model::DocumentId> {
    let id = session.create(Xlsx(Transitional))?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let table = blank.model().order()[0];
    let at = |row, column| CellAddress { table, row, column };
    doc.edit(blank.version(), |tx| {
        for row in 0..rows {
            let n = row + 1;
            set_value(tx, at(row, 0), CellValue::Number(f64::from(row % 97)))?;
            set_value(tx, at(row, 1), CellValue::Formula(format!("=A{n}*3+1")))?;
            let chain = if row == 0 {
                "=B1".into()
            } else {
                format!("=C{row}+B{n}")
            };
            set_value(tx, at(row, 2), CellValue::Formula(chain))?;
        }
        let total = format!("=SUM(B1:B{rows})");
        set_value(tx, at(0, 4), CellValue::Formula(total))
    })?;
    Ok(id)
}

/// Every frame of a one-second effect on a page with one moving box.
fn frames(snapshot: &Snapshot) -> Vec<Frame> {
    let page = snapshot.model().slides()[0];
    let mut timeline = Timeline::new(snapshot, page).unwrap();
    assert!(timeline.trigger(Trigger::Advance, 0).unwrap());
    (0..=50).map(|n| timeline.sample(n * 10).unwrap()).collect()
}

fn deck(session: &mut Session<'_>) -> Result<Snapshot> {
    let id = session.create(Pptx(Transitional))?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let page = blank.model().slides()[0];
    Ok(doc.edit(blank.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })?;
        let Object::Drawing(mut moving) = drawing("") else {
            unreachable!()
        };
        moving.shape = Shape::Rectangle;
        let moving = tx.insert_on_slide(page, moving)?;
        tx.insert_animation(
            page,
            0,
            SlideAnimation::new(moving, AnimationEffect::FadeIn),
        )
    })?)
}

fn values(snapshot: &Snapshot) -> Vec<(CellAddress, CalculatedValue)> {
    let cells = snapshot.calculated_cells();
    cells.map(|(at, value)| (at, value.clone())).collect()
}

fn run(limit: usize) -> Result {
    let rows = setting("EOC_A39_ROWS", 3_000) as u32;
    let inputs = setting("EOC_A39_INPUTS", 60);
    let folder = Folder::new();
    let store = folder.store();
    let engine = Engine::new(EngineLimits {
        parallelism: NonZeroUsize::new(limit).unwrap(),
        ..EngineLimits::default()
    })
    .unwrap();
    let scheduler = engine.scheduler();
    let mut session = engine.session();
    let (letter, book, deck) = (
        letter(&mut session)?,
        book(&mut session, rows)?,
        deck(&mut session)?,
    );
    let sheet = session.shared_document(book)?;
    let calculator = Arc::<Mutex<Calculator>>::default();
    let version = |sheet: &eoc::model::Document| sheet.snapshot().unwrap().version();
    let calculate = || {
        let order = (Command::Full, CONTEXT);
        let (sheet, calculator) = (sheet.clone(), calculator.clone());
        let expected = version(&sheet);
        engine.recalculate(Queue::Background, sheet, calculator, expected, order)
    };
    // Nothing competes with the first round. Each later one has to give the same answers.
    let alone = values(&calculate().unwrap().wait().unwrap().snapshot);
    assert_eq!(alone.len(), 2 * rows as usize + 1);
    let still = frames(&deck);

    let log = Arc::new(start(&session, letter, &store)?);
    let (mut rounds, mut after_drop) = (0, 0);
    // Whether the running round began after the limit had dropped.
    let mut alone_slot = false;
    let mut round = calculate().unwrap();
    let (mut save, mut point) = (None, None);
    let mut typed = String::new();
    // Typing goes on until two rounds have started and ended on the single slot.
    let mut input = 0;
    while input < inputs || after_drop < 2 {
        assert!(input < inputs * 1_000, "the calculation makes no progress");
        if typed.len() == 200 {
            typed.clear();
        }
        typed.push(char::from(b'a' + (input % 26) as u8));
        let snapshot = set_text(&session, letter, &typed)?;
        assert_eq!(text(&session, letter)?, typed);
        assert!(frames(&deck) == still, "{limit} {input}");
        if input == inputs / 3 {
            scheduler.set_limit(1);
            scheduler.wait_within_limit().unwrap();
            let job = session.output_job(&snapshot, OutputTarget::NewFile)?;
            let saving = engine.encode_output(Queue::Standard, job).unwrap();
            let capture = session.capture_recovery(&log, &snapshot, None)?.unwrap();
            let clocks = (|| 0, || 1);
            let writing = engine.write_recovery(Queue::Standard, log.clone(), capture, DUE, clocks);
            save = Some((saving, typed.clone()));
            point = Some((writing.unwrap(), typed.clone()));
        }
        if input > inputs / 3 {
            let now = scheduler.stats();
            assert!(now.running <= 1, "{now:?}");
        }
        if round.status().state.is_final() {
            assert!(values(&round.wait().unwrap().snapshot) == alone);
            rounds += 1;
            after_drop += usize::from(alone_slot);
            alone_slot = input > inputs / 3;
            round = calculate().unwrap();
        }
        input += 1;
    }

    // The save and the recovery point finish on the single slot while the calculation still loops.
    let (save, saved) = save.unwrap();
    let output = save.wait().unwrap();
    let SavePlan::Write(bytes) = &output.content else {
        panic!("nothing was written")
    };
    let mut check = Session::default();
    let copy = check.open_bytes(bytes)?;
    assert_eq!(text(&check, copy)?, saved);
    let (point, kept) = point.unwrap();
    point.wait().unwrap();
    log.release()?;
    assert_eq!(rebuilt(&store, log.branch())?, kept);
    assert!(values(&round.wait().unwrap().snapshot) == alone);
    let last = calculate().unwrap().wait().unwrap();
    assert!(values(&last.snapshot) == alone && last.blocks.max_threads <= 1);
    eprintln!("a39 limit={limit} rounds={rounds} after_drop={after_drop}");

    // The pages of the newest text are those of a layout that had the machine for itself.
    let fonts = || {
        let mut fonts = Fonts::default();
        let face = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
        fonts.add_embedded(face.as_slice().into()).unwrap();
        fonts
    };
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    let newest = session.document(letter)?.snapshot()?;
    let state = (Default::default(), fonts());
    let laid = engine.paginate(Queue::Visible, newest.clone(), state, options.clone(), None);
    let mut laid = laid.unwrap().wait().unwrap();
    let pages = laid
        .pagination
        .finish(&newest, &mut laid.fonts, &options)
        .unwrap();
    assert!(
        pages
            == paginate(&newest, &mut fonts(), &options)
                .unwrap()
                .as_slice()
    );
    let end = scheduler.stats();
    assert!(end.peak <= limit, "{end:?}");
    Ok(())
}

#[test]
fn a39_contending_work_keeps_its_results_and_moves_on_when_the_limit_drops() -> Result {
    let available = std::thread::available_parallelism().unwrap().get();
    for limit in [1, 2, available.max(3)] {
        run(limit)?;
    }
    Ok(())
}
