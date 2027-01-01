use super::*;
use eoc::desk::{CalculationReport, PageCount, Scope};
use eoc::model::{CalculatedValue, CalculationState};

fn calculate(scope: Scope) -> Command {
    Command::Calculate {
        scope,
        now: 45_888.25,
        seed: 7,
    }
}

type Shown = Vec<(u32, Option<CalculatedValue>, CalculationState)>;

fn results(trace: &mut Trace, sheet: ObjectId) -> Result<Shown> {
    let Answer::Region(region) = trace.ask(Query::Region(range(sheet, 1, 8)))? else {
        panic!("a region")
    };
    let cells = region.cells.into_iter();
    Ok(cells
        .map(|c| (c.address.column, c.result, c.state))
        .collect())
}

#[test]
fn a_calculation_confirms_results_and_leaves_the_revision() {
    both(|trace| {
        trace.create(XLSX)?;
        let sheet = trace.objects()?[0].id;
        let set = |column, text: &str| Operation::SetCell {
            cell: cell(sheet, 0, column),
            value: CellValue::Formula(text.to_owned()),
        };
        let number = |value| Operation::SetCell {
            cell: cell(sheet, 0, 0),
            value: CellValue::Number(value),
        };
        trace.edit(Command::Transaction(vec![
            number(2.),
            set(1, "=A1*3"),
            set(2, "=B1+1"),
            set(3, "=1/0"),
            set(4, "=E1+1"),
            set(5, "=RAND()+NOW()"),
        ]))?;
        trace.open_window(1.)?;
        trace.paint()?;
        let before = trace.revision;
        let update = trace.run(calculate(Scope::Edit))?;
        assert_eq!(update.version.revision, before);
        assert_eq!(update.version.calculation, 1);
        let report = update.calculated.unwrap();
        assert_eq!((report.cycles, report.evaluated), (1, 4));
        let shown = results(trace, sheet)?;
        let number_at = |shown: &Shown, at: u32| match &shown[at as usize].1 {
            Some(CalculatedValue::Number(value)) => *value,
            other => panic!("{other:?}"),
        };
        assert_eq!(number_at(&shown, 1), 6.);
        assert_eq!(number_at(&shown, 2), 7.);
        let error = CalculatedValue::Error("#DIV/0!".to_owned());
        assert_eq!(shown[3].1, Some(error));
        // The date and the seed come from the request, so both sides draw the same number.
        assert_eq!(number_at(&shown, 5).floor(), 45_888.);

        // Results for other inputs are out of date, and a request can name those it read.
        trace.edit(Command::Transaction(vec![number(5.)]))?;
        let shown = results(trace, sheet)?;
        assert_ne!(shown[2].2, CalculationState::Calculated);
        let read = eoc::desk::Revision {
            revision: trace.revision,
            ..update.version
        };
        let part = Scope::Range(range(sheet, 1, 2));
        let request = Request {
            basis: read.into(),
            view: None,
            command: calculate(part),
        };
        let report = trace.send(&request)?.calculated.unwrap();
        assert!(report.pending > 0, "{report:?}");
        assert_eq!(number_at(&results(trace, sheet)?, 1), 15.);
        let late = trace.send(&request).unwrap_err();
        assert_eq!(late.code, ErrorCode::StaleRevision);

        check_areas(trace, calculate(Scope::Full), 0.3)?;
        let shown = results(trace, sheet)?;
        assert_eq!(number_at(&shown, 2), 16.);
        assert_eq!(shown[2].2, CalculationState::Calculated);
        let text = trace.create(DOCX);
        text?;
        let nothing = trace.edit(calculate(Scope::Edit))?;
        assert_eq!(nothing.calculated, Some(CalculationReport::default()));
        assert_eq!(nothing.changes, Some(Default::default()));
        Ok(())
    });
}

#[test]
fn pages_are_counted_step_by_step_between_other_requests() {
    both(|trace| {
        let pages = |trace: &mut Trace, through| -> Result<PageCount> {
            let view = VIEW;
            match trace.ask(Query::Pages { view, through })? {
                Answer::Pages(count) => Ok(count),
                other => panic!("{other:?}"),
            }
        };
        trace.create(DOCX)?;
        let lines = vec!["A line of text"; 1_200];
        trace.edit(paragraphs(&lines))?;
        trace.open_window(1.)?;
        let first = pages(trace, 2)?;
        assert!(first.confirmed >= 2 && first.total.is_none(), "{first:?}");
        let last = trace.objects()?.last().unwrap().id.into_target();
        trace.run(caret(last, 0))?;
        trace.run(Command::Type("x".to_owned()))?;
        let mut through = first.confirmed;
        let total = loop {
            through += 5;
            let next = pages(trace, through)?;
            if let Some(total) = next.total {
                assert_eq!(next.confirmed, total);
                break total;
            }
            assert!(next.confirmed >= through);
        };
        assert!(total > 10, "{total}");
        assert_eq!(pages(trace, 1)?.total, Some(total));
        let refused = pages(trace, 0).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        trace.create(XLSX)?;
        trace.attach()?;
        assert_eq!(pages(trace, 1).unwrap_err().code, ErrorCode::Conflict);
        Ok(())
    });
}
