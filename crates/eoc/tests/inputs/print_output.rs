use super::*;

use eoc::model::{
    CalculatedValue, Cell, CellAddress, CellRange, CellValue, Condition, ConditionalRule,
    ConditionalStyle, Document, FilterColumn, FilterCondition, Format, NamedStyle, PrintArea,
    PrintPaper, RuleLook, RuleOperator, SheetPrintSettings, SheetRule, Style, StyleKind,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    format::{Locale, ValueKind},
    grid::{DEFAULT_COLUMN_WIDTH as W, DEFAULT_ROW_HEIGHT as H},
    organize::apply_filter,
    print::{PrintRect, set_settings},
    rules, workbook,
};
use eoc_export::{
    OutputError, PageParity, PageSelection,
    sheet::{PrintedCell, PrintedPage, SheetError, SheetOutput, WaitingCells},
};
use eoc_render::RenderError;

const CONTEXT: Context = Context {
    now: 45_123.75,
    seed: 31,
    cell_limit: 64,
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn single(cell: CellAddress) -> CellRange {
    CellRange {
        table: cell.table,
        first_row: cell.row,
        first_column: cell.column,
        row_count: 1,
        column_count: 1,
    }
}

fn output(
    state: &Snapshot,
    page_limit: usize,
    cell_limit: usize,
) -> std::result::Result<SheetOutput, SheetError> {
    SheetOutput::new(
        state,
        state.model().order()[0],
        Locale::EnUs,
        &Context {
            cell_limit,
            ..CONTEXT
        },
        page_limit,
        &mut || false,
    )
}

fn printed(page: &PrintedPage, address: CellAddress) -> &PrintedCell {
    let mut matches = page.cells.iter().filter(|c| c.address == address);
    let cell = matches.next().unwrap();
    assert!(matches.next().is_none());
    cell
}

fn filtered(doc: &Document) -> Result<Snapshot> {
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let entered = doc.edit(empty.version(), |tx| {
        for (r, s) in ["EOC", "A", "A", "A", "B", "A", "A"]
            .into_iter()
            .enumerate()
        {
            edit::set_value(tx, at(id, r as u32, 0), CellValue::Text(s.into()))?;
        }
        for (r, c, s) in [(0, 1, "C"), (0, 4, "D"), (5, 4, "ABC")] {
            edit::set_value(tx, at(id, r, c), CellValue::Text(s.into()))?;
        }
        for (r, c, n) in [(1, 1, 1.), (3, 3, 3.), (6, 3, 63.), (6, 5, 65.)] {
            edit::set_value(tx, at(id, r, c), CellValue::Number(n))?;
        }
        // A hidden column, a manually hidden row, a filtered row and a row outside the print area.
        for (r, c) in [(1, 2), (2, 3), (4, 3), (7, 5)] {
            edit::set_value(tx, at(id, r, c), CellValue::Formula("=1+1".into()))?;
        }
        edit::merge(
            tx,
            CellRange {
                table: id,
                first_row: 5,
                first_column: 4,
                row_count: 1,
                column_count: 2,
            },
        )?;
        edit::configure(tx, id, |grid| {
            grid.rtl = true;
            grid.rows.set_default_size(Some(H))?;
            grid.columns.set_default_size(Some(W))?;
            grid.rows.set_hidden(2..3, true)?;
            grid.columns.set_hidden(2..3, true)
        })?;
        set_settings(
            tx,
            id,
            SheetPrintSettings {
                paper: PrintPaper {
                    width: 3 * W,
                    height: 3 * H,
                },
                margins: [0; 4],
                areas: vec![PrintArea {
                    rows: 0..7,
                    columns: 0..6,
                }],
                repeat_rows: Some(0..1),
                repeat_columns: Some(0..1),
                ..Default::default()
            },
        )
    })?;
    Ok(apply_filter(
        doc,
        &entered,
        CellRange {
            table: id,
            first_row: 0,
            first_column: 0,
            row_count: 7,
            column_count: 1,
        },
        vec![FilterColumn {
            column: 0,
            condition: FilterCondition::Values {
                items: vec!["A".into()],
                blank: false,
            },
        }],
    )?)
}

#[test]
fn rtl_preview_repeats_visible_titles_once_and_prints_the_merged_anchor_only() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(Xlsx(Strict))?;
    let state = filtered(session.document(file)?)?;
    let id = state.model().order()[0];
    let data = workbook::table(state.model(), id)?;
    assert!(data.is_filtered_out(4));
    assert!(!data.is_filtered_out(2));
    assert_eq!(state.confirmed_result(at(id, 4, 3)), None);

    let job = output(&state, 4, 21).unwrap();
    assert_eq!(job.sheet(), id);
    assert_eq!(job.snapshot().version(), state.version());
    let pages = job.preview();
    let expected: &[&[(u32, u32)]] = &[
        &[(0, 0), (0, 1), (1, 0), (1, 1), (3, 0), (3, 3)],
        &[(0, 0), (0, 1), (5, 0), (6, 0), (6, 3)],
        &[(0, 0), (0, 4), (1, 0), (3, 0)],
        &[(0, 0), (0, 4), (5, 0), (5, 4), (6, 0), (6, 5)],
    ];
    assert_eq!(pages.len(), expected.len());
    for (i, (page, &addresses)) in pages.iter().zip(expected).enumerate() {
        assert_eq!(page.physical, i as u32 + 1);
        let mut coordinates: Vec<_> = page
            .cells
            .iter()
            .map(|cell| (cell.address.row, cell.address.column))
            .collect();
        coordinates.sort_unstable();
        assert_eq!(coordinates, addresses);
        let corner = printed(page, at(id, 0, 0));
        assert_eq!(corner.value.text, "EOC");
        assert_eq!(
            corner.rect,
            PrintRect {
                x: 2 * W,
                y: 0,
                width: W,
                height: H
            }
        );
    }
    assert_eq!(
        printed(&pages[0], at(id, 3, 3)).rect,
        PrintRect {
            x: 0,
            y: 2 * H,
            width: W,
            height: H,
        }
    );
    let merged = printed(&pages[3], at(id, 5, 4));
    assert_eq!(merged.value.text, "ABC");
    assert_eq!(
        merged.rect,
        PrintRect {
            x: 0,
            y: H,
            width: 2 * W,
            height: H
        }
    );
    assert_eq!(printed(&pages[3], at(id, 6, 5)).value.text, "65");
    Ok(())
}

#[test]
fn range_and_parity_jobs_borrow_the_same_preview_pages_in_physical_order() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(Ods(OdfVersion::V1_4))?;
    let state = filtered(session.document(file)?)?;
    let job = output(&state, 4, 21).unwrap();
    for (ranges, parity, expected) in [
        (vec![], PageParity::Odd, vec![1, 3]),
        (
            std::iter::once(2..=4).collect(),
            PageParity::Even,
            vec![2, 4],
        ),
        (vec![3..=4, 2..=3], PageParity::All, vec![2, 3, 4]),
        (std::iter::once(2..=4).collect(), PageParity::Odd, vec![3]),
    ] {
        let selected = job
            .select(&PageSelection {
                ranges,
                parity,
                ..Default::default()
            })
            .unwrap();
        assert_eq!(selected.len(), expected.len());
        for (page, physical) in selected.iter().zip(expected) {
            assert_eq!(page.physical, physical);
            assert!(std::ptr::eq(*page, &job.preview()[physical as usize - 1]));
        }
    }
    for range in [0..=1, 4..=5] {
        assert!(matches!(
            job.select(&PageSelection {
                ranges: vec![range],
                ..Default::default()
            }),
            Err(OutputError::InvalidRange)
        ));
    }
    assert!(matches!(
        job.select(&PageSelection {
            ranges: std::iter::once(2..=2).collect(),
            parity: PageParity::Odd,
            ..Default::default()
        }),
        Err(OutputError::EmptySelection)
    ));
    Ok(())
}

#[test]
fn cancellation_and_limits_abort_the_whole_job_and_leave_the_source_reusable() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(Xlsx(Transitional))?;
    let doc = session.document(file)?;
    let state = filtered(doc)?;
    let id = state.model().order()[0];
    for stop in [1, 6] {
        let mut count = 0;
        let result = SheetOutput::new(&state, id, Locale::EnUs, &CONTEXT, 4, &mut || {
            count += 1;
            count >= stop
        });
        assert!(matches!(result, Err(SheetError::Cancelled)));
        assert_eq!(count, stop);
    }
    assert!(matches!(
        output(&state, 3, 21),
        Err(SheetError::Geometry(RenderError::ResourceLimit))
    ));
    assert!(matches!(output(&state, 4, 20), Err(SheetError::Limit)));
    assert_eq!(doc.snapshot()?.version(), state.version());
    let pages = output(&state, 4, 21).unwrap();
    assert_eq!(
        pages.preview().iter().map(|p| p.cells.len()).sum::<usize>(),
        21
    );
    let disabled = doc.edit(state.version(), |tx| {
        let mut settings = workbook::table(tx.model(), id)?.print_settings().clone();
        settings.print = false;
        set_settings(tx, id, settings)
    })?;
    let off = output(&disabled, 0, 0).unwrap();
    assert!(off.preview().is_empty());
    assert!(matches!(
        off.select(&PageSelection::default()),
        Err(OutputError::EmptySelection)
    ));
    assert_eq!(pages.preview().len(), 4);
    Ok(())
}

fn full(doc: &Document, calculator: &mut Calculator, base: &Snapshot, now: f64) -> Snapshot {
    let report = calculator
        .calculate(
            doc,
            base.version(),
            Command::Full,
            Context { now, ..CONTEXT },
        )
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    report.snapshot
}

fn style_cells(
    tx: &mut eoc::model::Transaction<'_>,
    id: ObjectId,
) -> std::result::Result<(), eoc::model::ModelError> {
    // A style with a name, because a workbook takes no other. Nothing is saved here.
    let name = NamedStyle::new("amount", StyleKind::Character);
    let style = tx.insert_named_style(
        name,
        Style {
            format: Format {
                italic: Some(true),
                ..Default::default()
            },
            ..Default::default()
        },
    )?;
    let mut data = workbook::table(tx.model(), id)?.clone();
    let mut amount = data.cell(0, 1).unwrap().clone();
    amount.style = Some(style);
    data.set(0, 1, amount).unwrap();
    let empty = Cell {
        style: Some(style),
        ..Default::default()
    };
    data.set(1, 2, empty).unwrap();
    tx.replace(id, Object::Table(data))
}

/// `styled` adds a cell style, which worksheets cannot save.
fn formulas(doc: &Document, styled: bool) -> Result<Snapshot> {
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    Ok(doc.edit(blank.version(), |tx| {
        edit::set_value(tx, at(id, 0, 0), CellValue::Number(600.))?;
        edit::set_value(tx, at(id, 0, 1), CellValue::Formula("=A1*2".into()))?;
        edit::set_value(tx, at(id, 0, 2), CellValue::Formula("=NOW()".into()))?;
        edit::set_number_format(tx, at(id, 0, 1), Some("#,##0.00".into()))?;
        edit::set_number_format(tx, at(id, 0, 2), Some("0.00".into()))?;
        if styled {
            style_cells(tx, id)?;
        }
        rules::insert(
            tx,
            SheetRule::conditional(
                CellRange {
                    table: id,
                    first_row: 0,
                    first_column: 1,
                    row_count: 1,
                    column_count: 1,
                },
                ConditionalRule {
                    condition: Condition::CellIs(RuleOperator::GreaterThan),
                    priority: 1,
                    stop_if_true: true,
                    style: ConditionalStyle {
                        fill: Some([1, 2, 3].into()),
                        font: Format {
                            bold: Some(true),
                            ..Default::default()
                        },
                        ..ConditionalStyle::default()
                    },
                },
                vec!["=1000".into()],
            ),
        )?;
        Ok(())
    })?)
}

#[test]
fn a_job_keeps_its_calculation_round_styles_and_text_across_recalculation_and_edits() -> Result<()>
{
    let mut session = Session::default();
    let file = session.create(Xlsx(Strict))?;
    let doc = session.document(file)?;
    let entered = formulas(doc, true)?;
    let id = entered.model().order()[0];
    let amount = at(id, 0, 1);
    let clock = at(id, 0, 2);
    // Without any value the cells stay empty and are named, each formula column by itself.
    let waiting = output(&entered, 1, 64).unwrap();
    let empty = |cell| WaitingCells {
        range: single(cell),
        last_value: false,
    };
    assert_eq!(waiting.waiting(), [empty(amount), empty(clock)]);
    assert!(printed(&waiting.preview()[0], amount).value.text.is_empty());
    let mut calculator = Calculator::default();
    let ready = full(doc, &mut calculator, &entered, CONTEXT.now);
    let job = output(&ready, 1, 64).unwrap();
    let saved = job.preview().to_vec();
    let page = &job.preview()[0];
    assert_eq!(page.cells.len(), 4);
    assert_eq!(printed(page, clock).value.text, "45123.75");
    let price = printed(page, amount);
    assert_eq!(price.value.text, "1,200.00");
    assert_eq!(price.value.kind, ValueKind::Number);
    assert_eq!(price.conditional.fill_rgb(), Some([1, 2, 3]));
    assert_eq!(price.conditional.font.bold, Some(true));
    let style = price.style.unwrap();
    assert_eq!(
        job.snapshot().model().style(style)?.format.italic,
        Some(true)
    );
    let empty = printed(page, at(id, 1, 2));
    assert_eq!(empty.style, Some(style));
    assert_eq!(empty.value.kind, ValueKind::Blank);
    assert!(empty.value.text.is_empty());

    let later = full(doc, &mut calculator, &ready, CONTEXT.now + 1.);
    assert_eq!(later.version().revision, ready.version().revision);
    assert_ne!(later.version().calculation, ready.version().calculation);
    let next = output(&later, 1, 64).unwrap();
    assert_eq!(next.snapshot().version(), later.version());
    assert_eq!(printed(&next.preview()[0], clock).value.text, "45124.75");

    let edited = doc.edit(later.version(), |tx| {
        edit::set_value(tx, at(id, 0, 0), CellValue::Number(300.))
    })?;
    assert_eq!(edited.result(amount), Some(&CalculatedValue::Number(1200.)));
    assert_eq!(edited.confirmed_result(amount), None);
    let outdated = output(&edited, 1, 64).unwrap();
    let last = WaitingCells {
        range: single(amount),
        last_value: true,
    };
    assert!(outdated.waiting().contains(&last));
    assert_eq!(
        printed(&outdated.preview()[0], amount).value.text,
        "1,200.00"
    );
    let current = full(doc, &mut calculator, &edited, CONTEXT.now + 1.);
    let refreshed = output(&current, 1, 64).unwrap();
    assert!(refreshed.waiting().is_empty());
    let changed = printed(&refreshed.preview()[0], amount);
    assert_eq!(changed.value.text, "600.00");
    assert_eq!(changed.conditional, RuleLook::default());
    assert_eq!(changed.style, Some(style));

    assert_eq!(job.snapshot().version(), ready.version());
    assert_eq!(
        job.snapshot().confirmed_result(amount),
        Some(&CalculatedValue::Number(1200.))
    );
    assert_eq!(job.preview(), saved.as_slice());
    let selected = job.select(&PageSelection::default()).unwrap();
    assert!(std::ptr::eq(selected[0], page));
    assert_eq!(printed(selected[0], clock).value.text, "45123.75");
    Ok(())
}

#[test]
fn a_file_prints_its_stored_results_before_calculation_and_names_them() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(Xlsx(Strict))?;
    let doc = session.document(file)?;
    let entered = formulas(doc, false)?;
    let ready = full(doc, &mut Calculator::default(), &entered, CONTEXT.now);
    let bytes = session.encode(&ready, SaveTarget::NewFile)?;

    let file = session.open_bytes(&bytes)?;
    let opened = session.document(file)?.snapshot()?;
    let id = opened.model().order()[0];
    let (amount, clock) = (at(id, 0, 1), at(id, 0, 2));
    assert_eq!(opened.confirmed_result(amount), None);
    let job = output(&opened, 1, 64).unwrap();
    let held = |cell| WaitingCells {
        range: single(cell),
        last_value: true,
    };
    assert_eq!(job.waiting(), [held(amount), held(clock)]);
    let page = &job.preview()[0];
    assert_eq!(printed(page, amount).value.text, "1,200.00");
    assert_eq!(printed(page, clock).value.text, "45123.75");
    // The rule on the formula cell uses the stored value too.
    assert_eq!(
        printed(page, amount).conditional.fill_rgb(),
        Some([1, 2, 3])
    );
    assert!(job.skipped_rules().is_empty());
    Ok(())
}

#[test]
fn spill_cells_are_printed_once_and_only_visible_output_consumes_the_cell_budget() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(Xlsx(Transitional))?;
    let doc = session.document(file)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let member = at(id, 3, 3);
    let data = doc.edit(start.version(), |tx| {
        edit::set_value(tx, at(id, 0, 0), CellValue::Number(9.))?;
        edit::set_value(
            tx,
            at(id, 2, 1),
            CellValue::Formula("=SEQUENCE(2,3)".into()),
        )?;
        edit::set_number_format(tx, member, Some("0.00".into()))
    })?;
    let ready = full(doc, &mut Calculator::default(), &data, CONTEXT.now);
    assert_eq!(
        ready.confirmed_result(member),
        Some(&CalculatedValue::Number(6.))
    );
    let job = output(&ready, 1, 7).unwrap();
    let page = &job.preview()[0];
    assert_eq!(page.cells.len(), 7);
    for (index, expected) in ["1", "2", "3", "4", "5", "6.00"].into_iter().enumerate() {
        let index = index as u32;
        let cell = printed(page, at(id, 2 + index / 3, 1 + index % 3));
        assert_eq!(cell.value.text, expected);
        assert_eq!(cell.value.kind, ValueKind::Number);
    }
    assert!(matches!(output(&ready, 1, 6), Err(SheetError::Limit)));

    for (rows, columns, address, text) in [
        (0..1, 0..1, at(id, 0, 0), "9"),
        (2..3, 2..3, at(id, 2, 2), "2"),
        (3..4, 3..4, member, "6.00"),
    ] {
        let selected = doc.edit(doc.snapshot()?.version(), |tx| {
            set_settings(
                tx,
                id,
                SheetPrintSettings {
                    areas: vec![PrintArea { rows, columns }],
                    ..Default::default()
                },
            )
        })?;
        assert_eq!(selected.version().calculation, ready.version().calculation);
        assert_eq!(
            selected.confirmed_result(member),
            ready.confirmed_result(member)
        );
        let one = output(&selected, 1, 1).unwrap();
        assert_eq!(one.preview()[0].cells.len(), 1);
        assert_eq!(printed(&one.preview()[0], address).value.text, text);
        assert!(matches!(output(&selected, 1, 0), Err(SheetError::Limit)));
    }
    let stale = doc.edit(doc.snapshot()?.version(), |tx| {
        edit::set_value(tx, at(id, 0, 0), CellValue::Number(10.))
    })?;
    assert_eq!(stale.result(member), ready.result(member));
    assert_eq!(stale.confirmed_result(member), None);
    let outdated = output(&stale, 1, 1).unwrap();
    let last = WaitingCells {
        range: single(member),
        last_value: true,
    };
    assert_eq!(outdated.waiting(), [last]);
    assert_eq!(printed(&outdated.preview()[0], member).value.text, "6.00");
    assert_eq!(job.preview()[0].cells.len(), 7);
    Ok(())
}

#[test]
fn a_rule_that_needs_a_formula_without_any_value_is_left_out_and_named() -> Result<()> {
    use eoc::table::{eval::EvalError, rules::RuleError};

    let mut session = Session::default();
    let file = session.create(Xlsx(Strict))?;
    let doc = session.document(file)?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let shown = at(id, 0, 0);
    let hidden = at(id, 0, 1);
    let entered = doc.edit(start.version(), |tx| {
        edit::set_value(tx, shown, CellValue::Number(3.))?;
        edit::set_value(tx, hidden, CellValue::Formula("=A1*2".into()))?;
        edit::configure(tx, id, |grid| grid.columns.set_hidden(1..2, true))?;
        rules::insert(
            tx,
            SheetRule::conditional(
                CellRange {
                    table: id,
                    first_row: 0,
                    first_column: 0,
                    row_count: 1,
                    column_count: 1,
                },
                ConditionalRule {
                    condition: Condition::Expression,
                    priority: 1,
                    stop_if_true: false,
                    style: ConditionalStyle {
                        fill: Some([7, 8, 9].into()),
                        ..Default::default()
                    },
                },
                vec!["=$B$1>5".into()],
            ),
        )?;
        Ok(())
    })?;
    let waiting = output(&entered, 1, 64).unwrap();
    let [skipped] = waiting.skipped_rules() else {
        panic!("one rule waits for its formula");
    };
    assert_eq!(skipped.error, RuleError::Eval(EvalError::Pending(hidden)));
    let cell = printed(&waiting.preview()[0], shown);
    assert_eq!(cell.conditional, RuleLook::default());
    let ready = full(doc, &mut Calculator::default(), &entered, CONTEXT.now);
    let job = output(&ready, 1, 64).unwrap();
    let page = &job.preview()[0];
    assert_eq!(page.cells.len(), 1);
    assert_eq!(printed(page, shown).conditional.fill_rgb(), Some([7, 8, 9]));
    Ok(())
}
