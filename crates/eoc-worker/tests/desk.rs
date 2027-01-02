//! Runs the same cases in this process and through a worker and compares every answer.

#[path = "desk/calculate.rs"]
mod calculate;
#[path = "desk/clipboard.rs"]
mod clipboard;
mod common;
#[path = "desk/protect.rs"]
mod protect;
#[path = "desk/refresh.rs"]
mod refresh;
#[path = "desk/repaint.rs"]
mod repaint;
#[path = "desk/review.rs"]
mod review;
#[path = "desk/submit.rs"]
mod submit;
#[path = "desk/transfer.rs"]
mod transfer;

use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Cursor, Read, Write};
use std::num::{NonZeroU32, NonZeroU64};
use std::path::Path;

use eoc::desk::{
    Answer, Availability, Basis, Command, Edit, Figure, Geometry, Hit, Inputs, MAX_VIEWS,
    ObjectInfo, ObjectKind, Operation, Quad, Query, Question, Request, SearchFor, Selected,
    SlideInfo, UPDATE_ITEMS, Update,
};
use eoc::doc::ReviewView;
use eoc::model::{
    AlignTo, Alignment, CellAddress, CellRange, CellValue, Comment, CommentReply, CommentTarget,
    Crop, Document, Drawing, DrawingStyle, Format, FormatLoss, LayerOrder, MatchSize, ModelError,
    Object, ObjectId, ParagraphFormat, Shape, SheetVisibility, SlideAlign, SlideAxis, SlideRect,
    SlideTransition, Snapshot, Style, StyleId, TransitionEffect,
};
use eoc::render::{DevicePoint, Point, Rect, Viewport};
use eoc::table::edit::{Axis, Resize};
use eoc::table::remap::SortKey;
use eoc::{
    Action, CompositionId, Conformance, DeleteDirection, DropAction, EditTarget, FileFormat,
    FindScope, Layout, Movement, OdfVersion, Position, SaveTarget, SearchOptions, SelectMode,
    Session,
};
use eoc_worker::{
    ErrorCode, Failure, Host, Limits, Picture, Place, Quota, Start, Worker, local_handshake,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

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
            let kind = head.trim_end_matches('(');
            let kind = kind.rsplit(|c: char| !c.is_alphanumeric()).next().unwrap();
            // Each kind of ID may have a counter of its own.
            let key = format!("{kind} {}", &tail[..digits]);
            let name = self.0.entry(key).or_insert(next);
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
            let update = trace.run(compose(id, preedit))?;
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

/// A host may call from the main thread of a Windows program, which has 1 MiB.
#[test]
fn many_documents_of_one_host_fit_on_a_small_stack() {
    let work = || {
        let mut host = Host::in_process();
        for count in 1..=40 {
            let format = FileFormat::Docx(Conformance::Transitional);
            assert_eq!(host.create(format).unwrap(), count);
        }
    };
    let thread = std::thread::Builder::new().stack_size(1 << 20).spawn(work);
    thread.unwrap().join().unwrap();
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

const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"/>"#;

fn frame(left_emu: i64, top_emu: i64) -> SlideRect {
    SlideRect {
        left_emu,
        top_emu,
        width_emu: 952_500,
        height_emu: 476_250,
    }
}

fn picture(bytes: &[u8]) -> Figure {
    Figure::Picture {
        bytes: bytes.to_vec(),
        crop: Crop::new(10_000, 0, 0, 0).unwrap(),
        alt_text: "alt".to_owned(),
    }
}

#[test]
fn styles_comments_tables_and_pictures_change_a_text_document() {
    both(|trace| {
        trace.create(DOCX)?;
        trace.edit(paragraphs(&["first", "second"]))?;
        let ids: Vec<_> = trace.objects()?.iter().map(|object| object.id).collect();
        let (first, second) = (ids[ids.len() - 2], ids[ids.len() - 1]);
        let bold = Style {
            parent: None,
            format: Format {
                bold: Some(true),
                ..Format::default()
            },
        };
        // DOCX has no form for a style without a name, and the refusal says so.
        let refused = trace.edit(Command::Transaction(vec![Operation::InsertStyle(bold)]));
        let refused = refused.unwrap_err();
        assert_eq!(refused.code, ErrorCode::Unsupported);
        assert_eq!(refused.subject.loss, Some(FormatLoss::Style));
        let update = trace.edit(Command::Transaction(vec![
            Operation::SetParagraphFormat {
                object: second,
                format: ParagraphFormat {
                    heading_level: NonZeroU32::new(2),
                    alignment: Some(Alignment::Center),
                },
            },
            Operation::InsertTable {
                before: Some(second),
                rows: 2,
                columns: 3,
            },
            Operation::InsertDrawing {
                slide: None,
                frame: frame(0, 0),
                figure: picture(SVG),
            },
            Operation::InsertComment(Comment {
                target: CommentTarget::Text {
                    paragraph: first,
                    bytes: 0..5,
                },
                author: "A".to_owned(),
                created_unix_ms: -1,
                text: "why".to_owned(),
            }),
        ]))?;
        let id = *update.changes.unwrap().comments.first().unwrap();
        trace.edit(Command::Transaction(vec![
            Operation::ReplyToComment {
                id,
                reply: CommentReply {
                    author: "B".to_owned(),
                    created_unix_ms: 5,
                    text: "because".to_owned(),
                    parent: None,
                },
            },
            Operation::ResolveComment { id, resolved: true },
            Operation::Duplicate(second),
            Operation::MoveObject {
                object: first,
                to: 1,
            },
        ]))?;
        trace.ask(Query::SelectionFormat(vec![first.into_target()]))?;
        let edit = Operation::EditComment {
            id,
            text: "how".to_owned(),
        };
        let order = trace.objects()?;
        let at = order.iter().position(|object| object.id == first).unwrap();
        // The model edits the text of slide comments only.
        let refused = trace.edit(Command::Transaction(vec![edit])).unwrap_err();
        assert_eq!(refused.subject.place, Some(Place::Object(at as u64)));
        trace.edit(Command::Transaction(vec![Operation::RemoveComment(id)]))?;
        let kinds = trace.objects()?;
        assert!(kinds.iter().any(|object| object.kind
            == ObjectKind::Table {
                rows: 2,
                columns: 3,
                sheet: None
            }));
        let wrong = trace.edit(Command::Transaction(vec![Operation::InsertComment(
            Comment {
                target: CommentTarget::Cell(cell(first, 0, 0)),
                author: "A".to_owned(),
                created_unix_ms: 0,
                text: "cell".to_owned(),
            },
        )]));
        assert_eq!(wrong.unwrap_err().subject.step, Some(0));
        Ok(())
    });
}

#[test]
fn sheets_merge_fill_grow_sort_and_copy() {
    both(|trace| {
        trace.create(XLSX)?;
        let sheet = trace.objects()?[0].id;
        let area = |first_row, first_column, row_count, column_count| CellRange {
            table: sheet,
            first_row,
            first_column,
            row_count,
            column_count,
        };
        trace.edit(Command::Transaction(vec![
            Operation::SetRange {
                range: area(0, 0, 3, 1),
                values: [3., 1., 2.].map(CellValue::Number).to_vec(),
            },
            Operation::SortRows {
                range: area(0, 0, 3, 1),
                keys: vec![SortKey {
                    column: 0,
                    descending: false,
                }],
            },
            Operation::FillCells {
                source: area(0, 0, 3, 1),
                destination: area(0, 0, 3, 3),
            },
            Operation::MergeCells(area(5, 0, 2, 2)),
            Operation::DefineName {
                sheet: None,
                name: "Total".to_owned(),
                source: "=1+1".to_owned(),
            },
        ]))?;
        assert_eq!(trace.text(EditTarget::Cell(cell(sheet, 0, 0)))?, "1");
        trace.edit(Command::Transaction(vec![
            Operation::ResizeSheet {
                sheet,
                axis: Axis::Rows,
                at: 0,
                count: 2,
                change: Resize::Insert,
            },
            Operation::CopyRange {
                source: area(2, 0, 3, 1),
                to: cell(sheet, 2, 6),
            },
            Operation::MoveRange {
                source: area(2, 6, 3, 1),
                to: cell(sheet, 2, 8),
            },
            Operation::SplitCells(cell(sheet, 7, 0)),
            Operation::SetArrayFormula {
                range: area(12, 0, 2, 1),
                formula: "=A3:A4*2".to_owned(),
            },
            Operation::CopySheet {
                sheet,
                name: "Copy".to_owned(),
            },
        ]))?;
        assert_eq!(trace.text(EditTarget::Cell(cell(sheet, 2, 8)))?, "1");
        trace.edit(Command::Transaction(vec![Operation::InsertCut {
            source: area(2, 8, 1, 1),
            before: cell(sheet, 4, 8),
            axis: Axis::Rows,
        }]))?;
        assert_eq!(trace.text(EditTarget::Cell(cell(sheet, 3, 8)))?, "1");
        let copy = trace.objects()?[1].id;
        trace.edit(Command::Transaction(vec![
            Operation::SetSheetVisibility {
                sheet: copy,
                visibility: SheetVisibility::Hidden,
            },
            Operation::ProtectSheet {
                sheet: copy,
                protect: true,
                key: None,
            },
            Operation::RemoveDefinedName {
                sheet: None,
                name: "Total".to_owned(),
            },
            Operation::ClearArrayFormula(area(12, 0, 2, 1)),
        ]))?;
        let hidden = trace.edit(Command::Transaction(vec![Operation::SetSheetVisibility {
            sheet,
            visibility: SheetVisibility::Hidden,
        }]));
        assert_eq!(hidden.unwrap_err().subject.step, Some(0));
        trace.ask(Query::Region(area(0, 0, 14, 9)))?;
        Ok(())
    });
}

#[test]
fn slides_hold_drawings_that_align_group_and_connect() {
    both(|trace| {
        trace.create(PPTX)?;
        trace.edit(Command::Transaction(vec![Operation::InsertSlide { at: 1 }]))?;
        let slides = trace.slides()?;
        let slide = slides[1].id;
        let draw = |left, top, figure| Operation::InsertDrawing {
            slide: Some(slide),
            frame: frame(left, top),
            figure,
        };
        trace.edit(Command::Transaction(vec![
            draw(0, 0, Figure::Rectangle),
            draw(2_000_000, 300_000, Figure::Ellipse),
            draw(4_500_000, 900_000, Figure::TextBox("box".to_owned())),
            draw(100_000, 3_000_000, picture(SVG)),
        ]))?;
        let on_slide = |trace: &mut Trace| -> Result<Vec<ObjectId>> {
            let objects = trace.objects()?.into_iter();
            Ok(objects
                .filter(|object| object.slide == Some(slide))
                .map(|object| object.id)
                .collect())
        };
        let ids = on_slide(trace)?;
        let selected = || Selected {
            slide,
            objects: ids[..3].to_vec(),
        };
        trace.edit(Command::Transaction(vec![
            Operation::AlignObjects {
                selected: selected(),
                align: SlideAlign::Top,
                to: AlignTo::Selection,
            },
            Operation::DistributeObjects {
                selected: selected(),
                axis: SlideAxis::Horizontal,
            },
            Operation::MoveObjects {
                selected: selected(),
                by_emu: [10_000, 20_000],
            },
            Operation::MatchObjectSize {
                selected: selected(),
                size: MatchSize::Both,
            },
            Operation::RotateObjects {
                selected: Selected {
                    slide,
                    objects: vec![ids[0]],
                },
                angle: 90 * 60_000,
                center_emu: None,
            },
            Operation::OrderObjects {
                selected: Selected {
                    slide,
                    objects: vec![ids[3]],
                },
                order: LayerOrder::Back,
            },
            Operation::ConnectObjects {
                start: ids[0],
                end: ids[1],
            },
            Operation::SetTransition {
                slide,
                transition: SlideTransition {
                    effect: TransitionEffect::Dissolve,
                    duration_ms: Some(700),
                    ..SlideTransition::default()
                },
            },
            Operation::SetSlideLink {
                object: ids[2],
                target: Some(slides[0].id),
            },
        ]))?;
        let comment = Comment {
            target: CommentTarget::Slide {
                slide,
                x_emu: 10,
                y_emu: 20,
            },
            author: "A".to_owned(),
            created_unix_ms: 0,
            text: "why".to_owned(),
        };
        let insert = Command::Transaction(vec![Operation::InsertComment(comment)]);
        let id = *trace
            .edit(insert)?
            .changes
            .unwrap()
            .comments
            .first()
            .unwrap();
        trace.edit(Command::Transaction(vec![
            Operation::EditComment {
                id,
                text: "how".to_owned(),
            },
            Operation::RemoveComment(id),
        ]))?;
        trace.edit(Command::Transaction(vec![Operation::DuplicateSlide(slide)]))?;
        assert_eq!(trace.slides()?.len(), 3);
        let broken = trace.edit(Command::Transaction(vec![
            draw(0, 0, Figure::Rectangle),
            draw(0, 0, picture(b"not a picture")),
        ]));
        let broken = broken.unwrap_err();
        assert_eq!(broken.code, ErrorCode::Unsupported);
        assert_eq!(broken.subject.step, Some(1));
        assert_eq!(broken.subject.place, Some(Place::Slide(1)));
        assert_eq!(on_slide(trace)?.len(), ids.len() + 1);
        Ok(())
    });
}

const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const WINDOW: (u32, u32) = (900, 500);

impl Trace {
    /// Attaches a view with a window that shows the start of the document.
    fn open_window(&mut self, zoom: f64) -> Result<Viewport> {
        self.host.attach_font(self.document, FONT)?;
        self.attach()?;
        let viewport = Viewport::new(WINDOW.0, WINDOW.1, zoom, 1.).unwrap();
        self.run(Command::SetViewport(viewport))?;
        Ok(viewport)
    }

    /// Draws the view and notes a digest of its pixels, so both sides have to agree on each.
    fn paint(&mut self) -> Result<Picture> {
        let picture = self.host.paint(self.document, VIEW, self.revision)?;
        let mut digest = DefaultHasher::new();
        picture.pixels.hash(&mut digest);
        self.note(&(picture.width, picture.height, digest.finish()));
        Ok(picture)
    }

    fn geometry(&mut self) -> Result<Geometry> {
        match self.ask(Query::Geometry(VIEW))? {
            Answer::Geometry(geometry) => Ok(geometry),
            other => panic!("{other:?}"),
        }
    }

    fn hit(&mut self, point: DevicePoint) -> Result<Option<Hit>> {
        match self.ask(Query::Hit { view: VIEW, point })? {
            Answer::Hit(hit) => Ok(hit),
            other => panic!("{other:?}"),
        }
    }

    fn click(&mut self, point: DevicePoint, mode: SelectMode) -> Result<Update> {
        self.run(Command::SelectPoint { point, mode })
    }
}

fn middle(quad: &Quad) -> DevicePoint {
    let sum = |pick: fn(&DevicePoint) -> f64| quad.iter().map(pick).sum::<f64>() / 4.;
    DevicePoint {
        x: sum(|p| p.x),
        y: sum(|p| p.y),
    }
}

/// Dark pixels inside the upright box around a quad.
fn ink(picture: &Picture, quad: &Quad) -> usize {
    let range = |pick: fn(&DevicePoint) -> f64, limit: u32| {
        let low = quad.iter().map(pick).fold(f64::INFINITY, f64::min);
        let high = quad.iter().map(pick).fold(0., f64::max);
        low.max(0.) as usize..(high.ceil() as usize).min(limit as usize)
    };
    let (columns, rows) = (
        range(|p| p.x, picture.width),
        range(|p| p.y, picture.height),
    );
    let pixels = picture.pixels.as_chunks::<4>().0;
    rows.flat_map(|y| columns.clone().map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let [red, green, blue, alpha] = pixels[y * picture.width as usize + x];
            alpha == 255 && red.max(green).max(blue) < 120
        })
        .count()
}

/// Pixels outside the areas an update names are the same in the next picture.
fn check_areas(trace: &mut Trace, command: Command, most: f64) -> Result {
    let before = trace.paint()?;
    let areas = trace.run(command)?.areas.expect("a partial update");
    let after = trace.paint()?;
    let width = before.width as usize;
    let pixels = [&before, &after].map(|picture| picture.pixels.as_chunks::<4>().0);
    for (index, (old, new)) in pixels[0].iter().zip(pixels[1]).enumerate() {
        let (x, y) = ((index % width) as u32, (index / width) as u32);
        let named = areas.iter().any(|area| {
            (area.x..area.x + area.width).contains(&x)
                && (area.y..area.y + area.height).contains(&y)
        });
        assert!(old == new || named, "{x},{y} {old:?} {new:?} {areas:?}");
    }
    let sizes = areas
        .iter()
        .map(|area| f64::from(area.width) * f64::from(area.height));
    let share = sizes.sum::<f64>() / f64::from(before.width * before.height);
    assert!(share <= most, "{share} of the window in {areas:?}");
    Ok(())
}

fn compose(id: CompositionId, preedit: &str) -> Command {
    Command::UpdateComposition {
        id,
        preedit: preedit.to_owned(),
        caret: preedit.len(),
    }
}

/// Composed text looks like committed text with a line under it, and leaves nothing behind.
fn check_composing(trace: &mut Trace, target: EditTarget, text: &str) -> Result {
    let whole = |mode, at| Command::SelectText {
        target,
        at: Position::Utf8(at),
        mode,
    };
    trace.run(whole(SelectMode::Replace, 1))?;
    trace.run(whole(SelectMode::Extend, 2))?;
    trace.run(Command::SetFocused(true))?;
    let before = trace.paint()?;
    let update = trace.run(Command::BeginComposition)?;
    let id = update.view.unwrap().composition.unwrap().id;
    assert_eq!(trace.paint()?, before);
    for preedit in ["W", "Wi", "Wim"] {
        check_areas(trace, compose(id, preedit), 0.3)?;
    }
    let composing = trace.paint()?;
    assert_eq!(trace.text(target)?, text);
    let geometry = trace.geometry()?;
    let ([caret], Some(start)) = (&geometry.carets[..], geometry.composition) else {
        panic!("{geometry:?}");
    };
    assert!(caret[0].x > start[0].x);
    let inside = Command::UpdateComposition {
        id,
        preedit: "Wim".to_owned(),
        caret: 1,
    };
    check_areas(trace, inside, 0.)?;
    assert!(trace.geometry()?.carets[0][0].x < caret[0].x);
    let beyond = Command::UpdateComposition {
        id,
        preedit: "é".to_owned(),
        caret: 1,
    };
    assert_eq!(trace.run(beyond).unwrap_err().code, ErrorCode::Conflict);
    check_areas(trace, Command::CancelComposition(id), 0.3)?;
    assert_eq!(trace.paint()?, before);

    trace.run(whole(SelectMode::Replace, 1))?;
    trace.run(whole(SelectMode::Extend, 2))?;
    let update = trace.run(Command::BeginComposition)?;
    let id = update.view.unwrap().composition.unwrap().id;
    trace.run(compose(id, "Wim"))?;
    assert_eq!(trace.paint()?, composing);
    let text = "Wim".to_owned();
    trace.run(Command::CommitComposition { id, text })?;
    let committed = trace.paint()?;
    // Only the line under the text is gone.
    let dark = |picture: &Picture| {
        let pixels = picture.pixels.as_chunks::<4>().0.iter();
        pixels.filter(|p| p[0].max(p[1]).max(p[2]) < 120).count()
    };
    assert!(dark(&composing) > dark(&committed));
    trace.run(Command::Undo)?;
    assert_eq!(trace.paint()?, before);
    trace.run(Command::SetFocused(false))?;
    Ok(())
}

/// Every caret of a text answers a click on it, and typing there changes the picture.
fn check_text(trace: &mut Trace, target: EditTarget, text: &str) -> Result {
    let mut last = None;
    for stop in eoc::text::boundaries(text) {
        trace.run(caret(target, stop.utf8))?;
        let geometry = trace.geometry()?;
        let [quad] = geometry.carets[..] else {
            panic!("byte {} {geometry:?}", stop.utf8);
        };
        assert!(geometry.selected.is_empty());
        let left = middle(&[quad[0], quad[3], quad[0], quad[3]]);
        let hit = trace.hit(left)?.unwrap();
        assert_eq!((hit.target, hit.at), (target, Some(stop)), "{left:?}");
        last = Some(left);
    }
    let before = trace.paint()?;
    trace.run(caret(target, 0))?;
    trace.run(Command::SelectText {
        target,
        at: Position::Utf8(text.len()),
        mode: SelectMode::Extend,
    })?;
    let geometry = trace.geometry()?;
    let marked: usize = geometry
        .selected
        .iter()
        .map(|(owner, quad)| {
            assert_eq!(*owner, target);
            ink(&before, quad)
        })
        .sum();
    assert!(marked > 20, "{marked} dark pixels in {geometry:?}");
    trace.run(caret(target, text.len()))?;
    trace.run(Command::Type("W".to_owned()))?;
    let after = trace.paint()?;
    assert_ne!(before, after);
    assert!(trace.hit(last.unwrap())?.is_some());
    trace.run(Command::Undo)?;
    assert_eq!(trace.paint()?, before);
    Ok(())
}

#[test]
fn pages_show_text_where_clicks_and_carets_find_it() {
    both(|trace| {
        trace.create(DOCX)?;
        let line = "Office pages wrap when a paragraph is long enough. ".repeat(4);
        trace.edit(paragraphs(&["First", &line, "", "Last"]))?;
        let ids: Vec<_> = trace.objects()?.iter().map(|object| object.id).collect();
        let [first, long, empty, last] = ids[ids.len() - 4..] else {
            panic!()
        };
        trace.open_window(1.)?;
        check_text(trace, first.into_target(), "First")?;
        check_composing(trace, first.into_target(), "First")?;
        check_text(trace, long.into_target(), line.trim_end_matches('\n'))?;
        trace.run(caret(empty.into_target(), 0))?;
        let blank = trace.geometry()?.carets[0];
        let hit = trace.hit(middle(&blank))?.unwrap();
        assert_eq!(hit.target, empty.into_target());
        trace.run(caret(last.into_target(), 4))?;
        let end = trace.geometry()?.carets[0];
        // Far to the right of the short line, but still on the page.
        let beside = DevicePoint {
            x: end[0].x + 200.,
            y: middle(&end).y,
        };
        let update = trace.click(beside, SelectMode::Replace)?;
        let ranges = update.view.unwrap().ranges;
        assert_eq!(
            (ranges[0].target, ranges[0].focus.utf8),
            (last.into_target(), 4)
        );
        trace.run(caret(first.into_target(), 1))?;
        // A text range stays inside one paragraph. The refused click leaves the caret alone.
        let refused = trace.click(beside, SelectMode::Extend).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        let Answer::View(view) = trace.ask(Query::View(VIEW))? else {
            panic!()
        };
        assert_eq!(view.ranges[0].target, first.into_target());
        assert_eq!(view.ranges[0].focus.utf8, 1);
        let outside = DevicePoint { x: -1., y: 5. };
        assert_eq!(trace.hit(outside)?, None);
        Ok(())
    });
}

#[test]
fn scrolling_shows_later_pages_and_equals_a_new_picture() {
    both(|trace| {
        trace.create(DOCX)?;
        let many: Vec<_> = (0..150).map(|n| format!("Paragraph number {n}")).collect();
        let many: Vec<_> = many.iter().map(String::as_str).collect();
        trace.edit(paragraphs(&many))?;
        let last = trace.objects()?.last().unwrap().id.into_target();
        let viewport = trace.open_window(1.25)?;
        let start = trace.paint()?;
        trace.run(caret(last, 3))?;
        assert!(trace.geometry()?.carets.is_empty());
        let mut seen = false;
        for step in 1..40 {
            let scroll = Point {
                x: 0.,
                y: f64::from(step) * 1_500_000.,
            };
            let moved = viewport.with_scroll(scroll).unwrap();
            trace.run(Command::SetViewport(moved))?;
            trace.paint()?;
            seen |= !trace.geometry()?.carets.is_empty();
        }
        assert!(seen, "the last paragraph never came into view");
        trace.run(Command::SetViewport(viewport))?;
        assert_eq!(trace.paint()?, start);
        Ok(())
    });
}

#[test]
fn sheets_show_cells_where_clicks_and_carets_find_them() {
    both(|trace| {
        trace.create(XLSX)?;
        let sheet = trace.objects()?[0].id;
        trace.edit(Command::Transaction(vec![
            Operation::SetCell {
                cell: cell(sheet, 1, 1),
                value: CellValue::Text("Cell".to_owned()),
            },
            Operation::SetCell {
                cell: cell(sheet, 2, 1),
                value: CellValue::Number(12.5),
            },
            Operation::AddSheet {
                name: "Second".to_owned(),
            },
        ]))?;
        trace.open_window(1.5)?;
        let target = EditTarget::Cell(cell(sheet, 1, 1));
        check_text(trace, target, "Cell")?;
        check_composing(trace, target, "Cell")?;
        let select = Command::SelectTarget {
            target,
            mode: SelectMode::Replace,
        };
        trace.run(select)?;
        let geometry = trace.geometry()?;
        let [(owner, quad)] = geometry.selected[..] else {
            panic!("{geometry:?}");
        };
        assert_eq!((owner, geometry.carets.len()), (target, 0));
        let below = DevicePoint {
            x: middle(&quad).x,
            y: quad[2].y + 5.,
        };
        let plain = trace.paint()?;
        let update = trace.click(below, SelectMode::Extend)?;
        let next = EditTarget::Cell(cell(sheet, 2, 1));
        assert_eq!(update.view.unwrap().targets, [target, next]);
        assert_ne!(trace.paint()?, plain);
        assert_eq!(trace.geometry()?.selected.len(), 2);
        let second = trace.objects()?[1].id;
        trace.run(Command::ShowSheet(second))?;
        assert_eq!(trace.geometry()?.selected, []);
        let update = trace.click(below, SelectMode::Replace)?;
        assert_eq!(update.view.unwrap().targets[0].object(), second);
        let unknown = Command::ShowSheet(ObjectId::from_value(u64::MAX));
        let unknown = trace.run(unknown).unwrap_err();
        assert_eq!(unknown.code, ErrorCode::InvalidHandle);
        Ok(())
    });
}

#[test]
fn slides_show_boxes_where_clicks_and_carets_find_them() {
    both(|trace| {
        trace.create(PPTX)?;
        trace.edit(Command::Transaction(vec![Operation::InsertSlide { at: 1 }]))?;
        let slide = trace.slides()?[1].id;
        let draw = |left_emu, top_emu, width_emu, height_emu, figure| Operation::InsertDrawing {
            slide: Some(slide),
            frame: SlideRect {
                left_emu,
                top_emu,
                width_emu,
                height_emu,
            },
            figure,
        };
        trace.edit(Command::Transaction(vec![
            draw(
                500_000,
                500_000,
                4_000_000,
                900_000,
                Figure::TextBox("Slide".to_owned()),
            ),
            // Too small for its text, which an export refuses and an editing view shows.
            draw(
                500_000,
                2_000_000,
                900_000,
                200_000,
                Figure::TextBox("Too much text".to_owned()),
            ),
            draw(6_000_000, 2_000_000, 1_000_000, 1_000_000, Figure::Ellipse),
        ]))?;
        let ids: Vec<_> = trace
            .objects()?
            .iter()
            .filter(|object| object.slide == Some(slide))
            .map(|object| object.id)
            .collect();
        trace.open_window(0.6)?;
        let other = trace.paint()?;
        trace.run(Command::ShowSlide(slide))?;
        assert_ne!(trace.paint()?, other);
        check_text(trace, ids[0].into_target(), "Slide")?;
        trace.run(caret(ids[1].into_target(), 13))?;
        assert_eq!(trace.geometry()?.carets.len(), 1);
        trace.run(Command::SelectTarget {
            target: ids[0].into_target(),
            mode: SelectMode::Replace,
        })?;
        let [(_, frame)] = trace.geometry()?.selected[..] else {
            panic!()
        };
        // Turning the box turns its carets with it.
        let turn = Operation::RotateObjects {
            selected: Selected {
                slide,
                objects: vec![ids[0]],
            },
            angle: 10 * 60_000,
            center_emu: None,
        };
        trace.run(Command::Transaction(vec![turn]))?;
        let [(_, turned)] = trace.geometry()?.selected[..] else {
            panic!()
        };
        assert_ne!(frame, turned);
        check_text(trace, ids[0].into_target(), "Slide")?;
        check_composing(trace, ids[0].into_target(), "Slide")
    });
}

#[test]
fn a_view_that_cannot_be_drawn_says_why() {
    both(|trace| {
        trace.create(DOCX)?;
        trace.edit(paragraphs(&["text"]))?;
        trace.attach()?;
        let mut expect = |revision, view, code| {
            let refused = trace
                .host
                .paint(trace.document, view, revision)
                .unwrap_err();
            trace.note(&refused);
            assert_eq!(refused.code, code);
        };
        expect(1, VIEW + 1, ErrorCode::InvalidHandle);
        expect(1, VIEW, ErrorCode::Conflict);
        let viewport = Viewport::new(WINDOW.0, WINDOW.1, 1., 1.).unwrap();
        trace.run(Command::SetViewport(viewport))?;
        let mut expect = |revision, code| {
            let refused = trace
                .host
                .paint(trace.document, VIEW, revision)
                .unwrap_err();
            trace.note(&refused);
            assert_eq!(refused.code, code);
        };
        // No font has been attached yet.
        expect(1, ErrorCode::Unsupported);
        expect(0, ErrorCode::StaleRevision);
        trace.host.attach_font(trace.document, FONT)?;
        trace.paint()?;
        trace.run(Command::DetachView)?;
        Ok(())
    });
}

#[test]
fn an_update_names_every_changed_pixel_and_little_more() {
    both(|trace| {
        trace.create(DOCX)?;
        trace.edit(paragraphs(&["First line", "Second line", "Third line"]))?;
        let ids: Vec<_> = trace.objects()?.iter().map(|object| object.id).collect();
        let second = ids[ids.len() - 2].into_target();
        trace.open_window(1.)?;
        // Nothing has been drawn, so no picture can be brought up to date.
        assert_eq!(trace.run(caret(second, 6))?.areas, None);
        for text in ["W", "g", "\u{301}"] {
            check_areas(trace, Command::Type(text.to_owned()), 0.1)?;
        }
        check_areas(trace, Command::Undo, 0.1)?;
        // A caret is not part of the picture.
        check_areas(trace, caret(second, 0), 0.)?;
        let twice = [Command::Type("x".to_owned()), Command::Type("y".to_owned())];
        let picture = trace.paint()?;
        let areas = twice.map(|command| trace.run(command).unwrap().areas.unwrap());
        assert!(!areas[1].is_empty());
        assert_ne!(trace.paint()?, picture);

        trace.create(XLSX)?;
        let sheet = trace.objects()?[0].id;
        trace.open_window(1.)?;
        let set = |row, text: &str| {
            Command::Transaction(vec![Operation::SetCell {
                cell: cell(sheet, row, 0),
                value: CellValue::Text(text.to_owned()),
            }])
        };
        let select = |row| Command::SelectTarget {
            target: EditTarget::Cell(cell(sheet, row, 1)),
            mode: SelectMode::Replace,
        };
        // No more than the rows that change, across the whole window.
        let mut height = |row| -> Result<f64> {
            trace.run(select(row))?;
            let [(_, quad)] = trace.geometry()?.selected[..] else {
                panic!("one selected cell");
            };
            Ok(quad[2].y - quad[0].y)
        };
        let [third, fourth, sixth] = [height(3)?, height(4)?, height(6)?];
        let share = |rows: f64| rows / f64::from(WINDOW.1) + 1e-9;
        let long = "A long text that runs over its neighbours";
        check_areas(trace, set(3, long), share(third))?;
        check_areas(trace, set(4, "=1"), share(fourth))?;
        check_areas(trace, select(3), share(third + sixth))?;
        check_areas(trace, select(6), share(third + sixth))?;

        trace.create(PPTX)?;
        let slide = trace.slides()?[0].id;
        let draw = |left, top, figure| Operation::InsertDrawing {
            slide: Some(slide),
            frame: frame(left, top),
            figure,
        };
        trace.edit(Command::Transaction(vec![
            draw(500_000, 500_000, Figure::TextBox("Box".to_owned())),
            draw(4_000_000, 2_000_000, Figure::Ellipse),
        ]))?;
        let ids: Vec<_> = trace
            .objects()?
            .iter()
            .filter(|object| object.slide == Some(slide))
            .map(|object| object.id)
            .collect();
        trace.open_window(0.6)?;
        trace.run(caret(ids[ids.len() - 2].into_target(), 3))?;
        check_areas(trace, Command::Type(" W".to_owned()), 0.3)?;
        let go = Operation::MoveObjects {
            selected: Selected {
                slide,
                objects: vec![ids[ids.len() - 1]],
            },
            by_emu: [900_000, 100_000],
        };
        check_areas(trace, Command::Transaction(vec![go]), 0.3)
    });
}

/// Bytes of a new document after one edit with operations that `Desk` does not have.
fn built(
    format: FileFormat,
    edit: impl FnOnce(&Document, &Snapshot) -> std::result::Result<Snapshot, ModelError>,
) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(format).unwrap();
    let document = session.document(id).unwrap();
    let edited = edit(document, &document.snapshot().unwrap()).unwrap();
    session.encode(&edited, SaveTarget::NewFile).unwrap()
}

impl Trace {
    fn open(&mut self, bytes: &[u8]) -> Result {
        self.document = self.host.open(bytes)?;
        self.revision = 0;
        Ok(())
    }
}

#[test]
fn tracked_changes_show_in_three_views_that_keep_their_own_pages() {
    let file = built(DOCX, |document, start| {
        let mut id = None;
        let next = document.edit(start.version(), |tx| {
            id = Some(tx.insert(Object::Paragraph("Keep old end".to_owned()))?);
            Ok(())
        })?;
        document.track_text(next.version(), id.unwrap(), 5..8, "newer", "A", Some(0))
    });
    both(|trace| {
        trace.open(&file)?;
        let target = trace.objects()?.last().unwrap().id.into_target();
        assert_eq!(trace.text(target)?, "Keep newer end");
        trace.open_window(1.5)?;
        let last = trace.paint()?;
        let mut pictures = vec![last.clone()];
        for review in [ReviewView::Original, ReviewView::Markup] {
            let update = trace.run(Command::SetReview(review))?;
            assert_eq!(update.areas, None);
            let picture = trace.paint()?;
            assert!(!pictures.contains(&picture), "{review:?}");
            pictures.push(picture);
        }
        // With marks shown, the inserted word is still found where it is drawn.
        for byte in [5, 7, 10, 14] {
            trace.run(caret(target, byte))?;
            let quad = trace.geometry()?.carets[0];
            let left = middle(&[quad[0], quad[3], quad[0], quad[3]]);
            let hit = trace.hit(left)?.unwrap();
            assert_eq!((hit.target, hit.at.unwrap().utf8), (target, byte));
        }
        check_areas(trace, Command::Type("W".to_owned()), 0.2)?;
        trace.run(Command::Undo)?;
        trace.run(Command::SetReview(ReviewView::Final))?;
        assert_eq!(trace.paint()?, last);
        Ok(())
    });
}

#[test]
fn mirrored_boxes_keep_carets_and_clicks_on_their_text() {
    let flips = [(true, false), (false, true), (true, true)];
    let file = built(PPTX, |document, start| {
        let slide = start.model().slides()[0];
        document.edit(start.version(), |tx| {
            for (index, (flip_x, flip_y)) in flips.into_iter().enumerate() {
                let id = tx.insert_on_slide(
                    slide,
                    Drawing {
                        left_emu: 600_000,
                        top_emu: 400_000 + 1_500_000 * index as i64,
                        width_emu: 4_000_000,
                        height_emu: 1_000_000,
                        shape: Shape::TextBox("Mirror".to_owned()),
                    },
                )?;
                let style = DrawingStyle {
                    flip_x,
                    flip_y,
                    ..DrawingStyle::default()
                };
                tx.set_drawing_style(id, style)?;
            }
            Ok(())
        })
    });
    both(|trace| {
        trace.open(&file)?;
        let ids: Vec<_> = trace
            .objects()?
            .iter()
            .filter(|object| object.kind == ObjectKind::Drawing { text: Some(6) })
            .map(|object| object.id.into_target())
            .collect();
        assert_eq!(ids.len(), flips.len());
        trace.open_window(0.7)?;
        for (id, (_, flip_y)) in ids.into_iter().zip(flips) {
            check_text(trace, id, "Mirror")?;
            let mut at = |byte| -> Result<f64> {
                trace.run(caret(id, byte))?;
                Ok(trace.geometry()?.carets[0][0].x)
            };
            // Only a vertical flip turns the text over. It never reads backwards.
            assert_eq!(at(0)? > at(6)?, flip_y);
        }
        Ok(())
    });
}

/// Declares one embedded font in a text document.
fn with_font(bytes: &[u8], font: &[u8]) -> Vec<u8> {
    const NAMES: &str = concat!(
        r#"xmlns:s="urn:oasis:names:tc:opendocument:xmlns:style:1.0" "#,
        r#"xmlns:v="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" "#,
        r#"xmlns:x="http://www.w3.org/1999/xlink""#
    );
    let mut input = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default();
    for index in 0..input.len() {
        let mut file = input.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        if name == "content.xml" || name == "META-INF/manifest.xml" {
            let text = String::from_utf8(data).unwrap();
            let changed = if name == "content.xml" {
                let at = ["<office:automatic-styles", "<office:body"];
                let at = at.into_iter().find(|at| text.contains(at)).unwrap();
                let face = format!(
                    r#"<office:font-face-decls {NAMES}><s:font-face s:name="Own" v:font-family="Own">
                    <v:font-face-src><v:font-face-uri x:type="simple" x:href="Fonts/own.ttf"/>
                    </v:font-face-src></s:font-face></office:font-face-decls>{at}"#
                );
                text.replacen(at, &face, 1)
            } else {
                let entry = r#"<manifest:file-entry manifest:full-path="Fonts/own.ttf" manifest:media-type="font/ttf"/></manifest:manifest>"#;
                text.replace("</manifest:manifest>", entry)
            };
            assert_ne!(text, changed);
            data = changed.into_bytes();
        }
        let same = options.compression_method(file.compression());
        output.start_file(&name, same).unwrap();
        output.write_all(&data).unwrap();
    }
    output.start_file("Fonts/own.ttf", options).unwrap();
    output.write_all(font).unwrap();
    output.finish().unwrap().into_inner()
}

#[test]
fn a_view_uses_the_fonts_embedded_in_its_document() {
    let plain = built(FileFormat::Odt(OdfVersion::V1_4), |document, start| {
        document.edit(start.version(), |tx| {
            tx.insert(Object::Paragraph("Embedded".to_owned()))
                .map(drop)
        })
    });
    let (whole, damaged) = (with_font(&plain, FONT), with_font(&plain, &FONT[..4000]));
    both(|trace| {
        let viewport = Viewport::new(WINDOW.0, WINDOW.1, 1., 1.).unwrap();
        trace.open(&whole)?;
        let target = trace.objects()?.last().unwrap().id.into_target();
        trace.attach()?;
        trace.run(Command::SetViewport(viewport))?;
        // No other font is there, so the text can only be drawn with the embedded one.
        check_text(trace, target, "Embedded")?;
        for file in [&plain, &damaged] {
            trace.open(file)?;
            trace.attach()?;
            trace.run(Command::SetViewport(viewport))?;
            let refused = trace.host.paint(trace.document, VIEW, 0).unwrap_err();
            trace.note(&refused);
            assert_eq!(refused.code, ErrorCode::Unsupported);
            trace.host.attach_font(trace.document, FONT)?;
            trace.paint()?;
        }
        Ok(())
    });
}
