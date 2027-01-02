use super::*;
use crate::{FileFormat, OdfVersion, Package, Parts};
use eoc_model::{Crop, Fill, LayerOrder, Picture, Segment, Shadow, SlideId, Stroke, VectorPath};

const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];

fn object(left_emu: i64, top_emu: i64, shape: Shape) -> Drawing {
    Drawing {
        left_emu,
        top_emu,
        width_emu: 360_000,
        height_emu: 180_000,
        shape,
    }
}

fn layers(model: &Model, page: SlideId) -> Result<Vec<ObjectId>> {
    Ok(model
        .slide_layers(page)?
        .into_iter()
        .map(|layer| layer.id)
        .collect())
}

fn same_geometry(first: (&Model, ObjectId), second: (&Model, ObjectId)) -> Result<()> {
    let a = first.0.slide_geometry(first.1)?.corners_emu;
    let b = second.0.slide_geometry(second.1)?.corners_emu;
    for (a, b) in a.into_iter().flatten().zip(b.into_iter().flatten()) {
        assert!((a - b).abs() <= 1.);
    }
    Ok(())
}

#[test]
fn group_layout_resolves_a_turned_scaled_group_and_reattaches_both_ends() -> Result<()> {
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Odp(version))?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let edited = doc.edit(start.version(), |tx| {
            let a = tx.insert_on_slide(page, object(180_000, 0, Shape::Rectangle))?;
            let b = tx.insert_on_slide(page, object(900_000, 180_000, Shape::Ellipse))?;
            let c = tx.insert_on_slide(
                page,
                object(2_160_000, 360_000, Shape::TextBox("27".into())),
            )?;
            tx.connect_objects(a, c)?;
            let pair = tx.model().select_objects(page, &[a, b])?;
            let group = tx.group_objects(&pair)?;
            let selection = tx.model().select_objects(page, &[group])?;
            let Object::Drawing(mut resized) = tx.model().object(group)?.clone() else {
                unreachable!()
            };
            resized.width_emu *= 2;
            resized.height_emu *= 2;
            tx.replace(group, Object::Drawing(resized))?;
            tx.rotate_objects(&selection, 90 * 60_000, None)?;
            tx.move_objects(&selection, [720_000, 1_080_000])?;
            tx.order_objects(&selection, LayerOrder::Front)?;
            tx.set_slide_link(b, Some(page))
        })?;
        let expected = layers(edited.model(), page)?;
        let bytes = package.encode(&edited)?;
        let out = Parts::read(&bytes)?;
        let xml = out.text(CONTENT)?;
        assert!(
            xml.contains("<draw:g ")
                && xml.contains("<draw:rect ")
                && xml.contains("<draw:ellipse ")
        );
        assert!(xml.contains("draw:start-shape=") && xml.contains("draw:end-shape="));
        let (package, doc) = Package::open(&bytes)?;
        let snapshot = doc.snapshot()?;
        let model = snapshot.model();
        let page = model.slides()[0];
        let actual = layers(model, page)?;
        let [text, line, group, first, second] = actual[..] else {
            unreachable!()
        };
        assert_eq!(drawing(model, text)?.shape, Shape::TextBox("27".into()));
        assert_eq!(
            drawing(model, line)?.shape,
            Shape::Connector {
                start: first,
                end: text
            }
        );
        assert_eq!(
            drawing(model, group)?.shape,
            Shape::Group(vec![first, second])
        );
        assert_eq!(drawing(model, first)?.shape, Shape::Rectangle);
        assert_eq!(drawing(model, second)?.shape, Shape::Ellipse);
        assert_eq!(model.slide_link(second)?, Some(page));
        for i in [0, 1, 3, 4] {
            same_geometry((edited.model(), expected[i]), (model, actual[i]))?;
        }
        assert_eq!(
            model.connector_points(line)?,
            edited.model().connector_points(expected[1])?
        );
        let released = doc.edit(snapshot.version(), |tx| {
            let group = tx.model().select_objects(page, &[group])?;
            assert_eq!(tx.split_groups(&group)?.objects, [first, second]);
            tx.reconnect_objects(line, second, text)
        })?;
        let (_, doc) = Package::open(&package.encode(&released)?)?;
        let final_state = doc.snapshot()?;
        let model = final_state.model();
        let [text, line, a, b] = model.order()[..] else {
            unreachable!()
        };
        assert_eq!(
            drawing(model, line)?.shape,
            Shape::Connector {
                start: b,
                end: text
            }
        );
        assert_eq!(model.slide_link(b)?, Some(model.slides()[0]));
        same_geometry((released.model(), first), (model, a))?;
        same_geometry((released.model(), second), (model, b))?;
    }
    Ok(())
}

#[test]
fn adding_stroke_to_a_native_horizontal_line_keeps_the_previous_geometry_and_the_title()
-> Result<()> {
    let mut parts = crate::odf::blank(DocumentApp::Show, OdfVersion::V1_4)?;
    let raw = r#"<draw:line draw:name="L1" svg:x1="2cm" svg:y1="1cm" svg:x2="1cm" svg:y2="1cm"><svg:title>27</svg:title></draw:line>"#;
    let page = format!(
        r#"<draw:page draw:master-page-name="Default">{raw}<draw:rect svg:width="2cm" svg:height="1cm"/></draw:page>"#
    );
    let content = parts.text(CONTENT)?.replace(slides::blank(), &page);
    parts.set(CONTENT, content)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let model = state.model();
    let [line, rectangle] = model.order()[..] else {
        unreachable!()
    };
    assert_eq!(
        bounds(drawing(model, line)?),
        (360_000, 360_000, 360_000, 1)
    );
    let moved = doc.edit(state.version(), |tx| {
        let one = tx.model().select_objects(model.slides()[0], &[rectangle])?;
        tx.move_objects(&one, [0, 720_000])
    })?;
    assert!(
        Parts::read(&package.encode(&moved)?)?
            .text(CONTENT)?
            .contains(raw)
    );
    let style = DrawingStyle {
        stroke: Some(Stroke {
            width_emu: 9_525,
            rgba: [0, 51, 93, 128],
        }),
        ..Default::default()
    };
    let changed = doc.edit(moved.version(), |tx| {
        tx.set_drawing_style(line, style.clone())
    })?;
    let bytes = package.encode(&changed)?;
    let saved = Parts::read(&bytes)?;
    assert!(
        saved
            .text(CONTENT)?
            .contains("<svg:title>27</svg:title></draw:path>")
    );
    let (_, doc) = Package::open(&bytes)?;
    let loaded = doc.snapshot()?;
    let reopened = loaded.model();
    let first = reopened.order()[0];
    assert_eq!(reopened.object(first)?, model.object(line)?);
    assert_eq!(reopened.drawing_style(first)?, Some(&style));
    assert_eq!(reopened.slide_object_settings(first)?.name, "L1");
    Ok(())
}

#[test]
fn projected_line_keeps_its_center_and_stroke_when_the_group_is_scaled_turned_and_moved()
-> Result<()> {
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Odp(version))?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let state = doc.edit(start.version(), |tx| {
            let line = tx.insert_on_slide(
                page,
                Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 914_400,
                    height_emu: 9_525,
                    shape: Shape::Path(VectorPath {
                        segments: vec![Segment::Move([0, 4762]), Segment::Line([914_400, 4762])],
                        even_odd: false,
                    }),
                },
            )?;
            tx.set_drawing_style(
                line,
                DrawingStyle {
                    stroke: Some(Stroke {
                        width_emu: 9_525,
                        rgba: [29, 31, 33, 255],
                    }),
                    ..Default::default()
                },
            )?;
            let oval = tx.insert_on_slide(page, object(90_000, 180_000, Shape::Ellipse))?;
            tx.set_drawing_style(
                oval,
                DrawingStyle {
                    fill: Some(Fill::Solid([0x11, 0x22, 0x33, 128])),
                    stroke: Some(Stroke {
                        width_emu: 12_700,
                        rgba: [5, 10, 15, 255],
                    }),
                    angle: 90 * 60_000,
                    flip_x: true,
                    ..Default::default()
                },
            )?;
            let both = tx.model().select_objects(page, &[line, oval])?;
            let group = tx.group_objects(&both)?;
            let Object::Drawing(mut value) = tx.model().object(group)?.clone() else {
                unreachable!()
            };
            value.width_emu *= 2;
            value.height_emu *= 2;
            tx.replace(group, Object::Drawing(value))?;
            let selection = tx.model().select_objects(page, &[group])?;
            tx.rotate_objects(&selection, 90 * 60_000, None)?;
            tx.set_slide_link(line, Some(page))
        })?;
        let [_, source_line, source_oval] = layers(state.model(), page)?[..] else {
            unreachable!()
        };
        let bytes = package.encode(&state)?;
        let raw = Parts::read(&bytes)?;
        assert!(
            raw.text(CONTENT)?
                .contains(r#"svg:d="M0 9524 L1828800 9524""#)
        );
        let (package, doc) = Package::open(&bytes)?;
        let open = doc.snapshot()?;
        let model = open.model();
        let page = model.slides()[0];
        let [group, line, oval] = layers(model, page)?[..] else {
            unreachable!()
        };
        assert_eq!(model.slide_link(line)?, Some(page));
        assert_eq!(
            drawing(model, line)?.shape,
            Shape::Path(VectorPath {
                even_odd: false,
                segments: vec![Segment::Move([0, 9524]), Segment::Line([1_828_800, 9524])]
            })
        );
        let line_style = model.drawing_style(line)?.unwrap();
        // PowerPoint 16.0.20625 printed a line of 3 pt in groups enlarged by 2, by 0.5 and by 1.5 in one
        // direction: it was 3 pt wide in all of them.
        assert_eq!(
            line_style.stroke,
            Some(Stroke {
                width_emu: 9_525,
                rgba: [29, 31, 33, 255]
            })
        );
        assert_eq!(line_style.angle, 90 * 60_000);
        let style = model.drawing_style(oval)?.unwrap();
        assert_eq!(style.fill, Some(Fill::Solid([0x11, 0x22, 0x33, 128])));
        assert_eq!(style.opacity, 255);
        assert_eq!(
            style.stroke,
            Some(Stroke {
                width_emu: 12_700,
                rgba: [5, 10, 15, 255]
            })
        );
        same_geometry((state.model(), source_line), (model, line))?;
        same_geometry((state.model(), source_oval), (model, oval))?;
        let moved = doc.edit(open.version(), |tx| {
            let group = tx.model().select_objects(page, &[group])?;
            tx.move_objects(&group, [360_000, 180_000])
        })?;
        let (_, doc) = Package::open(&package.encode(&moved)?)?;
        let after = doc.snapshot()?;
        let output = after.model();
        let [_, other, oval] = layers(output, output.slides()[0])?[..] else {
            unreachable!()
        };
        same_geometry((moved.model(), line), (output, other))?;
        assert_eq!(drawing(output, other)?.shape, drawing(model, line)?.shape);
        assert_eq!(output.drawing_style(other)?, Some(line_style));
        assert_eq!(output.drawing_style(oval)?, Some(style));
    }
    Ok(())
}

#[test]
fn graphic_properties_are_local_to_a_locked_hidden_object_and_remain_editable_after_unlocking()
-> Result<()> {
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Odp(version))?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let style = DrawingStyle {
            fill: Some(Fill::Solid([23, 42, 55, 203])),
            stroke: Some(Stroke {
                width_emu: 19_753,
                rgba: [11, 22, 33, 143],
            }),
            shadow: Some(Shadow {
                offset_emu: [-8_341, 21_345],
                blur_emu: 0,
                rgba: [12, 20, 40, 201],
                ..Shadow::default()
            }),
            angle: 31 * 60_000,
            flip_x: true,
            ..Default::default()
        };
        let added = doc.edit(start.version(), |tx| {
            let id = tx.insert_on_slide(page, object(-101, 500_001, Shape::Rectangle))?;
            tx.insert_on_slide(page, object(500_000, 500_000, Shape::Rectangle))?;
            tx.set_drawing_style(id, style.clone())?;
            tx.set_slide_object_settings(
                id,
                SlideObjectSettings {
                    name: "R1".into(),
                    lock_position: true,
                    lock_size: true,
                    hidden: true,
                    ..Default::default()
                },
            )
        })?;
        let bytes = package.encode(&added)?;
        let (package, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let [id, second] = model.order()[..] else {
            unreachable!()
        };
        let settings = model.slide_object_settings(id)?;
        assert_eq!(settings.name, "R1");
        assert!(settings.hidden && settings.lock_position && settings.lock_size);
        assert!(model.slide_geometry(id)?.visible_bounds.is_none());
        assert_eq!(model.drawing_style(id)?, Some(&style));
        same_geometry((added.model(), added.model().order()[0]), (model, id))?;
        assert_eq!(
            model.slide_object_settings(second)?,
            &SlideObjectSettings::default()
        );
        assert!(model.drawing_style(second)?.is_none());
        let selection = model.select_objects(model.slides()[0], &[id])?;
        assert!(
            doc.edit(state.version(), |tx| tx.move_objects(&selection, [0, 21]))
                .is_err()
        );
        let moved = doc.edit(state.version(), |tx| {
            tx.lock_objects(&selection, false, false)?;
            tx.set_slide_object_settings(id, SlideObjectSettings::default())?;
            tx.move_objects(&selection, [0, 21])
        })?;
        let (_, doc) = Package::open(&package.encode(&moved)?)?;
        let current = doc.snapshot()?;
        let saved = current.model();
        let [a, b] = saved.order()[..] else {
            unreachable!()
        };
        assert_eq!(
            saved.slide_object_settings(a)?,
            &SlideObjectSettings::default()
        );
        assert!(saved.slide_geometry(a)?.visible_bounds.is_some());
        assert_eq!(saved.drawing_style(a)?, Some(&style));
        assert!(saved.drawing_style(b)?.is_none());
        same_geometry((moved.model(), id), (saved, a))?;
    }
    Ok(())
}

#[test]
fn linked_images_survive_page_copy_media_replacement_and_removal_of_the_source() -> Result<()> {
    const IMAGE: &[u8] =
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="5" height="3"><circle r="1"/></svg>"#;
    const OTHER: &[u8] =
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="6" height="4"><circle r="2"/></svg>"#;
    let a = eoc_render::picture_data(IMAGE.into())?;
    let b = eoc_render::picture_data(OTHER.into())?;
    for version in VERSIONS {
        let (package, doc) = Package::create(FileFormat::Odp(version))?;
        let start = doc.snapshot()?;
        let page = start.model().slides()[0];
        let added = doc.edit(start.version(), |tx| {
            let dest = tx.insert_slide(1)?;
            let pic = tx.insert_on_slide(
                page,
                object(
                    0,
                    101,
                    Shape::Picture(Picture {
                        data: a.clone(),
                        crop: Crop::new(1, 5, 20, 50)?,
                        alt_text: "1".into(),
                    }),
                ),
            )?;
            tx.insert_on_slide(page, object(400_000, 200, Shape::TextBox("27".into())))?;
            tx.set_slide_link(pic, Some(dest))
        })?;
        let bytes = package.encode(&added)?;
        let (package, doc) = Package::open(&bytes)?;
        let prior = doc.snapshot()?;
        let model = prior.model();
        let [first, dest] = model.slides()[..] else {
            unreachable!()
        };
        let inserted = doc.edit(prior.version(), |tx| {
            let copy = tx.duplicate_slide(first)?;
            let ids = tx.model().page_objects()?.remove(&copy).unwrap();
            let [image, text] = ids[..] else {
                unreachable!()
            };
            let mut next = object(
                360_000,
                10,
                Shape::Picture(Picture {
                    data: b.clone(),
                    crop: Crop::new(100, 200, 300, 400)?,
                    alt_text: "2".into(),
                }),
            );
            next.width_emu = 720_000;
            tx.replace(image, Object::Drawing(next))?;
            tx.set_slide_link(image, Some(copy))?;
            tx.replace(
                text,
                Object::Drawing(object(400_000, 300, Shape::TextBox("42".into()))),
            )?;
            let selection = tx.model().select_objects(copy, &[text])?;
            tx.order_objects(&selection, LayerOrder::Back)?;
            tx.remove_slide(first)?;
            tx.move_slide(dest, 0)
        })?;
        let bytes = package.encode(&inserted)?;
        let (_, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let [text, image] = model.order()[..] else {
            unreachable!()
        };
        assert_eq!(drawing(model, text)?.shape, Shape::TextBox("42".into()));
        assert_eq!(drawing(model, image)?.width_emu, 720_000);
        assert_eq!(model.slide_link(image)?, Some(model.slides()[1]));
        let Shape::Picture(pic) = &drawing(model, image)?.shape else {
            unreachable!()
        };
        assert_eq!(pic.data.bytes(), OTHER);
        assert_eq!(pic.alt_text, "2");
        assert_eq!(pic.crop, Crop::new(100, 200, 300, 400)?);
        let Shape::Picture(original) = &drawing(prior.model(), prior.model().order()[0])?.shape
        else {
            unreachable!()
        };
        assert_eq!(original.data.bytes(), IMAGE);
    }
    Ok(())
}

#[test]
fn turned_members_of_a_stretched_group_are_exact_and_unmapped_paint_is_not_silently_flattened()
-> Result<()> {
    let (package, doc) = Package::create(FileFormat::Odp(OdfVersion::V1_4))?;
    let original = doc.snapshot()?;
    let page = original.model().slides()[0];
    let state = doc.edit(original.version(), |tx| {
        let a = tx.insert_on_slide(page, object(0, 0, Shape::Rectangle))?;
        let b = tx.insert_on_slide(page, object(720_000, 720_000, Shape::Ellipse))?;
        let one = tx.model().select_objects(page, &[a])?;
        tx.rotate_objects(&one, 45 * 60_000, None)?;
        let pair = tx.model().select_objects(page, &[a, b])?;
        let group = tx.group_objects(&pair)?;
        let Object::Drawing(mut shape) = tx.model().object(group)?.clone() else {
            unreachable!()
        };
        shape.width_emu *= 2;
        tx.replace(group, Object::Drawing(shape))
    })?;
    // ODP has no scale of a group. Every member is written with the size, place and angle that
    // PowerPoint gives it, so the file shows the same without any loss.
    let (_, copy) = Package::open(&package.encode(&state)?)?;
    let saved = copy.snapshot()?;
    let (old, new) = (state.model(), saved.model());
    let [shown, read] = [old, new].map(|model| layers(model, model.slides()[0]));
    let (shown, read) = (shown?, read?);
    assert_eq!((shown.len(), read.len()), (3, 3));
    // The frame of a group is never drawn. In ODP it is just as large as the members.
    let edges = |id| {
        let r = new.slide_geometry(id)?.bounds;
        let (right, bottom) = (r.width_emu as i64, r.height_emu as i64);
        Ok::<_, Error>([
            r.left_emu,
            r.top_emu,
            r.left_emu + right,
            r.top_emu + bottom,
        ])
    };
    let [frame, a, b] = [edges(read[0])?, edges(read[1])?, edges(read[2])?];
    let outer = [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ];
    assert_eq!(frame, outer);
    for (&own, &other) in shown.iter().zip(&read).skip(1) {
        same_geometry((old, own), (new, other))?;
        let ((a, placed), (b, kept)) = (old.project_drawing(own)?, new.project_drawing(other)?);
        assert_eq!((a.width_emu, a.height_emu), (b.width_emu, b.height_emu));
        assert_eq!(placed.angle, kept.angle);
    }
    // The member turned by 45 degrees takes the factor along its height, the level one its width.
    let size = |id| {
        let (drawing, _) = new.project_drawing(id)?;
        Ok::<_, Error>((drawing.width_emu, drawing.height_emu))
    };
    assert_eq!(size(read[1])?, (360_000, 360_000));
    assert_eq!(size(read[2])?, (720_000, 180_000));
    let reverted = doc.undo(state.version())?;
    let styled = doc.edit(reverted.version(), |tx| {
        let id = tx.insert_on_slide(page, object(180_000, 0, Shape::Rectangle))?;
        tx.set_drawing_style(
            id,
            DrawingStyle {
                shadow: Some(Shadow {
                    offset_emu: [1, 2],
                    blur_emu: 125,
                    rgba: [3, 4, 5, 255],
                    ..Shadow::default()
                }),
                ..Default::default()
            },
        )
    })?;
    assert_eq!(package.encode(&styled), Err(Error::Unrepresentable));
    let reverted = doc.undo(styled.version())?;
    let opacity = doc.edit(reverted.version(), |tx| {
        let id = tx.insert_on_slide(page, object(180_000, 0, Shape::Rectangle))?;
        tx.set_drawing_style(
            id,
            DrawingStyle {
                opacity: 203,
                fill: Some(Fill::Solid([11, 22, 33, 190])),
                stroke: Some(Stroke {
                    width_emu: 12_700,
                    rgba: [11, 22, 33, 255],
                }),
                ..Default::default()
            },
        )
    })?;
    assert_eq!(package.encode(&opacity), Err(Error::Unrepresentable));
    let reverted = doc.undo(opacity.version())?;
    assert_eq!(reverted.content_id(), original.content_id());
    assert_eq!(
        package.part(CONTENT)?,
        Parts::read(&package.encode(&reverted)?)?.bytes(CONTENT)?
    );
    Ok(())
}

#[test]
fn standard_glue_points_are_numbered_clockwise_and_own_ones_are_kept() -> Result<()> {
    use eoc_model::ConnectionSite::*;
    for version in VERSIONS {
        let mut parts = crate::odf::blank(DocumentApp::Show, version)?;
        let line = |id: &str, from: &str, to: &str| {
            format!(
                r#"<draw:connector draw:name="{id}" draw:type="line" draw:start-shape="a" draw:end-shape="b"{from}{to} svg:x1="1cm" svg:y1="1cm" svg:x2="2cm" svg:y2="1cm"/>"#
            )
        };
        let start = |n| format!(r#" draw:start-glue-point="{n}""#);
        let end = |n| format!(r#" draw:end-glue-point="{n}""#);
        let lines = [
            line("1", &start(1), &end(3)),
            line("2", &start(4), ""),
            line("3", "", &end(0)),
        ]
        .concat();
        let page = format!(
            r#"<draw:page draw:master-page-name="Default"><draw:rect xml:id="a" svg:x="0cm" svg:y="0cm" svg:width="2cm" svg:height="1cm"><draw:glue-point draw:id="4" svg:x="20%" svg:y="10%"/></draw:rect><draw:ellipse xml:id="b" svg:x="5cm" svg:y="0cm" svg:width="2cm" svg:height="1cm"/>{lines}</draw:page>"#
        );
        let content = parts.text(CONTENT)?.replace(slides::blank(), &page);
        parts.set(CONTENT, content)?;
        let (package, document) = Package::open(&parts.encode()?)?;
        let opened = document.snapshot()?;
        let model = opened.model();
        let &[a, b, first, second, third] = model.order() else {
            unreachable!()
        };
        let sites = |id| model.slide_object_settings(id).map(|s| s.connection);
        assert_eq!(sites(first)?, [Some(Site(3)), Some(Site(2))]);
        assert_eq!(sites(second)?, [Some(Unplaced(4)), None]);
        assert_eq!(sites(third)?, [None, Some(Site(0))]);
        assert_eq!(
            model.connector_points(first)?,
            [[720_000., 180_000.], [1_800_000., 180_000.]]
        );
        let changed = document.edit(opened.version(), |tx| {
            let page = tx.model().slides()[0];
            let selected = tx.model().select_objects(page, &[a])?;
            tx.move_objects(&selected, [0, 720_000])?;
            tx.attach_connector(third, [Some(2), Some(4)])?;
            tx.reconnect_objects(first, b, a)
        })?;
        let saved = Parts::read(&package.encode(&changed)?)?;
        let xml = saved.text(CONTENT)?;
        let glue = |name: &str| {
            let tag = xml
                .split("<draw:connector")
                .find(|s| s.contains(name))
                .unwrap();
            let tag = &tag[..tag.find('>').unwrap()];
            ["start", "end"].map(|side| {
                let key = format!(r#"draw:{side}-glue-point=""#);
                tag.split(&key)
                    .nth(1)
                    .map(|s| s[..s.find('"').unwrap()].to_owned())
            })
        };
        assert_eq!(glue(r#"draw:name="1""#), [None, None]);
        assert_eq!(glue(r#"draw:name="2""#), [Some("4".into()), None]);
        assert_eq!(
            glue(r#"draw:name="3""#),
            [Some("2".into()), Some("2".into())]
        );
        let reopened = Package::open(&saved.encode()?)?.1.snapshot()?;
        for (&old, &new) in changed.model().order().iter().zip(reopened.model().order()) {
            assert_eq!(
                changed.model().slide_object_settings(old)?,
                reopened.model().slide_object_settings(new)?
            );
        }
        // The corner sites of an ellipse have no standard glue point.
        let corner = document.edit(changed.version(), |tx| {
            tx.attach_connector(third, [None, Some(5)])
        })?;
        assert!(matches!(
            package.encode(&corner),
            Err(Error::Unrepresentable)
        ));
    }
    Ok(())
}
