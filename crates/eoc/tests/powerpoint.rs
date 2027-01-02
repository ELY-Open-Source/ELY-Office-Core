//! Decks that Microsoft PowerPoint judges, driven by bench/office/powerpoint_decks.py.
use std::io::{Cursor, Read, Write};

use eoc::export::show::{Options, Output};
use eoc::model::{
    BoxDesign, BoxFont, Capability, DiagnosticKind, Drawing, EditTarget, Format, FormatProperty,
    Impact, ModelError, Object, Script, Shape, SlideLossKind, SlideResize, SlideSize,
    SlideThemeMode, Snapshot, Strike, Underline,
};
use eoc::show::timeline::{Part, Timeline};
use eoc::{
    Conformance, ConversionSubject, FileFormat, Layout, OdfVersion, Position, SaveTarget,
    SelectMode, Session, SlideOmission, SlidePasteTarget,
};
use zip::{ZipArchive, write::SimpleFileOptions};

#[path = "powerpoint/decks.rs"]
mod decks;
#[path = "powerpoint/effects.rs"]
mod effects;
#[path = "powerpoint/frames.rs"]
mod frames;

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

/// PowerPoint writes settings such as text outlines that EOC keeps without reading them.
/// Such text is drawn and exported, its source stays as it is, and a lossy rewrite is refused.
#[test]
fn text_with_unread_settings_is_exported_and_kept() {
    let bytes = rewrite(decks::text(), |name, text| {
        if name.starts_with("ppt/slides/slide") {
            let run = r#"<a:r><a:rPr lang="en-US"><a:ln w="12700"/></a:rPr><a:t>"#;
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
    assert_eq!(output.unfinished().collect::<Vec<_>>(), kept);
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

/// Underline, strike, capitals, rise and second language are read, inherited, drawn and written.
#[test]
fn lines_capitals_and_raised_text_survive_an_edit_and_are_drawn() {
    let old = r#"<a:r><a:rPr b="1"></a:rPr><a:t>"#;
    let new = r#"<a:r><a:rPr u="wavyHeavy" strike="dblStrike" cap="small" baseline="-25000" altLang="zh-CN"/><a:t>"#;
    let bytes = rewrite(decks::text(), |name, text| {
        if name == "ppt/slides/slide4.xml" {
            assert_eq!(text.matches(old).count(), 1);
            text.replace(old, new)
        } else {
            text
        }
    });
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let document = session.document(id).unwrap();
    let state = document.snapshot().unwrap();
    let page = state.model().slides()[3];
    let text = state.model().slide_layers(page).unwrap()[0].id;
    let expected = Format {
        underline: Some(Underline::WavyHeavy),
        strike: Some(Strike::Double),
        caps: Some(false),
        small_caps: Some(true),
        baseline: Some(-25_000),
        alt_language: Some("zh-CN".into()),
        ..Format::default()
    };
    assert_eq!(
        state.model().text_formats(text).unwrap()[0].format,
        expected
    );
    assert_eq!(
        state.model().capability(text).unwrap(),
        Capability::Editable
    );
    // A new format for the last word rewrites the body, and the first run keeps its own.
    let length = match state.model().object(text).unwrap() {
        Object::Drawing(Drawing {
            shape: Shape::TextBox(text),
            ..
        }) => text.len(),
        _ => unreachable!(),
    };
    let edited = document
        .edit(state.version(), |tx| {
            let italic = Format {
                italic: Some(true),
                underline: Some(Underline::None),
                ..Format::default()
            };
            tx.set_text_format(text, length - 3..length, italic)
        })
        .unwrap();
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let id = session.open_bytes(&saved).unwrap();
    let again = session.document(id).unwrap().snapshot().unwrap();
    let model = again.model();
    let text = model.slide_layers(model.slides()[3]).unwrap()[0].id;
    let formats = model.text_formats(text).unwrap();
    assert_eq!(formats[0].format, expected);
    assert_eq!(
        formats.last().unwrap().format.underline,
        Some(Underline::None)
    );

    let mut fonts = eoc::text::Fonts::default();
    let latin = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice();
    let hans = include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice();
    for data in [latin, hans] {
        fonts.add_embedded(data.into()).unwrap();
    }
    // The same page without the lines differs from the page with them, in the PDF as well.
    let plain = again
        .preview_edit(|tx| {
            for run in tx.model().text_formats(text)?.to_vec() {
                let bare = Format {
                    underline: Some(Underline::None),
                    strike: Some(Strike::None),
                    ..Format::default()
                };
                tx.set_text_format(text, run.bytes, bare)?;
            }
            Ok(())
        })
        .unwrap();
    let mut drawn = |state: &Snapshot| {
        let pages = [state.model().slides()[3]];
        let mut output = Output::new(state, &pages, &mut fonts, &Options::default()).unwrap();
        let pdf = output.pdf(&mut || false).unwrap();
        let image = output.image(0, 96, [255; 4], &mut || false).unwrap();
        (image.rgba.to_vec(), pdf.len())
    };
    let (with, without) = (drawn(&again), drawn(&plain));
    assert!(with.0.len() == without.0.len() && with.0 != without.0);
    let dark = |pixels: &[u8]| pixels.iter().filter(|value| **value < 128).count();
    assert!(dark(&with.0) > dark(&without.0));
    assert!(with.1 > without.1);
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

/// Text properties that a file format does not hold never stop a conversion, a range or a paste.
/// Each loss has a name, and OpenDocument slides keep the second language.
/// The Latin font of Chinese text decides only where the last line stands. A format that does not
/// hold it must not refuse the text.
#[test]
fn chinese_text_with_a_latin_font_converts_and_pastes() {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let page = start.model().slides()[0];
    let edited = document
        .edit(start.version(), |tx| {
            let drawing = Drawing {
                left_emu: 360_000,
                top_emu: 360_000,
                width_emu: 3_600_000,
                height_emu: 720_000,
                shape: Shape::TextBox("中文".into()),
            };
            let id = tx.insert_on_slide(page, drawing)?;
            let mut design = BoxDesign::default();
            design.properties.paragraph.format.font_family = Some("Calibri".into());
            design.properties.paragraph.east_asian = Some(BoxFont::Named("SimSun".into()));
            tx.set_box_design(id, design)
        })
        .unwrap();
    for target in [
        FileFormat::Odp(OdfVersion::default()),
        FileFormat::Pptx(Conformance::Strict),
    ] {
        let plan = session.plan_conversion(&edited, target).unwrap();
        plan.encode_confirmed().unwrap();
        let host = session.create(target).unwrap();
        let before = session.document(host).unwrap().snapshot().unwrap();
        let place = SlidePasteTarget::Slides {
            slides: vec![page],
            at: 1,
        };
        let (pasted, _) = session
            .paste_slides(
                before.version(),
                &edited,
                &place,
                SlideThemeMode::UseDestination,
            )
            .unwrap();
        session.encode(&pasted, SaveTarget::NewFile).unwrap();
    }
}

#[test]
fn text_that_a_format_does_not_hold_is_converted_and_pasted_with_named_losses() {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let page = start.model().slides()[0];
    let rich = Format {
        language: Some("zh-CN".into()),
        alt_language: Some("en-US".into()),
        underline: Some(Underline::Wavy),
        baseline: Some(30_000),
        kern: Some(36),
        ..Format::default()
    };
    let mut text = None;
    let edited = document
        .edit(start.version(), |tx| {
            let drawing = Drawing {
                left_emu: 360_000,
                top_emu: 360_000,
                width_emu: 3_600_000,
                height_emu: 720_000,
                shape: Shape::TextBox("中文 text".into()),
            };
            let id = tx.insert_on_slide(page, drawing)?;
            text = Some(id);
            tx.set_text_format(id, 0..6, rich.clone())
        })
        .unwrap();
    let text = text.unwrap();
    let odp = FileFormat::Odp(OdfVersion::default());
    let odt = FileFormat::Odt(OdfVersion::default());
    let docx = FileFormat::Docx(Conformance::Transitional);
    let kept = Format {
        language: Some("en-US".into()),
        alt_language: Some("zh-CN".into()),
        script: Some(Script::Superscript),
        underline: Some(Underline::Wavy),
        ..Format::default()
    };
    let first = |session: &mut Session<'_>, bytes: &[u8]| {
        let id = session.open_bytes(bytes).unwrap();
        let state = session.document(id).unwrap().snapshot().unwrap();
        let model = state.model();
        let object = model
            .order()
            .iter()
            .find(|&&id| !model.text_formats(id).unwrap().is_empty());
        model.text_formats(*object.unwrap()).unwrap()[0]
            .format
            .clone()
    };

    let plan = session.plan_conversion(&edited, odp).unwrap();
    let lost: Vec<_> = plan
        .differences()
        .iter()
        .filter_map(|change| match change.subject {
            ConversionSubject::TextProperty { object, property } => Some((object, property)),
            _ => None,
        })
        .collect();
    assert_eq!(lost, [(Some(text), FormatProperty::Kern)]);
    let bytes = plan.encode_confirmed().unwrap();
    assert_eq!(first(&mut session, &bytes), kept);

    let range = session
        .plan_slide_range(&edited, &[page], odp, Default::default())
        .unwrap();
    assert!(range.omitted().contains(&SlideOmission::TextProperty {
        object: Some(text),
        property: FormatProperty::Kern
    }));
    let bytes = range.encode().unwrap();
    assert_eq!(first(&mut session, &bytes), kept);

    // A whole slide into OpenDocument.
    let host = session.create(odp).unwrap();
    let before = session.document(host).unwrap().snapshot().unwrap();
    let target = SlidePasteTarget::Slides {
        slides: vec![page],
        at: 1,
    };
    let (pasted, report) = session
        .paste_slides(
            before.version(),
            &edited,
            &target,
            SlideThemeMode::UseDestination,
        )
        .unwrap();
    assert!(report.losses.iter().any(|loss| loss.object == Some(text)
        && loss.kind == SlideLossKind::TextProperty(FormatProperty::Kern)));
    session.encode(&pasted, SaveTarget::NewFile).unwrap();

    // The words alone into documents and into a slide. Each result can be saved.
    let side = std::num::NonZeroU64::new(9_525_000).unwrap();
    let layout = Layout {
        content_width_emu: side,
        content_height_emu: side,
    };
    let mut view = session.attach_view(id, layout).unwrap();
    let whole = EditTarget::Object(text);
    for (at, mode) in [(0, SelectMode::Replace), (11, SelectMode::Extend)] {
        let at = Position::Utf8(at);
        session
            .select_text(&mut view, edited.version(), whole, at, mode)
            .unwrap();
    }
    let clip = session
        .copy_selection(&view, edited.version())
        .unwrap()
        .into_clip();
    for (format, lost) in [
        (docx, &[FormatProperty::AltLanguage][..]),
        (odt, &[FormatProperty::Kern, FormatProperty::AltLanguage]),
        (odp, &[FormatProperty::Kern]),
    ] {
        let host = session.create(format).unwrap();
        let before = session.document(host).unwrap().snapshot().unwrap();
        let mut view = session.attach_view(host, layout).unwrap();
        let slide = before.model().slides().first().copied();
        if slide.is_none() {
            let paragraph = EditTarget::Object(before.model().order()[0]);
            session
                .select_text(
                    &mut view,
                    before.version(),
                    paragraph,
                    Position::Utf8(0),
                    SelectMode::Replace,
                )
                .unwrap();
        }
        assert_eq!(session.clip_losses(host, &clip).unwrap(), lost);
        let pasted = session
            .paste_clip(
                &mut view,
                before.version(),
                &clip,
                slide,
                (&mut eoc::text::Fonts::default(), "", &|| false),
            )
            .unwrap()
            .snapshot;
        let bytes = session.encode(&pasted, SaveTarget::NewFile).unwrap();
        assert_eq!(
            first(&mut session, &bytes).script,
            Some(Script::Superscript),
            "{format:?}"
        );
    }

    // An edit that the file cannot hold is still refused when it is saved. Microsoft PowerPoint
    // 16.0.20625 writes the space between letters into ODP, so that is none.
    let host = session.create(odp).unwrap();
    let spacing = Format {
        spacing: Some(20),
        ..Format::default()
    };
    let kern = Format {
        kern: Some(36),
        ..Format::default()
    };
    for (format, held) in [(spacing, true), (kern, false)] {
        let document = session.document(host).unwrap();
        let before = document.snapshot().unwrap();
        let page = before.model().slides()[0];
        let edited = document
            .edit(before.version(), |tx| {
                let drawing = Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 3_600_000,
                    height_emu: 720_000,
                    shape: Shape::TextBox("text".into()),
                };
                let id = tx.insert_on_slide(page, drawing)?;
                tx.set_text_format(id, 0..4, format.clone())
            })
            .unwrap();
        let saved = session.encode(&edited, SaveTarget::NewFile);
        if held {
            assert_eq!(first(&mut session, &saved.unwrap()), format);
        } else {
            assert_eq!(saved.err(), Some(eoc::FileError::Unrepresentable));
        }
    }
}

/// Flags of runs, details of fonts and the last paragraph mark are not in the model. Text that has
/// them is editable, and they stay with the words they belong to.
#[test]
fn settings_outside_the_model_stay_when_text_of_several_runs_is_edited() {
    let font =
        r#"<a:latin typeface="Arial" panose="020B0604020202020204" pitchFamily="34" charset="0"/>"#;
    let end = r#"<a:endParaRPr lang="en-US" sz="2000" dirty="0"><a:ln w="9525"><a:noFill/></a:ln></a:endParaRPr>"#;
    let paragraphs = format!(
        concat!(
            r#"<a:p><a:r><a:rPr lang="en-US" b="1" dirty="0">{font}</a:rPr><a:t>Bold</a:t></a:r>"#,
            r#"<a:r><a:rPr lang="en-US" dirty="0" err="1"/><a:t> wrod</a:t></a:r>"#,
            r#"<a:endParaRPr lang="en-US" noProof="1"/></a:p>"#,
            r#"<a:p><a:r><a:rPr kumimoji="1" lang="ja-JP"/><a:t>last</a:t></a:r>{end}</a:p>"#
        ),
        font = font,
        end = end
    );
    let bytes = rewrite(decks::text(), |name, text| {
        if name != "ppt/slides/slide1.xml" {
            return text;
        }
        let from = text.find("<a:p>").unwrap();
        let to = text.find("</p:txBody>").unwrap();
        format!("{}{paragraphs}{}", &text[..from], &text[to..])
    });
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let document = session.document(id).unwrap();
    let state = document.snapshot().unwrap();
    let model = state.model();
    let text = model.slide_layers(model.slides()[0]).unwrap()[0].id;
    assert_eq!(model.capability(text).unwrap(), Capability::Editable);
    let target = EditTarget::Object(text);
    assert_eq!(target.text(model).unwrap(), "Bold wrod\nlast");
    let edited = document
        .edit(state.version(), |tx| {
            tx.replace_utf8(target, &[(4..4, "er")])?;
            let italic = Format {
                italic: Some(true),
                ..Format::default()
            };
            tx.set_text_format(text, 12..16, italic)
        })
        .unwrap();
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let mut slide = String::new();
    rewrite(saved.clone(), |name, text| {
        if name == "ppt/slides/slide1.xml" {
            slide = text.clone();
        }
        text
    });
    for part in [font, end, r#"err="1""#, r#"kumimoji="1""#, r#"noProof="1""#] {
        assert_eq!(slide.matches(part).count(), 1, "{part}\n{slide}");
    }
    let run = |words: &str| {
        let at = slide.find(&format!("<a:t>{words}</a:t>")).expect(words);
        &slide[slide[..at].rfind("<a:r>").unwrap()..at]
    };
    assert!(run("Bolder").contains(r#"dirty="0""#) && !run("Bolder").contains("err="));
    assert!(run(" wrod").contains(r#"err="1""#));
    assert!(run("last").contains(r#"kumimoji="1""#) && run("last").contains(r#"i="1""#));
    let id = session.open_bytes(&saved).unwrap();
    let again = session.document(id).unwrap().snapshot().unwrap();
    let model = again.model();
    let text = model.slide_layers(model.slides()[0]).unwrap()[0].id;
    assert_eq!(model.capability(text).unwrap(), Capability::Editable);
    let target = EditTarget::Object(text);
    assert_eq!(target.text(model).unwrap(), "Bolder wrod\nlast");
}
