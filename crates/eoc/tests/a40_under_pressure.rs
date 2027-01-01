//! Acceptance flow A40: a recalculation, an edit and an export of an old revision under a memory limit.
//!
//! `EOC_A40_ROWS` sets the size of the workbook. The suite uses 2,000 rows.

use eoc::model::memory::{Limits as Quotas, MemoryError, Quota};
use eoc::model::{
    CalculatedValue, CellAddress, CellValue, DocumentId, EditTarget, ModelError, Object, Snapshot,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::{
    Conformance::Transitional,
    Engine, FileError,
    FileFormat::{Docx, Xlsx},
    Limits, OutputTarget, Queue, SavePlan, SaveTarget, Session, TaskError,
};

type Result<T = ()> = std::result::Result<T, FileError>;

/// Kept for saving once the rest of the account is full.
const RESERVED: u64 = 64 << 20;

fn rows() -> u32 {
    std::env::var("EOC_A40_ROWS").map_or(2_000, |n| n.parse().unwrap())
}

fn letter(session: &mut Session<'_>) -> Result<DocumentId> {
    let id = session.create(Docx(Transitional))?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    doc.edit(blank.version(), |tx| {
        for n in 0..400 {
            tx.insert(Object::Paragraph(format!("L{n}")))?;
        }
        Ok(())
    })?;
    Ok(id)
}

fn book(session: &mut Session<'_>, rows: u32) -> Result<(DocumentId, CellAddress)> {
    let id = session.create(Xlsx(Transitional))?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    let at = |row, column| CellAddress {
        table: sheet,
        row,
        column,
    };
    doc.edit(blank.version(), |tx| {
        for row in 0..rows {
            set_value(tx, at(row, 0), CellValue::Number(f64::from(row)))?;
            let source = format!("=A{}*2", row + 1);
            set_value(tx, at(row, 1), CellValue::Formula(source))?;
        }
        let total = format!("=SUM(B1:B{rows})");
        set_value(tx, at(0, 3), CellValue::Formula(total))
    })?;
    Ok((id, at(0, 3)))
}

fn last(snapshot: &Snapshot) -> Result<String> {
    let id = *snapshot.model().order().last().unwrap();
    Ok(EditTarget::Object(id).text(snapshot.model())?.to_owned())
}

fn append(session: &Session<'_>, id: DocumentId, text: &str) -> Result<Snapshot> {
    let doc = session.document(id)?;
    Ok(doc.edit(doc.snapshot()?.version(), |tx| {
        tx.insert(Object::Paragraph(text.into())).map(drop)
    })?)
}

#[test]
fn a40_limits_stop_new_work_by_name_and_keep_edits_old_exports_and_later_saves() -> Result {
    let rows = rows();
    let engine = Engine::new(Limits {
        parallelism: 3.try_into().unwrap(),
        ..Limits::default()
    })
    .unwrap();
    let mut session = engine.session();
    let letter = letter(&mut session)?;
    let (book, total) = book(&mut session, rows)?;

    // Calculation and export of the old revision start, then the document is edited.
    let old = append(&session, letter, "old")?;
    let job = session.output_job(&old, OutputTarget::NewFile)?;
    let table = session.shared_document(book)?;
    let calculating = engine
        .submit::<Snapshot, String>(Queue::Background, move |context| {
            let version = table.snapshot().unwrap().version();
            let settings = Context {
                now: 46_022.5,
                seed: 1,
                cell_limit: 1 << 24,
            };
            context.check()?;
            let report = Calculator::default()
                .calculate(&table, version, Command::Full, settings)
                .map_err(|error| TaskError::Failed(format!("{error:?}")))?;
            Ok(report.snapshot)
        })
        .unwrap();
    let writing = engine.encode_output(Queue::Standard, job).unwrap();
    let new = append(&session, letter, "unsaved")?;
    let written = writing.wait().unwrap();
    assert_eq!(written.plan.version, old.version());
    let SavePlan::Write(bytes) = &written.content else {
        panic!("nothing was written")
    };
    let mut check = Session::default();
    let copy = check.open_bytes(bytes)?;
    assert_eq!(last(&check.document(copy)?.snapshot()?)?, "old");
    let result = calculating.wait().unwrap();
    let expected = f64::from(rows) * f64::from(rows - 1);
    assert_eq!(
        result.confirmed_result(total),
        Some(&CalculatedValue::Number(expected))
    );

    // A task that asks for more than the engine has fails by name. Nothing it held stays.
    let before = engine.usage().memory_bytes;
    let limit = engine.limits().memory_bytes;
    let greedy = engine
        .submit::<(), ()>(Queue::Standard, move |context| {
            let _half = context.reserve::<()>(limit / 4)?;
            context.reserve::<()>(limit)?;
            Ok(())
        })
        .unwrap()
        .wait();
    let Err(TaskError::Memory(MemoryError::Limit(refused))) = greedy else {
        panic!("{greedy:?}")
    };
    assert!(matches!(refused.quota, Quota::Process | Quota::Task));
    assert!(refused.before <= refused.limit && refused.after > refused.limit);
    assert_eq!(engine.usage().memory_bytes, before);

    // With the account full, a further edit is refused and the unsaved one still reaches a file.
    let used = engine.ledger().usage().bytes;
    engine
        .ledger()
        .set_limits(Quotas {
            process: used + RESERVED,
            high: used,
            low: used,
            reserved: RESERVED,
            ..Quotas::default()
        })
        .unwrap();
    let doc = session.document(letter)?;
    let extra = doc.edit(new.version(), |tx| {
        tx.insert(Object::Paragraph("more".into())).map(drop)
    });
    let Err(ModelError::Memory(MemoryError::Limit(refused))) = extra else {
        panic!("the edit was accepted")
    };
    assert_eq!((refused.quota, refused.limit), (Quota::Process, used));
    assert_eq!(doc.snapshot()?.version(), new.version());
    assert!(doc.is_modified()? && doc.can_undo(new.version())?);
    let tight = session.encode(&new, SaveTarget::NewFile)?;
    let copy = check.open_bytes(&tight)?;
    assert_eq!(last(&check.document(copy)?.snapshot()?)?, "unsaved");

    // Released snapshots give room back, and editing and saving go on.
    drop((written, old, result));
    assert!(engine.usage().memory_bytes < used);
    let more = append(&session, letter, "more")?;
    let bytes = session.encode(&more, SaveTarget::NewFile)?;
    let copy = check.open_bytes(&bytes)?;
    assert_eq!(last(&check.document(copy)?.snapshot()?)?, "more");
    drop((new, more));
    session.close(letter)?;
    session.close(book)?;
    session.wait_released();
    assert_eq!(engine.usage().memory_bytes, 0);
    Ok(())
}
