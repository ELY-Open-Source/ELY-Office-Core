use std::num::NonZeroU32;

use eoc::model::{
    Comment, CommentReply, CommentTarget, DocumentId, Drawing, Format, Model, ModelError, Object,
    ObjectId, Shape, SlideId, SlideOverflowTarget,
    SlideResize::{self, Fill, Fit},
    SlideSetup, SlideSize, Snapshot,
};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError,
    FileFormat::{self, Odp, Pptx},
    Input,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session,
};

const FORMATS: [FileFormat; 6] = [
    Pptx(Strict),
    Pptx(Transitional),
    Odp(V1_2),
    Odp(V1_3),
    Odp(V1_4),
    Odp(V1_4Extended),
];

const fn size(width_emu: u64, height_emu: u64) -> SlideSize {
    SlideSize {
        width_emu,
        height_emu,
    }
}

const WIDE: SlideSize = size(16_000_000, 9_000_000);
const TALL: SlideSize = size(12_000_000, 18_000_000);
const START: SlideSetup = SlideSetup {
    first_number: 17,
    notes_size: Some(size(7_200_001, 10_200_003)),
};
const CHANGED: SlideSetup = SlideSetup {
    first_number: 99,
    notes_size: Some(size(10_200_007, 7_200_005)),
};

fn save(session: &Session<'_>, snapshot: &Snapshot) -> Vec<u8> {
    session.encode(snapshot, SaveTarget::NewFile).unwrap()
}

fn open(session: &mut Session<'_>, bytes: &[u8], format: FileFormat) -> (DocumentId, Snapshot) {
    let id = session.open_bytes(bytes).unwrap();
    assert_eq!(session.input(id).unwrap(), Input::Document(format));
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (id, snapshot)
}

fn blank(session: &mut Session<'_>, format: FileFormat) -> (DocumentId, Snapshot) {
    let id = session.create(format).unwrap();
    let start = session.document(id).unwrap().snapshot().unwrap();
    let bytes = save(session, &start);
    session.close(id).unwrap();
    let (opened, blank) = open(session, &bytes, format);
    let model = blank.model();
    assert_eq!(model.slides().len(), 1);
    assert_eq!(model.slide_number(model.slides()[0]).unwrap(), 1);
    assert_eq!(model.slide_setup(), start.model().slide_setup());
    assert_eq!(model.slide_size(), start.model().slide_size());
    (opened, blank)
}

fn shape(left_emu: i64, top_emu: i64, width_emu: u64, height_emu: u64, shape: Shape) -> Drawing {
    Drawing {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
        shape,
    }
}

fn rectangle() -> Drawing {
    shape(4_000_000, 1_000_000, 8_000_000, 2_000_000, Shape::Rectangle)
}

fn text() -> Drawing {
    shape(
        6_000_000,
        5_000_000,
        4_000_000,
        2_000_000,
        Shape::TextBox("EOC".into()),
    )
}

fn sample(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    let (id, start) = blank(&mut session, format);
    let page = start.model().slides()[0];
    let doc = session.document(id).unwrap();
    let edited = doc
        .edit(start.version(), |tx| {
            tx.set_slide_size(WIDE)?;
            tx.set_slide_setup(START)?;
            tx.insert_on_slide(page, rectangle())?;
            let other = tx.insert_slide(1)?;
            tx.set_slide_notes(other, "形式".into())?;
            let label = tx.insert_on_slide(other, text())?;
            tx.set_text_format(
                label,
                0..3,
                Format {
                    font_size_hundredths_pt: NonZeroU32::new(1600),
                    ..Format::default()
                },
            )
        })
        .unwrap();
    let bytes = save(&session, &edited);
    assert_eq!(doc.snapshot().unwrap().version(), edited.version());
    bytes
}

fn only(model: &Model, page: SlideId) -> ObjectId {
    let layers = model.slide_layers(page).unwrap();
    assert_eq!(layers.len(), 1);
    layers[0].id
}

fn check(snapshot: &Snapshot, mode: Option<SlideResize>, setup: SlideSetup) {
    let model = snapshot.model();
    let [first, second] = *model.slides() else {
        panic!()
    };
    assert_eq!(model.slide_setup(), setup);
    assert_eq!(
        model.slide_number(first).unwrap(),
        i64::from(setup.first_number)
    );
    assert_eq!(
        model.slide_number(second).unwrap(),
        1 + i64::from(setup.first_number)
    );
    assert_eq!(model.slide_notes(first).unwrap(), "");
    assert_eq!(model.slide_notes(second).unwrap(), "形式");
    let label = Shape::TextBox("EOC".into());
    let (size, box1, box2, font) = match mode {
        None => (WIDE, rectangle(), text(), 1600),
        Some(Fit) => (
            TALL,
            shape(3_000_000, 6_375_000, 6_000_000, 1_500_000, Shape::Rectangle),
            shape(4_500_000, 9_375_000, 3_000_000, 1_500_000, label),
            1200,
        ),
        Some(Fill) => (
            TALL,
            shape(
                -2_000_000,
                2_000_000,
                16_000_000,
                4_000_000,
                Shape::Rectangle,
            ),
            shape(2_000_000, 10_000_000, 8_000_000, 4_000_000, label),
            3200,
        ),
    };
    assert_eq!(model.slide_size(), Some(size));
    assert_eq!(
        model.object(only(model, first)).unwrap(),
        &Object::Drawing(box1)
    );
    let id = only(model, second);
    assert_eq!(model.object(id).unwrap(), &Object::Drawing(box2));
    let resolved = model.effective_box(id).unwrap();
    let run = &resolved.paragraphs[0];
    let actual = run
        .formats
        .iter()
        .find(|r| r.bytes.contains(&0))
        .and_then(|r| r.format.font_size_hundredths_pt)
        .or(run.format.font_size_hundredths_pt);
    assert_eq!(actual, NonZeroU32::new(font));
}

#[test]
fn custom_paper_numbers_and_both_resize_modes_survive_history_and_repeated_saves() {
    for format in FORMATS {
        let seed = sample(format);
        for mode in [Fit, Fill] {
            let mut session = Session::default();
            let (id, original) = open(&mut session, &seed, format);
            check(&original, None, START);
            let doc = session.document(id).unwrap();
            let saved = doc.saved_revision().unwrap();
            let preview = original.preview_slide_resize(TALL, mode).unwrap();
            check(&preview.snapshot, Some(mode), START);
            match mode {
                Fit => assert!(preview.overflow.is_empty()),
                Fill => {
                    assert_eq!(preview.overflow.len(), 1);
                    let edge = preview.overflow[0];
                    let model = original.model();
                    assert_eq!(edge.slide, model.slides()[0]);
                    assert_eq!(
                        edge.target,
                        SlideOverflowTarget::Object(only(model, edge.slide))
                    );
                    assert_eq!(edge.before, None);
                    assert_eq!(edge.after.left_emu, -2_000_000);
                }
            }
            assert_eq!(doc.snapshot().unwrap().version(), original.version());
            assert!(!doc.can_undo(original.version()).unwrap());
            let changed = doc
                .edit(original.version(), |tx| {
                    tx.resize_slides(TALL, mode)?;
                    tx.set_slide_setup(CHANGED)
                })
                .unwrap();
            check(&changed, Some(mode), CHANGED);
            check(&original, None, START);
            let undo = doc.undo(changed.version()).unwrap();
            check(&undo, None, START);
            assert!(!doc.needs_write(&undo).unwrap());
            let redo = doc.redo(undo.version()).unwrap();
            check(&redo, Some(mode), CHANGED);
            let bytes = save(&session, &redo);
            assert_eq!(doc.saved_revision().unwrap(), saved);
            assert!(doc.needs_write(&redo).unwrap());
            session.close(id).unwrap();
            let (id, again) = open(&mut session, &bytes, format);
            check(&again, Some(mode), CHANGED);
            let repeated = session
                .document(id)
                .unwrap()
                .edit(again.version(), |tx| {
                    tx.resize_slides(TALL, mode)?;
                    tx.set_slide_setup(SlideSetup {
                        first_number: 1,
                        ..CHANGED
                    })
                })
                .unwrap();
            let bytes = save(&session, &repeated);
            session.close(id).unwrap();
            let (_, final_state) = open(&mut session, &bytes, format);
            check(
                &final_state,
                Some(mode),
                SlideSetup {
                    first_number: 1,
                    ..CHANGED
                },
            );
        }
    }
}

fn reply() -> CommentReply {
    CommentReply {
        author: "EOC".into(),
        created_unix_ms: 1_714_000_001_000,
        text: "形势".into(),
        parent: None,
    }
}

fn check_comments(model: &Model, x_emu: i64, y_emu: i64, replies: bool) {
    let slide = model.slides()[0];
    let mut entries = model.comments();
    let (id, root) = entries.next().unwrap();
    assert!(entries.next().is_none());
    assert_eq!(
        root.target,
        CommentTarget::Slide {
            slide,
            x_emu,
            y_emu
        }
    );
    assert_eq!(root.text, "形式");
    assert_eq!(root.author, "EOC");
    assert_eq!(root.created_unix_ms, 1_714_000_000_000);
    let thread = model.comment_thread(id).unwrap();
    if replies {
        assert_eq!(thread.replies, [reply()]);
    } else {
        assert!(thread.replies.is_empty());
    }
}

fn check_native_positions(bytes: &[u8], format: FileFormat, mode: SlideResize) {
    use std::io::{Cursor, Read};

    const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
    const SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut positions = 0;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        if !entry.name().unwrap().ends_with(".xml") {
            continue;
        }
        let mut xml = String::new();
        entry.read_to_string(&mut xml).unwrap();
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let root = doc.root_element();
        if matches!(format, Pptx(_)) && root.tag_name().name() == "cmLst" {
            let expected = match mode {
                Fit => ("3780", "5433"),
                Fill => ("3780", "5039"),
            };
            for pos in root.descendants().filter(|n| n.has_tag_name("pos")) {
                assert_eq!(pos.attribute("x"), Some(expected.0));
                assert_eq!(pos.attribute("y"), Some(expected.1));
                positions += 1;
            }
        }
        if matches!(format, Odp(_)) {
            let expected = match mode {
                Fit => (6_000_003, 8_625_003),
                Fill => (6_000_008, 8_000_008),
            };
            for mark in root
                .descendants()
                .filter(|n| n.has_tag_name((OFFICE, "annotation")))
            {
                for (axis, value) in [("x", expected.0), ("y", expected.1)] {
                    let cm = mark
                        .attribute((SVG, axis))
                        .unwrap()
                        .strip_suffix("cm")
                        .unwrap();
                    assert_eq!(
                        (cm.parse::<f64>().unwrap() * 360_000.).round() as i64,
                        value
                    );
                }
                positions += 1;
            }
        }
    }
    assert_eq!(positions, if format == Odp(V1_4) { 1 } else { 2 });
}

#[test]
fn native_root_and_reply_positions_move_together_when_reopened_pages_are_resized() {
    for format in [
        Pptx(Strict),
        Pptx(Transitional),
        Odp(V1_4),
        Odp(V1_4Extended),
    ] {
        let replies = format != Odp(V1_4);
        let mut session = Session::default();
        let (id, start) = blank(&mut session, format);
        let slide = start.model().slides()[0];
        let seed = session
            .document(id)
            .unwrap()
            .edit(start.version(), |tx| {
                tx.set_slide_size(WIDE)?;
                let message = tx.insert_comment(Comment {
                    target: CommentTarget::Slide {
                        slide,
                        x_emu: 8_000_004,
                        y_emu: 4_000_004,
                    },
                    text: "形式".into(),
                    author: "EOC".into(),
                    created_unix_ms: 1_714_000_000_000,
                })?;
                if replies {
                    tx.reply_to_comment(message, reply())?;
                }
                Ok(())
            })
            .unwrap();
        let bytes = save(&session, &seed);
        session.close(id).unwrap();
        for (mode, x, y) in [(Fit, 6_000_003, 8_625_003), (Fill, 6_000_008, 8_000_008)] {
            let (id, before) = open(&mut session, &bytes, format);
            check_comments(before.model(), 8_000_004, 4_000_004, replies);
            let after = session
                .document(id)
                .unwrap()
                .edit(before.version(), |tx| tx.resize_slides(TALL, mode))
                .unwrap();
            check_comments(after.model(), x, y, replies);
            let revised = save(&session, &after);
            session.close(id).unwrap();
            check_native_positions(&revised, format, mode);
            let (id, again) = open(&mut session, &revised, format);
            check_comments(again.model(), x, y, replies);
            assert_eq!(again.model().slide_size(), Some(TALL));
            session.close(id).unwrap();
        }
    }
}

#[test]
fn invalid_paper_or_an_unwritable_page_size_leaves_the_saved_document_recoverable() {
    for format in FORMATS {
        let mut session = Session::default();
        let (id, start) = blank(&mut session, format);
        let doc = session.document(id).unwrap();
        let saved = doc.saved_revision().unwrap();
        let rejected = doc.edit(start.version(), |tx| {
            tx.resize_slides(TALL, Fit)?;
            tx.set_slide_setup(SlideSetup {
                notes_size: Some(size(1, 0)),
                ..START
            })
        });
        assert_eq!(rejected.err(), Some(ModelError::InvalidLocation));
        assert_eq!(doc.snapshot().unwrap().version(), start.version());
        assert!(!doc.can_undo(start.version()).unwrap());
        assert_eq!(doc.saved_revision().unwrap(), saved);
        assert!(!doc.needs_write(&start).unwrap());
        if matches!(format, Pptx(_)) {
            let too_small = doc
                .edit(start.version(), |tx| {
                    tx.set_slide_size(size(914_399, 914_400))
                })
                .unwrap();
            assert_eq!(
                session.encode(&too_small, SaveTarget::NewFile),
                Err(FileError::Unrepresentable)
            );
            assert_eq!(doc.snapshot().unwrap().version(), too_small.version());
            assert_eq!(doc.saved_revision().unwrap(), saved);
            assert!(doc.needs_write(&too_small).unwrap());
            let restored = doc.undo(too_small.version()).unwrap();
            assert_eq!(restored.model().slide_size(), start.model().slide_size());
            assert!(!doc.needs_write(&restored).unwrap());
            let bytes = save(&session, &restored);
            let (_, again) = open(&mut session, &bytes, format);
            assert_eq!(again.model().slide_size(), start.model().slide_size());
            assert_eq!(again.model().slide_setup(), start.model().slide_setup());
        }
    }
}
