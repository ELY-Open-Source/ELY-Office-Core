use eoc::model::{
    Crop, DocumentId, Drawing, DrawingStyle, Format, ModelError, Object, ObjectId, Picture,
    Placeholder, PlaceholderKind, Shadow, Shape, SlideDesign, SlideRect, SlideSize, Snapshot,
    Style, Transaction,
};
use eoc::render::{DeviceRect, DisplayList, Draw, Viewport, picture_data};
use eoc::text::Fonts;
use eoc::{Frame, Position, RepaintReason, SelectMode, Session, View};

use super::{PX, latin, layout};

const AREA: DeviceRect = DeviceRect {
    x: 0,
    y: 0,
    width: 400,
    height: 300,
};

fn at(left: u64, top: u64, width: u64, height: u64, shape: Shape) -> Drawing {
    Drawing {
        left_emu: (left * PX) as i64,
        top_emu: (top * PX) as i64,
        width_emu: width * PX,
        height_emu: height * PX,
        shape,
    }
}

/// An uncompressed picture with a different color in every column.
fn bitmap() -> Vec<u8> {
    let (width, height) = (16_u32, 8_u32);
    let mut bytes = b"BM".to_vec();
    let size = 54 + width * height * 4;
    for value in [
        size,
        0,
        54,
        40,
        width,
        height,
        1 | 32 << 16,
        0,
        0,
        0,
        0,
        0,
        0,
    ] {
        bytes.extend(value.to_le_bytes());
    }
    for index in 0..width * height {
        bytes.extend([(index % width * 16) as u8, 90, 200, 255]);
    }
    bytes
}

/// Text, picture, shape with a shadow, group of two, and a connector, from back to front.
struct Slide {
    session: Session<'static>,
    id: DocumentId,
    view: View,
    fonts: Fonts,
    draws: Vec<Draw>,
    text: ObjectId,
    picture: ObjectId,
    shape: ObjectId,
    member: ObjectId,
    group: ObjectId,
    line: ObjectId,
}

fn draw(id: ObjectId) -> Draw {
    Draw::Drawing {
        id,
        angle: 0,
        rgba: [40, 80, 160, 255],
    }
}

fn pixels(list: &DisplayList) -> Vec<u8> {
    list.paint(AREA, 400 * 300 * 4).unwrap().pixels().to_vec()
}

impl Slide {
    fn new() -> Self {
        let mut model = eoc::model::Model::default();
        let page = model.begin_slide().unwrap();
        model
            .set_slide_size(SlideSize {
                width_emu: 400 * PX,
                height_emu: 300 * PX,
            })
            .unwrap();
        let picture = Picture {
            data: picture_data(bitmap().into()).unwrap(),
            crop: Crop::default(),
            alt_text: String::new(),
        };
        let mut add = |drawing| model.insert_on_slide(page, drawing).unwrap();
        let text = add(at(10, 10, 200, 40, Shape::TextBox("EOC".into())));
        let picture = add(at(220, 10, 160, 80, Shape::Picture(picture)));
        let shape = add(at(20, 120, 60, 40, Shape::Ellipse));
        let member = add(at(150, 120, 40, 40, Shape::Rectangle));
        let other = add(at(210, 140, 40, 40, Shape::Ellipse));
        let group = add(at(150, 120, 100, 60, Shape::Group(vec![member, other])));
        let line = add(at(
            80,
            140,
            70,
            1,
            Shape::Connector {
                start: shape,
                end: group,
            },
        ));
        let shadow = DrawingStyle {
            shadow: Some(Shadow {
                offset_emu: [6 * PX as i64; 2],
                blur_emu: 4 * PX,
                rgba: [0, 0, 0, 200],
                ..Shadow::default()
            }),
            ..DrawingStyle::default()
        };
        model.set_drawing_style(shape, shadow).unwrap();
        let mut session = Session::default();
        let id = session.add_document(model, None).unwrap();
        let mut view = session.attach_view(id, layout(400, 300)).unwrap();
        view.set_viewport(Viewport::new(400, 300, 1., 1.).unwrap());
        let mut fonts = Fonts::default();
        fonts.load_file(&latin()).unwrap();
        Self {
            session,
            id,
            view,
            fonts,
            // The member is also drawn on its own, as it is while only it is animated.
            draws: [text, picture, shape, group, line, member].map(draw).into(),
            text,
            picture,
            shape,
            member,
            group,
            line,
        }
    }

    fn fresh(&mut self) -> Frame {
        self.session
            .view_frame(&mut self.view, &self.draws, &mut self.fonts)
            .unwrap()
    }

    /// The next frame, which must equal one that was built from nothing.
    fn follow(&mut self, base: &Frame) -> Frame {
        let fresh = self.fresh();
        let next = self
            .session
            .next_view_frame(&mut self.view, &self.draws, &mut self.fonts, base)
            .unwrap();
        self.session.check_frame(&self.view, next.key()).unwrap();
        assert_eq!(next.key().version, fresh.key().version);
        assert_eq!(next.list().commands(), fresh.list().commands());
        assert_eq!(next.list().notices(), fresh.list().notices());
        assert!(pixels(next.list()) == pixels(fresh.list()));
        next
    }

    fn edit(&self, apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>) -> Snapshot {
        let document = self.session.document(self.id).unwrap();
        let version = document.snapshot().unwrap().version();
        document.edit(version, apply).unwrap()
    }

    fn move_by(tx: &mut Transaction<'_>, id: ObjectId, pixels: i64) -> Result<(), ModelError> {
        let Object::Drawing(drawing) = tx.model().object(id)? else {
            return Err(ModelError::MissingObject(id));
        };
        let mut moved = drawing.clone();
        moved.left_emu += pixels * PX as i64;
        tx.replace(id, Object::Drawing(moved))
    }
}

#[test]
fn typing_redraws_the_edited_text_box_and_takes_over_the_rest() {
    let mut slide = Slide::new();
    let first = slide.fresh();
    assert_eq!(first.list().reused(), 0);
    let same = slide.follow(&first);
    assert_eq!(same.list().reused(), 6);
    let target = eoc::EditTarget::Object(slide.text);
    let version = first.key().version;
    let (view, end) = (&mut slide.view, Position::Utf8(3));
    slide
        .session
        .select_text(view, version, target, end, SelectMode::Replace)
        .unwrap();
    let mut base = same;
    for _ in 0..3 {
        let version = base.key().version;
        slide
            .session
            .type_text(&mut slide.view, version, "E")
            .unwrap();
        let next = slide.follow(&base);
        assert_eq!(next.list().reused(), 5);
        assert!(pixels(next.list()) != pixels(base.list()));
        let changed = next.changes_since(&base).unwrap();
        assert_eq!((changed.full, changed.regions.len()), (None, 1));
        base = next;
    }
    // Leaving the first frame does not take the shared pictures from the last one.
    let kept = pixels(base.list());
    drop(first);
    assert!(kept == pixels(base.list()));
}

#[test]
fn changes_that_reach_other_objects_redraw_those_too() {
    let mut slide = Slide::new();
    let mut base = slide.fresh();
    let (picture, shape, member, group) = (slide.picture, slide.shape, slide.member, slide.group);
    type Edit = Box<dyn FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>>;
    let cases: [(&str, usize, Edit); 5] = [
        (
            "picture",
            5,
            Box::new(move |tx| Slide::move_by(tx, picture, -9)),
        ),
        // The connector starts at the shape.
        (
            "shape",
            4,
            Box::new(move |tx| Slide::move_by(tx, shape, 12)),
        ),
        // The group holds the member and the connector ends at the group.
        (
            "member",
            3,
            Box::new(move |tx| Slide::move_by(tx, member, 5)),
        ),
        (
            "group",
            3,
            Box::new(move |tx| {
                let style = DrawingStyle {
                    opacity: 90,
                    ..DrawingStyle::default()
                };
                tx.set_drawing_style(group, style)
            }),
        ),
        ("nothing", 6, Box::new(|_| Ok(()))),
    ];
    for (name, reused, edit) in cases {
        slide.edit(edit);
        let next = slide.follow(&base);
        assert_eq!(next.list().reused(), reused, "{name}");
        assert_eq!(
            pixels(next.list()) == pixels(base.list()),
            name == "nothing",
            "{name}"
        );
        base = next;
    }
    // A shared style reaches only the objects that use it.
    let (text, line) = (slide.text, slide.line);
    let mut style = None;
    slide.edit(|tx| {
        let id = tx.insert_style(Style::default())?;
        style = Some(id);
        tx.set_style(text, Some(id))
    });
    base = slide.follow(&base);
    slide.edit(|tx| {
        let format = Format {
            font_size_hundredths_pt: std::num::NonZeroU32::new(2400),
            ..Format::default()
        };
        let large = Style {
            format,
            ..Style::default()
        };
        tx.update_style(style.unwrap(), large)
    });
    let next = slide.follow(&base);
    assert_eq!(next.list().reused(), 5);
    assert!(pixels(next.list()) != pixels(base.list()));
    let undone = slide.session.document(slide.id).unwrap();
    undone.undo(next.key().version).unwrap();
    assert_eq!(slide.follow(&next).list().reused(), 5);
    // Another order and another tint of the same objects.
    slide.draws.swap(0, 2);
    let base = slide.fresh();
    slide.draws.swap(1, 3);
    if let Draw::Drawing { rgba, .. } = &mut slide.draws[4] {
        *rgba = [200, 0, 0, 255];
    }
    assert_eq!(
        slide.draws[4],
        Draw::Drawing {
            id: line,
            angle: 0,
            rgba: [200, 0, 0, 255]
        }
    );
    assert_eq!(slide.follow(&base).list().reused(), 5);
}

#[test]
fn changes_that_can_reach_everything_redraw_everything() {
    let mut slide = Slide::new();
    let base = slide.fresh();
    slide.edit(|tx| {
        let mut design = SlideDesign::default();
        let number = Placeholder {
            kind: PlaceholderKind::SlideNumber,
            index: None,
        };
        let frame = SlideRect {
            left_emu: 0,
            top_emu: 0,
            width_emu: 20 * PX,
            height_emu: 20 * PX,
        };
        design.defaults.placeholder_frames.insert(number, frame);
        tx.set_slide_design(design)
    });
    let next = slide.follow(&base);
    assert_eq!(next.list().reused(), 0);
    let changed = next.changes_since(&base).unwrap();
    assert_eq!(changed.full, Some(RepaintReason::DocumentStructure));

    let view = Viewport::new(400, 300, 0.5, 1.).unwrap();
    slide.view.set_viewport(view);
    let zoomed = slide.follow(&next);
    assert_eq!(zoomed.list().reused(), 0);
    slide.session.resources_changed().unwrap();
    assert_eq!(slide.follow(&zoomed).list().reused(), 0);
}
