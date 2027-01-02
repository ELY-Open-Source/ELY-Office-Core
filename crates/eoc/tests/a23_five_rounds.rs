//! Acceptance flow A23: five edited round trips keep comments, notes and picture bytes.

use std::sync::Arc;

use eoc::model::{
    CellAddress, CellValue, Comment, CommentReply, CommentTarget, Crop, Drawing, EditTarget,
    FormatLoss, ModelError, Object, Picture, Shape, SlideSize, Snapshot, Transaction,
};
use eoc::table::edit::set_value;
use eoc::{
    Conformance::{Strict, Transitional},
    FileError,
    FileFormat::{self, Docx, Odp, Ods, Odt, Pptx, Xlsx},
    Input,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session,
};

type Result<T = ()> = std::result::Result<T, FileError>;

const TIME: i64 = 1_798_675_200_000;

/// Two by two pixels, 24 bits, rows from the bottom up.
fn bitmap() -> Arc<[u8]> {
    let mut bytes = b"BM".to_vec();
    for value in [70_u32, 0, 54, 40, 2, 2] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend([1, 0, 24, 0]);
    for value in [0_u32, 16, 2835, 2835, 0, 0] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend([255, 0, 0, 0, 255, 0, 0, 0, 0, 0, 255, 9, 8, 7, 0, 0]);
    bytes.into()
}

/// Two uncompressed grey pages of one pixel each.
fn tiff() -> Arc<[u8]> {
    let mut bytes = b"II*\0\x08\0\0\0".to_vec();
    for (page, pixel) in [10_u32, 200].into_iter().enumerate() {
        let start = bytes.len() as u32;
        let entries: [(u16, u16, u32); 9] = [
            (256, 3, 1),
            (257, 3, 1),
            (258, 3, 8),
            (259, 3, 1),
            (262, 3, 1),
            (273, 4, start + 2 + 9 * 12 + 4),
            (277, 3, 1),
            (278, 3, 1),
            (279, 4, 1),
        ];
        bytes.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, value) in entries {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(kind.to_le_bytes());
            bytes.extend(1_u32.to_le_bytes());
            bytes.extend(value.to_le_bytes());
        }
        let next = if page == 0 { start + 2 + 9 * 12 + 8 } else { 0 };
        bytes.extend(next.to_le_bytes());
        bytes.extend(pixel.to_le_bytes());
    }
    bytes.into()
}

fn picture(bytes: Arc<[u8]>, left: i64) -> Drawing {
    Drawing {
        left_emu: left,
        top_emu: 2_000_000,
        width_emu: 900_000,
        height_emu: 900_000,
        shape: Shape::Picture(Picture {
            data: eoc::render::picture_data(bytes).unwrap(),
            crop: Crop::default(),
            alt_text: "1".into(),
        }),
    }
}

fn remark(target: CommentTarget) -> Comment {
    Comment {
        target,
        author: "u1".into(),
        created_unix_ms: TIME,
        text: "形式".into(),
    }
}

/// Standard ODF text has no reply. Only the extended profile and Word files store one.
fn replies(format: FileFormat) -> bool {
    matches!(format, Docx(_) | Odt(V1_4Extended))
}

/// EOC writes slide comments into ODP 1.4 only and refuses them in older versions.
fn remarks(format: FileFormat) -> bool {
    !matches!(format, Odp(V1_2 | V1_3))
}

fn fill(
    tx: &mut Transaction<'_>,
    commented: bool,
    answered: bool,
) -> std::result::Result<(), ModelError> {
    let reply = CommentReply {
        author: "u2".into(),
        created_unix_ms: TIME + 60_000,
        text: "形势".into(),
        parent: None,
    };
    if let Some(&slide) = tx.model().slides().first() {
        tx.set_slide_size(SlideSize {
            width_emu: 9_144_000,
            height_emu: 6_858_000,
        })?;
        let label = Drawing {
            shape: Shape::TextBox("0".into()),
            ..picture(bitmap(), 0)
        };
        tx.insert_on_slide(slide, label)?;
        tx.insert_on_slide(slide, picture(bitmap(), 1_000_000))?;
        tx.insert_on_slide(slide, picture(tiff(), 3_000_000))?;
        if commented {
            tx.insert_comment(remark(CommentTarget::Slide {
                slide,
                x_emu: 914_400,
                y_emu: 457_200,
            }))?;
        }
        return Ok(());
    }
    let first = tx.model().order()[0];
    if matches!(tx.model().object(first)?, Object::Table(_)) {
        let cell = CellAddress {
            table: first,
            row: 2,
            column: 1,
        };
        set_value(tx, CellAddress { row: 0, ..cell }, CellValue::Number(0.))?;
        set_value(tx, cell, CellValue::Number(7.))?;
        return tx
            .insert_comment(remark(CommentTarget::Cell(cell)))
            .map(drop);
    }
    tx.replace(first, Object::Paragraph("0 形式形势".into()))?;
    let id = tx.insert_comment(remark(CommentTarget::Text {
        paragraph: first,
        bytes: 2..8,
    }))?;
    if answered {
        tx.reply_to_comment(id, reply)?;
    }
    tx.insert(Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        ..picture(bitmap(), 0)
    }))?;
    tx.insert(Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        ..picture(tiff(), 0)
    }))
    .map(drop)
}

/// The part of the file that changes in every round.
fn count(tx: &mut Transaction<'_>, round: usize) -> std::result::Result<(), ModelError> {
    if let Some(slide) = tx.model().slides().first() {
        let id = tx.model().page_objects()?[slide][0];
        let end = EditTarget::Object(id).text(tx.model())?.len();
        return tx.replace_utf8(EditTarget::Object(id), &[(0..end, &round.to_string())]);
    }
    let first = tx.model().order()[0];
    if matches!(tx.model().object(first)?, Object::Table(_)) {
        let cell = CellAddress {
            table: first,
            row: 0,
            column: 1,
        };
        return set_value(tx, cell, CellValue::Number(round as f64));
    }
    tx.replace_utf8(EditTarget::Object(first), &[(0..1, &round.to_string())])
}

/// Comments with their anchors, notes and every picture's own bytes.
fn state(snapshot: &Snapshot) -> Result<Vec<String>> {
    let model = snapshot.model();
    let mut seen = Vec::new();
    for (id, comment) in model.comments() {
        let place = match &comment.target {
            CommentTarget::Text { paragraph, bytes } => {
                let text = EditTarget::Object(*paragraph).text(model)?;
                format!("text {:?} {}", bytes, &text[bytes.clone()])
            }
            CommentTarget::Cell(cell) => format!("cell {} {}", cell.row, cell.column),
            CommentTarget::Slide {
                slide,
                x_emu,
                y_emu,
            } => {
                let at = model.slides().iter().position(|other| other == slide);
                // PowerPoint keeps comment positions in 576ths of an inch.
                format!("slide {at:?} {} {}", x_emu / 1588, y_emu / 1588)
            }
        };
        seen.push(format!(
            "{place} {} {} {} {:?}",
            comment.author,
            comment.created_unix_ms,
            comment.text,
            model.comment_thread(id)?
        ));
    }
    for &id in model.order() {
        if let Object::Drawing(drawing) = model.object(id)?
            && let Shape::Picture(picture) = &drawing.shape
        {
            seen.push(format!("{:?}", picture.data.bytes()));
        }
    }
    Ok(seen)
}

#[test]
fn a23_five_edited_rounds_keep_version_comments_and_picture_bytes() -> Result {
    for format in [
        Docx(Strict),
        Docx(Transitional),
        Xlsx(Strict),
        Xlsx(Transitional),
        Pptx(Strict),
        Pptx(Transitional),
        Odt(V1_2),
        Odt(V1_3),
        Odt(V1_4),
        Odt(V1_4Extended),
        Ods(V1_2),
        Ods(V1_3),
        Ods(V1_4),
        Ods(V1_4Extended),
        Odp(V1_2),
        Odp(V1_3),
        Odp(V1_4),
        Odp(V1_4Extended),
    ] {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let made = doc.edit(doc.snapshot()?.version(), |tx| {
            fill(tx, remarks(format), replies(format))
        })?;
        let expected = state(&made)?;
        let sheet = matches!(format, FileFormat::Xlsx(_) | FileFormat::Ods(_));
        let marks = if sheet {
            1
        } else {
            2 + usize::from(remarks(format))
        };
        assert_eq!(expected.len(), marks, "{format:?}");
        let mut bytes = session.encode(&made, SaveTarget::NewFile)?;
        if matches!(format, Odt(_)) && !replies(format) || !remarks(format) {
            let mut other = Session::default();
            let id = other.create(format)?;
            let doc = other.document(id)?;
            let refused = doc.edit(doc.snapshot()?.version(), |tx| fill(tx, true, true));
            let loss = if remarks(format) {
                FormatLoss::Reply
            } else {
                FormatLoss::Comment
            };
            assert_eq!(refused.err(), Some(loss.into()), "{format:?}");
        }
        for round in 1..=5 {
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            assert_eq!(session.input(id)?, Input::Document(format));
            let doc = session.document(id)?;
            let opened = doc.snapshot()?;
            assert_eq!(state(&opened)?, expected, "{format:?} {round}");
            let edited = doc.edit(opened.version(), |tx| count(tx, round))?;
            assert_eq!(state(&edited)?, expected, "{format:?} {round}");
            bytes = session.encode(&edited, SaveTarget::NewFile)?;
        }
        let mut last = Session::default();
        let id = last.open_bytes(&bytes)?;
        assert_eq!(last.input(id)?, Input::Document(format));
        assert_eq!(state(&last.document(id)?.snapshot()?)?, expected);
    }
    Ok(())
}
