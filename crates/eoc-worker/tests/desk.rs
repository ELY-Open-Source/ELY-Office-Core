//! Runs the same cases in this process and through a worker and compares every answer.

use std::collections::HashMap;
use std::fmt::Debug;
use std::num::NonZeroU64;
use std::path::Path;

use eoc::desk::{
    Answer, Availability, Basis, Command, Edit, Inputs, MAX_VIEWS, ObjectInfo, Operation, Query,
    Question, Request, SearchFor, SlideInfo, UPDATE_ITEMS, Update,
};
use eoc::model::{CellAddress, CellRange, CellValue, Format, ObjectId, StyleId};
use eoc::render::{DevicePoint, Rect, Viewport};
use eoc::{
    Action, Conformance, DeleteDirection, DropAction, EditTarget, FileFormat, FindScope, Layout,
    Movement, Position, SearchOptions, SelectMode,
};
use eoc_worker::{ErrorCode, Failure, Host, Limits, Place, Quota, Start, Worker, local_handshake};

const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);
const PPTX: FileFormat = FileFormat::Pptx(Conformance::Transitional);
const XLSX: FileFormat = FileFormat::Xlsx(Conformance::Transitional);
const VIEW: u64 = 7;

type Result<T = ()> = std::result::Result<T, Failure>;

/// IDs differ between processes, so each one is written as the order in which it was first seen.
#[derive(Default)]
struct Names(HashMap<String, usize>);

impl Names {
    fn rewrite(&mut self, text: &str) -> String {
        let mut output = String::new();
        let mut rest = text;
        while let Some(at) = rest.find("Id(") {
            let (head, tail) = rest.split_at(at + 3);
            let digits = tail.find(')').unwrap();
            let next = self.0.len();
            let name = self.0.entry(tail[..digits].to_owned()).or_insert(next);
            output.push_str(&format!("{head}#{name}"));
            rest = &tail[digits..];
        }
        output + rest
    }
}

struct Trace {
    host: Host,
    document: u64,
    revision: u64,
    names: Names,
    lines: Vec<String>,
}

impl Trace {
    fn note(&mut self, value: &impl Debug) {
        let line = self.names.rewrite(&format!("{value:?}"));
        self.lines.push(line);
    }

    fn create(&mut self, format: FileFormat) -> Result {
        self.document = self.host.create(format)?;
        self.revision = 0;
        Ok(())
    }

    fn request(&self, command: Command) -> Request {
        Request {
            basis: Basis::revision(self.revision),
            view: Some(VIEW),
            command,
        }
    }

    fn send(&mut self, request: &Request) -> Result<Update> {
        let result = self.host.apply(self.document, request);
        self.note(&result);
        if let Ok(update) = &result {
            self.revision = update.version.revision;
        }
        result
    }

    fn run(&mut self, command: Command) -> Result<Update> {
        self.send(&self.request(command))
    }

    /// Runs an edit without a view.
    fn edit(&mut self, command: Command) -> Result<Update> {
        self.send(&Request {
            view: None,
            ..self.request(command)
        })
    }

    fn ask(&mut self, query: Query) -> Result<Answer> {
        let question = Question {
            basis: Basis::revision(self.revision),
            query,
        };
        let result = self.host.ask(self.document, &question);
        self.note(&result);
        result
    }

    fn objects(&mut self) -> Result<Vec<ObjectInfo>> {
        let count = usize::MAX;
        match self.ask(Query::Objects { first: 0, count })? {
            Answer::Objects(objects) => Ok(objects),
            other => panic!("{other:?}"),
        }
    }

    fn slides(&mut self) -> Result<Vec<SlideInfo>> {
        match self.ask(Query::Slides)? {
            Answer::Slides(slides) => Ok(slides),
            other => panic!("{other:?}"),
        }
    }

    fn text(&mut self, target: EditTarget) -> Result<String> {
        match self.ask(Query::Text(target))? {
            Answer::Text(text) => Ok(text),
            other => panic!("{other:?}"),
        }
    }

    fn attach(&mut self) -> Result<Update> {
        self.run(Command::AttachView(layout()))
    }
}

fn layout() -> Layout {
    Layout {
        content_width_emu: NonZeroU64::new(9_525_000).unwrap(),
        content_height_emu: NonZeroU64::new(19_050_000).unwrap(),
    }
}

/// Runs a case on both sides and returns what the worker's side reported.
#[track_caller]
fn both(case: impl Fn(&mut Trace) -> Result) {
    let run = |host: Host| {
        let mut trace = Trace {
            host,
            document: 0,
            revision: 0,
            names: Names::default(),
            lines: Vec::new(),
        };
        case(&mut trace).unwrap();
        let documents: Vec<_> = (1..=trace.document).collect();
        for document in documents {
            trace.document = document;
            trace.host.close(document).unwrap();
            let gone = trace.ask(Query::Info).unwrap_err();
            assert_eq!(gone.code, ErrorCode::InvalidHandle);
        }
        trace.host.shutdown().unwrap();
        trace.lines
    };
    let program = Path::new(env!("CARGO_BIN_EXE_eoc-worker"));
    let worker = Worker::start(program, Start::OnDemand, local_handshake()).unwrap();
    let here = run(Host::in_process());
    let there = run(Host::in_worker(worker).unwrap());
    for (step, (here, there)) in here.iter().zip(&there).enumerate() {
        assert_eq!(here, there, "step {step}");
    }
    assert_eq!(here.len(), there.len());
}

fn paragraphs(texts: &[&str]) -> Command {
    let insert = |text: &&str| Operation::InsertParagraph {
        before: None,
        text: (*text).to_owned(),
    };
    Command::Transaction(texts.iter().map(insert).collect())
}

fn search(pattern: &str, regex: bool) -> SearchFor {
    SearchFor {
        pattern: pattern.to_owned(),
        options: SearchOptions {
            regex,
            ..SearchOptions::default()
        },
        scope: FindScope::Document,
    }
}

fn caret(target: EditTarget, at: usize) -> Command {
    Command::SelectText {
        target,
        at: Position::Utf8(at),
        mode: SelectMode::Replace,
    }
}

fn state(update: &Update, action: Action) -> Availability {
    let found = update.actions.iter().find(|(known, _)| *known == action);
    found.unwrap().1
}

#[test]
fn typing_runs_undo_as_one_step_and_the_update_names_the_caret() {
    both(|trace| {
        trace.create(DOCX)?;
        trace.edit(paragraphs(&["one", "two"]))?;
        let objects = trace.objects()?;
        let last = EditTarget::Object(objects.last().unwrap().id);
        trace.attach()?;
        trace.run(caret(last, 3))?;
        for (index, text) in ["a", "é", "👩‍👩‍👧"].iter().enumerate() {
            let update = trace.run(Command::Type((*text).to_owned()))?;
            let view = update.view.unwrap();
            assert_eq!(view.version, update.version);
            assert_eq!(view.ranges[0].focus.grapheme, 4 + index);
            assert_eq!(view.ranges[0].anchor, view.ranges[0].focus);
            let changes = update.changes.unwrap();
            assert!(changes.updated.contains(&last.object()));
        }
        assert_eq!(trace.text(last)?, "twoaé👩‍👩‍👧");
        let undone = trace.run(Command::Undo)?;
        assert_eq!(state(&undone, Action::Redo), Availability::Available);
        assert_eq!(trace.text(last)?, "two");
        trace.run(Command::Redo)?;
        assert_eq!(trace.text(last)?, "twoaé👩‍👩‍👧");
        trace.run(Command::Delete(DeleteDirection::Backward))?;
        assert_eq!(trace.text(last)?, "twoaé");
        trace.ask(Query::Info)?;
        trace.ask(Query::Changes)?;
        trace.ask(Query::Actions(VIEW))?;
        Ok(())
    });
}

#[test]
fn a_view_keeps_its_window_selection_and_composition() {
    both(|trace| {
        trace.create(DOCX)?;
        trace.edit(paragraphs(&["alpha beta", "gamma"]))?;
        let ids: Vec<_> = trace.objects()?.iter().map(|object| object.id).collect();
        let (first, second) = (ids[ids.len() - 2], ids[ids.len() - 1]);
        let first = EditTarget::Object(first);
        trace.attach()?;
        let viewport = Viewport::new(800, 600, 1.5, 2.0)
            .unwrap()
            .with_rtl(true)
            .with_rotation(-90 * 60_000);
        let update = trace.run(Command::SetViewport(viewport))?;
        assert_eq!(update.view.unwrap().viewport, Some(viewport));
        assert_eq!(update.changes, Some(Default::default()));
        let rect = Rect {
            left: 0.,
            top: 1e7,
            right: 1e5,
            bottom: 1.1e7,
        };
        let refused = trace.run(Command::Reveal(rect)).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        trace.run(Command::SetViewport(viewport.with_rotation(0)))?;
        trace.run(Command::Reveal(rect))?;
        let anchor = DevicePoint { x: 400., y: 300. };
        trace.run(Command::ZoomAt { zoom: 3., anchor })?;
        trace.run(Command::SetFocused(true))?;
        trace.run(caret(first, 0))?;
        trace.run(Command::MoveCaret {
            movement: Movement::NextWord,
            extend: true,
        })?;
        trace.ask(Query::SelectedText(VIEW))?;
        let update = trace.run(Command::BeginComposition)?;
        let id = update.view.unwrap().composition.unwrap().id;
        for preedit in ["に", "にほ"] {
            let preedit = preedit.to_owned();
            let update = trace.run(Command::UpdateComposition { id, preedit })?;
            assert_eq!(
                state(&update, Action::Bold),
                Availability::Disabled(eoc::DisabledReason::Composing)
            );
        }
        trace.ask(Query::ImeAnchor { view: VIEW, id })?;
        let text = "日本".to_owned();
        trace.run(Command::CommitComposition { id, text })?;
        assert!(trace.text(first)?.starts_with("日本"));
        let stale = trace.run(Command::CancelComposition(id)).unwrap_err();
        assert_eq!(stale.code, ErrorCode::StaleRevision);
        trace.run(Command::SelectTargets(vec![first, second.into_target()]))?;
        trace.run(Command::SelectTarget {
            target: first,
            mode: SelectMode::Add,
        })?;
        trace.run(Command::DetachView)?;
        let gone = trace.ask(Query::View(VIEW)).unwrap_err();
        assert_eq!(gone.code, ErrorCode::InvalidHandle);
        Ok(())
    });
}

trait IntoTarget {
    fn into_target(self) -> EditTarget;
}

impl IntoTarget for ObjectId {
    fn into_target(self) -> EditTarget {
        EditTarget::Object(self)
    }
}

#[test]
fn find_replace_batches_and_formats_report_the_same_changes() {
    both(|trace| {
        trace.create(DOCX)?;
        trace.edit(paragraphs(&["cat and dog", "cat", "bird"]))?;
        let objects = trace.objects()?;
        let ids: Vec<_> = objects.iter().rev().take(3).map(|o| o.id).collect();
        let [bird, cat, both] = ids[..] else { panic!() };
        trace.ask(Query::Find(search("cat", false)))?;
        let update = trace.edit(Command::ReplaceAll {
            search: search("(cat|dog)s?", true),
            replacement: "${1}s".to_owned(),
        })?;
        assert_eq!(update.replaced, 3);
        assert_eq!(trace.text(both.into_target())?, "cats and dogs");
        let none = trace.edit(Command::ReplaceAll {
            search: search("wolf", false),
            replacement: String::new(),
        })?;
        assert_eq!((none.replaced, none.version), (0, update.version));
        trace.edit(Command::Undo)?;
        assert_eq!(trace.text(cat.into_target())?, "cat");
        trace.edit(Command::Batch(vec![
            Edit::Text {
                target: cat.into_target(),
                bytes: 0..1,
                value: "h".to_owned(),
            },
            Edit::Text {
                target: bird.into_target(),
                bytes: 0..4,
                value: "bee".to_owned(),
            },
            Edit::Style {
                target: bird.into_target(),
                style: None,
            },
        ]))?;
        assert_eq!(trace.text(cat.into_target())?, "hat");
        let format = Format {
            bold: Some(true),
            font_family: Some("Test".to_owned()),
            color_rgb: Some([1, 2, 255]),
            ..Format::default()
        };
        trace.edit(Command::Transaction(vec![
            Operation::FormatText {
                object: cat,
                bytes: 0..3,
                format,
            },
            Operation::ReplaceText {
                target: both.into_target(),
                bytes: 0..3,
                text: "cow".to_owned(),
            },
            Operation::RemoveObject(bird),
        ]))?;
        let targets = vec![cat.into_target(), both.into_target()];
        trace.ask(Query::SelectionFormat(targets.clone()))?;
        trace.edit(Command::PaintFormat {
            source: cat.into_target(),
            targets: vec![both.into_target()],
        })?;
        let missing = trace.edit(Command::ApplyStyle {
            style: Some(StyleId::from_value(u64::MAX)),
            targets,
        });
        assert_eq!(missing.unwrap_err().code, ErrorCode::InvalidHandle);
        trace.attach()?;
        trace.run(caret(cat.into_target(), 0))?;
        trace.run(Command::SelectText {
            target: cat.into_target(),
            at: Position::Grapheme(1),
            mode: SelectMode::Extend,
        })?;
        trace.run(Command::DropText {
            to: both.into_target(),
            at: Position::Utf16(0),
            action: DropAction::Move,
        })?;
        assert!(trace.text(both.into_target())?.starts_with("hcow"));
        trace.run(Command::Paste(vec!["x\ny".to_owned()]))?;
        // The selected paragraph goes away, so the view ends up without a selection.
        let update = trace.run(Command::Transaction(vec![Operation::RemoveObject(both)]))?;
        assert!(update.view.unwrap().targets.is_empty());
        Ok(())
    });
}

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn range(table: ObjectId, row_count: u32, column_count: u32) -> CellRange {
    CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count,
        column_count,
    }
}

#[test]
fn workbook_edits_name_the_failing_operation_and_its_cell() {
    both(|trace| {
        trace.create(XLSX)?;
        let sheet = trace.objects()?[0].id;
        let set = |row, value| Operation::SetCell {
            cell: cell(sheet, row, 1),
            value,
        };
        trace.edit(Command::Transaction(vec![
            set(0, CellValue::Number(0.1)),
            set(1, CellValue::Text("text".to_owned())),
            set(2, CellValue::Boolean(true)),
            set(3, CellValue::Formula("=B1*2".to_owned())),
            Operation::SetNumberFormat {
                range: range(sheet, 1, 2),
                code: Some("0.00".to_owned()),
            },
            Operation::AddSheet {
                name: "Zwei".to_owned(),
            },
        ]))?;
        let second = trace.objects()?[1].id;
        trace.edit(Command::Transaction(vec![
            Operation::RenameSheet {
                sheet: second,
                name: "Two".to_owned(),
            },
            Operation::MoveSheet {
                sheet: second,
                to: 0,
            },
        ]))?;
        assert_eq!(trace.objects()?[0].id, second);
        trace.ask(Query::Region(range(sheet, 5, 3)))?;
        let refused = trace
            .edit(Command::Transaction(vec![
                set(5, CellValue::Number(1.)),
                set(6, CellValue::Formula("=1+".to_owned())),
            ]))
            .unwrap_err();
        assert_eq!(refused.subject.step, Some(1));
        assert_eq!(
            refused.subject.place,
            Some(Place::Cell { row: 6, column: 1 })
        );
        assert_eq!(refused.code, ErrorCode::Conflict);
        let wrong = trace.edit(Command::Transaction(vec![Operation::SetRange {
            range: range(sheet, 2, 2),
            values: vec![CellValue::Blank; 3],
        }]));
        assert_eq!(wrong.unwrap_err().subject.step, Some(0));
        let kept = trace.ask(Query::Info)?;
        let Answer::Info(info) = kept else { panic!() };
        assert_eq!(info.version.revision, trace.revision);
        trace.attach()?;
        trace.run(caret(EditTarget::Cell(cell(sheet, 1, 1)), 4))?;
        trace.run(Command::Type("!".to_owned()))?;
        trace.run(Command::SelectTarget {
            target: EditTarget::Cell(cell(sheet, 0, 0)),
            mode: SelectMode::Replace,
        })?;
        trace.run(Command::SelectTarget {
            target: EditTarget::Cell(cell(sheet, 3, 2)),
            mode: SelectMode::Extend,
        })?;
        Ok(())
    });
}

#[test]
fn slide_edits_and_the_last_slide() {
    both(|trace| {
        trace.create(PPTX)?;
        let slide = trace.slides()?[0].id;
        trace.edit(Command::Transaction(vec![
            Operation::SetNotes {
                slide,
                text: "say hello".to_owned(),
            },
            Operation::HideSlide {
                slide,
                hidden: true,
            },
            Operation::MoveSlide { slide, to: 0 },
        ]))?;
        let shown = trace.slides()?;
        assert!(shown[0].hidden);
        assert_eq!(shown[0].notes, "say hello");
        let last = trace.edit(Command::Transaction(vec![Operation::RemoveSlide(slide)]));
        let last = last.unwrap_err();
        assert_eq!(last.subject.place, Some(Place::Slide(0)));
        assert_eq!(last.subject.step, Some(0));
        trace.edit(Command::Undo)?;
        assert!(!trace.slides()?[0].hidden);
        Ok(())
    });
}

#[test]
fn requests_and_answers_longer_than_a_frame_arrive_whole() {
    const ROWS: u32 = 3000;
    both(|trace| {
        trace.create(XLSX)?;
        let sheet = trace.objects()?[0].id;
        let area = range(sheet, ROWS, 3);
        let values = (0..ROWS * 3).map(|n| CellValue::Text(format!("value {n}")));
        let update = trace.edit(Command::Transaction(vec![Operation::SetRange {
            range: area,
            values: values.collect(),
        }]))?;
        assert_eq!(update.version.revision, trace.revision);
        let Answer::Region(region) = trace.ask(Query::Region(area))? else {
            panic!()
        };
        assert_eq!(region.cells.len(), ROWS as usize * 3);
        trace.attach()?;
        let corner = |row| Command::SelectTarget {
            target: EditTarget::Cell(cell(sheet, row, 0)),
            mode: if row == 0 {
                SelectMode::Replace
            } else {
                SelectMode::Extend
            },
        };
        trace.run(corner(0))?;
        let update = trace.run(corner(ROWS - 1))?;
        assert!(ROWS as usize > UPDATE_ITEMS && update.view.is_none());
        let Answer::View(view) = trace.ask(Query::View(VIEW))? else {
            panic!()
        };
        assert_eq!(view.targets.len(), ROWS as usize);
        trace.create(DOCX)?;
        let many: Vec<_> = (0..UPDATE_ITEMS + 1).map(|n| n.to_string()).collect();
        let many: Vec<_> = many.iter().map(String::as_str).collect();
        let update = trace.edit(paragraphs(&many))?;
        assert_eq!(update.changes, None);
        let Answer::Changes(changes) = trace.ask(Query::Changes)? else {
            panic!()
        };
        assert_eq!(changes.inserted.len(), many.len());
        Ok(())
    });
}

#[test]
fn refusals_leave_the_document_and_name_the_request() {
    both(|trace| {
        trace.create(DOCX)?;
        trace.edit(paragraphs(&["text"]))?;
        let target = trace.objects()?.last().unwrap().id.into_target();
        trace.attach()?;
        let mut expect = |request: Request, code| {
            let refused = trace.send(&request).unwrap_err();
            assert_eq!(refused.code, code, "{request:?}");
            assert_eq!(refused.subject.document, Some(trace.document));
            assert_eq!(refused.subject.revision, Some(request.basis.revision));
        };
        let basis = Basis::revision(1);
        let ask = |view, command| Request {
            basis,
            view,
            command,
        };
        let typed = || Command::Type("x".to_owned());
        expect(ask(Some(VIEW), typed()), ErrorCode::Conflict);
        expect(ask(None, typed()), ErrorCode::InvalidHandle);
        expect(ask(Some(VIEW + 1), Command::Undo), ErrorCode::InvalidHandle);
        let again = Command::AttachView(layout());
        expect(ask(Some(VIEW), again.clone()), ErrorCode::Conflict);
        expect(ask(None, again), ErrorCode::InvalidHandle);
        for revision in [0, 2, u64::MAX] {
            let late = Request {
                basis: Basis::revision(revision),
                ..ask(None, Command::Undo)
            };
            expect(late, ErrorCode::StaleRevision);
        }
        let other = Request {
            basis: Basis {
                inputs: Some(Inputs {
                    calculation: 9,
                    external: 0,
                }),
                ..basis
            },
            ..ask(None, Command::Undo)
        };
        expect(other, ErrorCode::StaleRevision);
        expect(ask(None, Command::Redo), ErrorCode::Conflict);
        expect(ask(None, Command::Batch(Vec::new())), ErrorCode::Conflict);
        expect(
            ask(None, Command::Transaction(Vec::new())),
            ErrorCode::Conflict,
        );
        let bad = Command::ReplaceAll {
            search: search("(", true),
            replacement: String::new(),
        };
        expect(ask(None, bad), ErrorCode::Conflict);
        let unknown = Operation::RemoveObject(ObjectId::from_value(u64::MAX));
        let unknown = Command::Transaction(vec![unknown]);
        expect(ask(None, unknown), ErrorCode::InvalidHandle);
        assert_eq!(trace.text(target)?, "text");
        for view in 100..100 + MAX_VIEWS as u64 - 1 {
            let request = ask(Some(view), Command::AttachView(layout()));
            trace.send(&request)?;
        }
        let request = ask(Some(1), Command::AttachView(layout()));
        let full = trace.send(&request).unwrap_err();
        assert_eq!(full.code, ErrorCode::ResourceLimit);
        Ok(())
    });
}

#[test]
fn a_limit_refuses_an_edit_before_it_is_committed() {
    both(|trace| {
        trace.create(XLSX)?;
        let sheet = trace.objects()?[0].id;
        let mut limits = Limits::default();
        limits.set(Quota::FormulaDepth, 2).unwrap();
        trace.host.set_limits(limits)?;
        let nested = |depth: usize| {
            let formula = format!("={}1{}", "ABS(".repeat(depth), ")".repeat(depth));
            Command::Transaction(vec![Operation::SetCell {
                cell: cell(sheet, 0, 0),
                value: CellValue::Formula(formula),
            }])
        };
        trace.edit(nested(2))?;
        let refused = trace.edit(nested(3)).unwrap_err();
        assert_eq!(refused.code, ErrorCode::ResourceLimit);
        assert_eq!(refused.quota.unwrap().quota, Quota::FormulaDepth);
        let Answer::Info(info) = trace.ask(Query::Info)? else {
            panic!()
        };
        assert_eq!(info.version.revision, 1);
        Ok(())
    });
}

#[test]
fn several_documents_keep_their_own_views_and_reopen_from_their_files() {
    both(|trace| {
        trace.create(DOCX)?;
        let text = trace.document;
        trace.edit(paragraphs(&["first document"]))?;
        trace.attach()?;
        let written = trace.revision;
        trace.create(XLSX)?;
        let sheet = trace.objects()?[0].id;
        trace.attach()?;
        trace.edit(Command::Transaction(vec![Operation::SetCell {
            cell: cell(sheet, 2, 2),
            value: CellValue::Number(4.5),
        }]))?;
        let book = trace.host.encode(trace.document, trace.revision)?;
        let late = trace.host.encode(trace.document, 0).unwrap_err();
        trace.note(&late);
        assert_eq!(late.code, ErrorCode::StaleRevision);
        let file = trace.host.encode(text, written)?;
        for bytes in [book, file] {
            trace.document = trace.host.open(&bytes)?;
            trace.revision = 0;
            trace.ask(Query::Info)?;
            trace.objects()?;
        }
        let last = trace.objects()?.last().unwrap().id.into_target();
        assert_eq!(trace.text(last)?, "first document");
        let broken = trace.host.open(b"PK\x03\x04 not a document").unwrap_err();
        trace.note(&broken);
        Ok(())
    });
}
