use super::*;

/// A red picture, which stands out from the black shapes around it.
const RED: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30"><rect width="40" height="30" fill="#ff0000"/></svg>"##;

/// The picture of a second view, which has nothing to take over.
fn fresh(trace: &mut Trace) -> Result<Picture> {
    const OTHER: u64 = VIEW + 1;
    let viewport = match trace.ask(Query::View(VIEW))? {
        Answer::View(view) => view.viewport.unwrap(),
        other => panic!("{other:?}"),
    };
    let host = &mut trace.host;
    let (document, revision) = (trace.document, trace.revision);
    let mut run = |command| {
        let request = Request {
            basis: Basis::revision(revision),
            view: Some(OTHER),
            command,
        };
        host.apply(document, &request)
    };
    run(Command::AttachView(layout()))?;
    run(Command::SetViewport(viewport))?;
    let picture = trace.host.paint(document, OTHER, revision)?;
    let detach = Request {
        basis: Basis::revision(revision),
        view: Some(OTHER),
        command: Command::DetachView,
    };
    trace.host.apply(document, &detach)?;
    Ok(picture)
}

#[test]
fn a_slide_drawn_after_each_edit_equals_one_drawn_from_nothing() {
    both(|trace| {
        trace.create(PPTX)?;
        let slide = trace.slides()?[0].id;
        let draw = |left, top, figure| Operation::InsertDrawing {
            slide: Some(slide),
            frame: frame(left, top),
            figure,
        };
        trace.edit(Command::Transaction(vec![
            draw(500_000, 500_000, Figure::TextBox("Box".to_owned())),
            draw(2_000_000, 900_000, Figure::Rectangle),
            draw(2_400_000, 1_100_000, Figure::Ellipse),
            draw(2_200_000, 1_000_000, picture(RED)),
            draw(5_500_000, 2_000_000, Figure::Rectangle),
        ]))?;
        let objects = trace.objects()?.into_iter();
        let ids: Vec<_> = objects
            .filter(|object| object.slide == Some(slide))
            .map(|object| object.id)
            .collect();
        let [text, back, front, image, side] = *ids.last_chunk::<5>().unwrap();
        trace.open_window(0.6)?;
        trace.run(caret(text.into_target(), 3))?;
        let selected = |objects: &[ObjectId]| Selected {
            slide,
            objects: objects.to_vec(),
        };
        let one = |operation| Command::Transaction(vec![operation]);
        let steps = [
            Command::Type("W".to_owned()),
            Command::Type("g\u{301}".to_owned()),
            Command::Undo,
            one(Operation::ConnectObjects {
                start: back,
                end: side,
            }),
            // The line follows the object that it is tied to.
            one(Operation::MoveObjects {
                selected: selected(&[side]),
                by_emu: [300_000, 400_000],
            }),
            one(Operation::OrderObjects {
                selected: selected(&[image]),
                order: LayerOrder::Back,
            }),
            one(Operation::RotateObjects {
                selected: selected(&[image]),
                angle: 30 * 60_000,
                center_emu: None,
            }),
            one(Operation::GroupObjects(selected(&[front, image]))),
            one(Operation::RemoveObject(text)),
            Command::Undo,
            one(Operation::InsertSlide { at: 1 }),
            Command::SetViewport(Viewport::new(WINDOW.0, WINDOW.1, 0.5, 1.).unwrap()),
        ];
        let mut last = trace.paint()?;
        for step in steps {
            trace.run(step.clone())?;
            let next = trace.paint()?;
            let whole = fresh(trace)?;
            assert!(next == whole, "{step:?}");
            let added = matches!(step, Command::Transaction(ref list)
                if matches!(list[..], [Operation::InsertSlide { .. }]));
            assert_eq!(next == last, added, "{step:?}");
            last = next;
        }
        // Another slide and back again.
        let second = trace.slides()?[1].id;
        trace.run(Command::ShowSlide(second))?;
        assert!(trace.paint()? != last);
        trace.run(Command::ShowSlide(slide))?;
        assert!(trace.paint()? == last);

        let id = {
            trace.run(caret(text.into_target(), 0))?;
            trace.run(Command::SetFocused(true))?;
            let view = trace.run(Command::BeginComposition)?.view.unwrap();
            view.composition.unwrap().id
        };
        for preedit in ["a", "ab"] {
            trace.run(compose(id, preedit))?;
            assert!(trace.paint()? != last);
        }
        trace.run(Command::CancelComposition(id))?;
        assert!(trace.paint()? == last);
        Ok(())
    });
}
