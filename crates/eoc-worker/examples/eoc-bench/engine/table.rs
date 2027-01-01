use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, FilterColumn, FilterCondition,
};
use eoc::render::{DevicePoint, DeviceRect, Point};
use eoc::table::calculation::{Command, Mode, Report};
use eoc::table::eval::Context;
use eoc::table::grid::{GridView, Selection};
use eoc::table::{edit, organize, pivot, remap};

const CELL_LIMIT: usize = 1 << 26;

/// Fixed so that volatile functions repeat.
fn context() -> Context {
    Context {
        now: 46_000.,
        seed: 1,
        cell_limit: CELL_LIMIT,
    }
}

pub(super) fn calculator(settings: &Map<String, Value>) -> Calculator {
    let count = |key: &str| {
        let value = settings.get(key).and_then(Value::as_u64)?;
        std::num::NonZeroUsize::new(value as usize)
    };
    let mut calculator = Calculator::default();
    calculator.parallelism = count("parallelism");
    calculator.block_size = count("block_size");
    calculator
}

fn address(snapshot: &Snapshot, v: &Value) -> Result<CellAddress> {
    let find = || {
        let part = |i: usize| u32::try_from(v[i].as_u64()?).ok();
        Some(CellAddress {
            table: snapshot.model().sheet_by_name(v[0].as_str()?)?,
            row: part(1)?,
            column: part(2)?,
        })
    };
    find().ok_or_else(|| Refusal::Refused("target:cell".into()))
}

fn range(snapshot: &Snapshot, v: &Value) -> Result<CellRange> {
    let start = address(snapshot, v)?;
    let size = |i: usize| v[i].as_u64().and_then(|n| u32::try_from(n).ok());
    let (Some(row_count), Some(column_count)) = (size(3), size(4)) else {
        return refuse("target:range");
    };
    Ok(CellRange {
        table: start.table,
        first_row: start.row,
        first_column: start.column,
        row_count,
        column_count,
    })
}

/// Applies [sheet, row, column, value] items in one transaction.
pub(super) fn edit_cells(session: &Session<'_>, open: &Open, items: &Value) -> Result<()> {
    let snapshot = open.snapshot(session)?;
    let mut edits = Vec::new();
    for item in items.as_array().into_iter().flatten() {
        let value = match &item[3] {
            Value::Number(n) => CellValue::Number(n.as_f64().unwrap_or(f64::NAN)),
            Value::Bool(b) => CellValue::Boolean(*b),
            Value::String(s) if s.starts_with('=') => CellValue::Formula(s.clone()),
            Value::String(s) => CellValue::Text(s.clone()),
            _ => CellValue::Blank,
        };
        edits.push((address(&snapshot, item)?, value));
    }
    if edits.is_empty() {
        return refuse("target:edits");
    }
    session
        .document(open.id)
        .map_err(code)?
        .edit(snapshot.version(), |tx| {
            for (at, value) in edits {
                edit::set_value(tx, at, value)?;
            }
            Ok(())
        })
        .map_err(code)?;
    Ok(())
}

fn calculate(session: &Session<'_>, open: &mut Open, command: Command) -> Result<Report> {
    let document = session.document(open.id).map_err(code)?;
    let version = document.snapshot().map_err(code)?.version();
    open.calculator.mode_override = Some(if command == Command::Edit {
        Mode::Automatic
    } else {
        Mode::Manual
    });
    let report = open
        .calculator
        .calculate(document, version, command, context())
        .map_err(code)?;
    if !report.failures.is_empty() {
        return wrong("formula_failures");
    }
    Ok(report)
}

/// Confirms the original values again. Otherwise repeating the undone edit would change nothing.
pub(super) fn settle(session: &Session<'_>, open: &mut Open) -> Result<()> {
    calculate(session, open, Command::Recalculate).map(drop)
}

/// Whether a formula the scenario reads has no confirmed result yet.
fn awaits_result(session: &Session<'_>, open: &Open, job: &Job) -> Result<bool> {
    let snapshot = open.snapshot(session)?;
    for item in job.target["read"].as_array().into_iter().flatten() {
        let at = address(&snapshot, item)?;
        let sheet = eoc::table::workbook::table(snapshot.model(), at.table).map_err(code)?;
        if sheet.formula(at.row, at.column).is_some() && snapshot.confirmed_result(at).is_none() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn values(session: &Session<'_>, open: &Open, job: &Job) -> Result<Value> {
    let snapshot = open.snapshot(session)?;
    let mut list = Vec::new();
    for item in job.target["read"].as_array().into_iter().flatten() {
        let at = address(&snapshot, item)?;
        let sheet = eoc::table::workbook::table(snapshot.model(), at.table).map_err(code)?;
        let stored = sheet.value(at.row, at.column);
        list.push(match (snapshot.confirmed_result(at), &stored) {
            (Some(CalculatedValue::Number(n)), _) | (None, CellValue::Number(n)) => json!(n),
            (Some(CalculatedValue::Boolean(b)), _) | (None, CellValue::Boolean(b)) => json!(b),
            (Some(CalculatedValue::Text(s) | CalculatedValue::Error(s)), _) => json!(s),
            (None, CellValue::Text(s) | CellValue::Error(s)) => json!(s),
            // An unconfirmed formula has no result, whatever its file cache shows.
            (None, CellValue::Formula(_)) => return wrong("unconfirmed_formula"),
            (Some(CalculatedValue::Blank), _) | (None, CellValue::Blank) => Value::Null,
        });
    }
    Ok(Value::Array(list))
}

fn calculated(session: &Session<'_>, open: &Open, job: &Job, report: &Report) -> Outcome {
    let list = values(session, open, job)?;
    Ok(Reply {
        artifact: Some(Artifact::Values),
        payload: list.to_string().into_bytes(),
        facts: facts([
            ("values", list),
            ("evaluated", json!(report.evaluated.len())),
        ]),
        path: facts([
            ("parallelism", json!(report.blocks.max_threads)),
            ("block_size", json!(report.blocks.max_formulas)),
            ("blocks", json!(report.blocks.blocks)),
            ("cells_read", json!(report.scans.cells_read)),
            ("rebuilt", json!(report.rebuilt)),
        ]),
    })
}

/// Pixels of the viewport around the target cell, with a hit test on that cell.
fn paint(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
    let snapshot = open.snapshot(session)?;
    let at = address(&snapshot, &job.target["cell"])?;
    let mut view = GridView::new(1920, 1080, 1., 1.).map_err(code)?;
    view.calculation = context();
    let bounds = view
        .layout(&snapshot, at.table)
        .and_then(|l| l.bounds(at.row, at.column))
        .map_err(code)?;
    let Some(bounds) = bounds else {
        return wrong("hidden_cell");
    };
    if bounds.right > 1000. * 9525. || bounds.bottom > 1000. * 9525. {
        view.scroll = Point {
            x: bounds.left,
            y: bounds.top,
        };
    }
    if let Some(length) = job.number("length") {
        let sheet = eoc::table::workbook::table(snapshot.model(), at.table).map_err(code)?;
        let focus = (at.row + length as u32, at.column);
        view.selection = Some(Selection::new(sheet, (at.row, at.column), focus).map_err(code)?);
    }
    let layout = view.layout(&snapshot, at.table).map_err(code)?;
    let Some(cell) = layout.visible().iter().find(|c| c.address == at) else {
        return wrong("hidden_cell");
    };
    let point = DevicePoint {
        x: f64::from(cell.clip.x) + f64::from(cell.clip.width) / 2.,
        y: f64::from(cell.clip.y) + f64::from(cell.clip.height) / 2.,
    };
    if layout.hit(point).map_err(code)? != Some(at) {
        return wrong("hit");
    }
    let selected = layout.visible().iter().filter(|c| c.selected).count();
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    let style = open.style();
    let tile = layout
        .paint(&mut open.fonts, &style, area, 1920 * 1080 * 4)
        .map_err(code)?;
    Ok(Reply {
        artifact: Some(Artifact::Pixels),
        facts: facts([
            ("width", json!(area.width)),
            ("height", json!(area.height)),
            ("selected", json!(selected)),
        ]),
        payload: tile.pixels().to_vec(),
        ..Reply::default()
    })
}

fn edited(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
    let mut result = paint(session, open, job)?;
    result
        .facts
        .insert("values".into(), values(session, open, job)?);
    Ok(result)
}

pub(super) fn save(
    session: &Session<'_>,
    open: &mut Open,
    target: SaveTarget,
) -> Result<eoc::SavePlan> {
    let version = open.snapshot(session)?.version();
    let stop = Arc::new(AtomicBool::new(false));
    session
        .prepare_workbook_save(version, target, &mut open.calculator, context(), stop)
        .map(|(_, plan)| plan)
        .map_err(code)
}

pub(super) fn setup(session: &Session<'_>, open: &mut Open, job: &Job) -> Result<()> {
    use Operation::*;
    let edits = &job.target["edits"];
    match job.operation {
        CalculatePending | CalculateFull | CalculateRebuild | CancelCalculation => {
            if job.operation == CalculatePending || !edits.is_null() {
                edit_cells(session, open, edits)?;
            }
            if job.operation == CalculatePending && !awaits_result(session, open, job)? {
                return refuse("nothing_pending");
            }
        }
        CalculateUnchanged | Sort | Filter | PrintLayout | ExportPdf | ExportImage | SplitText => {
            if job.operation == SplitText {
                fill_rows(session, open, job)?;
            }
            calculate(session, open, Command::Recalculate)?;
        }
        ScanText => {
            fill_rows(session, open, job)?;
            open.text = column_text(session, open, job)?;
        }
        Save | SaveAs | Reopen | Undo | Redo => edit_cells(session, open, edits)?,
        // A pivot cache reads confirmed results only.
        PivotRefresh => {
            edit_cells(session, open, edits)?;
            let snapshot = open.snapshot(session)?;
            let anchor = address(&snapshot, &job.target["anchor"])?;
            let source = pivot::get(&snapshot, anchor).map_err(code)?.layout.source;
            calculate(session, open, Command::Range(source))?;
        }
        _ => {}
    }
    if job.operation == Redo {
        doc::step(session, open, true)?;
    }
    Ok(())
}

/// Writes target.text into every row of the range, for text longer than any generated file holds.
fn fill_rows(session: &Session<'_>, open: &Open, job: &Job) -> Result<()> {
    if job.target["text"].is_null() {
        return Ok(());
    }
    let text = job.text("text")?;
    let snapshot = open.snapshot(session)?;
    let area = range(&snapshot, &job.target["range"])?;
    session
        .document(open.id)
        .map_err(code)?
        .edit(snapshot.version(), |tx| {
            for row in area.first_row..area.first_row + area.row_count {
                let at = CellAddress {
                    table: area.table,
                    row,
                    column: area.first_column,
                };
                edit::set_value(tx, at, CellValue::Text(text.into()))?;
            }
            Ok(())
        })
        .map_err(code)?;
    Ok(())
}

/// The rows that SplitText would search, repeated up to the requested size.
fn column_text(session: &Session<'_>, open: &Open, job: &Job) -> Result<String> {
    let snapshot = open.snapshot(session)?;
    let area = range(&snapshot, &job.target["range"])?;
    let sheet = eoc::table::workbook::table(snapshot.model(), area.table).map_err(code)?;
    let mut rows = String::new();
    for row in area.first_row..area.first_row + area.row_count {
        if let CellValue::Text(text) = sheet.value(row, area.first_column) {
            rows.push_str(&text);
            rows.push('\n');
        }
    }
    if rows.is_empty() {
        return refuse("target:range");
    }
    let size = job.need("bytes")? as usize;
    Ok(rows.repeat(size.div_ceil(rows.len())))
}

fn delimiter(job: &Job) -> Result<char> {
    match job.text("delimiter")?.chars().next() {
        Some(mark) if mark.is_ascii() => Ok(mark),
        _ => refuse("target:delimiter"),
    }
}

fn printed(snapshot: &Snapshot, job: &Job) -> Result<SheetOutput> {
    let at = address(snapshot, &job.target["cell"])?;
    let mut never = || false;
    let locale = Default::default();
    SheetOutput::new(snapshot, at.table, locale, &context(), 100_000, &mut never).map_err(code)
}

fn cancel(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
    let delay = Duration::from_millis(job.need("delay_ms")?);
    let document = session.document(open.id).map_err(code)?;
    let before = document.snapshot().map_err(code)?.version();
    let stop = AtomicBool::new(false);
    open.calculator.mode_override = Some(Mode::Manual);
    let calculator = &mut open.calculator;
    let (result, latency) = thread::scope(|scope| {
        let task = scope.spawn(|| {
            calculator
                .calculate_until(document, before, Command::Rebuild, context(), &stop)
                .map(drop)
        });
        thread::sleep(delay);
        let at = Instant::now();
        stop.store(true, Ordering::Release);
        (task.join(), at.elapsed())
    });
    match result {
        Ok(Ok(())) => return Err(Refusal::Raced),
        Ok(Err(eoc::table::calculation::Error::Cancelled)) => {}
        Ok(Err(error)) => return Err(code(error)),
        Err(_) => return wrong("panicked"),
    }
    let kept = document.snapshot().map_err(code)?.version() == before;
    Ok(Reply {
        artifact: Some(Artifact::Released),
        facts: facts([("version_kept", json!(kept))]),
        path: facts([("elapsed_ns", json!(latency.as_nanos() as u64))]),
        ..Reply::default()
    })
}

pub(super) fn run(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
    use Operation::*;
    let target = &job.target;
    let snapshot = open.snapshot(session)?;
    let document = session.document(open.id).map_err(code)?;
    match job.operation {
        New | Open | Reopen => {
            let shown = paint(session, open, job)?;
            // A reopened file already contains the saved edit and needs a different one.
            let probe = [&target["probe"], &target["edits"]];
            let probe = probe.into_iter().find(|v| !v.is_null());
            edit_cells(session, open, probe.unwrap_or(&Value::Null))?;
            let result = edited(session, open, job)?;
            if result.payload == shown.payload {
                return wrong("unchanged_view");
            }
            Ok(result)
        }
        FullyAvailable => {
            if !target["edits"].is_null() {
                edit_cells(session, open, &target["edits"])?;
            }
            let report = calculate(session, open, Command::Edit)?;
            calculated(session, open, job, &report)
        }
        Select => paint(session, open, job),
        Type => {
            edit_cells(session, open, &target["edits"])?;
            edited(session, open, job)
        }
        Paste | Drag => {
            let from = range(&snapshot, &target["range"])?;
            let to = address(&snapshot, &target["to"])?;
            document
                .edit(snapshot.version(), |tx| {
                    if job.operation == Paste {
                        remap::copy_range(tx, from, to)
                    } else {
                        remap::move_range(tx, from, to)
                    }
                })
                .map_err(code)?;
            edited(session, open, job)
        }
        Undo | Redo => {
            doc::step(session, open, job.operation == Undo)?;
            edited(session, open, job)
        }
        CalculateEdit => {
            edit_cells(session, open, &target["edits"])?;
            let report = calculate(session, open, Command::Edit)?;
            calculated(session, open, job, &report)
        }
        CalculatePending | CalculateUnchanged => {
            let report = calculate(session, open, Command::Recalculate)?;
            calculated(session, open, job, &report)
        }
        CalculateFull | CalculateRebuild => {
            let command = if job.operation == CalculateFull {
                Command::Full
            } else {
                Command::Rebuild
            };
            let report = calculate(session, open, command)?;
            calculated(session, open, job, &report)
        }
        CancelCalculation => cancel(session, open, job),
        Sort => {
            let area = range(&snapshot, &target["range"])?;
            let keys: Option<Vec<_>> = target["keys"].as_array().map(|list| {
                list.iter()
                    .map(|k| remap::SortKey {
                        column: k[0].as_u64().unwrap_or(0) as u32,
                        descending: k[1].as_bool().unwrap_or(false),
                    })
                    .collect()
            });
            let Some(keys) = keys.filter(|k| !k.is_empty()) else {
                return refuse("target:keys");
            };
            remap::sort_confirmed(document, &snapshot, area, &keys).map_err(code)?;
            calculate(session, open, Command::Edit)?;
            edited(session, open, job)
        }
        Filter => {
            let area = range(&snapshot, &target["range"])?;
            let items = vec![job.text("filter_value")?.to_owned()];
            let criteria = vec![FilterColumn {
                column: job.need("filter_column")? as u32,
                condition: FilterCondition::Values {
                    items,
                    blank: false,
                },
            }];
            let next = organize::apply_filter(document, &snapshot, area, criteria).map_err(code)?;
            let sheet = eoc::table::workbook::table(next.model(), area.table).map_err(code)?;
            let excluded: usize = sheet
                .filters()
                .iter()
                .flat_map(|f| &f.excluded)
                .map(ExactSizeIterator::len)
                .sum();
            let mut result = edited(session, open, job)?;
            result.facts.insert(
                "visible_rows".into(),
                json!(area.row_count as usize - 1 - excluded),
            );
            Ok(result)
        }
        ArrayFormula => {
            let area = range(&snapshot, &target["range"])?;
            let formula = job.text("formula")?;
            document
                .edit(snapshot.version(), |tx| {
                    edit::set_array_formula(tx, area, formula)
                })
                .map_err(code)?;
            let report = calculate(session, open, Command::Edit)?;
            calculated(session, open, job, &report)
        }
        PivotRefresh => {
            let anchor = address(&snapshot, &target["anchor"])?;
            pivot::refresh(document, &snapshot, anchor).map_err(code)?;
            edited(session, open, job)
        }
        SplitText => {
            let options = organize::SplitOptions {
                delimiter: delimiter(job)?,
                quote: Some('"'),
                overwrite: false,
            };
            let from = range(&snapshot, &target["range"])?;
            let to = address(&snapshot, &target["to"])?;
            organize::split_columns(document, &snapshot, from, to, options, CELL_LIMIT)
                .map_err(code)?;
            edited(session, open, job)
        }
        ScanText => {
            let stops = [delimiter(job)? as u8, b'"', b'\r', b'\n', 0];
            let kernels = Kernels::active();
            let mut rest = open.text.as_bytes();
            let mut count = 0_u64;
            loop {
                let at = kernels.find_any(rest, &stops);
                if at == rest.len() {
                    break;
                }
                count += 1;
                rest = &rest[at + 1..];
            }
            Ok(Reply {
                artifact: Some(Artifact::Values),
                facts: facts([("stops", json!(count))]),
                payload: count.to_le_bytes().to_vec(),
                ..Reply::default()
            })
        }
        ExportPdf => {
            let at = address(&snapshot, &job.target["cell"])?;
            let content = Content::Workbook {
                sheets: vec![at.table],
                locale: Default::default(),
                context: context(),
                page_limit: 100_000,
                options: SheetOptions {
                    style: open.style(),
                    ..SheetOptions::default()
                },
            };
            portable(&snapshot, &open.fonts, content, job)
        }
        ExportImage => {
            let output = [printed(&snapshot, job)?];
            let options = SheetOptions {
                style: open.style(),
                ..SheetOptions::default()
            };
            let selection = exported(job);
            let fonts = &mut open.fonts;
            let pages = SheetPages::new(&output, fonts, &options, &selection, &mut || false)
                .and_then(PageSet::sheets)
                .map_err(code)?;
            picture(pages, job)
        }
        PrintLayout => {
            let output = printed(&snapshot, job)?;
            let mut payload = Vec::new();
            for cell in output.preview().iter().flat_map(|p| &p.cells) {
                payload.extend(cell.address.row.to_le_bytes());
                payload.extend(cell.address.column.to_le_bytes());
                payload.extend(cell.value.text.as_bytes());
            }
            Ok(Reply {
                artifact: Some(Artifact::Instructions),
                facts: facts([("pages", json!(output.preview().len()))]),
                payload,
                ..Reply::default()
            })
        }
        _ => refuse("operation"),
    }
}
