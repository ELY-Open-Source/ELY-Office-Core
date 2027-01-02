use eoc::model::{
    CellAddress, CellRange, CellValue, Clip, ClipContent, ClipPart, Drawing, Object, Shape,
};
use eoc::{ClipNotes, DocumentApp, Session};

use super::rng::{Rng, digest};
use super::run::Case;
use super::targets::Verdict;

/// A clip of every kind, as another program would put it on the clipboard.
pub fn package(rng: &mut Rng) -> Case {
    let kind = rng.below(4);
    let app = [
        DocumentApp::Doc,
        DocumentApp::Table,
        DocumentApp::Show,
        DocumentApp::Show,
    ][kind];
    let mut session = Session::default();
    let id = session.create(app.default_format()).unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let texts: Vec<_> = (0..1 + rng.below(3)).map(|_| rng.text()).collect();
    let mut made = Vec::new();
    let next = document
        .edit(start.version(), |tx| {
            for (row, text) in texts.iter().enumerate() {
                match app {
                    DocumentApp::Doc => made.push(tx.insert(Object::Paragraph(text.clone()))?),
                    DocumentApp::Table => {
                        let at = CellAddress {
                            table: start.model().order()[0],
                            row: row as u32,
                            column: 1,
                        };
                        let value = CellValue::Text(text.clone());
                        eoc::table::edit::set_value(tx, at, value)?;
                    }
                    DocumentApp::Show => made.push(tx.insert(Object::Drawing(Drawing {
                        left_emu: 9525 * (1 + row as i64),
                        top_emu: 9525,
                        width_emu: 952_500,
                        height_emu: 476_250,
                        shape: Shape::TextBox(text.clone()),
                    }))?),
                }
            }
            Ok(())
        })
        .unwrap();
    let model = next.model();
    let content = match kind {
        0 => {
            let last = made.len() - 1;
            let part = |(at, &object): (usize, _)| ClipPart {
                object,
                bytes: (at == 0 || at == last).then(|| 0..texts[at].len()),
            };
            ClipContent::Body(made.iter().enumerate().map(part).collect())
        }
        1 => ClipContent::Cells(CellRange {
            table: model.order()[0],
            first_row: 0,
            first_column: rng.below(2) as u32,
            row_count: 3,
            column_count: 2,
        }),
        2 => ClipContent::Objects {
            slide: model.slides()[0],
            objects: made,
        },
        _ => ClipContent::Slides(model.slides().to_vec()),
    };
    let clip = Clip::new(next, content).unwrap();
    let notes = ClipNotes {
        confidential: rng.one_in(2),
        lost_changes: rng.below(9) as u32,
        lost_rules: rng.below(9) as u32,
    };
    let data = session.pack_clip(&clip, notes).unwrap();
    Case::valid(data, Vec::new())
}

/// What is accepted can be sent on and says the same then.
pub fn unpack(case: &Case) -> Verdict {
    let session = Session::default();
    let found = match Session::unpack_clip(&case.bytes) {
        Ok(found) => found,
        Err(error) if case.valid => return Err(format!("{error:?}")),
        Err(error) => return Ok(digest(format!("{error:?}").as_bytes())),
    };
    let text = session.clip_text(&found.clip).unwrap();
    if let Ok(again) = session.pack_clip(&found.clip, found.notes) {
        let again = Session::unpack_clip(&again).map_err(|error| format!("{error:?}"))?;
        assert_eq!(again.notes, found.notes);
        assert_eq!(session.clip_text(&again.clip).unwrap(), text);
    } else if case.valid {
        return Err("a valid clip cannot be sent on".into());
    }
    Ok(digest(text.as_bytes()))
}
