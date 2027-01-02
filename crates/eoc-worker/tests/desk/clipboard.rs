use eoc::model::{RuleOperator, SheetRule, ValidationKind, ValidationRule};
use eoc::table::{rules, workbook};

use super::*;

/// The documents of one case, each with the revision it was left at.
struct Papers(Vec<(u64, u64)>);

impl Papers {
    /// Goes on in another document of the session.
    fn turn(&mut self, trace: &mut Trace, index: usize) {
        let now = (trace.document, trace.revision);
        if let Some(known) = self.0.iter_mut().find(|(document, _)| *document == now.0) {
            *known = now;
        } else {
            self.0.push(now);
        }
        (trace.document, trace.revision) = self.0[index];
    }
}

fn select(target: EditTarget, mode: SelectMode) -> Command {
    Command::SelectTarget { target, mode }
}

/// Selects a part of one text.
fn mark(trace: &mut Trace, target: EditTarget, bytes: std::ops::Range<usize>) -> Result {
    trace.run(caret(target, bytes.start))?;
    trace.run(Command::SelectText {
        target,
        at: Position::Utf8(bytes.end),
        mode: SelectMode::Extend,
    })?;
    Ok(())
}

fn copy(trace: &mut Trace, command: Command) -> Result<u64> {
    let before = trace.revision;
    let update = trace.run(command)?;
    assert_eq!(update.version.revision, before);
    Ok(update.copied.unwrap().clip)
}

fn clip_text(trace: &mut Trace, clip: u64) -> Result<String> {
    match trace.ask(Query::ClipText(clip))? {
        Answer::Text(text) => Ok(text),
        other => panic!("{other:?}"),
    }
}

/// The body as lines, with the shape of everything that is not a paragraph.
fn outline(trace: &mut Trace) -> Result<Vec<String>> {
    let objects = trace.objects()?.into_iter();
    objects
        .map(|object| match object.kind {
            ObjectKind::Paragraph { .. } => trace.text(object.id.into_target()),
            ObjectKind::Table { rows, columns, .. } => Ok(format!("[{rows}x{columns}]")),
            other => Ok(format!("[{other:?}]")),
        })
        .collect()
}

fn paper(trace: &mut Trace, texts: &[&str]) -> Result<Vec<EditTarget>> {
    trace.create(DOCX)?;
    let blank = trace.objects()?.len();
    trace.edit(paragraphs(texts))?;
    trace.attach()?;
    let ids = trace.objects()?.into_iter().skip(blank);
    Ok(ids.map(|object| object.id.into_target()).collect())
}

#[test]
fn a_cut_removes_its_content_only_after_the_host_has_stored_it() {
    both(|trace| {
        let ids = paper(trace, &["Keep this word"])?;
        let text = |trace: &mut Trace| trace.text(ids[0]);
        mark(trace, ids[0], 5..10)?;
        let clip = copy(trace, Command::Cut)?;
        assert_eq!(clip_text(trace, clip)?, "this ");
        assert_eq!(text(trace)?, "Keep this word");
        trace.run(Command::FinishCut(clip))?;
        assert_eq!(text(trace)?, "Keep word");
        let twice = trace.run(Command::FinishCut(clip)).unwrap_err();
        assert_eq!(twice.code, ErrorCode::InvalidHandle);
        trace.run(Command::Undo)?;

        // The host failed to store it.
        mark(trace, ids[0], 0..4)?;
        let clip = copy(trace, Command::Cut)?;
        trace.run(Command::AbandonCut(clip))?;
        let late = trace.run(Command::FinishCut(clip)).unwrap_err();
        assert_eq!(late.code, ErrorCode::InvalidHandle);
        assert_eq!(clip_text(trace, clip)?, "Keep");

        // The document changed while the host was busy.
        let clip = copy(trace, Command::Cut)?;
        trace.run(caret(ids[0], 14))?;
        trace.run(Command::Type("!".to_owned()))?;
        let changed = trace.run(Command::FinishCut(clip)).unwrap_err();
        assert_eq!(changed.code, ErrorCode::StaleRevision);
        assert_eq!(text(trace)?, "Keep this word!");

        // A plain copy is no cut, and a later copy replaces an earlier one.
        mark(trace, ids[0], 0..4)?;
        let next = copy(trace, Command::Copy)?;
        for command in [Command::FinishCut(next), Command::PasteClip(clip)] {
            let refused = trace.run(command).unwrap_err();
            assert_eq!(refused.code, ErrorCode::InvalidHandle);
        }
        trace.run(caret(ids[0], 0))?;
        let empty = trace.run(Command::Copy).unwrap_err();
        assert_eq!(empty.code, ErrorCode::Conflict);
        assert_eq!(clip_text(trace, next)?, "Keep");
        Ok(())
    });
}

#[test]
fn a_text_body_is_pasted_into_a_line_or_between_split_paragraphs() {
    both(|trace| {
        let ids = paper(trace, &["one bold two", "middle", "last"])?;
        let bold = Format {
            bold: Some(true),
            ..Format::default()
        };
        trace.edit(Command::Transaction(vec![
            Operation::FormatText {
                object: ids[0].object(),
                bytes: 4..8,
                format: bold,
            },
            Operation::InsertTable {
                before: Some(ids[1].object()),
                rows: 2,
                columns: 2,
            },
        ]))?;
        mark(trace, ids[0], 2..8)?;
        let clip = copy(trace, Command::Copy)?;
        trace.run(caret(ids[2], 2))?;
        let update = trace.run(Command::PasteClip(clip))?;
        assert_eq!(trace.text(ids[2])?, "lae boldst");
        let range = update.view.unwrap().ranges[0];
        assert_eq!((range.target, range.focus.utf8), (ids[2], 8));
        trace.run(Command::Undo)?;
        assert_eq!(trace.text(ids[2])?, "last");

        let table = trace.objects()?;
        let table = table
            .iter()
            .find(|object| matches!(object.kind, ObjectKind::Table { .. }))
            .unwrap()
            .id;
        trace.run(Command::SelectTargets(vec![
            ids[0],
            table.into_target(),
            ids[1],
        ]))?;
        let clip = copy(trace, Command::Copy)?;
        assert_eq!(clip_text(trace, clip)?, "one bold two\n\t\n\t\nmiddle");
        let before = outline(trace)?;
        trace.run(caret(ids[2], 2))?;
        trace.run(Command::PasteClip(clip))?;
        let after = outline(trace)?;
        let tail = ["la", "one bold two", "[2x2]", "middle", "st"];
        assert!(after.ends_with(&tail.map(str::to_owned)), "{after:?}");
        trace.run(Command::Undo)?;
        assert_eq!(outline(trace)?, before);

        // Another document takes the same clip, also after its source has changed.
        trace.edit(Command::Transaction(vec![Operation::RemoveObject(table)]))?;
        let mut papers = Papers(Vec::new());
        papers.turn(trace, 0);
        let other = paper(trace, &["end"])?;
        trace.run(caret(other[0], 0))?;
        trace.run(Command::PasteClip(clip))?;
        let after = outline(trace)?;
        let tail = ["one bold two", "[2x2]", "middle", "end"];
        assert!(after.ends_with(&tail.map(str::to_owned)), "{after:?}");
        Ok(())
    });
}

#[test]
fn cells_move_between_workbooks_and_become_tables_and_lines_elsewhere() {
    both(|trace| {
        let book = |trace: &mut Trace| -> Result<ObjectId> {
            trace.create(XLSX)?;
            trace.attach()?;
            Ok(trace.objects()?[0].id)
        };
        let sheet = book(trace)?;
        let set = |row, column, value| Operation::SetCell {
            cell: cell(sheet, row, column),
            value,
        };
        trace.edit(Command::Transaction(vec![
            set(0, 0, CellValue::Number(2.)),
            set(0, 1, CellValue::Formula("=A1*3".to_owned())),
            set(1, 0, CellValue::Text("a\tb".to_owned())),
            Operation::MergeCells(CellRange {
                table: sheet,
                first_row: 2,
                first_column: 0,
                row_count: 1,
                column_count: 2,
            }),
            set(2, 0, CellValue::Text("wide".to_owned())),
        ]))?;
        let at = |table, row, column| EditTarget::Cell(cell(table, row, column));
        trace.run(Command::SelectTargets(vec![
            at(sheet, 0, 0),
            at(sheet, 0, 1),
            at(sheet, 1, 0),
            at(sheet, 1, 1),
            at(sheet, 2, 0),
        ]))?;
        let clip = copy(trace, Command::Copy)?;
        assert!(clip_text(trace, clip)?.contains("\"a\tb\""));
        let mut papers = Papers(Vec::new());
        papers.turn(trace, 0);

        let other = book(trace)?;
        trace.run(select(at(other, 4, 2), SelectMode::Replace))?;
        let update = trace.run(Command::PasteClip(clip))?;
        assert!(update.view.unwrap().targets.contains(&at(other, 4, 2)));
        let Answer::Region(region) = trace.ask(Query::Region(range(other, 8, 6)))? else {
            panic!()
        };
        let value = |row, column| {
            let found = region
                .cells
                .iter()
                .find(|c| c.address == cell(other, row, column));
            found.map(|c| c.value.clone())
        };
        assert_eq!(value(4, 2), Some(CellValue::Number(2.)));
        // Everything the formula reads came along, so it stays a formula.
        assert_eq!(value(4, 3), Some(CellValue::Formula("=C5*3".to_owned())));
        assert_eq!(value(6, 2), Some(CellValue::Text("wide".to_owned())));
        trace.run(Command::Undo)?;

        let lines = paper(trace, &["before"])?;
        trace.run(caret(lines[0], 6))?;
        trace.run(Command::PasteClip(clip))?;
        assert_eq!(outline(trace)?.last().unwrap(), "[3x2]");

        mark(trace, lines[0], 0..3)?;
        let clip = copy(trace, Command::Copy)?;
        let last = trace.document;
        papers.turn(trace, 0);
        trace.run(select(at(sheet, 6, 4), SelectMode::Replace))?;
        trace.run(Command::PasteClip(clip))?;
        assert_eq!(trace.text(at(sheet, 6, 4))?, "bef");
        // One value goes into a merged cell, as in Excel.
        trace.run(select(at(sheet, 2, 0), SelectMode::Replace))?;
        trace.run(Command::PasteClip(clip))?;
        assert_eq!(trace.text(at(sheet, 2, 0))?, "bef");
        trace.run(Command::Undo)?;
        // A paste that would cut the merged cell is refused and keeps the document.
        papers.turn(trace, 1);
        trace.edit(paragraphs(&["after"]))?;
        let after = trace.objects()?.last().unwrap().id.into_target();
        trace.run(Command::SelectTargets(vec![lines[0], after]))?;
        let clip = copy(trace, Command::Copy)?;
        papers.turn(trace, 0);
        trace.run(select(at(sheet, 1, 0), SelectMode::Replace))?;
        let refused = trace.run(Command::PasteClip(clip)).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        let place = Place::Cell { row: 2, column: 0 };
        assert_eq!(refused.subject.place, Some(place));
        assert_eq!(trace.text(at(sheet, 2, 0))?, "wide");
        trace.document = last;
        Ok(())
    });
}

#[test]
fn running_text_goes_into_a_text_box_or_makes_one_on_the_slide() {
    both(|trace| {
        let ids = paper(trace, &["Title text", "Second"])?;
        trace.edit(Command::Transaction(vec![Operation::InsertDrawing {
            slide: None,
            frame: frame(0, 0),
            figure: picture(SVG),
        }]))?;
        let drawing = trace.objects()?.last().unwrap().id.into_target();
        trace.run(Command::SelectTargets(vec![ids[0], ids[1], drawing]))?;
        let update = trace.run(Command::Copy)?;
        let report = update.copied.unwrap();
        assert_eq!(report.pictures, 1);
        let query = Query::ClipPicture {
            clip: report.clip,
            index: 0,
        };
        assert_eq!(trace.ask(query)?, Answer::Picture(SVG.to_vec()));

        trace.create(PPTX)?;
        trace.attach()?;
        let slide = trace.slides()?[0].id;
        let on_slide = |trace: &mut Trace| -> Result<Vec<ObjectInfo>> {
            let objects = trace.objects()?.into_iter();
            Ok(objects
                .filter(|object| object.slide == Some(slide))
                .collect())
        };
        let before = on_slide(trace)?.len();
        let update = trace.run(Command::PasteClip(report.clip))?;
        let objects = on_slide(trace)?;
        assert_eq!(objects.len(), before + 2);
        let made = update.view.unwrap().ranges[0].target;
        assert_eq!(trace.text(made)?, "Title text\nSecond");
        trace.run(Command::Undo)?;
        assert_eq!(on_slide(trace)?.len(), before);

        trace.edit(Command::Transaction(vec![Operation::InsertDrawing {
            slide: Some(slide),
            frame: frame(100_000, 100_000),
            figure: Figure::TextBox("a box".to_owned()),
        }]))?;
        let target = on_slide(trace)?.last().unwrap().id.into_target();
        mark(trace, target, 2..5)?;
        let inner = copy(trace, Command::Copy)?;
        assert_eq!(clip_text(trace, inner)?, "box");
        trace.run(caret(target, 0))?;
        trace.run(Command::PasteClip(inner))?;
        assert_eq!(trace.text(target)?, "boxa box");

        // A whole box goes to another presentation as an object.
        trace.run(select(target, SelectMode::Replace))?;
        let whole = copy(trace, Command::Cut)?;
        trace.run(Command::FinishCut(whole))?;
        assert!(
            !on_slide(trace)?
                .iter()
                .any(|o| o.id.into_target() == target)
        );
        trace.create(PPTX)?;
        trace.attach()?;
        let update = trace.run(Command::PasteClip(whole))?;
        let pasted = update.view.unwrap().targets[0];
        assert_eq!(trace.text(pasted)?, "boxa box");
        Ok(())
    });
}

#[test]
fn a_move_says_which_rules_it_changed_without_a_word() {
    let file = built(XLSX, |document, start| {
        let sheet = start.model().order()[0];
        document.edit(start.version(), |tx| {
            workbook::add_sheet(tx, "Other")?;
            let area = |column| CellRange {
                table: sheet,
                first_row: 1,
                first_column: column,
                row_count: 5,
                column_count: 1,
            };
            // One reads a fixed cell, one only what goes along, and one is below another.
            for (column, low) in [(1, "=$H$1"), (2, "=C2"), (4, "=5")] {
                let rule = ValidationRule {
                    kind: ValidationKind::Whole,
                    operator: RuleOperator::GreaterThan,
                    ..ValidationRule::default()
                };
                let rule = SheetRule::validation(area(column), rule, vec![low.to_owned()]);
                rules::insert(tx, rule)?;
            }
            Ok(())
        })
    });
    both(|trace| {
        trace.open(&file)?;
        trace.attach()?;
        let sheets = trace.objects()?;
        let (sheet, other) = (sheets[0].id, sheets[1].id);
        let moved = |from: (u32, u32), rows, columns, to| Operation::MoveRange {
            source: CellRange {
                table: sheet,
                first_row: from.0,
                first_column: from.1,
                row_count: rows,
                column_count: columns,
            },
            to,
        };
        for (step, expected) in [
            (moved((1, 1), 5, 2, cell(other, 1, 1)), 1),
            (moved((1, 1), 5, 2, cell(sheet, 1, 7)), 0),
            (moved((1, 1), 2, 1, cell(sheet, 2, 4)), 1),
            (moved((1, 1), 5, 1, cell(sheet, 2, 4)), 0),
        ] {
            let update = trace.edit(Command::Transaction(vec![step]))?;
            assert_eq!(update.changed_rules, expected);
            trace.run(Command::Undo)?;
        }
        Ok(())
    });
}
