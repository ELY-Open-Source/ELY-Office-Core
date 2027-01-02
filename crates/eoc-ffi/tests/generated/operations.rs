//! Every operation by its name, in a document of this process and in one of a worker.
#[path = "storable.rs"]
mod storable;

use std::collections::{BTreeMap, BTreeSet};

use eoc::desk::form::NAMES;
use eoc::model::{ModelError, Object as ModelObject, SlideRect, Table};
use eoc::{
    Conformance::Transitional,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
};

use super::*;

/// Two by two pixels, red above blue.
const PICTURE: [u8; 74] = [
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0,
    0, 0, 253, 212, 154, 115, 0, 0, 0, 17, 73, 68, 65, 84, 120, 218, 99, 56, 160, 160, 0, 68, 12,
    96, 242, 0, 0, 28, 14, 4, 1, 98, 124, 128, 90, 0, 0, 0, 0, 73, 69, 78, 68, 174, 66, 96, 130,
];
const INCH: i64 = 914_400;

/// A field before each side puts in its own numbers.
#[derive(Clone, Debug)]
enum Part {
    Nothing,
    Yes(bool),
    Int(i64),
    Real(f64),
    Word(&'static str),
    Data(&'static [u8]),
    List(Vec<Part>),
    Record(Vec<Field>),
    /// An object by its place in the document.
    Object(usize),
    Slide(usize),
    /// What an earlier step made.
    Made(&'static str),
}
use Part::{Data, Int, List, Made, Nothing, Object, Real, Record, Slide, Word, Yes};

type Field = (&'static str, Part);

#[derive(Clone, Debug)]
struct Step {
    name: &'static str,
    fields: Vec<Field>,
    /// Names the first of these items after the step.
    makes: Option<(&'static str, u32)>,
}

fn step(name: &'static str, fields: Vec<Field>) -> Step {
    Step {
        name,
        fields,
        makes: None,
    }
}

impl Step {
    fn makes(mut self, label: &'static str, kind: u32) -> Self {
        self.makes = Some((label, kind));
        self
    }
}

/// The numbers of one side.
#[derive(Default)]
struct Names {
    objects: Vec<u64>,
    slides: Vec<u64>,
    made: BTreeMap<&'static str, u64>,
}

/// Keeps the fields of lists and records where the pointers to them point.
#[derive(Default)]
struct Shelf(Vec<Vec<eoc_field>>);

impl Shelf {
    fn put(&mut self, fields: Vec<eoc_field>) -> (*const c_void, u64) {
        let place = (fields.as_ptr().cast(), fields.len() as u64);
        self.0.push(fields);
        place
    }

    fn field(&mut self, name: &'static str, part: &Part, names: &Names) -> eoc_field {
        let number = |id: Option<&u64>| id.map_or(i64::MAX, |id| *id as i64);
        let integer = match part {
            Yes(yes) => i64::from(*yes),
            Int(number) => *number,
            Object(index) => number(names.objects.get(*index)),
            Slide(index) => number(names.slides.get(*index)),
            Made(label) => number(names.made.get(label)),
            _ => 0,
        };
        let (kind, (data, length)) = match part {
            Nothing => (EOC_FIELD_NOTHING, (null(), 0)),
            Yes(_) => (EOC_FIELD_BOOLEAN, (null(), 0)),
            Int(_) | Object(_) | Slide(_) | Made(_) => (EOC_FIELD_INTEGER, (null(), 0)),
            Real(_) => (EOC_FIELD_NUMBER, (null(), 0)),
            Word(text) => (EOC_FIELD_TEXT, (text.as_ptr().cast(), text.len() as u64)),
            Data(bytes) => (EOC_FIELD_BYTES, (bytes.as_ptr().cast(), bytes.len() as u64)),
            List(items) => {
                let items = items.iter().map(|item| self.field("", item, names));
                let items = items.collect();
                (EOC_FIELD_LIST, self.put(items))
            }
            Record(fields) => (EOC_FIELD_RECORD, self.record(fields, names)),
        };
        eoc_field {
            name: name.as_ptr().cast(),
            name_length: name.len() as u64,
            kind,
            reserved: 0,
            integer,
            number: if let Real(number) = part { *number } else { 0. },
            data,
            length,
        }
    }

    fn record(&mut self, fields: &[Field], names: &Names) -> (*const c_void, u64) {
        let fields = fields
            .iter()
            .map(|(name, part)| self.field(name, part, names));
        let fields = fields.collect();
        self.put(fields)
    }

    fn operation(&mut self, step: &Step, names: &Names) -> eoc_operation {
        let mut operation: eoc_operation = sized();
        operation.name = step.name.as_ptr().cast();
        operation.name_length = step.name.len() as u64;
        let (fields, count) = self.record(&step.fields, names);
        (operation.fields, operation.count) = (fields.cast(), count);
        operation
    }
}

fn failure() -> (String, u32) {
    let mut error: eoc_error = sized();
    // SAFETY: The structure is writable.
    must(unsafe { eoc_last_error(&mut error) });
    (message(), error.edit_index)
}

/// Asks first how many there are, as a caller without a guess does.
fn listed(ask: impl Fn(*mut u64, u64, *mut u64) -> eoc_status) -> Vec<u64> {
    let mut count = u64::MAX;
    must(ask(null_mut(), 0, &mut count));
    let mut ids = vec![0; count as usize + 1];
    must(ask(ids.as_mut_ptr(), count + 1, &mut count));
    assert_eq!(ids.pop(), Some(0));
    assert_eq!(ids.len() as u64, count);
    if count > 1 {
        let mut first = [0; 2];
        must(ask(first.as_mut_ptr(), 1, &mut count));
        assert_eq!(first, [ids[0], 0]);
    }
    ids
}

struct Pair<'a> {
    desk: &'a Desk,
    paper: Paper,
    document: u64,
    here: Names,
    there: Names,
    /// Steps that did not do what they should, all told at the end.
    problems: Vec<String>,
}

impl<'a> Pair<'a> {
    fn new(host: &Host, desk: &'a Desk, bytes: &[u8]) -> Self {
        let paper = host.open(bytes).unwrap();
        Self::of(desk, paper, desk.open_bytes(bytes, &[]).unwrap())
    }

    /// New documents that were never stored.
    fn created(host: &Host, desk: &'a Desk, format: FileFormat) -> Self {
        let number = match format {
            FileFormat::Docx(_) => EOC_FORMAT_DOCX,
            FileFormat::Xlsx(_) => EOC_FORMAT_XLSX,
            FileFormat::Pptx(_) => EOC_FORMAT_PPTX,
            FileFormat::Odt(_) => EOC_FORMAT_ODT,
            FileFormat::Ods(_) => EOC_FORMAT_ODS,
            FileFormat::Odp(_) => EOC_FORMAT_ODP,
        };
        let (mut here, mut there) = (0, 0);
        // SAFETY: The handle and the number are writable.
        unsafe {
            let variant = match format {
                FileFormat::Odt(version) | FileFormat::Ods(version) | FileFormat::Odp(version) => {
                    match version {
                        V1_2 => EOC_VARIANT_ODF_1_2,
                        V1_3 => EOC_VARIANT_ODF_1_3,
                        V1_4 => EOC_VARIANT_DEFAULT,
                        V1_4Extended => EOC_VARIANT_ODF_1_4_EXTENDED,
                    }
                }
                _ => EOC_VARIANT_DEFAULT,
            };
            must(eoc_document_create(host.0, number, variant, &mut here));
            must(eoc_worker_create(desk.0, number, variant, &mut there));
        }
        Self::of(desk, Paper(here), there)
    }

    fn of(desk: &'a Desk, paper: Paper, document: u64) -> Self {
        let mut pair = Self {
            desk,
            paper,
            document,
            here: Names::default(),
            there: Names::default(),
            problems: Vec::new(),
        };
        pair.look();
        pair
    }

    fn items(&self, kind: u32) -> [Vec<u64>; 2] {
        let now = self.paper.revision();
        let other = self.desk.info(self.document).revision;
        // SAFETY: The list has room for the numbers it declares, and the other values are valid.
        unsafe {
            [
                listed(|ids, room, count| {
                    eoc_document_items(self.paper.0, &now, kind, ids, room, count)
                }),
                listed(|ids, room, count| {
                    let (desk, document) = (self.desk.0, self.document);
                    eoc_worker_items(desk, document, &other, kind, ids, room, count)
                }),
            ]
        }
    }

    /// Reads what both sides hold, which must be the same but for the numbers.
    fn look(&mut self) {
        let (here, there) = (self.paper.objects(), self.desk.objects(self.document));
        assert_eq!(texts(&here), texts(&there));
        self.here.objects = here.iter().map(|(id, _)| *id).collect();
        self.there.objects = there.iter().map(|(id, _)| *id).collect();
        [self.here.slides, self.there.slides] = self.items(EOC_ITEMS_SLIDES);
        assert_eq!(self.here.slides.len(), self.there.slides.len());
        for kind in EOC_ITEMS_COMMENTS..=EOC_ITEMS_CHANGED_COMMENTS {
            let [here, there] = self.items(kind);
            assert_eq!(here.len(), there.len(), "items {kind}");
        }
    }

    /// Runs the steps as one on both sides. Returns the failure, which is the same on both.
    fn apply(&self, steps: &[Step]) -> Result<(), (String, u32)> {
        let (now, other) = (
            self.paper.revision(),
            self.desk.info(self.document).revision,
        );
        let (mut after, mut later) = (now, other);
        let mut run = |names: &Names, worker: bool| {
            let mut shelf = Shelf::default();
            let list: Vec<_> = steps.iter().map(|s| shelf.operation(s, names)).collect();
            let (pointer, count) = (list.as_ptr(), list.len() as u64);
            // SAFETY: The shelf keeps the fields, and the constants their text and bytes.
            let status = unsafe {
                if worker {
                    let (desk, document) = (self.desk.0, self.document);
                    eoc_worker_apply(desk, document, &other, pointer, count, &mut later)
                } else {
                    eoc_document_apply(self.paper.0, &now, pointer, count, &mut after)
                }
            };
            if done(status) { Ok(()) } else { Err(failure()) }
        };
        let (here, there) = (run(&self.here, false), run(&self.there, true));
        match (&here, &there) {
            (Ok(()), Ok(())) => {
                assert_eq!(after.revision, now.revision + 1);
                assert_eq!(after.revision, later.revision);
            }
            (Err((key, index)), Err((other, twin))) => {
                assert_eq!(index, twin, "{key} {other} {steps:?}");
                // A worker tells less exactly why its document refused an operation.
                if key.starts_with("operation.") || other.starts_with("operation.") {
                    assert_eq!(key, other);
                }
            }
            _ => panic!("{here:?} {there:?} {steps:?}"),
        }
        here
    }

    /// Runs one step and compares what both sides store. Returns why it was refused.
    fn attempt(&mut self, step: &Step) -> Result<Option<Vec<u8>>, (String, u32)> {
        self.apply(std::slice::from_ref(step))?;
        if let Some((label, kind)) = step.makes {
            let [here, there] = self.items(kind);
            self.here.made.insert(label, here[0]);
            self.there.made.insert(label, there[0]);
        }
        self.look();
        match self.stored() {
            [Ok(here), Ok(there)] if here == there => return Ok(Some(here)),
            [Err(here), Err(there)] => eprintln!("{} is not stored: {here} {there}", step.name),
            files => {
                let told = files.map(|file| file.map(|bytes| bytes.len()));
                self.problems
                    .push(format!("{} is stored differently: {told:?}", step.name));
            }
        }
        Ok(None)
    }

    /// A step that has to change the file.
    fn step(&mut self, step: &Step) {
        let [before, _] = self.stored();
        match self.attempt(step) {
            Ok(Some(after)) if before.as_ref() != Ok(&after) => {}
            Ok(Some(_)) => self
                .problems
                .push(format!("{} leaves the file as it was", step.name)),
            Ok(None) => self.problems.push(format!("{} is not stored", step.name)),
            Err(failure) => self.problems.push(format!("{failure:?} {step:?}")),
        }
    }

    fn undo(&self) {
        self.paper.undo();
        self.desk.run(self.document, EOC_WORKER_UNDO, "");
    }

    /// The file of this process and that of the worker, or why there is none.
    fn stored(&self) -> [Result<Vec<u8>, String>; 2] {
        let now = self.desk.info(self.document).revision;
        let (mut snapshot, mut here, mut there) = (0, 0, 0);
        let end = |status, buffer| {
            if done(status) {
                Ok(taken(buffer))
            } else {
                Err(message())
            }
        };
        // SAFETY: The revision is readable and the handles are writable.
        unsafe {
            must(eoc_document_snapshot(self.paper.0, &mut snapshot));
            let saved = eoc_document_save(self.paper.0, snapshot, EOC_SAVE_NEW_FILE, &mut here);
            let saved = end(saved, here);
            must(eoc_snapshot_release(snapshot));
            let encoded = eoc_worker_encode(self.desk.0, self.document, &now, &mut there);
            [saved, end(encoded, there)]
        }
    }
}

fn record(fields: &[Field]) -> Part {
    Record(fields.to_vec())
}

fn text_of(object: Part, start: i64, end: i64) -> Field {
    let bytes = List(vec![Int(start), Int(end)]);
    ("target", record(&[("object", object), ("bytes", bytes)]))
}

fn frame(left: i64, top: i64, width: i64, height: i64) -> Field {
    let emu = |eighths: i64| Int(eighths * INCH / 8);
    (
        "frame",
        record(&[
            ("left_emu", emu(left)),
            ("top_emu", emu(top)),
            ("width_emu", emu(width)),
            ("height_emu", emu(height)),
        ]),
    )
}

fn point(x: i64, y: i64) -> Part {
    List(vec![Int(x * INCH), Int(y * INCH)])
}

fn size(name: &'static str, width: i64, height: i64) -> Field {
    let fields = [
        ("width_emu", Int(width * INCH)),
        ("height_emu", Int(height * INCH)),
    ];
    (name, record(&fields))
}

/// The fields that name who wrote a comment.
fn written(text: &'static str) -> [Field; 3] {
    [
        ("author", Word("A")),
        ("created_unix_ms", Int(1_790_000_000_000)),
        ("text", Word(text)),
    ]
}

fn with(mut fields: Vec<Field>, more: &[Field]) -> Vec<Field> {
    fields.extend_from_slice(more);
    fields
}

fn document_steps() -> Vec<Step> {
    let comment = || ("comment", Made("comment"));
    vec![
        step("insert_paragraph", vec![("text", Word("second"))]),
        step(
            "insert_paragraph",
            vec![("before", Object(0)), ("text", Word("first"))],
        ),
        step(
            "insert_paragraph_after",
            vec![("after", Object(0)), ("text", Word("between"))],
        ),
        step(
            "replace_text",
            vec![text_of(Object(0), 0, 2), ("to", Word("文é"))],
        ),
        step(
            "format_text",
            vec![
                text_of(Object(0), 0, 3),
                (
                    "format",
                    record(&[
                        ("bold", Yes(true)),
                        ("italic", Yes(false)),
                        ("size_pt", Real(11.5)),
                        ("color", Word("1F4E79")),
                        ("font", Word("Arial")),
                        ("underline", Word("double")),
                        ("strike", Word("single")),
                    ]),
                ),
            ],
        ),
        step(
            "set_paragraph_format",
            vec![
                ("object", Object(1)),
                (
                    "format",
                    record(&[("heading_level", Int(2)), ("alignment", Word("center"))]),
                ),
            ],
        ),
        step("insert_comment", {
            with(vec![text_of(Object(0), 0, 3)], &written("note"))
        })
        .makes("comment", EOC_ITEMS_CHANGED_COMMENTS),
        step("reply_to_comment", with(vec![comment()], &written("yes"))),
        step(
            "reply_to_comment",
            with(vec![comment(), ("parent", Int(0))], &written("no")),
        ),
        step("resolve_comment", vec![comment(), ("resolved", Yes(true))]),
        step("remove_comment", vec![comment()]),
        step("duplicate", vec![("object", Object(0))]),
        step("move_object", vec![("object", Object(0)), ("to", Int(2))]),
        step("remove_object", vec![("object", Object(2))]),
        step(
            "insert_table",
            vec![("before", Object(0)), ("rows", Int(2)), ("columns", Int(2))],
        )
        .makes("table", EOC_ITEMS_NEW_OBJECTS),
        step(
            "merge_cells",
            vec![
                ("object", Made("table")),
                ("range", List(vec![Int(0), Int(0), Int(1), Int(2)])),
            ],
        ),
        step(
            "split_cells",
            vec![("object", Made("table")), ("cell", Word("A1"))],
        ),
        step(
            "insert_drawing",
            vec![frame(8, 8, 8, 8), ("figure", picture(Nothing))],
        ),
    ]
}

/// A curved outline on a slide, which the formats refuse.
fn outline_steps() -> Vec<Step> {
    let outline = record(&[
        ("kind", Word("path")),
        ("even_odd", Yes(false)),
        (
            "segments",
            List(vec![
                record(&[("kind", Word("move")), ("to", point(0, 0))]),
                record(&[("kind", Word("line")), ("to", point(1, 0))]),
                record(&[
                    ("kind", Word("quadratic")),
                    ("control", point(1, 1)),
                    ("to", point(0, 1)),
                ]),
                Word("close"),
            ]),
        ),
    ]);
    vec![
        step("insert_slide", vec![("at", Int(1))]),
        step(
            "insert_drawing",
            vec![("slide", Slide(0)), frame(8, 8, 8, 8), ("figure", outline)],
        ),
    ]
}

/// A presentation with a table, which no operation puts on a slide.
fn deck() -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(FileFormat::Pptx(Transitional)).unwrap();
    let document = session.document(id).unwrap();
    let now = document.snapshot().unwrap().version();
    let bounds = SlideRect {
        left_emu: INCH,
        top_emu: INCH,
        width_emu: INCH as u64,
        height_emu: INCH as u64,
    };
    let filled = document
        .edit(now, |tx| {
            let slide = tx.insert_slide(0)?;
            let table = Table::new(2, 2).map_err(|_| ModelError::InvalidLocation)?;
            tx.insert_slide_structure(slide, bounds, ModelObject::Table(table))
                .map(drop)
        })
        .unwrap();
    session.encode(&filled, SaveTarget::NewFile).unwrap()
}

/// An OpenDocument text that has a table in its file, which can be protected.
fn guarded() -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(FileFormat::Odt(V1_4)).unwrap();
    let document = session.document(id).unwrap();
    let now = document.snapshot().unwrap().version();
    let filled = document
        .edit(now, |tx| {
            let table = Table::new(2, 2).map_err(|_| ModelError::InvalidLocation)?;
            tx.insert(ModelObject::Table(table)).map(drop)
        })
        .unwrap();
    session.encode(&filled, SaveTarget::NewFile).unwrap()
}

/// Styles without a name, which the formats refuse.
fn style_steps() -> Vec<Step> {
    let bold = || record(&[("bold", Yes(true))]);
    vec![
        step("insert_style", vec![("format", bold())]).makes("base", EOC_ITEMS_CHANGED_STYLES),
        step(
            "insert_style",
            vec![
                ("parent", Made("base")),
                ("format", record(&[("italic", Yes(true))])),
            ],
        )
        .makes("style", EOC_ITEMS_CHANGED_STYLES),
        step(
            "update_style",
            vec![
                ("style", Made("style")),
                ("parent", Nothing),
                ("format", record(&[("size_pt", Int(20))])),
            ],
        ),
        step(
            "set_style",
            vec![("object", Object(0)), ("style", Made("style"))],
        ),
        step("set_style", vec![("object", Object(0)), ("style", Nothing)]),
        step("remove_style", vec![("style", Made("style"))]),
    ]
}

fn picture(crop: Part) -> Part {
    record(&[
        ("kind", Word("picture")),
        ("data", Data(&PICTURE)),
        ("crop", crop),
        ("alt_text", Word("red above blue")),
    ])
}

fn table_steps() -> Vec<Step> {
    let sheet = || ("sheet", Object(0));
    let area = |range| record(&[("sheet", Object(0)), ("range", Word(range))]);
    let cell = |name| record(&[("sheet", Object(0)), ("cell", Word(name))]);
    let formula = record(&[("formula", Word("=A1+1"))]);
    let row = |cells: &[Part]| List(cells.to_vec());
    let thread = || ("comment", Made("thread"));
    vec![
        step("add_sheet", vec![("name", Word("Two"))]),
        step(
            "rename_sheet",
            vec![("sheet", Object(0)), ("name", Word("Data"))],
        ),
        step(
            "set_cell",
            vec![sheet(), ("cell", Word("C1")), ("value", formula)],
        ),
        step(
            "set_cell",
            vec![
                sheet(),
                ("cell", List(vec![Int(1), Int(2)])),
                ("value", Yes(true)),
            ],
        ),
        step(
            "set_range",
            vec![
                sheet(),
                ("range", Word("A1:B3")),
                (
                    "values",
                    List(vec![
                        row(&[Int(3), Word("c")]),
                        row(&[Real(1.5), Word("a")]),
                        row(&[Int(2), Nothing]),
                    ]),
                ),
            ],
        ),
        step(
            "set_number_format",
            vec![sheet(), ("range", Word("A1:A3")), ("code", Word("0.00"))],
        ),
        step(
            "sort_rows",
            vec![
                sheet(),
                ("range", Word("A1:B3")),
                (
                    "keys",
                    List(vec![record(&[
                        ("column", Int(0)),
                        ("descending", Yes(false)),
                    ])]),
                ),
            ],
        ),
        step(
            "fill_cells",
            vec![("source", area("A1:A2")), ("destination", area("A1:A6"))],
        ),
        step(
            "copy_range",
            vec![("source", area("A1:B2")), ("to", cell("E1"))],
        ),
        step(
            "move_range",
            vec![("source", area("E1:F2")), ("to", cell("E4"))],
        ),
        step(
            "insert_cut",
            vec![
                ("source", area("A1:B1")),
                ("before", cell("A4")),
                ("axis", Word("rows")),
            ],
        ),
        step("merge_cells", vec![sheet(), ("range", Word("H1:I2"))]),
        step("split_cells", vec![sheet(), ("cell", Word("H1"))]),
        step(
            "set_array_formula",
            vec![
                sheet(),
                ("range", Word("K1:K3")),
                ("formula", Word("=A1:A3*2")),
            ],
        ),
        step(
            "clear_array_formula",
            vec![sheet(), ("range", Word("K1:K3"))],
        ),
        step(
            "resize_sheet",
            vec![
                sheet(),
                ("axis", Word("columns")),
                ("at", Int(1)),
                ("count", Int(2)),
                ("change", Word("insert")),
            ],
        ),
        step(
            "define_name",
            vec![("name", Word("Total")), ("source", Word("=Data!$A$1"))],
        ),
        step("remove_defined_name", vec![("name", Word("Total"))]),
        step("insert_comment", {
            with(vec![("target", cell("A1"))], &written("note"))
        })
        .makes("note", EOC_ITEMS_CHANGED_COMMENTS),
        step(
            "edit_note",
            vec![("comment", Made("note")), ("text", Word("other"))],
        ),
        step(
            "show_note",
            vec![("comment", Made("note")), ("visible", Yes(true))],
        ),
        step("insert_thread", {
            with(vec![("target", cell("A2"))], &written("question"))
        })
        .makes("thread", EOC_ITEMS_CHANGED_COMMENTS),
        step("reply_to_comment", with(vec![thread()], &written("yes"))),
        step("resolve_comment", vec![thread(), ("resolved", Yes(true))]),
        step(
            "copy_sheet",
            vec![("sheet", Object(1)), ("name", Word("Three"))],
        ),
        step("move_sheet", vec![("sheet", Object(2)), ("to", Int(1))]),
        step(
            "set_sheet_visibility",
            vec![("sheet", Object(0)), ("visibility", Word("very_hidden"))],
        ),
        step(
            "protect_sheet",
            vec![("sheet", Object(0)), ("protect", Yes(true))],
        ),
        step("protect_structure", vec![("protect", Yes(true))]),
    ]
}

fn slide_steps() -> Vec<Step> {
    let drawn = |label, place: Field, figure| {
        step(
            "insert_drawing",
            vec![("slide", Slide(0)), place, ("figure", figure)],
        )
        .makes(label, EOC_ITEMS_NEW_OBJECTS)
    };
    let kind = |name| record(&[("kind", Word(name))]);
    let on = |labels: &[&'static str], more: Field| {
        let objects = List(labels.iter().map(|label| Made(label)).collect());
        vec![("slide", Slide(0)), ("objects", objects), more]
    };
    let all = ["a", "b", "c"];
    let line = record(&[
        ("kind", Word("path")),
        ("even_odd", Yes(false)),
        (
            "segments",
            List(vec![
                record(&[("kind", Word("move")), ("to", List(vec![Int(0), Int(0)]))]),
                record(&[
                    ("kind", Word("line")),
                    ("to", List(vec![Int(INCH * 10 / 8), Int(INCH * 6 / 8)])),
                ]),
            ]),
        ),
    ]);
    let words = record(&[("kind", Word("text_box")), ("text", Word("words"))]);
    let crop = |left| {
        record(&[
            ("left", Int(left)),
            ("top", Int(0)),
            ("right", Int(0)),
            ("bottom", Int(10_000)),
        ])
    };
    let mut grouped = on(&["a", "b"], ("order", Nothing));
    grouped.pop();
    let transition = record(&[
        (
            "effect",
            record(&[
                ("kind", Word("move")),
                ("page", Word("cover")),
                ("direction", Word("up")),
            ]),
        ),
        ("duration_ms", Int(800)),
        ("speed", Word("slow")),
        ("advance_click", Yes(true)),
        ("advance_after_ms", Int(5_000)),
    ]);
    vec![
        // The table that the presentation begins with.
        step(
            "set_slide_frame",
            vec![("object", Object(0)), frame(6, 32, 20, 6)],
        ),
        step("insert_slide", vec![("at", Int(1))]),
        step("insert_slide", vec![("at", Int(1))]),
        drawn("a", frame(4, 4, 8, 8), kind("rectangle")),
        step("duplicate_slide", vec![("slide", Slide(0))]),
        step("move_slide", vec![("slide", Slide(1)), ("to", Int(3))]),
        step(
            "hide_slide",
            vec![("slide", Slide(2)), ("hidden", Yes(true))],
        ),
        step(
            "set_notes",
            vec![("slide", Slide(0)), ("text", Word("say"))],
        ),
        drawn("b", frame(16, 6, 6, 6), kind("ellipse")),
        drawn("c", frame(40, 20, 10, 6), line),
        drawn("t", frame(4, 30, 20, 6), words),
        drawn("p", frame(30, 30, 8, 8), picture(crop(10_000))),
        step(
            "move_objects",
            on(&all, ("by_emu", List(vec![Int(12_700), Int(25_400)]))),
        ),
        step("align_objects", {
            with(
                on(&all, ("align", Word("top"))),
                &[("to", Word("selection"))],
            )
        }),
        step("distribute_objects", on(&all, ("axis", Word("horizontal")))),
        step("match_object_size", on(&all, ("size", Word("both")))),
        step(
            "rotate_objects",
            with(on(&["a", "b"], ("angle", Int(2_700_000))), &[]),
        ),
        step("crop_objects", on(&["p"], ("crop", crop(20_000)))),
        step("order_objects", on(&["a"], ("order", Word("front")))),
        step("group_objects", grouped).makes("group", EOC_ITEMS_NEW_OBJECTS),
        step("split_groups", {
            let mut fields = on(&["group"], ("order", Nothing));
            fields.pop();
            fields
        }),
        step(
            "connect_objects",
            vec![("start", Made("t")), ("end", Made("p"))],
        ),
        step(
            "set_slide_link",
            vec![("object", Made("t")), ("slide", Slide(1))],
        ),
        step(
            "set_show_action",
            vec![("object", Made("p")), ("action", Word("next"))],
        ),
        step("insert_comment", {
            let target = record(&[
                ("slide", Slide(0)),
                ("x_emu", Int(INCH)),
                ("y_emu", Int(INCH)),
            ]);
            with(vec![("target", target)], &written("note"))
        })
        .makes("remark", EOC_ITEMS_CHANGED_COMMENTS),
        step(
            "edit_comment",
            vec![("comment", Made("remark")), ("text", Word("other"))],
        ),
        step(
            "set_sections",
            vec![(
                "sections",
                List(vec![record(&[
                    ("name", Word("Start")),
                    ("first", Slide(0)),
                ])]),
            )],
        ),
        step(
            "set_custom_shows",
            vec![(
                "shows",
                List(vec![record(&[
                    ("name", Word("Short")),
                    ("slides", List(vec![Slide(0), Slide(1)])),
                ])]),
            )],
        ),
        step(
            "set_show_setup",
            vec![
                (
                    "kind",
                    record(&[("kind", Word("window")), ("scrollbar", Yes(true))]),
                ),
                (
                    "pages",
                    record(&[("kind", Word("range")), ("first", Int(1)), ("last", Int(2))]),
                ),
                ("repeat", Yes(true)),
                ("pause_ms", Int(0)),
                ("timings", Yes(false)),
                ("animations", Yes(true)),
                ("narration", Yes(true)),
            ],
        ),
        step(
            "set_slide_setup",
            vec![("first_number", Int(3)), size("notes_size", 7, 10)],
        ),
        step(
            "set_transition",
            vec![("slide", Slide(0)), ("transition", transition)],
        ),
        step(
            "set_all_transitions",
            vec![("transition", record(&[("effect", Word("fade_smoothly"))]))],
        ),
        step("set_slide_size", vec![size("size", 12, 7)]),
        step(
            "resize_slides",
            vec![size("size", 10, 7), ("how", Word("fit"))],
        ),
        step("remove_slide", vec![("slide", Slide(3))]),
    ]
}

/// Changes one field somewhere in the step, so that it no longer says what it said.
fn spoil(rng: &mut Rng, fields: &mut Vec<Field>) {
    let at = rng.below(fields.len());
    if let Record(inner) = &mut fields[at].1
        && !inner.is_empty()
        && rng.one_in(2)
    {
        return spoil(rng, inner);
    }
    let (name, part) = &mut fields[at];
    match rng.below(6) {
        0 => {
            fields.remove(at);
        }
        1 => {
            let again = fields[at].clone();
            fields.push(again);
        }
        2 => *name = rng.pick(&["", "文", "kind", "object", "bytes"]),
        3 => *part = Int([-1, 0, 1, i64::MAX, i64::MIN][rng.below(5)]),
        4 => {
            let others = [
                Nothing,
                Yes(true),
                Real(f64::NAN),
                Word("none"),
                Data(b"\xff"),
            ];
            *part = others[rng.below(others.len())].clone();
        }
        _ => {
            for _ in 0..rng.below(12) {
                *part = List(vec![part.clone()]);
            }
        }
    }
}

/// The steps of one application in one format. Returns how many spoiled ones were refused.
fn compare(pair: &mut Pair<'_>, steps: &[Step], used: &mut BTreeSet<&'static str>) -> u32 {
    let mut refused = 0;
    for (number, step) in steps.iter().enumerate() {
        eprintln!("step {number} {}", step.name);
        let mut rng = Rng::new(rng::mix(number as u64, step.name));
        for _ in 0..seeds() / 40 {
            let mut bad = step.clone();
            spoil(&mut rng, &mut bad.fields);
            // Behind a good step that must not stay either.
            let list = [step.clone(), bad];
            let list = &list[usize::from(rng.one_in(2))..];
            match pair.apply(list) {
                Ok(()) => pair.undo(),
                Err((_, index)) => {
                    refused += 1;
                    assert!(index == EOC_NO_INDEX || index < list.len() as u32);
                }
            }
        }
        pair.look();
        pair.step(step);
        used.insert(step.name);
    }
    while pair.desk.info(pair.document).can_undo == 1 {
        pair.undo();
    }
    pair.look();
    refused
}

#[test]
fn every_operation_does_the_same_in_a_worker_and_in_this_process() {
    let host = Host::new();
    let folder = scratch("worker-operations");
    let (mut used, mut refused) = (BTreeSet::new(), 0);
    let mut problems = Vec::new();
    for (app, number, steps) in [
        (DocumentApp::Doc, EOC_APP_DOC, document_steps()),
        (DocumentApp::Table, EOC_APP_TABLE, table_steps()),
        (DocumentApp::Show, EOC_APP_SHOW, slide_steps()),
    ] {
        let desk = Desk::new(&host, &folder.join(format!("kept-{number}")), number);
        let (ooxml, odf) = (app.ooxml(Transitional), app.odf(V1_4));
        let first = match app {
            DocumentApp::Show => deck(),
            _ => empty(ooxml),
        };
        let mut pair = Pair::new(&host, &desk, &first);
        refused += compare(&mut pair, &steps, &mut used);
        problems.append(&mut pair.problems);
        must(eoc_worker_discard_document(desk.0, pair.document));
        // Other formats hold less, but every step has to end in the same way.
        let mut loose = vec![(odf, steps), (ooxml, style_steps()), (odf, style_steps())];
        if app == DocumentApp::Show {
            loose.extend([(ooxml, outline_steps()), (odf, outline_steps())]);
        }
        for (format, steps) in loose {
            let mut pair = Pair::new(&host, &desk, &empty(format));
            for step in &steps {
                let end = match pair.attempt(step) {
                    Ok(Some(_)) => "stored".into(),
                    Ok(None) => "not stored".into(),
                    Err((key, _)) => key,
                };
                eprintln!("outcome {format:?} {}: {end}", step.name);
                assert_ne!(end, "not stored", "{format:?} {step:?}");
                // Both sides refused it for the same reason, or stored the same.
                used.insert(step.name);
            }
            problems.append(&mut pair.problems);
            must(eoc_worker_discard_document(desk.0, pair.document));
        }
    }
    let desk = Desk::new(&host, &folder.join("kept-guarded"), EOC_APP_DOC);
    let mut pair = Pair::new(&host, &desk, &guarded());
    let table = pair.paper.objects().len() - 1;
    for protect in [true, false] {
        let fields = vec![("object", Object(table)), ("protect", Yes(protect))];
        let step = step("protect_part", fields);
        pair.step(&step);
        used.insert(step.name);
    }
    problems.append(&mut pair.problems);
    must(eoc_worker_discard_document(desk.0, pair.document));
    drop(pair);
    drop(desk);
    // ODS stores a key without chance, so both sides write the same file.
    let desk = Desk::new(&host, &folder.join("kept-keyed"), EOC_APP_TABLE);
    let mut pair = Pair::new(&host, &desk, &empty(DocumentApp::Table.odf(V1_4)));
    let keyed = |name, protect, key| {
        let place = ("sheet", Object(0));
        let mut fields = vec![("protect", Yes(protect)), ("key", key)];
        if name == "protect_sheet" {
            fields.push(place);
        }
        step(name, fields)
    };
    for name in ["protect_sheet", "protect_structure"] {
        pair.step(&keyed(name, true, Word("Test-only 1")));
        for (key, expected) in [
            (Nothing, "file.credential_required"),
            (Word("wrong"), "file.invalid_credential"),
            (Int(1), "operation.field.key"),
        ] {
            let (refused, _) = pair.attempt(&keyed(name, false, key)).unwrap_err();
            assert_eq!(refused, expected, "{name}");
        }
        pair.step(&keyed(name, false, Data(b"Test-only 1")));
    }
    problems.append(&mut pair.problems);
    must(eoc_worker_discard_document(desk.0, pair.document));
    drop(pair);
    drop(desk);
    let missing: Vec<_> = NAMES.iter().filter(|name| !used.contains(*name)).collect();
    assert!(missing.is_empty(), "{missing:?}");
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    assert!(refused > 0);
    drop(host);
    fs::remove_dir_all(folder).unwrap();
}

#[test]
fn lists_of_numbers_need_a_kind_and_room() {
    let host = Host::new();
    let paper = host.open(&empty(FileFormat::Pptx(Transitional))).unwrap();
    let now = paper.revision();
    let (mut ids, mut count) = ([7; 2], 7);
    // SAFETY: The list has room for the numbers it declares, and the other values are valid.
    unsafe {
        let mut ask =
            |kind, ids, room| eoc_document_items(paper.0, &now, kind, ids, room, &mut count);
        for kind in [0, EOC_ITEMS_CHANGED_COMMENTS + 1, u32::MAX] {
            assert_eq!(ask(kind, ids.as_mut_ptr(), 2), EOC_INVALID_ARGUMENT);
            assert_eq!(message(), "document.items");
        }
        assert_eq!(ask(EOC_ITEMS_SLIDES, null_mut(), 1), EOC_INVALID_ARGUMENT);
        assert_eq!(message(), "abi.null_pointer");
        let mut after = now;
        assert_eq!(
            eoc_document_apply(paper.0, &now, null(), 0, &mut after),
            EOC_INVALID_ARGUMENT
        );
    }
    assert_eq!((ids, count), ([7; 2], 7));
}
