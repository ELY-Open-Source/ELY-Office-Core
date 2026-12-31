use eoc_model::*;

fn deck() -> Result<(Model, Vec<SlideId>, ObjectId), ModelError> {
    let mut m = Model::default();
    let a = m.begin_slide()?;
    let shape = m.insert_on_slide(
        a,
        Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 100,
            height_emu: 100,
            shape: Shape::Rectangle,
        },
    )?;
    let pages = vec![a, m.begin_slide()?, m.begin_slide()?];
    m.set_custom_shows(vec![CustomShow {
        name: "one".into(),
        slides: vec![pages[1]],
    }])?;
    Ok((m, pages, shape))
}

fn range(first: u32, last: Option<u32>) -> ShowSetup {
    ShowSetup {
        pages: ShowPages::Range { first, last },
        ..Default::default()
    }
}

#[test]
fn invalid_setups_and_shows_in_use_are_refused_without_a_change() -> Result<(), ModelError> {
    let (m, _, shape) = deck()?;
    let doc = Document::new(m)?;
    let version = doc.snapshot()?.version();
    for setup in [
        range(0, None),
        range(4, None),
        range(3, Some(2)),
        range(1, Some(4)),
        ShowSetup {
            pages: ShowPages::Custom("two".into()),
            ..Default::default()
        },
        ShowSetup {
            pause_ms: 5,
            ..Default::default()
        },
    ] {
        assert_eq!(
            doc.edit(version, |tx| tx.set_show_setup(setup)).err(),
            Some(ModelError::InvalidShow)
        );
    }
    let action = ShowAction::Custom {
        name: "one".into(),
        returns: true,
    };
    let linked = doc.edit(version, |tx| tx.set_show_action(shape, Some(action)))?;
    assert!(linked.changes().invalidated.contains(&shape));
    assert_eq!(
        doc.edit(linked.version(), |tx| tx.set_custom_shows(Vec::new()))
            .err(),
        Some(ModelError::CustomShowInUse(shape))
    );
    let undone = doc.undo(linked.version())?;
    assert_eq!(undone.model().show_action(shape)?, None);
    Ok(())
}

#[test]
fn an_object_holds_one_click_target_and_page_removal_keeps_the_range_valid()
-> Result<(), ModelError> {
    let (mut m, pages, shape) = deck()?;
    m.set_show_action(shape, Some(ShowAction::Next))?;
    m.set_slide_link(shape, Some(pages[2]))?;
    assert_eq!(m.show_action(shape)?, None);
    m.set_show_action(shape, Some(ShowAction::End))?;
    assert_eq!(m.slide_link(shape)?, None);
    let copy = m.duplicate_slide(pages[0])?;
    let twin = *m.page_objects()?[&copy].first().unwrap();
    assert_eq!(m.show_action(twin)?, Some(&ShowAction::End));
    m.remove_slide(copy)?;
    m.set_show_setup(range(2, Some(3)))?;
    m.remove_slide(pages[2])?;
    assert_eq!(m.show_setup(), &range(2, Some(2)));
    m.set_show_setup(ShowSetup {
        pages: ShowPages::Custom("one".into()),
        ..Default::default()
    })?;
    m.remove_slide(pages[1])?;
    assert_eq!(m.show_setup().pages, ShowPages::All);
    Ok(())
}
