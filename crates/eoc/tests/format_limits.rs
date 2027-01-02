//! No way for a Rust program leads around the limits of the open format either.
use std::num::NonZeroU32;

use eoc::model::{
    Drawing, Emphasis, Format, FormatLoss, FormatProperty, Ligatures, Model, ModelError, Object,
    ObjectId, Script, Segment, Shape, Strike, Underline, VectorPath,
};
use eoc::{Conformance, FileFormat, OdfVersion, SaveTarget, Session};

fn drawing(shape: Shape) -> Drawing {
    Drawing {
        left_emu: 914_400,
        top_emu: 914_400,
        width_emu: 914_400,
        height_emu: 914_400,
        shape,
    }
}

fn path(last: Segment) -> Shape {
    Shape::Path(VectorPath {
        segments: vec![Segment::Move([0, 0]), last],
        even_odd: false,
    })
}

#[test]
fn a_replaced_drawing_follows_the_format_like_a_new_one() {
    let curve = path(Segment::Quadratic([914_400, 0], [914_400, 914_400]));
    for format in [
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odp(OdfVersion::V1_4),
    ] {
        let mut session = Session::default();
        let id = session.create(format).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let slide = start.model().slides()[0];
        let mut drawn = None;
        let line = path(Segment::Line([914_400, 914_400]));
        let state = document
            .edit(start.version(), |tx| {
                drawn = Some(tx.insert_on_slide(slide, drawing(line))?);
                Ok(())
            })
            .unwrap();
        let drawn = drawn.unwrap();
        let replaced = document.edit(state.version(), |tx| {
            tx.replace(drawn, Object::Drawing(drawing(curve.clone())))
        });
        assert_eq!(replaced.err(), Some(FormatLoss::Path.into()), "{format:?}");
        let other = document.edit(state.version(), |tx| {
            tx.replace(drawn, Object::Drawing(drawing(Shape::Ellipse)))
        });
        assert!(other.is_ok(), "{format:?}");
    }
}

#[test]
fn a_document_without_a_file_format_takes_everything() {
    let format = Format {
        spacing: Some(20),
        ..Format::default()
    };
    let text = |tx: &mut eoc::model::Transaction<'_>| -> Result<(), ModelError> {
        let id = tx.insert(Object::Paragraph("text".into()))?;
        tx.set_text_format(id, 0..4, format.clone())?;
        tx.insert(Object::Drawing(drawing(Shape::Ellipse)))
            .map(drop)
    };
    let free = eoc::model::Document::new(eoc::model::Model::default()).unwrap();
    assert!(free.edit(free.snapshot().unwrap().version(), text).is_ok());
    let mut session = Session::default();
    let id = session.create(FileFormat::Odt(OdfVersion::V1_4)).unwrap();
    let document = session.document(id).unwrap();
    let refused = document.edit(document.snapshot().unwrap().version(), text);
    let loss = FormatLoss::Text(FormatProperty::Spacing);
    assert_eq!(refused.err(), Some(loss.into()));
}

/// One format for each property that a text can state.
fn looks() -> Vec<Format> {
    let none = Format::default;
    let mut looks = vec![
        Format {
            bold: Some(true),
            ..none()
        },
        Format {
            italic: Some(true),
            ..none()
        },
        Format {
            hidden: Some(true),
            ..none()
        },
        Format {
            caps: Some(true),
            ..none()
        },
        Format {
            small_caps: Some(true),
            ..none()
        },
        Format {
            rtl: Some(true),
            ..none()
        },
        Format {
            snap_to_grid: Some(false),
            ..none()
        },
        Format {
            font_family: Some("Georgia".into()),
            ..none()
        },
        Format {
            language: Some("de-DE".into()),
            ..none()
        },
        Format {
            alt_language: Some("zh-CN".into()),
            ..none()
        },
        Format {
            font_size_hundredths_pt: NonZeroU32::new(1350),
            ..none()
        },
        Format {
            color_rgb: Some([31, 78, 121]),
            ..none()
        },
        Format {
            highlight_rgb: Some([255, 255, 0]),
            ..none()
        },
        Format {
            underline: Some(Underline::Single),
            underline_rgb: Some([255, 0, 0]),
            ..none()
        },
        Format {
            spacing: Some(20),
            ..none()
        },
        Format {
            position: Some(6),
            ..none()
        },
        Format {
            kern: Some(36),
            ..none()
        },
        Format {
            width_percent: Some(80),
            ..none()
        },
        Format {
            baseline: Some(30_000),
            ..none()
        },
        Format {
            strike: Some(Strike::Double),
            ..none()
        },
        Format {
            ligatures: Some(Ligatures {
                standard: true,
                ..Ligatures::default()
            }),
            ..none()
        },
    ];
    for emphasis in [
        Emphasis::Dot,
        Emphasis::Comma,
        Emphasis::Circle,
        Emphasis::UnderDot,
    ] {
        looks.push(Format {
            emphasis: Some(emphasis),
            ..none()
        });
    }
    for script in [Script::Subscript, Script::Superscript] {
        looks.push(Format {
            script: Some(script),
            ..none()
        });
    }
    for underline in [
        Underline::Double,
        Underline::Words,
        Underline::Heavy,
        Underline::Dotted,
        Underline::DashLongHeavy,
        Underline::DotDotDashHeavy,
        Underline::WavyDouble,
        Underline::Accounting,
        Underline::DoubleAccounting,
    ] {
        looks.push(Format {
            underline: Some(underline),
            ..none()
        });
    }
    looks
}

fn words(model: &Model) -> ObjectId {
    let has = |id: &&ObjectId| {
        let target = eoc::EditTarget::Object(**id);
        target.text(model).is_ok_and(|text| text == "words")
    };
    *model.order().iter().find(has).unwrap()
}

/// A writer may leave something out without a word. Then the edit has to be refused.
#[test]
fn a_look_that_an_edit_accepts_is_in_the_file() {
    let mut lost = Vec::new();
    for format in [
        FileFormat::Docx(Conformance::Transitional),
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odt(OdfVersion::V1_4),
        FileFormat::Odp(OdfVersion::V1_4),
    ] {
        let (mut stored, mut refused) = (0, Vec::new());
        for look in looks() {
            let mut session = Session::default();
            let id = session.create(format).unwrap();
            let document = session.document(id).unwrap();
            let start = document.snapshot().unwrap();
            let edited = document.edit(start.version(), |tx| {
                let id = match tx.model().slides().first() {
                    Some(&slide) => {
                        tx.insert_on_slide(slide, drawing(Shape::TextBox("words".into())))?
                    }
                    None => tx.insert(Object::Paragraph("words".into()))?,
                };
                tx.set_text_format(id, 0..5, look.clone())
            });
            let edited = match edited {
                Ok(edited) => edited,
                Err(ModelError::FormatLoss { loss, .. }) => {
                    refused.push(loss.name());
                    continue;
                }
                Err(error) => panic!("{format:?} {error:?} {look:?}"),
            };
            let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
            let mut again = Session::default();
            let id = again.open_bytes(&bytes).unwrap();
            let state = again.document(id).unwrap().snapshot().unwrap();
            let model = state.model();
            let runs = model.text_formats(words(model)).unwrap();
            let found = runs
                .first()
                .map(|run| run.format.clone())
                .unwrap_or_default();
            let mut whole = found.clone();
            whole.overlay(&look);
            if whole != found {
                lost.push(format!("{format:?} {look:?} became {found:?}"));
            }
            stored += 1;
        }
        eprintln!("{format:?}: {stored} stored, refused {refused:?}");
    }
    assert!(lost.is_empty(), "{}", lost.join("\n"));
}
