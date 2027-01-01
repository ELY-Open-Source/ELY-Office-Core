//! Decks that Microsoft PowerPoint judges, driven by bench/office/powerpoint_decks.py.
use std::io::{Cursor, Read, Write};

use eoc::export::show::{Options, Output};
use eoc::model::{
    Capability, DiagnosticKind, Drawing, Impact, ModelError, Object, Shape, SlideResize, SlideSize,
    Snapshot,
};
use eoc::show::timeline::{Part, Timeline};
use eoc::{Conformance, FileFormat, SaveTarget, Session};
use zip::{ZipArchive, write::SimpleFileOptions};

#[path = "powerpoint/decks.rs"]
mod decks;
#[path = "powerpoint/effects.rs"]
mod effects;

/// A new group that was resized scales its members in the file as it does in the model.
#[test]
fn a_resized_group_keeps_the_scale_of_its_members_in_the_file() {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let page = start.model().slides()[0];
    let edited = document
        .edit(start.version(), |tx| {
            let place = |left_emu, shape| Drawing {
                left_emu,
                top_emu: 720_000,
                width_emu: 1_440_000,
                height_emu: 720_000,
                shape,
            };
            let a = tx.insert_on_slide(page, place(360_000, Shape::Rectangle))?;
            let b = tx.insert_on_slide(page, place(2_160_000, Shape::Ellipse))?;
            let pair = tx.model().select_objects(page, &[a, b])?;
            let group = tx.group_objects(&pair)?;
            let Object::Drawing(mut drawing) = tx.model().object(group)?.clone() else {
                return Err(ModelError::InvalidLocation);
            };
            drawing.left_emu += 180_000;
            drawing.width_emu *= 2;
            drawing.height_emu *= 3;
            tx.replace(group, Object::Drawing(drawing))
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let id = session.open_bytes(&bytes).unwrap();
    let saved = session.document(id).unwrap().snapshot().unwrap();
    let corners = |state: &Snapshot| -> Vec<_> {
        let model = state.model();
        let layers = model.slide_layers(model.slides()[0]).unwrap();
        let geometry = |id| model.slide_geometry(id).unwrap().corners_emu;
        layers.into_iter().map(|layer| geometry(layer.id)).collect()
    };
    assert_eq!(corners(&edited), corners(&saved));
    assert_eq!(corners(&saved)[1][0], [540_000., 720_000.]);
    assert_eq!(corners(&saved)[1][2], [3_420_000., 2_880_000.]);
}

/// Centres in slide points at the end of the paths of the playback deck, read from a video that
/// PowerPoint 16.0.20625.20254 rendered at one pixel per point: a plain object, a member of a
/// group, a member of a turned and mirrored group, and a turned object.
const ENDS: [(usize, [[f64; 2]; 4]); 2] = [
    (
        4,
        [[292., 247.], [432.5, 246.5], [716., 304.], [887., 247.]],
    ),
    (5, [[288., 216.]; 4]),
];

#[test]
fn motion_paths_end_where_powerpoint_ends_them() {
    let mut session = Session::default();
    let id = session.open_bytes(&decks::playback()).unwrap();
    let state = session.document(id).unwrap().snapshot().unwrap();
    let model = state.model();
    for (page, ends) in ENDS {
        let slide = model.slides()[page];
        let frame = Timeline::new(&state, slide).unwrap().sample(2_000).unwrap();
        let items = model.slide_animations(slide).unwrap();
        assert_eq!(items.len(), ends.len());
        for (item, end) in items.iter().zip(ends) {
            let [a, _, b, _] = model.slide_geometry(item.target).unwrap().corners_emu;
            let moved = frame.layers[&(item.target, Part::Object)].offset_emu;
            for axis in 0..2 {
                let at = ((a[axis] + b[axis]) / 2. + moved[axis]) / 12_700.;
                // One pixel of the video and a last frame that may lie just before the end.
                assert!((at - end[axis]).abs() <= 1.5, "{page} {axis} {at} {end:?}");
            }
        }
    }
}

/// Position, size and turn of every shape, also of the members of scaled, turned, mirrored and
/// nested groups and of a group that was taken apart. Text ignores a horizontal flip, and a
/// vertical one turns it over.
#[test]
fn shapes_lie_where_powerpoint_places_them() {
    let rows: Vec<Vec<&str>> = include_str!("powerpoint/shapes.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split('\t').collect())
        .collect();
    assert_eq!(rows.len(), 19);
    let mut checked = 0;
    for name in ["flips", "groups", "released"] {
        let (_, build) = decks::ALL.iter().find(|(key, _)| *key == name).unwrap();
        let mut session = Session::default();
        let id = session.open_bytes(&build()).unwrap();
        let state = session.document(id).unwrap().snapshot().unwrap();
        let model = state.model();
        for (number, &slide) in (1..).zip(model.slides()) {
            let layers = model.slide_layers(slide).unwrap().into_iter();
            let shapes = layers.map(|layer| {
                let geometry = model.slide_geometry(layer.id).unwrap();
                // Only text boxes have insets.
                let insets = model.effective_box(layer.id).map_or([0; 4], |b| b.margins);
                (model.project_drawing(layer.id).unwrap(), geometry, insets)
            });
            let leaves =
                shapes.filter(|((drawing, _), ..)| !matches!(drawing.shape, Shape::Group(_)));
            for (index, ((drawing, style), geometry, insets)) in leaves.enumerate() {
                let key = [name, &format!("{number}"), &format!("{index}")];
                let row = rows.iter().find(|row| row[..3] == key).unwrap();
                let points = |value: f64| value / 12_700.;
                let own = [
                    points(drawing.left_emu as f64),
                    points(drawing.top_emu as f64),
                    points(drawing.width_emu as f64),
                    points(drawing.height_emu as f64),
                ];
                for (value, answer) in own.iter().zip(&row[3..7]) {
                    let answer: f64 = answer.parse().unwrap();
                    assert!((value - answer).abs() < 0.01, "{row:?} {own:?}");
                }
                let turn = f64::from(style.angle) / 60_000. - row[7].parse::<f64>().unwrap();
                assert!(
                    turn.rem_euclid(360.).min((-turn).rem_euclid(360.)) < 0.01,
                    "{row:?}"
                );
                assert_eq!(
                    geometry.text_corners_emu.is_some(),
                    row.len() == 11,
                    "{row:?}"
                );
                if let Some([start, right, _, bottom]) = geometry.text_corners_emu {
                    let unit = |to: [f64; 2]| {
                        let (x, y) = (to[0] - start[0], to[1] - start[1]);
                        [x / x.hypot(y), y / x.hypot(y)]
                    };
                    let (along, down) = (unit(right), unit(bottom));
                    let answer = |at: usize| row[at].parse::<f64>().unwrap();
                    let [top, _, _, left] = insets.map(|v| points(v as f64));
                    for axis in 0..2 {
                        let at = points(start[axis]) + left * along[axis] + top * down[axis];
                        assert!((at - answer(8 + axis)).abs() < 0.02, "{row:?} {at}");
                    }
                    let angle = along[1].atan2(along[0]).to_degrees() - answer(10);
                    assert!(
                        angle.rem_euclid(360.).min((-angle).rem_euclid(360.)) < 0.02,
                        "{row:?}"
                    );
                }
                checked += 1;
            }
        }
    }
    assert_eq!(checked, rows.len());
}

/// PowerPoint starts text without insets 7.2 pt from the left and 3.6 pt from the top. A file has
/// no place for other defaults, so a resized slide states the scaled insets on the text box.
#[test]
fn unstated_insets_have_the_size_of_powerpoint_and_follow_a_resized_slide() {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let page = start.model().slides()[0];
    let old = start.model().slide_size().unwrap();
    let edited = document
        .edit(start.version(), |tx| {
            tx.insert_on_slide(
                page,
                Drawing {
                    left_emu: 360_000,
                    top_emu: 720_000,
                    width_emu: 1_440_000,
                    height_emu: 720_000,
                    shape: Shape::TextBox("EOC".into()),
                },
            )?;
            Ok(())
        })
        .unwrap();
    let resized = document
        .edit(edited.version(), |tx| {
            let half = SlideSize {
                width_emu: old.width_emu / 2,
                height_emu: old.height_emu / 2,
            };
            tx.resize_slides(half, SlideResize::Fit)
        })
        .unwrap();
    for (state, insets) in [
        (&edited, [45_720, 91_440, 45_720, 91_440]),
        (&resized, [22_860, 45_720, 22_860, 45_720]),
    ] {
        let bytes = session.encode(state, SaveTarget::NewFile).unwrap();
        let id = session.open_bytes(&bytes).unwrap();
        let saved = session.document(id).unwrap().snapshot().unwrap();
        for model in [state.model(), saved.model()] {
            let text = model.slide_layers(model.slides()[0]).unwrap()[0].id;
            assert_eq!(model.effective_box(text).unwrap().margins, insets);
        }
    }
}

/// PowerPoint writes a second language on almost every run, which EOC keeps without reading it.
/// Such text is drawn and exported, its source stays as it is, and a lossy rewrite is refused.
#[test]
fn text_with_unread_settings_is_exported_and_kept() {
    let bytes = rewrite(decks::text(), |name, text| {
        if name.starts_with("ppt/slides/slide") {
            let run = r#"<a:r><a:rPr lang="en-US" altLang="zh-CN"/><a:t>"#;
            text.replace("<a:r><a:t>", run)
        } else {
            text
        }
    });
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let state = session.document(id).unwrap().snapshot().unwrap();
    let model = state.model();
    let kept: Vec<_> = model
        .diagnostics()
        .filter(|issue| issue.kind == DiagnosticKind::UnsupportedObject)
        .collect();
    assert!(!kept.is_empty());
    assert!(
        kept.iter()
            .all(|issue| issue.impact == Impact::LayoutMayDiffer)
    );
    let text = kept[0].location.object().unwrap();
    assert_eq!(model.capability(text).unwrap(), Capability::Preserve);
    let mut fonts = eoc::text::Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    let output = Output::new(&state, model.slides(), &mut fonts, &Options::default()).unwrap();
    assert_eq!(output.pages().len(), model.slides().len());
    assert!(!output.pdf(&mut || false).unwrap().is_empty());
    assert_eq!(output.unread().collect::<Vec<_>>(), kept);
    let refused = state.preview_edit(|tx| {
        let Object::Drawing(mut drawing) = tx.model().object(text)?.clone() else {
            return Err(ModelError::InvalidLocation);
        };
        drawing.shape = Shape::TextBox("EOC".into());
        tx.replace(text, Object::Drawing(drawing))
    });
    assert!(matches!(refused, Err(ModelError::Restricted { .. })));
    let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
    let parts = |bytes: &[u8]| {
        let mut slides = Vec::new();
        rewrite(bytes.to_vec(), |name, text| {
            slides.push((name.to_owned(), text.clone()));
            text
        });
        slides.retain(|(name, _)| name.starts_with("ppt/slides/slide"));
        slides.sort();
        slides
    };
    assert_eq!(parts(&saved), parts(&bytes));
}

fn rewrite(bytes: Vec<u8>, mut change: impl FnMut(&str, String) -> String) -> Vec<u8> {
    let mut input = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..input.len() {
        let mut file = input.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        if let Ok(text) = String::from_utf8(data.clone()) {
            data = change(&name, text).into_bytes();
        }
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(&data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// Prints every deck for `bench/office/powerpoint_decks.py`, which stores them for the driver.
#[test]
#[ignore = "prints input for the PowerPoint driver"]
fn print_decks() {
    let mut failed = Vec::new();
    for (name, build) in decks::ALL {
        println!("\nbuilding {name}");
        let Ok(bytes) = std::panic::catch_unwind(build) else {
            failed.push(name);
            continue;
        };
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        println!("\ndeck {name} {hex}");
    }
    assert!(failed.is_empty(), "{failed:?}");
}
