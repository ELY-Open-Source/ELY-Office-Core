use eoc::doc::{
    OutputPage, PrintOptions, WrapContext, WrapRect, paginate, place_picture, text_intervals,
};
use eoc::model::{
    AnchorAlign, Break, Crop, Drawing, DrawingStyle, EditTarget, HorizontalOrigin, ModelError,
    Object, Picture, PictureLayout, Section, Shape, Snapshot, VerticalOrigin, WrapMode, WrapSide,
};
use eoc::text::{Fonts, TextStyle};
use eoc::{Conformance, FileFormat, OdfVersion};
use eoc_io::{Error, Package, Result};
use eoc_render::picture_data;

const FORMATS: [FileFormat; 6] = [
    FileFormat::Docx(Conformance::Strict),
    FileFormat::Docx(Conformance::Transitional),
    FileFormat::Odt(OdfVersion::V1_2),
    FileFormat::Odt(OdfVersion::V1_3),
    FileFormat::Odt(OdfVersion::V1_4),
    FileFormat::Odt(OdfVersion::V1_4Extended),
];

const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";

fn image(x: i64, y: i64) -> Result<Drawing> {
    Ok(Drawing {
        left_emu: x,
        top_emu: y,
        width_emu: 720_000,
        height_emu: 360_000,
        shape: Shape::Picture(Picture {
            data: picture_data(GIF.into())?,
            crop: Crop::new(1000, 2000, 3000, 4000)?,
            alt_text: "1 & 2".into(),
        }),
    })
}

fn layout(mode: WrapMode) -> PictureLayout {
    let contour = if matches!(mode, WrapMode::Through | WrapMode::Tight) {
        vec![
            (0, 0),
            (21600, 0),
            (21600, 21600),
            (16200, 21600),
            (16200, 5400),
            (5400, 5400),
            (5400, 21600),
            (0, 21600),
        ]
    } else {
        Vec::new()
    };
    PictureLayout {
        wrap: mode,
        contour,
        ..Default::default()
    }
}

fn actual(snapshot: &Snapshot) -> Result<(&Drawing, &PictureLayout)> {
    let model = snapshot.model();
    let &[_, id] = model.order() else {
        return Err(Error::InvalidPackage);
    };
    let Object::Drawing(drawing) = model.object(id)? else {
        return Err(Error::InvalidPackage);
    };
    Ok((
        drawing,
        model.picture_layout(id)?.ok_or(Error::Unrepresentable)?,
    ))
}

fn create(format: FileFormat, drawing: &Drawing, layout: &PictureLayout) -> Result<Vec<u8>> {
    let (package, doc) = Package::create(format)?;
    let snapshot = doc.edit(doc.snapshot()?.version(), |tx| {
        let id = tx.insert(Object::Drawing(drawing.clone()))?;
        tx.set_picture_layout(id, layout.clone())
    })?;
    package.encode(&snapshot)
}

#[test]
fn reopened_contour_distinguishes_inside_text_from_an_outer_wrap() -> Result<()> {
    let section = Section::default();
    let ctx = WrapContext {
        style: None,
        section: &section,
        physical: 1,
        column: 0,
        paragraph: 1_000_000..1_800_000,
        line: 1_100_000..1_120_000,
        character: 1_500_000..1_520_000,
        baseline: 1_115_000,
        cell: None,
    };
    let drawing = image(1_080_000, 1_080_000)?;
    for format in FORMATS {
        for mode in [
            WrapMode::Square,
            WrapMode::Tight,
            WrapMode::Through,
            WrapMode::TopBottom,
            WrapMode::Behind,
            WrapMode::InFront,
        ] {
            let layout = layout(mode);
            let bytes = create(format, &drawing, &layout)?;
            let reopened = Package::open(&bytes)?.1.snapshot()?;
            let (object, props) = actual(&reopened)?;
            assert_eq!((object, props), (&drawing, &layout), "{format:?} {mode:?}");
            let picture = place_picture(object, props, &ctx, &[])?;
            let spans = text_intervals(900_000..2_000_000, 1_280_000..1_300_000, &[picture])?;
            let expected = match mode {
                WrapMode::TopBottom => vec![],
                WrapMode::Behind | WrapMode::InFront => {
                    std::iter::once(900_000..2_000_000).collect()
                }
                WrapMode::Through => vec![
                    900_000..1_080_000,
                    1_260_000..1_620_000,
                    1_800_000..2_000_000,
                ],
                _ => vec![900_000..1_080_000, 1_800_000..2_000_000],
            };
            assert_eq!(spans, expected, "{format:?} {mode:?}");
        }
    }
    Ok(())
}

#[test]
fn layout_only_edits_switch_modes_with_original_image_and_history() -> Result<()> {
    let drawing = image(0, 0)?;
    for format in FORMATS {
        let initial = layout(WrapMode::Inline);
        let (package, doc) = Package::open(&create(format, &drawing, &initial)?)?;
        let start = doc.snapshot()?;
        let id = start.model().order()[1];
        assert_eq!(actual(&start)?, (&drawing, &initial));
        let square = PictureLayout {
            horizontal: HorizontalOrigin::Character,
            vertical: VerticalOrigin::Paragraph,
            distances: [36_000, 72_000, 108_000, 144_000],
            side: WrapSide::Right,
            ..layout(WrapMode::Square)
        };
        let changed = doc.edit(start.version(), |tx| {
            tx.set_picture_layout(id, square.clone())
        })?;
        assert!(changed.changes().invalidated.contains(&id));
        let (saved, second) = Package::open(&package.encode(&changed)?)?;
        let loaded = second.snapshot()?;
        assert_eq!(actual(&loaded)?, (&drawing, &square), "{format:?}");
        let undone = doc.undo(changed.version())?;
        assert_eq!(actual(&undone)?, (&drawing, &initial));
        let redone = doc.redo(undone.version())?;
        assert_eq!(actual(&redone)?, (&drawing, &square));
        let new_id = loaded.model().order()[1];
        let inline = second.edit(loaded.version(), |tx| {
            tx.set_picture_layout(new_id, initial.clone())
        })?;
        let roundtrip = Package::open(&saved.encode(&inline)?)?.1.snapshot()?;
        assert_eq!(actual(&roundtrip)?, (&drawing, &initial));
        assert_eq!(actual(&start)?, (&drawing, &initial));
    }
    Ok(())
}

#[test]
fn aligned_anchors_and_layout_errors_are_atomic() -> Result<()> {
    let drawing = image(0, 0)?;
    for format in FORMATS {
        let props = PictureLayout {
            horizontal: HorizontalOrigin::Margin,
            vertical: VerticalOrigin::Page,
            align_x: Some(AnchorAlign::Center),
            align_y: Some(AnchorAlign::End),
            ..layout(WrapMode::Square)
        };
        let (package, doc) = Package::open(&create(format, &drawing, &props)?)?;
        let before = doc.snapshot()?;
        assert_eq!(actual(&before)?, (&drawing, &props), "{format:?}");
        let first = before.model().order()[0];
        let id = before.model().order()[1];
        for invalid in [
            PictureLayout {
                contour: vec![(0, 0), (1, 1), (2, 2)],
                ..layout(WrapMode::Tight)
            },
            PictureLayout {
                contour: vec![(0, 0), (1, 1), (2, 1)],
                ..layout(WrapMode::Square)
            },
            PictureLayout {
                side: WrapSide::Left,
                ..layout(WrapMode::Inline)
            },
        ] {
            let result = doc.edit(before.version(), |tx| {
                tx.replace(first, Object::Paragraph("123".into()))?;
                tx.set_picture_layout(id, invalid)
            });
            assert!(matches!(result, Err(ModelError::InvalidLocation)));
            assert_eq!(doc.snapshot()?.version(), before.version());
        }
        let mut positioned = drawing.clone();
        positioned.left_emu = 1;
        let result = doc.edit(before.version(), |tx| {
            tx.replace(id, Object::Drawing(positioned))
        });
        assert!(matches!(result, Err(ModelError::InvalidLocation)));
        assert_eq!(
            actual(&Package::open(&package.encode(&before)?)?.1.snapshot()?)?,
            (&drawing, &props)
        );
    }
    Ok(())
}

fn anchored_layout(locked: bool) -> PictureLayout {
    PictureLayout {
        horizontal: HorizontalOrigin::Character,
        vertical: VerticalOrigin::Line,
        locked,
        ..layout(WrapMode::InFront)
    }
}

fn mixed_docx(class: Conformance) -> Result<Vec<u8>> {
    let (package, doc) = Package::create(FileFormat::Docx(class))?;
    let start = doc.snapshot()?;
    let lead = start.model().order()[0];
    let mut props = start.model().paragraph_properties(lead)?.clone();
    props.breaks.push((1, Break::Page));
    let front = image(1_200, 240_000)?;
    let back = image(3_600, 300_000)?;
    let mixed = doc.edit(start.version(), |tx| {
        tx.replace(lead, Object::Paragraph("1\n2".into()))?;
        tx.set_paragraph_properties(lead, props)?;
        let owner = tx.insert(Object::Paragraph("形式EOC12".into()))?;
        let portrait = DrawingStyle {
            angle: 90 * 60_000,
            flip_x: true,
            ..DrawingStyle::default()
        };
        let inverted = DrawingStyle {
            angle: 180 * 60_000,
            ..DrawingStyle::default()
        };
        for (drawing, byte, layer, style, locked) in [
            (front, 6, 90, portrait, true),
            (back, 9, 10, inverted, false),
        ] {
            let id = tx.insert(Object::Drawing(drawing))?;
            tx.set_picture_layout(id, anchored_layout(locked))?;
            tx.set_picture_anchor(id, owner, byte)?;
            tx.set_picture_layer(id, layer)?;
            tx.set_drawing_style(id, style)?;
        }
        Ok(())
    })?;
    package.encode(&mixed)
}

fn preview(snapshot: &Snapshot) -> Vec<OutputPage> {
    let mut fonts = Fonts::default();
    for font in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(font.into()).unwrap();
    }
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into(), "EOC-Hans".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    paginate(snapshot, &mut fonts, &options).unwrap()
}

fn check_anchored_page(
    snapshot: &Snapshot,
    index: usize,
    text: &str,
    bytes: [usize; 2],
) -> Result<[(i64, i64); 2]> {
    let model = snapshot.model();
    assert_eq!(model.order().len(), 4);
    let owner = model.order()[index];
    let front = model.order()[index + 1];
    let back = model.order()[index + 2];
    let pages = preview(snapshot);
    assert_eq!(pages.len(), 2);
    assert!(pages[1 - index].images.is_empty());
    let page = &pages[index];
    assert_eq!(page.physical as usize, index + 1);
    assert!(page.overflow.is_empty());
    assert_eq!(page.images.len(), 2);
    assert_eq!(
        [page.images[0].object, page.images[1].object],
        [back, front]
    );
    let line = page.lines.iter().find(|line| line.object == owner).unwrap();
    assert_eq!(&line.text[line.line.bytes.clone()], text);
    let mut positions = [(0, 0); 2];
    for (i, id) in [front, back].into_iter().enumerate() {
        assert_eq!(model.picture_anchor(id)?, Some((owner, bytes[i])));
        assert_eq!(model.picture_layer(id)?, Some([90, 10][i]));
        assert_eq!(model.picture_layout(id)?, Some(&anchored_layout(i == 0)));
        let style = model.drawing_style(id)?.unwrap();
        assert_eq!(style.angle, [5_400_000, 10_800_000][i]);
        assert_eq!(style.flip_x, i == 0);
        assert!(!style.flip_y);
        let cluster = line
            .line
            .clusters
            .iter()
            .find(|c| c.bytes.start == bytes[i])
            .unwrap();
        let x = line.x + cluster.start + [1_200, 3_600][i];
        let y = line.baseline - line.line.ascent + [240_000, 300_000][i];
        let printed = page.images[1 - i];
        assert!(!printed.behind);
        assert_eq!((printed.x, printed.y), (x, y));
        assert_eq!((printed.width, printed.height), (720_000, 360_000));
        let inset = if i == 0 { 180_000 } else { 0 };
        assert_eq!(
            printed.bounds,
            WrapRect {
                left: x + inset,
                top: y - inset,
                right: x + 720_000 - inset,
                bottom: y + 360_000 + inset,
            }
        );
        positions[i] = (printed.x, printed.y);
    }
    Ok(positions)
}

#[test]
fn mixed_docx_anchors_follow_utf8_edits_and_page_moves_in_paint_order() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (package, doc) = Package::open(&mixed_docx(class)?)?;
        let xml = std::str::from_utf8(package.part("word/document.xml")?).unwrap();
        let (first, second) = xml.split_once(r#"relativeHeight="10""#).unwrap();
        assert!(first.contains(r#"relativeHeight="90""#));
        assert!(first.contains(r#"rot="5400000""#));
        assert!(second.contains(r#"rot="10800000""#));
        let base = doc.snapshot()?;
        let old = check_anchored_page(&base, 1, "形式EOC12", [6, 9])?;
        let inserted = doc.edit(base.version(), |tx| {
            tx.replace_utf8(
                EditTarget::Object(base.model().order()[1]),
                &[(0..0, "形势")],
            )
        })?;
        let shifted = check_anchored_page(&inserted, 1, "形势形式EOC12", [12, 15])?;
        assert!(shifted[0].0 > old[0].0 && shifted[1].0 > old[1].0);
        let (saved, copy) = Package::open(&package.encode(&inserted)?)?;
        let state = copy.snapshot()?;
        assert_eq!(
            check_anchored_page(&state, 1, "形势形式EOC12", [12, 15])?,
            shifted
        );
        let shortened = copy.edit(state.version(), |tx| {
            tx.replace_utf8(
                EditTarget::Object(state.model().order()[1]),
                &[(13..14, "")],
            )
        })?;
        let reduced = check_anchored_page(&shortened, 1, "形势形式EC12", [12, 14])?;
        assert_eq!(reduced[0], shifted[0]);
        assert!(reduced[1].0 < shifted[1].0);
        let (saved, copy) = Package::open(&saved.encode(&shortened)?)?;
        let state = copy.snapshot()?;
        assert_eq!(
            check_anchored_page(&state, 1, "形势形式EC12", [12, 14])?,
            reduced
        );
        let moved = copy.edit(state.version(), |tx| {
            tx.move_to(state.model().order()[1], 0)
        })?;
        let moved_positions = check_anchored_page(&moved, 0, "形势形式EC12", [12, 14])?;
        assert!(moved_positions[0].1 < reduced[0].1);
        let (saved, copy) = Package::open(&saved.encode(&moved)?)?;
        assert_eq!(
            check_anchored_page(&copy.snapshot()?, 0, "形势形式EC12", [12, 14])?,
            moved_positions
        );
        let rels = "word/_rels/document.xml.rels";
        assert_eq!(saved.part(rels)?, package.part(rels)?);
    }
    Ok(())
}

fn check_inline(snapshot: &Snapshot, text: &str, at: usize) -> Result<(i64, i64)> {
    let model = snapshot.model();
    let &[owner, id] = model.order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(model.object(owner)?, &Object::Paragraph(text.into()));
    assert_eq!(model.picture_anchor(id)?, Some((owner, at)));
    assert_eq!(model.picture_layout(id)?, Some(&layout(WrapMode::Inline)));
    assert_eq!(model.picture_layer(id)?, None);
    let pages = preview(snapshot);
    assert_eq!(pages.len(), 1);
    let page = &pages[0];
    assert!(page.overflow.is_empty());
    assert_eq!(page.images.len(), 1);
    let pic = page.images[0];
    assert_eq!(pic.object, id);
    assert_eq!((pic.width, pic.height), (720_000, 360_000));
    let mut cursor = 0;
    let mut before = None;
    let mut after = None;
    for line in &page.lines {
        assert_eq!(line.object, owner);
        let span = line.source.as_ref().unwrap();
        assert!(!span.is_empty());
        assert_eq!(span.start, cursor);
        assert_eq!(&line.text[line.line.bytes.clone()], &text[span.clone()]);
        assert_eq!(line.baseline, pic.y + pic.height);
        for cluster in &line.line.clusters {
            assert!(!cluster.bytes.is_empty());
            assert_eq!(
                cursor,
                span.start + (cluster.bytes.start - line.line.bytes.start)
            );
            if cursor == at {
                after = Some(line.x + cluster.start);
            }
            let end = cursor + cluster.bytes.len();
            assert_eq!(&line.text[cluster.bytes.clone()], &text[cursor..end]);
            if end == at {
                before = Some(line.x + cluster.start + cluster.advance);
            }
            cursor = end;
        }
        assert_eq!(cursor, span.end);
    }
    assert_eq!(cursor, text.len());
    assert_eq!(before, Some(pic.x));
    assert_eq!(after, Some(pic.x + pic.width));
    Ok((pic.x, pic.y))
}

#[test]
fn inline_docx_picture_advances_text_at_the_baseline_without_a_source_character() -> Result<()> {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let (blank, doc) = Package::create(FileFormat::Docx(class))?;
        let initial = doc.snapshot()?;
        let owner = initial.model().order()[0];
        let drawing = image(0, 0)?;
        let mixed = doc.edit(initial.version(), |tx| {
            tx.replace(owner, Object::Paragraph("形式12EOC".into()))?;
            let id = tx.insert(Object::Drawing(drawing))?;
            tx.set_picture_layout(id, layout(WrapMode::Inline))?;
            tx.set_picture_anchor(id, owner, 7)
        })?;
        let (package, copy) = Package::open(&blank.encode(&mixed)?)?;
        let base = copy.snapshot()?;
        let original = check_inline(&base, "形式12EOC", 7)?;
        let changed = copy.edit(base.version(), |tx| {
            tx.replace_utf8(
                EditTarget::Object(base.model().order()[0]),
                &[(0..0, "形势")],
            )
        })?;
        let shifted = check_inline(&changed, "形势形式12EOC", 13)?;
        assert!(shifted.0 > original.0);
        assert_eq!(shifted.1, original.1);
        let (saved, reopened) = Package::open(&package.encode(&changed)?)?;
        let xml = std::str::from_utf8(saved.part("word/document.xml")?).unwrap();
        assert_eq!(xml.matches("<wp:inline").count(), 1);
        assert!(!xml.contains('\u{fffc}'));
        assert_eq!(
            check_inline(&reopened.snapshot()?, "形势形式12EOC", 13)?,
            shifted
        );
    }
    Ok(())
}
