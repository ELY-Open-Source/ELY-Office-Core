use eoc::doc::{WrapContext, place_picture, text_intervals};
use eoc::model::{
    AnchorAlign, Crop, Drawing, HorizontalOrigin, ModelError, Object, Picture, PictureLayout,
    Section, Shape, Snapshot, VerticalOrigin, WrapMode, WrapSide,
};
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
