use eoc_model::{
    Crop, Drawing, DrawingStyle, Effects, Glow, Model, ModelError, Object, ObjectId, Picture,
    PictureData, Reflection, Segment, Shadow, Shape, SlideObjectSettings, SlideRect, Stroke, Table,
    VectorPath,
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

fn add(model: &mut Model, at: SlideRect, shape: Shape, style: DrawingStyle) -> Result<ObjectId> {
    let id = model.insert(Object::Drawing(Drawing {
        left_emu: at.left_emu,
        top_emu: at.top_emu,
        width_emu: at.width_emu,
        height_emu: at.height_emu,
        shape,
    }))?;
    model.set_drawing_style(id, style)?;
    Ok(id)
}

fn space(model: &mut Model, id: ObjectId, child_space: SlideRect) -> Result<()> {
    model.set_slide_object_settings(
        id,
        SlideObjectSettings {
            child_space: Some(child_space),
            ..Default::default()
        },
    )
}

fn flip(x: bool, y: bool, degrees: i32) -> DrawingStyle {
    DrawingStyle {
        flip_x: x,
        flip_y: y,
        angle: degrees * 60_000,
        ..Default::default()
    }
}

fn near(a: [f64; 2], b: [f64; 2]) {
    assert!(
        (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6,
        "{a:?} {b:?}"
    );
}

#[test]
fn nested_offsets_scales_turns_and_flips_compose_and_invert_level_by_level() -> Result<()> {
    let mut model = Model::default();
    model.begin_slide()?;
    let leaf = add(
        &mut model,
        rect(120, 210, 40, 20),
        Shape::Rectangle,
        flip(true, false, 30),
    )?;
    let inner = add(
        &mut model,
        rect(1_000, 500, 300, 100),
        Shape::Group(vec![leaf]),
        flip(false, true, 90),
    )?;
    space(&mut model, inner, rect(100, 200, 100, 50))?;
    let outer = add(
        &mut model,
        rect(-50, 40, 600, 800),
        Shape::Group(vec![inner]),
        flip(true, false, -45),
    )?;
    space(&mut model, outer, rect(900, 400, 500, 300))?;

    // Each level: scale about the child space center, flip, turn, then move to the group center.
    let level = |p: [f64; 2], from: SlideRect, to: SlideRect, style: &DrawingStyle| {
        let mid = |r: SlideRect| {
            [
                r.left_emu as f64 + r.width_emu as f64 / 2.,
                r.top_emu as f64 + r.height_emu as f64 / 2.,
            ]
        };
        let (c, d) = (mid(from), mid(to));
        let sx = to.width_emu as f64 / from.width_emu as f64;
        let sy = to.height_emu as f64 / from.height_emu as f64;
        let x = (p[0] - c[0]) * sx * if style.flip_x { -1. } else { 1. };
        let y = (p[1] - c[1]) * sy * if style.flip_y { -1. } else { 1. };
        let (sin, cos) = (f64::from(style.angle) / 60_000.).to_radians().sin_cos();
        [d[0] + x * cos - y * sin, d[1] + x * sin + y * cos]
    };
    let transform = model.slide_transform(leaf)?;
    // The middle follows its groups. The member itself is only flipped and turned, never skewed. Its
    // sizes come from PowerPoint's rule: the inner group is turned by 90 degrees and takes the factors
    // 1.2 and 8/3 swapped, so it is 800 by 120, and the member takes 800/100 and 120/50.
    let middle = level(
        [20., 10.],
        rect(0, 0, 40, 20),
        rect(120, 210, 40, 20),
        &flip(true, false, 30),
    );
    let middle = level(
        middle,
        rect(100, 200, 100, 50),
        rect(1_000, 500, 300, 100),
        &flip(false, true, 90),
    );
    let middle = level(
        middle,
        rect(900, 400, 500, 300),
        rect(-50, 40, 600, 800),
        &flip(true, false, -45),
    );
    for at in [[0., 0.], [40., 0.], [40., 20.], [7., 13.]] {
        let turn =
            |p, style: &DrawingStyle| level(p, rect(-1, -1, 2, 2), rect(-1, -1, 2, 2), style);
        let p = [(at[0] - 20.) * 8., (at[1] - 10.) * 2.4];
        let p = turn(p, &flip(true, false, 30));
        let p = turn(p, &flip(false, true, 90));
        let p = turn(p, &flip(true, false, -45));
        let p = [middle[0] + p[0], middle[1] + p[1]];
        near(transform.apply(at), p);
        near(transform.invert(p)?, at);
    }
    let corners = model.slide_geometry(leaf)?.corners_emu;
    near(corners[0], transform.apply([0., 0.]));
    near(corners[2], transform.apply([40., 20.]));
    assert!(transform.mirrored());
    Ok(())
}

#[test]
fn text_corners_drop_mirroring_and_turn_over_with_a_vertical_flip() -> Result<()> {
    let mut model = Model::default();
    model.begin_slide()?;
    let at = rect(10, 20, 100, 40);
    let upright = [[10., 20.], [110., 20.], [110., 60.], [10., 60.]];
    let turned = [[110., 60.], [10., 60.], [10., 20.], [110., 20.]];
    for (x, y, expected) in [
        (false, false, upright),
        (true, false, upright),
        (false, true, turned),
        (true, true, turned),
    ] {
        let text = add(&mut model, at, Shape::TextBox("27".into()), flip(x, y, 0))?;
        let geometry = model.slide_geometry(text)?;
        assert_eq!(geometry.text_corners_emu, Some(expected), "{x} {y}");
        assert_eq!(geometry.bounds, at);
        // The same flips on the group around a plain box read the same.
        let plain = add(
            &mut model,
            at,
            Shape::TextBox("27".into()),
            DrawingStyle::default(),
        )?;
        let group = add(&mut model, at, Shape::Group(vec![plain]), flip(x, y, 0))?;
        space(&mut model, group, at)?;
        assert_eq!(
            model.slide_geometry(plain)?.text_corners_emu,
            Some(expected)
        );
        assert_eq!(model.slide_geometry(group)?.text_corners_emu, None);
    }
    Ok(())
}

#[test]
fn outline_crop_shadow_and_visible_bounds_are_separate_quantities() -> Result<()> {
    let mut model = Model::default();
    model.begin_slide()?;
    let data = PictureData::new(
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="2"/>"#
            .as_slice()
            .into(),
        4,
        2,
    )?;
    let picture = add(
        &mut model,
        rect(100, 100, 60, 80),
        Shape::Picture(Picture {
            data,
            crop: Crop::new(25_000, 10_000, 15_000, 10_000)?,
            alt_text: String::new(),
        }),
        DrawingStyle {
            stroke: Some(Stroke {
                width_emu: 6,
                rgba: [0, 0, 0, 255],
            }),
            shadow: Some(Shadow {
                offset_emu: [20, 0],
                blur_emu: 2,
                rgba: [0, 0, 0, 128],
                ..Shadow::default()
            }),
            ..Default::default()
        },
    )?;
    let geometry = model.slide_geometry(picture)?;
    assert_eq!(geometry.bounds, rect(100, 100, 60, 80));
    let [a, _, c, _] = geometry.picture_corners_emu.unwrap();
    near(a, [75., 90.]);
    near(c, [175., 190.]);
    assert_eq!(geometry.shadow_bounds, Some(rect(115, 95, 70, 90)));
    assert_eq!(geometry.visible_bounds, Some(rect(97, 95, 88, 90)));
    assert_eq!(geometry.text_corners_emu, None);

    let line = VectorPath {
        segments: vec![Segment::Move([0, 0]), Segment::Line([50, 30])],
        even_odd: false,
    };
    let path = add(
        &mut model,
        rect(0, 0, 40, 40),
        Shape::Path(line.clone()),
        DrawingStyle::default(),
    )?;
    assert_eq!(model.slide_outline(path)?, line);
    let geometry = model.slide_geometry(path)?;
    assert_eq!(geometry.bounds, rect(0, 0, 40, 40));
    assert_eq!(geometry.visible_bounds, Some(rect(0, 0, 50, 40)));
    let oval = add(
        &mut model,
        rect(5, 5, 200, 100),
        Shape::Ellipse,
        DrawingStyle::default(),
    )?;
    assert_eq!(model.slide_outline(oval)?.hull(), Some([0, 0, 200, 100]));
    Ok(())
}

#[test]
fn a_group_is_as_visible_as_its_members_and_hidden_members_add_nothing() -> Result<()> {
    let mut model = Model::default();
    let slide = model.begin_slide()?;
    let inside = add(
        &mut model,
        rect(10, 10, 20, 20),
        Shape::Rectangle,
        DrawingStyle::default(),
    )?;
    let outside = add(
        &mut model,
        rect(90, 10, 40, 20),
        Shape::Ellipse,
        DrawingStyle::default(),
    )?;
    let group = add(
        &mut model,
        rect(0, 0, 200, 200),
        Shape::Group(vec![inside, outside]),
        DrawingStyle::default(),
    )?;
    space(&mut model, group, rect(0, 0, 100, 100))?;
    let geometry = model.slide_geometry(group)?;
    assert_eq!(geometry.bounds, rect(0, 0, 200, 200));
    assert_eq!(geometry.visible_bounds, Some(rect(20, 20, 240, 40)));
    let hide = |model: &mut Model, id| {
        model.set_slide_object_settings(
            id,
            SlideObjectSettings {
                hidden: true,
                ..Default::default()
            },
        )
    };
    hide(&mut model, outside)?;
    assert_eq!(
        model.slide_geometry(group)?.visible_bounds,
        Some(rect(20, 20, 40, 40))
    );
    hide(&mut model, inside)?;
    assert_eq!(model.slide_geometry(group)?.visible_bounds, None);
    assert_eq!(model.group_parent(inside)?, Some(group));

    let table = model.insert_slide_structure(
        slide,
        rect(7, 8, 90, 30),
        Object::Table(Table::new(1, 1).unwrap()),
    )?;
    let geometry = model.slide_geometry(table)?;
    assert_eq!(geometry.bounds, rect(7, 8, 90, 30));
    assert_eq!(geometry.visible_bounds, Some(rect(7, 8, 90, 30)));
    let source = model.insert(Object::Table(Table::new(1, 1).unwrap()))?;
    assert_eq!(
        model.slide_geometry(source),
        Err(ModelError::InvalidLocation)
    );
    Ok(())
}

#[test]
fn connection_sites_follow_the_preset_order_and_ignore_a_stored_connector_turn() -> Result<()> {
    let mut model = Model::default();
    model.begin_slide()?;
    let a = add(
        &mut model,
        rect(0, 0, 20, 10),
        Shape::Rectangle,
        flip(false, false, 90),
    )?;
    let b = add(
        &mut model,
        rect(100, 0, 40, 10),
        Shape::Ellipse,
        DrawingStyle::default(),
    )?;
    let sites = model.connection_sites(a)?;
    for (site, expected) in sites
        .iter()
        .zip([[15., 5.], [10., -5.], [5., 5.], [10., 15.]])
    {
        near(*site, expected);
    }
    let sites = model.connection_sites(b)?;
    assert_eq!(sites.len(), 8);
    near(sites[2], [100., 5.]);
    near(sites[6], [140., 5.]);
    let d = std::f64::consts::FRAC_1_SQRT_2;
    near(sites[5], [120. + 20. * d, 5. + 5. * d]);
    let line = add(
        &mut model,
        rect(400, 400, 9, 9),
        Shape::Connector { start: a, end: b },
        DrawingStyle {
            stroke: Some(Stroke {
                width_emu: 4,
                rgba: [0, 0, 0, 255],
            }),
            ..flip(true, true, 45)
        },
    )?;
    let geometry = model.slide_geometry(line)?;
    assert_eq!(geometry.bounds, rect(15, 5, 85, 1));
    assert_eq!(geometry.visible_bounds, Some(rect(13, 3, 89, 5)));
    assert!(model.connection_sites(line)?.is_empty());
    Ok(())
}

#[test]
fn level_and_upright_connectors_stored_without_height_or_width_have_a_place() -> Result<()> {
    let mut model = Model::default();
    model.begin_slide()?;
    let plain = DrawingStyle::default;
    let a = add(&mut model, rect(0, 0, 20, 10), Shape::Rectangle, plain())?;
    let b = add(&mut model, rect(100, 0, 20, 10), Shape::Rectangle, plain())?;
    let c = add(&mut model, rect(0, 90, 20, 10), Shape::Rectangle, plain())?;
    let level = Shape::Connector { start: a, end: b };
    let level = add(&mut model, rect(20, 5, 80, 0), level, plain())?;
    let upright = Shape::Connector { start: a, end: c };
    let upright = add(&mut model, rect(10, 10, 0, 80), upright, plain())?;
    for (line, stored, bounds) in [
        (level, rect(20, 5, 80, 0), rect(20, 5, 80, 1)),
        (upright, rect(10, 10, 0, 80), rect(10, 10, 1, 80)),
    ] {
        assert_eq!(model.slide_geometry(line)?.bounds, bounds);
        assert!(model.slide_geometry(line)?.visible_bounds.is_some());
        // What the file states is not changed by drawing it.
        let Object::Drawing(drawing) = model.object(line)? else {
            panic!()
        };
        assert_eq!(SlideRect::from(drawing), stored);
    }
    let members = vec![a, b, c, level, upright];
    let group = Shape::Group(members);
    let group = add(&mut model, rect(0, 0, 240, 200), group, plain())?;
    space(&mut model, group, rect(0, 0, 120, 100))?;
    assert_eq!(model.slide_geometry(level)?.bounds, rect(40, 10, 160, 1));
    assert_eq!(model.slide_geometry(upright)?.bounds, rect(20, 20, 1, 160));
    Ok(())
}

#[test]
fn a_connector_stays_on_its_sites_until_its_end_moves_to_another_shape() -> Result<()> {
    use eoc_model::{ConnectionSite::*, ModelError};
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let plain = DrawingStyle::default;
    let a = add(&mut model, rect(0, 0, 20, 10), Shape::Rectangle, plain())?;
    let b = add(&mut model, rect(100, 0, 40, 10), Shape::Ellipse, plain())?;
    let c = add(
        &mut model,
        rect(200, 100, 20, 10),
        Shape::Rectangle,
        plain(),
    )?;
    let document = eoc_model::Document::new(model)?;
    let mut line = None;
    document.edit(document.snapshot()?.version(), |tx| {
        let id = tx.connect_objects(a, b)?;
        line = Some(id);
        assert_eq!(tx.model().connector_points(id)?, [[20., 5.], [100., 5.]]);
        assert_eq!(
            tx.model().resolved_connection(id)?,
            [Some(Site(3)), Some(Site(2))]
        );
        tx.attach_connector(id, [Some(2), Some(6)])?;
        let [from, to] = tx.model().connector_points(id)?;
        near(from, [10., 10.]);
        near(to, [140., 5.]);
        assert_eq!(tx.model().slide_geometry(id)?.bounds, rect(10, 5, 130, 5));
        // The site turns and moves with its shape.
        let selected = tx.model().select_objects(page, &[a])?;
        tx.move_objects(&selected, [0, 30])?;
        near(tx.model().connector_points(id)?[0], [10., 40.]);
        assert_eq!(
            tx.attach_connector(id, [Some(4), None]),
            Err(ModelError::InvalidLocation)
        );
        tx.reconnect_objects(id, a, c)?;
        let sites = tx.model().slide_object_settings(id)?.connection;
        assert_eq!(sites, [Some(Site(2)), None]);
        // An index the shape does not have is kept, and that end floats.
        let mut settings = tx.model().slide_object_settings(id)?.clone();
        settings.connection = [Some(Site(9)), Some(Unplaced(3))];
        tx.set_slide_object_settings(id, settings.clone())?;
        assert_eq!(tx.model().slide_object_settings(id)?, &settings);
        let floating = tx.model().connector_points(id)?;
        settings.connection = [None; 2];
        tx.set_slide_object_settings(id, settings.clone())?;
        assert_eq!(tx.model().connector_points(id)?, floating);
        settings.connection = [Some(Site(0)), None];
        assert_eq!(
            tx.set_slide_object_settings(a, settings),
            Err(ModelError::InvalidLocation)
        );
        Ok(())
    })?;
    assert!(line.is_some());
    Ok(())
}

#[test]
fn glow_and_reflection_count_as_visible() -> Result<()> {
    let mut model = Model::default();
    model.begin_slide()?;
    let effects = Effects {
        glow: Some(Glow {
            radius_emu: 5,
            rgba: [0, 0, 255, 255],
        }),
        ..Effects::default()
    };
    let style = DrawingStyle {
        effects,
        ..DrawingStyle::default()
    };
    let at = rect(100, 100, 40, 20);
    let id = add(&mut model, at, Shape::Rectangle, style.clone())?;
    let geometry = model.slide_geometry(id)?;
    assert_eq!(geometry.bounds, at);
    assert_eq!(geometry.visible_bounds, Some(rect(95, 95, 50, 30)));

    let mirrored = |effects: Effects| Effects {
        reflection: Some(Reflection {
            distance_emu: 10,
            blur_emu: 2,
            places: [0, 100_000],
            strengths: [50_000, 0],
        }),
        ..effects
    };
    let plain = DrawingStyle {
        effects: mirrored(Effects::default()),
        ..DrawingStyle::default()
    };
    let id = add(&mut model, at, Shape::Rectangle, plain)?;
    // The picture reaches from 130 to 150, and its blur two further.
    let visible = model.slide_geometry(id)?.visible_bounds;
    assert_eq!(visible, Some(rect(98, 100, 44, 52)));
    let both = DrawingStyle {
        effects: mirrored(effects),
        ..style
    };
    let id = add(&mut model, at, Shape::Rectangle, both)?;
    let visible = model.slide_geometry(id)?.visible_bounds;
    assert_eq!(visible, Some(rect(93, 95, 54, 57)));
    Ok(())
}
