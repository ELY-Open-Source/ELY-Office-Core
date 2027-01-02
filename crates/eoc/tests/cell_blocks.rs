//! Paragraphs, tables and pictures that table cells own are found, described, formatted and edited.
use std::num::{NonZeroU32, NonZeroU64};

use eoc::SemanticAction::{Focus, ReplaceText, SelectText};
use eoc::desk::{
    Answer, Basis, Cause, Clipboard, Command, Desk, Edit, ObjectInfo, ObjectKind, Operation, Query,
    Question, Refused, Request, Site, Update,
};
use eoc::doc::{Pagination, PrintOptions};
use eoc::model::{
    Alignment, Cell, CellAddress, CellRange, Chart, ChartKind, Crop, DocumentId, Drawing, Format,
    Model, ModelError, Object, ObjectId, Page, ParagraphFlow, ParagraphFormat, ParagraphProperties,
    Picture, PictureData, Place, Revision, RevisionId, RevisionKind, Section, Series, Shading,
    Shape, Snapshot, Style, StyleId, Table, TableLayout, TextFormat,
};
use eoc::render::{EMU_PER_LOGICAL_PX, Rect, RenderError, Viewport};
use eoc::text::{Fonts, TextStyle};
use eoc::{
    Direction, EditTarget, FindError, FindScope, Layout, Mixed, Position, ReviewItem, Role, Search,
    SearchOptions, SelectMode, SelectionFormat, SemanticId, Session,
};

const LAYOUT: Layout = Layout {
    content_width_emu: NonZeroU64::new(1_905_000).unwrap(),
    content_height_emu: NonZeroU64::new(1_905_000).unwrap(),
};

fn text(value: &str) -> Object {
    Object::Paragraph(value.into())
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn plain(rows: u32, columns: u32, values: &[&str]) -> Table {
    let mut table = Table::new(rows, columns).unwrap();
    for (index, value) in (0..).zip(values) {
        let cell = Cell {
            text: (*value).into(),
            ..Cell::default()
        };
        table.set(index / columns, index % columns, cell).unwrap();
    }
    table
}

fn picture() -> Object {
    let data = PictureData::new(vec![0].into(), 1, 1).unwrap();
    Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 12700,
        height_emu: 12700,
        shape: Shape::Picture(Picture {
            data,
            crop: Crop::default(),
            alt_text: String::new(),
        }),
    })
}

fn object(id: ObjectId) -> EditTarget {
    EditTarget::Object(id)
}

/// "one", a two by two table and "one" again. The second cell starts with a table that owns its
/// paragraph and the last cell with one that holds plain text.
struct Sample {
    head: ObjectId,
    table: ObjectId,
    a: ObjectId,
    inner: ObjectId,
    nested: ObjectId,
    b: ObjectId,
    c: ObjectId,
    raw: ObjectId,
    d: ObjectId,
    tail: ObjectId,
}

fn sample() -> (Model, Sample) {
    let mut model = Model::default();
    let head = model.insert(text("one")).unwrap();
    let table = model
        .insert(Object::Table(plain(2, 2, &["a one", "b", "c one", "d"])))
        .unwrap();
    let tail = model.insert(text("one")).unwrap();
    model.adopt_cells(table).unwrap();
    let inner = model
        .insert_in_cell(at(table, 0, 1), 0, Object::Table(plain(1, 1, &["in one"])))
        .unwrap();
    model.adopt_cells(inner).unwrap();
    let raw = model
        .insert_in_cell(
            at(table, 1, 1),
            0,
            Object::Table(plain(1, 2, &["raw one", ""])),
        )
        .unwrap();
    let first = |cell, index: usize| model.story(cell).unwrap()[index];
    let sample = Sample {
        head,
        table,
        a: first(at(table, 0, 0), 0),
        inner,
        nested: first(at(inner, 0, 0), 0),
        b: first(at(table, 0, 1), 1),
        c: first(at(table, 1, 0), 0),
        raw,
        d: first(at(table, 1, 1), 1),
        tail,
    };
    (model, sample)
}

fn open(model: Model) -> (Session<'static>, DocumentId) {
    let mut session = Session::default();
    let id = session.add_document(model, None).unwrap();
    (session, id)
}

fn snapshot(session: &Session<'_>, id: DocumentId) -> Snapshot {
    session.document(id).unwrap().snapshot().unwrap()
}

fn search(direction: Direction) -> Search {
    let options = SearchOptions {
        direction,
        ..SearchOptions::default()
    };
    Search::new("one", options).unwrap()
}

#[test]
fn a_search_reaches_cells_at_any_depth_once_and_in_reading_order() {
    let (model, s) = sample();
    let (session, id) = open(model);
    let base = snapshot(&session, id);
    let find = |direction, scope| {
        session
            .find_text(base.version(), &search(direction), scope, || false)
            .map(|hits| {
                let hits = hits.into_iter();
                hits.map(|hit| (hit.target, hit.bytes()))
                    .collect::<Vec<_>>()
            })
    };
    let raw = EditTarget::Cell(at(s.raw, 0, 0));
    let mut all = vec![
        (object(s.head), 0..3),
        (object(s.a), 2..5),
        (object(s.nested), 3..6),
        (object(s.c), 2..5),
        (raw, 4..7),
        (object(s.tail), 0..3),
    ];
    assert_eq!(
        find(Direction::Forward, FindScope::Document).unwrap(),
        all.clone()
    );
    all.reverse();
    assert_eq!(find(Direction::Backward, FindScope::Document).unwrap(), all);
    for (cell, expected) in [
        (at(s.table, 0, 0), (object(s.a), 2..5)),
        (at(s.table, 0, 1), (object(s.nested), 3..6)),
        (at(s.table, 1, 1), (raw, 4..7)),
    ] {
        let scope = FindScope::Target(EditTarget::Cell(cell));
        assert_eq!(find(Direction::Forward, scope).unwrap(), [expected]);
    }
    // A range needs text of its own, which only the paragraphs of the cell have.
    let cell = at(s.table, 0, 0);
    let scope = FindScope::Range {
        target: EditTarget::Cell(cell),
        positions: Position::Utf8(0)..Position::Utf8(1),
    };
    assert_eq!(
        find(Direction::Forward, scope),
        Err(FindError::Model(ModelError::InvalidCell(cell)))
    );
}

#[test]
fn replacing_everywhere_changes_every_depth_in_one_step() {
    let (model, s) = sample();
    let (session, id) = open(model);
    let base = snapshot(&session, id);
    let everywhere = search(Direction::Forward);
    let (next, count) = session
        .replace_all(
            base.version(),
            &everywhere,
            FindScope::Document,
            "two",
            || false,
        )
        .unwrap();
    assert_eq!(count, 6);
    let read = |target: EditTarget| target.text(next.model()).unwrap().to_owned();
    for (target, expected) in [
        (object(s.head), "two"),
        (object(s.a), "a two"),
        (object(s.nested), "in two"),
        (object(s.b), "b"),
        (object(s.c), "c two"),
        (EditTarget::Cell(at(s.raw, 0, 0)), "raw two"),
        (object(s.tail), "two"),
    ] {
        assert_eq!(read(target), expected);
    }
    let document = session.document(id).unwrap();
    let back = document.undo(next.version()).unwrap();
    assert_eq!(back.content_id(), base.content_id());
    assert!(!document.can_undo(back.version()).unwrap());
}

fn rect(x: i64, y: i64, width: u64, height: u64) -> Rect {
    let px = EMU_PER_LOGICAL_PX;
    Rect::from_emu(x * px, y * px, width * px as u64, height * px as u64).unwrap()
}

#[test]
fn a_cell_is_described_once_with_its_own_paragraphs_and_tables_below_it() {
    let (mut model, s) = sample();
    let level = NonZeroU32::new(3).unwrap();
    let format = ParagraphFormat {
        heading_level: Some(level),
        ..ParagraphFormat::default()
    };
    model.set_paragraph_format(s.a, format).unwrap();
    let (session, id) = open(model);
    let mut view = session.attach_view(id, LAYOUT).unwrap();
    let version = snapshot(&session, id).version();
    let caret = Position::Utf8(1);
    session
        .select_text(&mut view, version, object(s.b), caret, SelectMode::Replace)
        .unwrap();
    view.set_focused(true);
    let viewport = Viewport::new(200, 200, 1., 1.).unwrap();
    let frame = session.frame(&mut view, viewport, &[]).unwrap();
    let whole = EditTarget::Cell(at(s.table, 0, 0));
    // The cell and its paragraph continue on a second page.
    let layout = [
        (whole, rect(0, 10, 50, 20)),
        (object(s.a), rect(1, 11, 30, 8)),
        (whole, rect(0, 100, 50, 30)),
        (object(s.a), rect(1, 101, 20, 8)),
    ];
    let tree = session.semantics(&view, &frame, &layout).unwrap();
    let root = SemanticId::Document(id);
    let target = SemanticId::Target;
    let cell = |table, row, column| target(EditTarget::Cell(at(table, row, column)));
    let item = |id| target(object(id));
    let outline: Vec<_> = tree
        .nodes
        .iter()
        .map(|node| (node.id, node.parent))
        .collect();
    assert_eq!(
        outline,
        [
            (root, None),
            (item(s.head), Some(root)),
            (item(s.table), Some(root)),
            (cell(s.table, 0, 0), Some(item(s.table))),
            (item(s.a), Some(cell(s.table, 0, 0))),
            (cell(s.table, 0, 1), Some(item(s.table))),
            (item(s.inner), Some(cell(s.table, 0, 1))),
            (cell(s.inner, 0, 0), Some(item(s.inner))),
            (item(s.nested), Some(cell(s.inner, 0, 0))),
            (item(s.b), Some(cell(s.table, 0, 1))),
            (cell(s.table, 1, 0), Some(item(s.table))),
            (item(s.c), Some(cell(s.table, 1, 0))),
            (cell(s.table, 1, 1), Some(item(s.table))),
            (item(s.raw), Some(cell(s.table, 1, 1))),
            (cell(s.raw, 0, 0), Some(item(s.raw))),
            (cell(s.raw, 0, 1), Some(item(s.raw))),
            (item(s.d), Some(cell(s.table, 1, 1))),
            (item(s.tail), Some(root)),
        ]
    );
    let node = |id| tree.nodes.iter().find(|node| node.id == id).unwrap();
    let holder = node(cell(s.table, 0, 0));
    assert_eq!(
        holder.role,
        Role::Cell {
            rows: 1,
            columns: 1
        }
    );
    assert!(holder.text.is_none() && holder.name.is_empty());
    assert_eq!(holder.actions, [Focus]);
    assert_eq!(holder.bounds.len(), 2);
    let title = node(item(s.a));
    assert_eq!(title.role, Role::Heading(level));
    assert_eq!(title.name, "a one");
    assert_eq!(title.bounds.len(), 2);
    assert_eq!(title.actions, [Focus, SelectText, ReplaceText]);
    let range = title.text.unwrap();
    assert_eq!((range.target, range.bytes()), (object(s.a), 0..5));
    let simple = node(cell(s.raw, 0, 0));
    assert_eq!(simple.name, "raw one");
    assert!(node(item(s.b)).focused && !holder.focused);
    assert_eq!(tree.selection.len(), 1);
    assert_eq!(tree.selection[0].target, object(s.b));
}

#[test]
fn the_data_of_a_chart_in_a_cell_is_neither_found_nor_described() {
    let (mut model, s) = sample();
    let data = model
        .insert(Object::Table(plain(2, 1, &["one", "1"])))
        .unwrap();
    let values = CellRange {
        table: data,
        first_row: 1,
        first_column: 0,
        row_count: 1,
        column_count: 1,
    };
    let series = Series::new("N".into(), ChartKind::Line, values);
    let chart = Object::Chart(Chart::new("T".into(), vec![series]));
    let chart = model.insert_in_cell(at(s.table, 0, 0), 1, chart).unwrap();
    model.own_chart_data(chart, data).unwrap();
    let (session, id) = open(model);
    let version = snapshot(&session, id).version();
    let hits = session
        .find_text(
            version,
            &search(Direction::Forward),
            FindScope::Document,
            || false,
        )
        .unwrap();
    assert_eq!(hits.len(), 6);
    assert!(hits.iter().all(|hit| hit.target.object() != data));
    let mut view = session.attach_view(id, LAYOUT).unwrap();
    let viewport = Viewport::new(200, 200, 1., 1.).unwrap();
    let frame = session.frame(&mut view, viewport, &[]).unwrap();
    let tree = session.semantics(&view, &frame, &[]).unwrap();
    let position = |id| {
        let id = SemanticId::Target(object(id));
        tree.nodes.iter().position(|node| node.id == id)
    };
    assert!(position(chart) > position(s.a) && position(data).is_none());
    assert_eq!(
        session.focus_target(&mut view, frame.key(), object(data)),
        Err(RenderError::InvalidSelection)
    );
}

fn bold(model: &mut Model) -> StyleId {
    let format = Format {
        bold: Some(true),
        ..Format::default()
    };
    model
        .insert_style(Style {
            parent: None,
            format,
        })
        .unwrap()
}

fn style_of(snapshot: &Snapshot, id: ObjectId) -> Option<StyleId> {
    snapshot.model().object_style(id).unwrap()
}

#[test]
fn a_style_for_a_whole_cell_reaches_all_its_text_and_undoes_once() {
    let (mut model, s) = sample();
    let style = bold(&mut model);
    let (session, id) = open(model);
    let base = snapshot(&session, id);
    let cell = |row, column| EditTarget::Cell(at(s.table, row, column));
    let next = session
        .apply_style(base.version(), Some(style), &[cell(0, 1), cell(1, 1)])
        .unwrap();
    for id in [s.nested, s.b, s.d] {
        assert_eq!(style_of(&next, id), Some(style));
    }
    for id in [s.head, s.a, s.c, s.tail] {
        assert_eq!(style_of(&next, id), None);
    }
    let Object::Table(raw) = next.model().object(s.raw).unwrap() else {
        panic!("not a table");
    };
    for column in 0..2 {
        assert_eq!(raw.cell(0, column).unwrap().style, Some(style));
    }
    let format = |targets: &[EditTarget]| {
        let found = session.selection_format(next.version(), targets);
        found.unwrap().bold
    };
    assert_eq!(format(&[cell(0, 1)]), Mixed::Uniform(Some(true)));
    assert_eq!(format(&[cell(1, 1)]), Mixed::Uniform(Some(true)));
    assert_eq!(format(&[cell(0, 0)]), Mixed::Uniform(None));
    assert_eq!(format(&[cell(0, 0), cell(0, 1)]), Mixed::Mixed);
    let document = session.document(id).unwrap();
    let back = document.undo(next.version()).unwrap();
    assert_eq!(back.content_id(), base.content_id());

    let painted = session
        .apply_style(back.version(), Some(style), &[object(s.nested)])
        .and_then(|next| session.paint_format(next.version(), cell(0, 1), &[cell(0, 0)]))
        .unwrap();
    assert_eq!(style_of(&painted, s.a), Some(style));
    assert_eq!(style_of(&painted, s.b), None);
}

#[test]
fn a_cell_and_a_paragraph_in_it_are_styled_once_but_a_repeated_cell_is_refused() {
    let (mut model, s) = sample();
    let style = bold(&mut model);
    model.replace(s.c, picture()).unwrap();
    let (session, id) = open(model);
    let base = snapshot(&session, id);
    let cell = at(s.table, 0, 1);
    let whole = EditTarget::Cell(cell);
    let apply = |targets: &[EditTarget]| session.apply_style(base.version(), Some(style), targets);
    assert_eq!(
        apply(&[whole, whole]).err(),
        Some(ModelError::DuplicateCell(cell))
    );
    let pictured = EditTarget::Cell(at(s.table, 1, 0));
    assert_eq!(apply(&[pictured]).err(), Some(ModelError::InvalidLocation));
    assert_eq!(
        session.selection_format(base.version(), &[pictured]),
        Ok(SelectionFormat::from(Format::default()))
    );
    assert_eq!(snapshot(&session, id).version(), base.version());
    let next = apply(&[whole, object(s.b), pictured]).unwrap();
    assert_eq!(style_of(&next, s.b), Some(style));
    assert_eq!(style_of(&next, s.nested), Some(style));
}

#[test]
fn extending_over_blocks_stays_in_one_cell() {
    let (model, s) = sample();
    let (session, id) = open(model);
    let version = snapshot(&session, id).version();
    let mut view = session.attach_view(id, LAYOUT).unwrap();
    session
        .select_target(&mut view, version, object(s.b), SelectMode::Replace)
        .unwrap();
    session
        .select_target(&mut view, version, object(s.inner), SelectMode::Extend)
        .unwrap();
    let both = [object(s.b), object(s.inner)];
    assert_eq!(view.selected_targets(), both);
    for other in [s.a, s.nested, s.head] {
        let refused = session.select_target(&mut view, version, object(other), SelectMode::Extend);
        assert_eq!(refused, Err(ModelError::InvalidLocation));
        assert_eq!(view.selected_targets(), both);
    }
}

#[test]
fn tracked_changes_in_cells_are_listed_in_reading_order() {
    let (mut model, s) = sample();
    for id in [s.tail, s.nested, s.head] {
        let revision = Revision {
            id: RevisionId::new().unwrap(),
            bytes: 0..1,
            end: false,
            removed: Vec::new(),
            author: "A".into(),
            created_unix_ms: None,
            kind: RevisionKind::Insertion,
        };
        model.record_revisions(id, vec![revision]).unwrap();
    }
    let (session, id) = open(model);
    let items = session
        .review_items(snapshot(&session, id).version())
        .unwrap();
    let found: Vec<_> = items
        .value
        .iter()
        .map(|item| match item {
            ReviewItem::Revision { object, .. } => *object,
            ReviewItem::Comment { .. } => panic!("no comment was added"),
        })
        .collect();
    assert_eq!(found, [s.head, s.nested, s.tail]);
}

struct Host {
    session: Session<'static>,
    id: DocumentId,
    desk: Desk,
    clipboard: Clipboard,
}

impl Host {
    fn new(model: Model) -> Self {
        let (session, id) = open(model);
        Self {
            session,
            id,
            desk: Desk::default(),
            clipboard: Clipboard::default(),
        }
    }

    fn basis(&self) -> Basis {
        Basis::revision(snapshot(&self.session, self.id).version().revision)
    }

    fn ask(&mut self, query: Query) -> Result<Answer, Refused> {
        let question = Question {
            basis: self.basis(),
            query,
        };
        self.desk
            .ask(&self.session, self.id, &self.clipboard, &question, &|| {
                false
            })
    }

    fn objects(&mut self, query: Query) -> Vec<ObjectInfo> {
        match self.ask(query).unwrap() {
            Answer::Objects(objects) => objects,
            other => panic!("{other:?}"),
        }
    }

    fn run(&mut self, command: Command) -> Result<Update, Refused> {
        let request = Request {
            basis: self.basis(),
            view: None,
            command,
        };
        self.desk.apply(
            &self.session,
            self.id,
            &mut self.clipboard,
            &request,
            &|| false,
        )
    }

    fn edit(&mut self, operation: Operation) -> Result<Update, Refused> {
        self.run(Command::Transaction(vec![operation]))
    }

    fn texts(&self, cell: CellAddress) -> Vec<String> {
        let now = snapshot(&self.session, self.id);
        let story = now.model().story(cell).unwrap().iter();
        story
            .map(|&id| match now.model().object(id).unwrap() {
                Object::Paragraph(text) => text.clone(),
                _ => "#".into(),
            })
            .collect()
    }
}

#[test]
fn a_host_reaches_every_block_by_its_id_and_learns_its_cell() {
    let (model, s) = sample();
    let mut host = Host::new(model);
    let body = host.objects(Query::Objects { first: 0, count: 9 });
    let ids: Vec<_> = body.iter().map(|info| info.id).collect();
    assert_eq!(ids, [s.head, s.table, s.tail]);
    assert!(body.iter().all(|info| info.cell.is_none()));
    let Answer::Info(info) = host.ask(Query::Info).unwrap() else {
        panic!("no information");
    };
    assert_eq!(info.objects, 3);

    let cell = at(s.table, 0, 1);
    let blocks = host.objects(Query::Blocks(cell));
    let ids: Vec<_> = blocks.iter().map(|info| info.id).collect();
    assert_eq!(ids, [s.inner, s.b]);
    assert!(blocks.iter().all(|info| info.cell == Some(cell)));
    let found = host.objects(Query::Object(s.nested));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].cell, Some(at(s.inner, 0, 0)));
    assert_eq!(found[0].kind, ObjectKind::Paragraph { bytes: 6 });
    assert!(host.objects(Query::Blocks(at(s.raw, 0, 0))).is_empty());
    assert_eq!(
        host.ask(Query::Text(object(s.b))).unwrap(),
        Answer::Text("b".into())
    );
    let refused = host.ask(Query::Text(EditTarget::Cell(cell))).unwrap_err();
    assert_eq!(refused.cause, Cause::Model(ModelError::InvalidCell(cell)));
    let refused = host.ask(Query::Blocks(at(s.table, 9, 0))).unwrap_err();
    assert_eq!(
        refused.cause,
        Cause::Model(ModelError::InvalidCell(at(s.table, 9, 0)))
    );

    let area = CellRange {
        table: s.table,
        first_row: 0,
        first_column: 1,
        row_count: 2,
        column_count: 1,
    };
    let Answer::Region(region) = host.ask(Query::Region(area)).unwrap() else {
        panic!("no region");
    };
    let blocks: Vec<_> = region.cells.iter().map(|cell| &cell.blocks[..]).collect();
    assert_eq!(blocks, [[s.inner, s.b], [s.raw, s.d]]);
}

#[test]
fn objects_go_before_a_block_into_its_cell_and_the_last_block_stays() {
    let (model, s) = sample();
    let mut host = Host::new(model);
    let base = snapshot(&host.session, host.id);
    let cell = at(s.table, 0, 1);
    host.edit(Operation::InsertParagraph {
        before: Some(s.b),
        text: "new".into(),
    })
    .unwrap();
    assert_eq!(host.texts(cell), ["#", "new", "b"]);
    host.edit(Operation::InsertTable {
        before: Some(s.a),
        rows: 1,
        columns: 1,
    })
    .unwrap();
    assert_eq!(host.texts(at(s.table, 0, 0)), ["#", "a one"]);
    let now = snapshot(&host.session, host.id);
    assert_eq!(now.model().order(), base.model().order());
    host.edit(Operation::InsertParagraph {
        before: Some(s.tail),
        text: "body".into(),
    })
    .unwrap();
    let now = snapshot(&host.session, host.id);
    assert_eq!(now.model().place(s.tail), Ok(Place::Body(3)));

    let refused = host.edit(Operation::RemoveObject(s.c)).unwrap_err();
    let content = ModelError::CellContent(at(s.table, 1, 0));
    assert_eq!(refused.cause, Cause::Model(content));
    assert_eq!(refused.step, Some(0));
    assert_eq!(refused.site, Some(Site::Object(s.c)));
    assert_eq!(snapshot(&host.session, host.id).version(), now.version());
    for _ in 0..3 {
        host.run(Command::Undo).unwrap();
    }
    let back = snapshot(&host.session, host.id);
    assert_eq!(back.content_id(), base.content_id());
}

/// Measured in Word 16.0.20625.
#[test]
fn a_new_table_fills_its_column_and_takes_the_look_of_the_paragraph_where_it_goes_in() {
    let (mut model, s) = sample();
    let style = model.insert_style(Style::default()).unwrap();
    model.set_style(s.tail, Some(style)).unwrap();
    let format = ParagraphFormat {
        alignment: Some(Alignment::Center),
        ..ParagraphFormat::default()
    };
    model.set_paragraph_format(s.tail, format).unwrap();
    let bold = Format {
        bold: Some(true),
        ..Format::default()
    };
    let run = TextFormat {
        bytes: 0..1,
        format: bold.clone(),
    };
    model.record_text_formats(s.tail, &[run]).unwrap();
    let given = ParagraphProperties {
        mark: Format {
            italic: Some(true),
            ..Format::default()
        },
        flow: ParagraphFlow {
            start: Some(300),
            end: Some(200),
            keep_next: Some(true),
            shading: Some(Shading::default()),
            ..ParagraphFlow::default()
        },
        section: Some(Box::new(Section {
            page: Page {
                width: 11907,
                left: 1580,
                right: 1480,
                ..Page::default()
            },
            ..Section::default()
        })),
        ..ParagraphProperties::default()
    };
    model.set_paragraph_properties(s.tail, given).unwrap();
    let mut host = Host::new(model);
    host.edit(Operation::InsertTable {
        before: Some(s.tail),
        rows: 2,
        columns: 4,
    })
    .unwrap();
    let now = snapshot(&host.session, host.id);
    let model = now.model();
    let Ok(Place::Body(index)) = model.place(s.tail) else {
        panic!("{:?}", model.place(s.tail));
    };
    let id = model.order()[index - 1];
    let Ok(Object::Table(table)) = model.object(id) else {
        panic!("no table");
    };
    let layout = table.document_layout().unwrap();
    assert!(layout.fixed);
    assert_eq!(layout.widths, [2211, 2212, 2212, 2212]);
    for (row, column) in (0..2).flat_map(|row| (0..4).map(move |column| (row, column))) {
        let &[block] = model.story(at(id, row, column)).unwrap() else {
            panic!("{row} {column}");
        };
        assert_eq!(model.object(block), Ok(&text("")));
        assert_eq!(model.object_style(block), Ok(Some(style)));
        assert_eq!(model.paragraph_format(block), Ok(format));
        let found = model.paragraph_properties(block).unwrap();
        let expected = ParagraphProperties {
            mark: bold.clone(),
            flow: ParagraphFlow {
                start: Some(0),
                end: Some(200),
                keep_next: Some(true),
                ..ParagraphFlow::default()
            },
            ..ParagraphProperties::default()
        };
        assert_eq!(found, &expected);
    }
}

#[test]
fn merging_cells_joins_their_blocks_and_splitting_leaves_an_empty_paragraph() {
    let (model, s) = sample();
    let mut host = Host::new(model);
    let base = snapshot(&host.session, host.id);
    let column = CellRange {
        table: s.table,
        first_row: 0,
        first_column: 0,
        row_count: 2,
        column_count: 1,
    };
    let first = at(s.table, 0, 0);
    host.edit(Operation::MergeCells(column)).unwrap();
    assert_eq!(host.texts(first), ["a one", "c one"]);
    let covered = at(s.table, 1, 0);
    let refused = host.edit(Operation::SplitCells(covered)).unwrap_err();
    assert_eq!(
        refused.cause,
        Cause::Model(ModelError::InvalidCell(covered))
    );
    host.edit(Operation::SplitCells(first)).unwrap();
    assert_eq!(host.texts(first), ["a one", "c one"]);
    assert_eq!(host.texts(covered), [""]);
    let outside = CellRange {
        row_count: 3,
        ..column
    };
    let refused = host.edit(Operation::MergeCells(outside)).unwrap_err();
    assert_eq!(
        refused.cause,
        Cause::Model(ModelError::InvalidRange(outside))
    );
    host.run(Command::Undo).unwrap();
    host.run(Command::Undo).unwrap();
    let back = snapshot(&host.session, host.id);
    assert_eq!(back.content_id(), base.content_id());
}

#[test]
fn a_batch_styles_the_blocks_of_a_cell_together_with_its_other_edits() {
    let (mut model, s) = sample();
    let style = bold(&mut model);
    let mut host = Host::new(model);
    let edits = vec![
        Edit::Style {
            target: EditTarget::Cell(at(s.table, 0, 1)),
            style: Some(style),
        },
        Edit::Text {
            target: object(s.b),
            bytes: 0..1,
            value: "B".into(),
        },
    ];
    host.run(Command::Batch(edits)).unwrap();
    let now = snapshot(&host.session, host.id);
    assert_eq!(object(s.b).text(now.model()), Ok("B"));
    for id in [s.nested, s.b] {
        assert_eq!(style_of(&now, id), Some(style));
    }
    assert_eq!(style_of(&now, s.a), None);
}

fn laid_out(snapshot: &Snapshot) -> Pagination {
    const LATN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    let mut fonts = Fonts::default();
    fonts.add_embedded(LATN.into()).unwrap();
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    let mut pages = Pagination::default();
    pages.finish(snapshot, &mut fonts, &options).unwrap();
    pages
}

#[test]
fn the_bounds_of_a_page_name_paragraphs_in_cells_but_no_picture_and_no_repeated_header() {
    let mut model = Model::default();
    let table = model.insert(Object::Table(plain(1, 1, &["A"]))).unwrap();
    model.adopt_cells(table).unwrap();
    let cell = at(table, 0, 0);
    let first = model.story(cell).unwrap()[0];
    model.insert_in_cell(cell, 1, picture()).unwrap();
    let (session, id) = open(model);
    let now = snapshot(&session, id);
    let pages = laid_out(&now);
    let page = session.page_bounds(now.version(), &pages, 1).unwrap().value;
    let content = page.content.unwrap();
    assert_eq!((content.start, content.end), ((first, 0), (first, 1)));

    let mut model = Model::default();
    let mut long = plain(200, 1, &["A"; 200]);
    let layout = TableLayout {
        header_rows: 1,
        ..TableLayout::default()
    };
    long.set_document_layout(layout).unwrap();
    let table = model.insert(Object::Table(long)).unwrap();
    model.adopt_cells(table).unwrap();
    let (session, id) = open(model);
    let now = snapshot(&session, id);
    let pages = laid_out(&now);
    let rows = |physical| {
        let page = session
            .page_bounds(now.version(), &pages, physical)
            .unwrap();
        let content = page.value.content.unwrap();
        let row = |block| now.model().cell_of(block).unwrap().row;
        (row(content.start.0), row(content.end.0))
    };
    let (top, next) = (rows(1), rows(2));
    assert_eq!(top.0, 0);
    assert_eq!(next.0, top.1 + 1);
}
