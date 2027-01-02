use eoc_model::{
    AlignTo, Crop, DiagnosticKind, Document, Drawing, DrawingStyle, LayerOrder, Location,
    MatchSize, Model, ModelError, Object, ObjectId, Picture, PictureData, Shadow, Shape,
    SlideAlign, SlideAxis, SlideGuide, SlideId, SlideObjectSettings, SlideRect, SlideSize,
    SlideSnap, Stroke,
};

type Result<T> = std::result::Result<T, ModelError>;

fn rect(left_emu: i64, top_emu: i64, width_emu: u64, height_emu: u64) -> SlideRect {
    SlideRect {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
    }
}

fn shape(bounds: SlideRect, shape: Shape) -> Object {
    Object::Drawing(Drawing {
        left_emu: bounds.left_emu,
        top_emu: bounds.top_emu,
        width_emu: bounds.width_emu,
        height_emu: bounds.height_emu,
        shape,
    })
}

fn drawing(model: &Model, id: ObjectId) -> Result<&Drawing> {
    match model.object(id)? {
        Object::Drawing(d) => Ok(d),
        _ => Err(ModelError::InvalidLocation),
    }
}

fn layers(model: &Model, page: SlideId) -> Result<Vec<ObjectId>> {
    Ok(model
        .slide_layers(page)?
        .into_iter()
        .map(|layer| layer.id)
        .collect())
}

fn page() -> Result<(Model, SlideId, [ObjectId; 3])> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let a = model.insert(shape(rect(10, 10, 20, 30), Shape::Rectangle))?;
    let b = model.insert(shape(rect(45, 90, 40, 10), Shape::Ellipse))?;
    let c = model.insert(shape(rect(170, 180, 30, 20), Shape::TextBox("27".into())))?;
    Ok((model, page, [a, b, c]))
}

#[test]
fn selections_validate_the_owner_and_do_not_outlive_removed_objects() -> Result<()> {
    let (mut model, first, [a, b, c]) = page()?;
    let other = model.begin_slide()?;
    let d = model.insert(shape(rect(0, 0, 10, 10), Shape::Rectangle))?;
    let (_, foreign, [x, ..]) = page()?;
    assert_eq!(
        model.select_objects(first, &[a, a]),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(
        model.select_objects(first, &[a, d]),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(
        model.select_objects(foreign, &[x]),
        Err(ModelError::MissingSlide(foreign))
    );
    assert_eq!(
        model.select_objects(first, &[x]),
        Err(ModelError::MissingObject(x))
    );
    let selected = model.select_objects(first, &[b, a])?;
    assert_eq!(selected.slide(), first);
    assert_eq!(selected.objects(), [b, a]);
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let after = doc.edit(start.version(), |tx| {
        assert_eq!(tx.connect_objects(a, d), Err(ModelError::InvalidLocation));
        tx.remove(a)?;
        assert_eq!(
            tx.move_objects(&selected, [45, 99]),
            Err(ModelError::MissingObject(a))
        );
        Ok(())
    })?;
    assert_eq!(layers(after.model(), first)?, [b, c]);
    assert_eq!(layers(after.model(), other)?, [d]);
    assert_eq!(after.model().object(b)?, start.model().object(b)?);
    let restored = doc.undo(after.version())?;
    assert_eq!(layers(restored.model(), first)?, [a, b, c]);
    Ok(())
}

#[test]
fn distribution_uses_equal_gaps_and_alignment_uses_the_transformed_frame() -> Result<()> {
    let (mut model, slide, [a, b, c]) = page()?;
    model.set_slide_size(SlideSize {
        width_emu: 400,
        height_emu: 240,
    })?;
    let all = model.select_objects(slide, &[c, a, b])?;
    let center = model.select_objects(slide, &[b])?;
    let doc = Document::new(model)?;
    let first = doc.snapshot()?;
    let spaced = doc.edit(first.version(), |tx| {
        tx.distribute_objects(&all, SlideAxis::Horizontal)?;
        tx.distribute_objects(&all, SlideAxis::Vertical)
    })?;
    assert_eq!(
        spaced.model().slide_geometry(b)?.bounds,
        rect(80, 105, 40, 10)
    );
    for id in [a, c] {
        assert_eq!(spaced.model().object(id)?, first.model().object(id)?);
    }
    let aligned = doc.edit(spaced.version(), |tx| {
        tx.rotate_objects(&center, 90 * 60_000, None)?;
        assert_eq!(tx.model().slide_geometry(b)?.bounds, rect(95, 90, 10, 40));
        tx.align_objects(&all, SlideAlign::Right, AlignTo::Selection)?;
        tx.align_objects(&all, SlideAlign::Middle, AlignTo::First)
    })?;
    assert_eq!(
        aligned.model().slide_geometry(a)?.bounds,
        rect(180, 175, 20, 30)
    );
    assert_eq!(
        aligned.model().slide_geometry(b)?.bounds,
        rect(190, 170, 10, 40)
    );
    let resized = doc.edit(aligned.version(), |tx| {
        tx.match_object_size(&all, MatchSize::Width)?;
        tx.match_object_size(&all, MatchSize::Height)?;
        tx.align_objects(&center, SlideAlign::Center, AlignTo::Slide)?;
        tx.align_objects(&center, SlideAlign::Middle, AlignTo::Slide)
    })?;
    assert_eq!(
        resized.model().slide_geometry(b)?.bounds,
        rect(190, 105, 20, 30)
    );
    assert_eq!(drawing(resized.model(), a)?.width_emu, 30);
    assert_eq!(
        drawing(resized.model(), c)?.shape,
        Shape::TextBox("27".into())
    );
    assert_eq!(
        doc.undo(resized.version())?.content_id(),
        aligned.content_id()
    );
    Ok(())
}

#[test]
fn guides_grid_and_object_edges_are_independent_on_negative_coordinates() -> Result<()> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let a = model.insert(shape(rect(-30, 12, 20, 20), Shape::Rectangle))?;
    let b = model.insert(shape(rect(0, 10, 40, 20), Shape::Ellipse))?;
    let selected = model.select_objects(slide, &[a])?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let snapped = doc.edit(start.version(), |tx| {
        assert_eq!(tx.add_slide_guide(slide, SlideGuide::Vertical(-24))?, 0);
        assert_eq!(tx.add_slide_guide(slide, SlideGuide::Horizontal(35))?, 1);
        tx.move_slide_guide(slide, 0, -25)?;
        let guides = SlideSnap {
            guides: true,
            tolerance_emu: 2,
            ..Default::default()
        };
        assert_eq!(tx.snap_objects(&selected, [7, 4], guides)?, [5, 3]);
        let grid = SlideSnap {
            grid_emu: Some(10),
            tolerance_emu: 5,
            ..Default::default()
        };
        assert_eq!(tx.snap_objects(&selected, [0, 0], grid)?, [-5, -5]);
        let objects = SlideSnap {
            objects: true,
            tolerance_emu: 2,
            ..Default::default()
        };
        assert_eq!(tx.snap_objects(&selected, [8, 1], objects)?, [10, 0]);
        tx.remove_slide_guide(slide, 1)?;
        assert_eq!(
            tx.remove_slide_guide(slide, 1),
            Err(ModelError::InvalidPosition { index: 1, len: 1 })
        );
        Ok(())
    })?;
    assert_eq!(
        snapped.model().slide_geometry(a)?.bounds,
        rect(-20, 10, 20, 20)
    );
    assert_eq!(
        snapped.model().slide_guides(slide)?,
        [SlideGuide::Vertical(-25)]
    );
    assert_eq!(snapped.model().object(b)?, start.model().object(b)?);
    assert!(snapped.changes().slides.contains(&slide));
    let undone = doc.undo(snapped.version())?;
    assert!(undone.model().slide_guides(slide)?.is_empty());
    assert_eq!(
        doc.redo(undone.version())?.content_id(),
        snapped.content_id()
    );
    Ok(())
}

#[test]
fn relative_stacking_keeps_unselected_order_and_groups_use_the_frontmost_slot() -> Result<()> {
    let (mut model, slide, [a, b, c]) = page()?;
    let d = model.insert(shape(rect(0, 0, 10, 10), Shape::Rectangle))?;
    let e = model.insert(shape(rect(2, 2, 20, 10), Shape::Rectangle))?;
    let chosen = model.select_objects(slide, &[d, b])?;
    let pair = model.select_objects(slide, &[c, a])?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let reordered = doc.edit(start.version(), |tx| {
        for (order, expected) in [
            (LayerOrder::Forward, [a, c, b, e, d]),
            (LayerOrder::Backward, [a, b, c, d, e]),
            (LayerOrder::Back, [b, d, a, c, e]),
            (LayerOrder::Front, [a, c, e, b, d]),
        ] {
            tx.order_objects(&chosen, order)?;
            assert_eq!(layers(tx.model(), slide)?, expected);
        }
        Ok(())
    })?;
    let undo = doc.undo(reordered.version())?;
    let grouped = doc.edit(undo.version(), |tx| {
        let id = tx.group_objects(&pair)?;
        assert_eq!(layers(tx.model(), slide)?, [b, id, a, c, d, e]);
        let raw = tx.model().slide_layers(slide)?;
        assert_eq!((raw[2].parent, raw[2].depth), (Some(id), 1));
        assert_eq!(
            tx.model().select_objects(slide, &[a, id]),
            Err(ModelError::InvalidLocation)
        );
        assert_eq!(tx.group_objects(&pair), Err(ModelError::InvalidLocation));
        let member = tx.model().select_objects(slide, &[c])?;
        tx.order_objects(&member, LayerOrder::Back)?;
        assert_eq!(layers(tx.model(), slide)?, [b, id, c, a, d, e]);
        Ok(())
    })?;
    let group = layers(grouped.model(), slide)?[1];
    let selection = grouped.model().select_objects(slide, &[group])?;
    let released = doc.edit(grouped.version(), |tx| {
        assert_eq!(tx.split_groups(&selection)?.objects, [c, a]);
        Ok(())
    })?;
    assert_eq!(layers(released.model(), slide)?, [b, c, a, d, e]);
    for id in [a, b, c, d, e] {
        assert_eq!(released.model().object(id)?, start.model().object(id)?);
    }
    assert_eq!(
        doc.undo(released.version())?.content_id(),
        grouped.content_id()
    );
    Ok(())
}

#[test]
fn nested_child_spaces_rotate_and_reflect_real_corners_and_the_shadow() -> Result<()> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let a = model.insert(shape(rect(10, 10, 20, 10), Shape::Rectangle))?;
    model.set_drawing_style(
        a,
        DrawingStyle {
            shadow: Some(Shadow {
                offset_emu: [3, 4],
                blur_emu: 1,
                rgba: [0, 0, 0, 255],
                ..Shadow::default()
            }),
            ..Default::default()
        },
    )?;
    let inner = model.insert(shape(rect(100, 200, 200, 100), Shape::Group(vec![a])))?;
    model.set_slide_object_settings(
        inner,
        SlideObjectSettings {
            child_space: Some(rect(0, 0, 100, 50)),
            ..Default::default()
        },
    )?;
    model.set_drawing_style(
        inner,
        DrawingStyle {
            flip_x: true,
            angle: 90 * 60_000,
            ..Default::default()
        },
    )?;
    let outer = model.insert(shape(rect(-100, 0, 400, 200), Shape::Group(vec![inner])))?;
    model.set_slide_object_settings(
        outer,
        SlideObjectSettings {
            child_space: Some(rect(100, 200, 200, 100)),
            ..Default::default()
        },
    )?;
    model.set_drawing_style(
        outer,
        DrawingStyle {
            flip_y: true,
            ..Default::default()
        },
    )?;
    let original = model.slide_geometry(a)?;
    assert_eq!(
        original.corners_emu,
        [[160., -60.], [160., 20.], [120., 20.], [120., -60.]]
    );
    assert_eq!(original.local_fraction([150., 0.])?, [0.75, 0.25]);
    assert_eq!(original.bounds, rect(120, -60, 40, 80));
    // The member is turned, so 3 to its right are 3 downwards here, and 4 below it are 4 to the left.
    assert_eq!(original.shadow_bounds, Some(rect(115, -58, 42, 82)));
    assert_eq!(original.visible_bounds, Some(rect(115, -60, 45, 84)));
    let projected = model.project_drawing(a)?;
    assert_eq!(SlideRect::from(&projected.0), rect(100, -40, 80, 40));
    assert!(projected.1.flip_x && projected.1.flip_y);
    let shadow = projected.1.shadow.unwrap();
    // PowerPoint keeps the place of a shadow when a group is stretched.
    assert_eq!((shadow.offset_emu, shadow.blur_emu), ([3, 4], 1));
    let selection = model.select_objects(slide, &[outer])?;
    let doc = Document::new(model)?;
    let released = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.split_groups(&selection)?;
        assert_eq!(tx.model().slide_geometry(a)?, original);
        let inner_only = tx.model().select_objects(slide, &[inner])?;
        tx.split_groups(&inner_only)?;
        Ok(())
    })?;
    assert_eq!(released.model().slide_geometry(a)?, original);
    assert_eq!(released.model().project_drawing(a)?, projected);
    assert_eq!(layers(released.model(), slide)?, [a]);
    Ok(())
}

#[test]
fn a_child_without_a_size_cannot_be_flattened_and_does_not_partially_remove_another_group()
-> Result<()> {
    let (mut model, slide, [a, b, c]) = page()?;
    let plain = model.insert(shape(rect(0, 0, 90, 100), Shape::Group(vec![a, b])))?;
    model.set_drawing_style(
        c,
        DrawingStyle {
            angle: 45 * 60_000,
            ..Default::default()
        },
    )?;
    let tiny = model.insert(shape(rect(0, 0, 200, 1), Shape::Group(vec![c])))?;
    model.set_slide_object_settings(
        tiny,
        SlideObjectSettings {
            child_space: Some(rect(140, 130, 100, 100)),
            ..Default::default()
        },
    )?;
    let selected = model.select_objects(slide, &[plain, tiny])?;
    assert_eq!(model.project_drawing(c), Err(ModelError::InvalidLocation));
    let doc = Document::new(model)?;
    let before = doc.snapshot()?;
    let same = doc.edit(before.version(), |tx| {
        assert_eq!(tx.split_groups(&selected), Err(ModelError::InvalidLocation));
        assert_eq!(tx.model().order(), before.model().order());
        assert_eq!(tx.model().object(a)?, before.model().object(a)?);
        Ok(())
    })?;
    assert_eq!(same.content_id(), before.content_id());
    assert!(same.changes().is_empty());
    Ok(())
}

/// Centre, sides and angle that PowerPoint 16.0.20625 printed for a member of 600,000 by 400,000 EMU
/// in a group stretched by 1.5 along its width, in points. No case is skewed.
#[test]
fn members_of_a_stretched_group_lie_where_powerpoint_places_them() -> Result<()> {
    // Turn of the member, turn of the group, then the sides and the angle on the slide.
    for (own, outer, sides, angle) in [
        (0, 0, [70.9, 31.5], 0),
        (30, 0, [70.9, 31.5], 30),
        (44, 0, [70.9, 31.5], 44),
        (45, 0, [47.2, 47.2], 45),
        (46, 0, [47.2, 47.2], 46),
        (90, 0, [47.2, 47.2], 90),
        (134, 0, [47.2, 47.2], 134),
        (135, 0, [70.9, 31.5], 135),
        (200, 0, [70.9, 31.5], 200),
        (224, 0, [70.9, 31.5], 224),
        (225, 0, [47.2, 47.2], 225),
        (270, 0, [47.2, 47.2], 270),
        (315, 0, [70.9, 31.5], 315),
        (30, 20, [70.9, 31.5], 50),
        (90, 20, [47.2, 47.2], 110),
    ] {
        let mut model = Model::default();
        let slide = model.begin_slide()?;
        let turned = |degrees: i32| DrawingStyle {
            angle: degrees * 60_000,
            stroke: Some(Stroke {
                width_emu: 38_100,
                rgba: [255, 0, 0, 255],
            }),
            ..Default::default()
        };
        let frame = rect(700_000, 400_000, 600_000, 400_000);
        let member = model.insert(shape(frame, Shape::Rectangle))?;
        model.set_drawing_style(member, turned(own))?;
        let frame = rect(100_000, 100_000, 3_000_000, 1_200_000);
        let group = model.insert(shape(frame, Shape::Group(vec![member])))?;
        model.set_slide_object_settings(
            group,
            SlideObjectSettings {
                child_space: Some(rect(0, 0, 2_000_000, 1_200_000)),
                ..Default::default()
            },
        )?;
        model.set_drawing_style(
            group,
            DrawingStyle {
                angle: outer * 60_000,
                ..Default::default()
            },
        )?;
        let case = format!("{own} {outer}");
        let (drawing, style) = model.project_drawing(member)?;
        let points = |emu: f64| emu / eoc_model::EMU_PER_PT as f64;
        let found = [drawing.width_emu, drawing.height_emu].map(|v| points(v as f64));
        for (own, printed) in found.iter().zip(sides) {
            assert!((own - printed).abs() < 0.1, "{case}: {own} {printed}");
        }
        assert_eq!(
            style.angle.rem_euclid(360 * 60_000),
            angle * 60_000,
            "{case}"
        );
        assert_eq!(style.stroke.unwrap().width_emu, 38_100, "{case}");
        let centre = [
            points(drawing.left_emu as f64 + drawing.width_emu as f64 / 2.),
            points(drawing.top_emu as f64 + drawing.height_emu as f64 / 2.),
        ];
        // The middle of the member is the middle of its group.
        assert!((centre[0] - 126.).abs() < 0.1 && (centre[1] - 55.1).abs() < 0.1);
        let all = model.select_objects(slide, &[group])?;
        let doc = Document::new(model)?;
        let split = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.split_groups(&all).map(drop)
        })?;
        let (after, _) = split.model().project_drawing(member)?;
        assert_eq!(SlideRect::from(&after), SlideRect::from(&drawing), "{case}");
    }
    Ok(())
}

/// The same for a group in a stretched group, as PowerPoint 16.0.20625 printed it: the inner group
/// takes the factors first, and its member those that the inner group then has.
#[test]
fn members_of_nested_groups_lie_where_powerpoint_places_them() -> Result<()> {
    let turned = |degrees: i32| DrawingStyle {
        angle: degrees * 60_000,
        ..Default::default()
    };
    for (left, own, middle, centre, angle) in [
        (100_000, 30, 30, [92.7, 421.5], 60),
        (3_200_000, 90, 0, [340.5, 419.3], 90),
    ] {
        let mut model = Model::default();
        model.begin_slide()?;
        let frame = rect(300_000, 200_000, 500_000, 300_000);
        let member = model.insert(shape(frame, Shape::Rectangle))?;
        model.set_drawing_style(member, turned(own))?;
        let frame = rect(200_000, 200_000, 1_000_000, 900_000);
        let inner = model.insert(shape(frame, Shape::Group(vec![member])))?;
        model.set_drawing_style(inner, turned(middle))?;
        let frame = rect(left, 4_600_000, 3_000_000, 1_200_000);
        let outer = model.insert(shape(frame, Shape::Group(vec![inner])))?;
        for (id, space) in [
            (inner, rect(0, 0, 1_000_000, 600_000)),
            (outer, rect(0, 0, 2_000_000, 1_200_000)),
        ] {
            model.set_slide_object_settings(
                id,
                SlideObjectSettings {
                    child_space: Some(space),
                    ..Default::default()
                },
            )?;
        }
        let (drawing, style) = model.project_drawing(member)?;
        let points = |emu: f64| emu / eoc_model::EMU_PER_PT as f64;
        let size = [drawing.width_emu as f64, drawing.height_emu as f64];
        let found = [
            points(size[0]),
            points(size[1]),
            points(drawing.left_emu as f64 + size[0] / 2.),
            points(drawing.top_emu as f64 + size[1] / 2.),
        ];
        for (own, printed) in found.iter().zip([59.1, 35.4, centre[0], centre[1]]) {
            assert!((own - printed).abs() < 0.1, "{left}: {own} {printed}");
        }
        assert_eq!(style.angle, angle * 60_000);
    }
    Ok(())
}

#[test]
fn connector_endpoints_follow_shapes_and_group_copies_rebind_only_internal_edges() -> Result<()> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let a = model.insert(shape(rect(0, 0, 20, 20), Shape::Rectangle))?;
    let b = model.insert(shape(rect(80, 0, 40, 20), Shape::Ellipse))?;
    let outside = model.insert(shape(rect(220, 0, 20, 20), Shape::Rectangle))?;
    model.set_slide_object_settings(
        a,
        SlideObjectSettings {
            name: "27".into(),
            ..Default::default()
        },
    )?;
    model.set_slide_link(a, Some(slide))?;
    let doc = Document::new(model)?;
    let linked = doc.edit(doc.snapshot()?.version(), |tx| {
        let line = tx.connect_objects(a, b)?;
        assert_eq!(tx.model().connector_points(line)?, [[20., 10.], [80., 10.]]);
        let selected = tx.model().select_objects(slide, &[b])?;
        tx.move_objects(&selected, [20, 0])?;
        assert_eq!(
            tx.model().connector_points(line)?,
            [[20., 10.], [100., 10.]]
        );
        tx.reconnect_objects(line, b, a)?;
        assert_eq!(
            tx.model().connector_points(line)?,
            [[100., 10.], [20., 10.]]
        );
        let external = tx.connect_objects(a, outside)?;
        let objects = tx.model().select_objects(slide, &[line, a, b, external])?;
        let owner = tx.group_objects(&objects)?;
        assert_eq!(
            tx.reconnect_objects(line, owner, outside),
            Err(ModelError::SelfReference(line))
        );
        assert_eq!(
            tx.reconnect_objects(line, b, b),
            Err(ModelError::InvalidLocation)
        );
        Ok(())
    })?;
    let raw = layers(linked.model(), slide)?;
    let owner = raw[1];
    assert_eq!(raw[0], outside);
    let copied = doc.edit(linked.version(), |tx| {
        let copy = tx.duplicate(owner)?;
        let Shape::Group(members) = &drawing(tx.model(), copy)?.shape else {
            return Err(ModelError::InvalidLocation);
        };
        let [ca, cb, line, external] = members[..] else {
            return Err(ModelError::InvalidLocation);
        };
        assert_ne!(ca, a);
        assert_ne!(cb, b);
        assert_eq!(tx.model().copy_source(ca), Some(a));
        assert_eq!(tx.model().slide_object_settings(ca)?.name, "27");
        assert_eq!(tx.model().slide_link(ca)?, Some(slide));
        assert_eq!(
            drawing(tx.model(), line)?.shape,
            Shape::Connector { start: cb, end: ca }
        );
        assert_eq!(
            drawing(tx.model(), external)?.shape,
            Shape::Connector {
                start: ca,
                end: outside
            }
        );
        let selected = tx.model().select_objects(slide, &[copy])?;
        tx.move_objects(&selected, [10, 0])?;
        assert_eq!(
            tx.model().connector_points(line)?,
            [[110., 10.], [30., 10.]]
        );
        assert_eq!(
            tx.model().connector_points(external)?,
            [[30., 10.], [220., 10.]]
        );
        Ok(())
    })?;
    assert_eq!(
        copied.model().connector_points(raw[4])?,
        [[100., 10.], [20., 10.]]
    );
    assert_eq!(
        doc.undo(copied.version())?.content_id(),
        linked.content_id()
    );
    Ok(())
}

#[test]
fn position_and_size_locks_are_distinct_and_members_guard_the_group() -> Result<()> {
    let (model, slide, [a, b, c]) = page()?;
    let pair = model.select_objects(slide, &[a, b])?;
    let first = model.select_objects(slide, &[a])?;
    let doc = Document::new(model)?;
    let locked = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.lock_objects(&first, true, false)?;
        assert_eq!(tx.move_objects(&pair, [1, 0]), Err(ModelError::ReadOnly));
        assert_eq!(tx.group_objects(&pair), Err(ModelError::ReadOnly));
        assert_eq!(tx.remove(a), Err(ModelError::ReadOnly));
        assert_eq!(tx.move_to(a, 2), Err(ModelError::ReadOnly));
        let selected = tx.model().select_objects(slide, &[b, a])?;
        tx.match_object_size(&selected, MatchSize::Both)?;
        tx.lock_objects(&first, false, true)?;
        tx.move_objects(&first, [5, 5])?;
        assert_eq!(
            tx.replace(a, shape(rect(15, 15, 10, 10), Shape::Rectangle)),
            Err(ModelError::ReadOnly)
        );
        tx.lock_objects(&first, false, false)?;
        let group = tx.group_objects(&pair)?;
        tx.lock_objects(&first, true, true)?;
        let all = tx.model().select_objects(slide, &[group, c])?;
        assert_eq!(
            tx.rotate_objects(&all, 60_000, None),
            Err(ModelError::ReadOnly)
        );
        assert_eq!(
            tx.set_drawing_style(
                group,
                DrawingStyle {
                    flip_x: true,
                    ..Default::default()
                }
            ),
            Err(ModelError::ReadOnly)
        );
        assert_eq!(tx.remove(group), Err(ModelError::ReadOnly));
        Ok(())
    })?;
    assert_eq!(
        locked.model().slide_geometry(a)?.bounds,
        rect(15, 15, 40, 10)
    );
    let group = layers(locked.model(), slide)?[0];
    let moved = doc.edit(locked.version(), |tx| {
        tx.lock_objects(&first, false, false)?;
        let selection = tx.model().select_objects(slide, &[group])?;
        tx.move_objects(&selection, [10, 20])
    })?;
    assert_eq!(
        moved.model().slide_geometry(a)?.bounds,
        rect(25, 35, 40, 10)
    );
    assert!(moved.changes().invalidated.contains(&b));
    assert!(
        doc.undo(moved.version())?
            .model()
            .slide_object_settings(a)?
            .lock_position
    );
    Ok(())
}

#[test]
fn multi_crop_shares_original_bytes_and_failed_mixed_edits_leave_no_changes() -> Result<()> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let data = PictureData::new(
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="4096" height="2160"><circle r="1"/></svg>"#.as_slice().into(),
        4096, 2160,
    )?;
    let picture = Picture {
        data: data.clone(),
        crop: Crop::default(),
        alt_text: "27".into(),
    };
    let a = model.insert(shape(rect(1, 2, 20, 30), Shape::Picture(picture)))?;
    let b = model.duplicate(a)?;
    let c = model.duplicate(a)?;
    let other = model.insert(shape(rect(60, 20, 10, 10), Shape::Rectangle))?;
    let mixed = model.select_objects(slide, &[b, other])?;
    let pair = model.select_objects(slide, &[b, c])?;
    let doc = Document::new(model)?;
    let original = doc.snapshot()?;
    let crop = Crop::new(1000, 2000, 3000, 4000)?;
    let result = doc.edit(original.version(), |tx| {
        assert_eq!(
            tx.crop_objects(&mixed, crop),
            Err(ModelError::InvalidLocation)
        );
        assert_eq!(tx.model().object(b)?, original.model().object(b)?);
        tx.crop_objects(&pair, crop)
    })?;
    for id in [a, b, c] {
        let Shape::Picture(picture) = &drawing(result.model(), id)?.shape else {
            return Err(ModelError::InvalidLocation);
        };
        assert_eq!(picture.crop, if id == a { Crop::default() } else { crop });
        assert!(std::ptr::eq(picture.data.bytes(), data.bytes()));
        assert_eq!(picture.alt_text, "27");
    }
    assert_eq!(
        doc.undo(result.version())?.content_id(),
        original.content_id()
    );
    Ok(())
}

#[test]
fn duplicate_group_ownership_invalid_geometry_and_protected_descendants_are_rejected() -> Result<()>
{
    let (mut model, slide, [a, b, c]) = page()?;
    let group = model.insert(shape(rect(0, 0, 100, 100), Shape::Group(vec![a, b])))?;
    assert_eq!(
        model.insert(shape(rect(0, 0, 100, 100), Shape::Group(vec![a, c]))),
        Err(ModelError::ObjectInUse {
            target: a,
            source: group
        })
    );
    assert_eq!(
        model.replace(a, shape(rect(0, 0, 10, 10), Shape::Group(vec![group]))),
        Err(ModelError::SelfReference(a))
    );
    assert_eq!(
        model.set_slide_object_settings(
            group,
            SlideObjectSettings {
                child_space: Some(rect(0, 0, 0, 10)),
                ..Default::default()
            }
        ),
        Err(ModelError::InvalidLocation)
    );
    assert_eq!(
        model.set_slide_guides(slide, vec![SlideGuide::Vertical(i64::MAX)]),
        Err(ModelError::InvalidLocation)
    );
    model.report(DiagnosticKind::ProtectedRegion, Location::Object(b))?;
    let all = model.select_objects(slide, &[c, group])?;
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    let result = doc.edit(start.version(), |tx| {
        assert_eq!(tx.move_objects(&all, [i64::MAX, 0]), Err(ModelError::InvalidLocation));
        assert!(matches!(tx.move_objects(&all, [1, 2]), Err(ModelError::Restricted { object: Some(id), .. }) if id == b));
        assert_eq!(tx.model().order(), start.model().order());
        Ok(())
    })?;
    assert_eq!(result.content_id(), start.content_id());
    Ok(())
}
