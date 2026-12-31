use eoc_model::*;

const SIZE: SlideSize = SlideSize {
    width_emu: 10_000_000,
    height_emu: 5_000_000,
};

fn drawing(left_emu: i64, top_emu: i64, shape: Shape) -> Drawing {
    Drawing {
        left_emu,
        top_emu,
        width_emu: 1_000_000,
        height_emu: 500_000,
        shape,
    }
}

fn page() -> Result<(Model, SlideId, ObjectId), ModelError> {
    let mut m = Model::default();
    let slide = m.begin_slide()?;
    m.set_slide_size(SIZE)?;
    let id = m.insert_on_slide(slide, drawing(1_000_000, 1_000_000, Shape::Rectangle))?;
    Ok((m, slide, id))
}

fn path(id: ObjectId, text: &str, motion: MotionGuide) -> SlideAnimation {
    SlideAnimation {
        motion,
        ..SlideAnimation::new(id, AnimationEffect::Path(text.into()))
    }
}

fn text(item: &SlideAnimation) -> &str {
    let AnimationEffect::Path(text) = &item.effect else {
        panic!()
    };
    text
}

#[test]
fn reversing_lines_curves_and_closed_paths_swaps_direction_and_undoes_itself()
-> Result<(), ModelError> {
    for (source, expected) in [
        ("M 0 0 L 0.25 0.5 E", "M 0.25 0.5 L 0 0 E"),
        (
            "M 0 0 C 0.1 0 0.2 0.1 0.3 0.2 l 0.1 0",
            "M 0.4 0.2 L 0.3 0.2 C 0.2 0.1 0.1 0 0 0 E",
        ),
        (
            "M 0 0 L 0.2 0 L 0.2 0.2 Z",
            "M 0 0 L 0.2 0.2 L 0.2 0 L 0 0 Z E",
        ),
        (
            "M 0 0 L 0.1 0 M 0.5 0.5 L 0.6 0.5",
            "M 0.6 0.5 L 0.5 0.5 M 0.1 0 L 0 0 E",
        ),
    ] {
        let once = AnimationEffect::Path(source.into()).reversed_path()?;
        assert_eq!(once, AnimationEffect::Path(expected.into()), "{source}");
    }
    let line = AnimationEffect::Path("M 0 0 L 0.25 0.5 E".into());
    assert_eq!(line.reversed_path()?.reversed_path()?, line);
    assert_eq!(
        AnimationEffect::FlyIn.reversed_path(),
        Err(ModelError::InvalidAnimation)
    );
    Ok(())
}

#[test]
fn a_fixed_path_stays_on_the_slide_while_a_relative_path_follows_its_object()
-> Result<(), ModelError> {
    let (mut m, slide, id) = page()?;
    let fixed = MotionGuide {
        fixed: true,
        center: Some([12_500, 0]),
        ..MotionGuide::default()
    };
    let parent = MotionGuide {
        origin: MotionOrigin::Parent,
        fixed: true,
        ..MotionGuide::default()
    };
    const LINE: &str = "M 0 0 L 0.25 0 E";
    let items = vec![
        path(id, LINE, fixed),
        path(id, LINE, MotionGuide::default()),
        path(id, LINE, parent),
    ];
    m.set_slide_animations(slide, items.clone())?;
    let doc = Document::new(m)?;
    let before = doc.snapshot()?;
    let moved = doc.edit(before.version(), |tx| {
        let selected = tx.model().select_objects(slide, &[id])?;
        tx.move_objects(&selected, [1_000_000, -500_000])
    })?;
    let after = moved.model().slide_animations(slide)?;
    assert_eq!(text(&after[0]), "M -0.1 0.1 L 0.15 0.1 E");
    assert_eq!(after[0].motion.center, Some([2_500, 10_000]));
    assert_eq!(after[1..], items[1..]);
    let rotated = doc.edit(moved.version(), |tx| {
        let selected = tx.model().select_objects(slide, &[id])?;
        tx.rotate_objects(&selected, 30 * 60_000, None)
    })?;
    assert_eq!(rotated.model().slide_animations(slide)?, after);
    let undone = doc.undo(rotated.version())?;
    let undone = doc.undo(undone.version())?;
    assert_eq!(undone.model().slide_animations(slide)?, items);
    // A path authored together with the move is taken as written.
    let authored = doc.edit(undone.version(), |tx| {
        let selected = tx.model().select_objects(slide, &[id])?;
        tx.move_objects(&selected, [1_000_000, 0])?;
        let mut item = items[0].clone();
        item.effect = AnimationEffect::Path("M 0 0 L 0.5 0 E".into());
        tx.replace_animation(slide, 0, item)
    })?;
    assert_eq!(
        text(&authored.model().slide_animations(slide)?[0]),
        "M 0 0 L 0.5 0 E"
    );
    Ok(())
}

#[test]
fn a_fixed_path_follows_neither_its_group_nor_other_objects() -> Result<(), ModelError> {
    let (mut m, slide, id) = page()?;
    let other = m.insert_on_slide(slide, drawing(3_000_000, 1_000_000, Shape::Ellipse))?;
    let fixed = MotionGuide {
        fixed: true,
        ..MotionGuide::default()
    };
    let items = vec![path(id, "M 0 0 L 0.25 0 E", fixed)];
    m.set_slide_animations(slide, items.clone())?;
    let doc = Document::new(m)?;
    let first = doc.snapshot()?;
    let aside = doc.edit(first.version(), |tx| {
        let selected = tx.model().select_objects(slide, &[other])?;
        tx.move_objects(&selected, [500_000, 0])
    })?;
    assert_eq!(aside.model().slide_animations(slide)?, items);
    let mut group = None;
    let grouped = doc.edit(aside.version(), |tx| {
        let selected = tx.model().select_objects(slide, &[id, other])?;
        group = Some(tx.group_objects(&selected)?);
        Ok(())
    })?;
    assert_eq!(grouped.model().slide_animations(slide)?, items);
    let moved = doc.edit(grouped.version(), |tx| {
        let selected = tx.model().select_objects(slide, &[group.unwrap()])?;
        tx.move_objects(&selected, [2_000_000, 0])
    })?;
    assert_eq!(
        text(&moved.model().slide_animations(slide)?[0]),
        "M -0.2 0 L 0.05 0 E"
    );
    Ok(())
}

#[test]
fn path_placement_is_refused_on_other_effects() -> Result<(), ModelError> {
    let (mut m, slide, id) = page()?;
    let mut item = SlideAnimation::new(id, AnimationEffect::FlyIn);
    item.motion.origin = MotionOrigin::Parent;
    assert_eq!(
        m.set_slide_animations(slide, vec![item]),
        Err(ModelError::InvalidAnimation)
    );
    assert!(m.slide_animations(slide)?.is_empty());
    Ok(())
}
