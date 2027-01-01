//! Acceptance flow A35: hidden pages, a returning custom show and edits made during the show.
//!
//! The smooth transition itself is checked in `eoc-show/tests/morph_session.rs`.

use eoc::model::{
    CustomShow, Drawing, EditTarget, Object, ObjectId, Shape, ShowAction, SlideId, SlideSize,
    Snapshot,
};
use eoc::show::session::{Command, Mode, Show, Start, Targets};
use eoc::{Conformance, FileError, FileFormat, SaveTarget, Session};

type Result<T = ()> = std::result::Result<T, FileError>;

const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};

fn label(
    tx: &mut eoc::model::Transaction<'_>,
    page: SlideId,
    text: &str,
) -> std::result::Result<ObjectId, eoc::model::ModelError> {
    tx.insert_on_slide(
        page,
        Drawing {
            left_emu: 360_000,
            top_emu: 360_000,
            width_emu: 3_600_000,
            height_emu: 720_000,
            shape: Shape::TextBox(text.into()),
        },
    )
}

fn text(snapshot: &Snapshot, id: ObjectId) -> Result<&str> {
    Ok(EditTarget::Object(id).text(snapshot.model())?)
}

/// The notes come from the snapshot that the running show holds.
fn notes(show: &Show) -> String {
    let (key, view) = show.presenter(1).unwrap();
    assert!(show.accepts(&key, 1));
    view.notes.to_string()
}

#[test]
fn a35_links_and_custom_shows_return_and_edits_wait_for_the_next_show() -> Result {
    let mut session = Session::default();
    let id = session.create(FileFormat::Pptx(Conformance::Transitional))?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let mut labels = Vec::new();
    let ready = doc.edit(blank.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })?;
        for at in 1..5 {
            tx.insert_slide(at)?;
        }
        let pages = tx.model().slides().to_vec();
        for (at, page) in pages.iter().enumerate() {
            labels.push(label(tx, *page, &format!("P{at}"))?);
            tx.set_slide_notes(*page, format!("P{at}"))?;
        }
        // Page 4 is hidden and only the link on page 0 leads there.
        tx.set_slide_hidden(pages[4], true)?;
        tx.set_slide_link(labels[0], Some(pages[4]))?;
        tx.set_custom_shows(vec![CustomShow {
            name: "in".into(),
            slides: vec![pages[3], pages[2]],
        }])?;
        tx.set_show_action(
            labels[1],
            Some(ShowAction::Custom {
                name: "in".into(),
                returns: true,
            }),
        )
    })?;
    let pages = ready.model().slides().to_vec();
    let mut show = Show::new(&ready, Start::Beginning, Mode::Fullscreen, SCREENS, 0).unwrap();
    let mut now = 0;
    let mut go = |show: &mut Show, command: Command<'_>| {
        now += 1_000;
        show.command(command, now).unwrap();
        show.current().unwrap()
    };

    // The link enters the hidden page. Going on from there skips nothing that is visible.
    assert_eq!(go(&mut show, Command::Object(labels[0])), Some(pages[4]));
    assert_eq!(go(&mut show, Command::Jump(pages[0])), Some(pages[0]));
    assert_eq!(go(&mut show, Command::NextPage), Some(pages[1]));

    // The source changes while the custom show runs: new text, a removed page, a new order.
    assert_eq!(go(&mut show, Command::Object(labels[1])), Some(pages[3]));
    assert_eq!(show.returning().unwrap(), 1);
    let edited = doc.edit(ready.version(), |tx| {
        let Object::Drawing(mut drawing) = tx.model().object(labels[2])?.clone() else {
            unreachable!()
        };
        drawing.shape = Shape::TextBox("new".into());
        tx.replace(labels[2], Object::Drawing(drawing))?;
        tx.set_slide_notes(pages[2], "new".into())?;
        tx.set_slide_link(labels[0], None)?;
        tx.remove_slide(pages[4])?;
        tx.move_slide(pages[0], 3)
    })?;
    assert_eq!(go(&mut show, Command::NextPage), Some(pages[2]));
    assert_eq!(notes(&show), "P2");
    // The custom show ends at the page that called it.
    assert_eq!(go(&mut show, Command::NextPage), Some(pages[1]));
    assert_eq!(show.returning().unwrap(), 0);
    assert_eq!(go(&mut show, Command::PreviousPage), Some(pages[0]));
    assert_eq!(go(&mut show, Command::Object(labels[0])), Some(pages[4]));
    assert_eq!(show.version().unwrap(), ready.version());
    assert_eq!(doc.snapshot()?.version(), edited.version());

    // A new show, also one from the saved file, starts with the latest commit.
    drop(show);
    let bytes = session.encode(&edited, SaveTarget::NewFile)?;
    let copy = session.open_bytes(&bytes)?;
    let saved = session.document(copy)?.snapshot()?;
    for snapshot in [&edited, &saved] {
        let order = snapshot.model().slides().to_vec();
        assert_eq!(order.len(), 4);
        let show = Show::new(snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, 0).unwrap();
        assert_eq!(show.current().unwrap(), Some(order[0]));
        assert_eq!(notes(&show), "P1");
        let names = snapshot
            .model()
            .page_objects()?
            .into_values()
            .flatten()
            .map(|id| text(snapshot, id).map(ToOwned::to_owned))
            .collect::<Result<Vec<_>>>()?;
        assert!(names.contains(&"new".to_owned()) && !names.contains(&"P2".to_owned()));
        assert!(!names.contains(&"P4".to_owned()));
    }
    Ok(())
}
