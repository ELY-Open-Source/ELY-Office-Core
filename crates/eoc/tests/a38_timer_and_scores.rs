//! Acceptance flow A38: countdown and scoreboard settings through page edits, a save and a range export.
//!
//! Foreign package comments are checked in `inputs/slide_tail.rs`, shown scores in `show_session.rs`.

use std::io::{Cursor, Read};

use eoc::model::{
    Countdown, Drawing, EditTarget, Scoreboard, Shape, SlideId, SlideSettings, SlideSize, Snapshot,
    TimerEnding, TimerSound, TimerSpot,
};
use eoc::show::session::{Audience, Mode, Show, Start, Targets};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError,
    FileFormat::{self, Odp, Pptx},
    FileIdentity, FileTarget, Fingerprint,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveOutcome, SaveStateError, SaveTarget, Session, SlideOmission, SlideRangeOptions,
};

type Result<T = ()> = std::result::Result<T, SaveStateError>;

const BOOK: &str = "C:/private/scores-746183.xlsx";
const NOTE: &str = "note-746184";

fn board() -> SlideSettings {
    SlideSettings {
        score: Some(Scoreboard {
            path: Some(BOOK.into()),
            name: "scores-746183".into(),
            sheet: "Sheet1".into(),
        }),
        timer: None,
    }
}

fn clock(seconds: u64) -> SlideSettings {
    SlideSettings {
        score: None,
        timer: Some(Countdown {
            id: 3,
            seconds,
            spot: TimerSpot::Corner,
            at: Some([0.25, 0.5]),
            ahead: true,
            ending: TimerEnding::Balloons,
            sound: TimerSound::Fanfare,
        }),
    }
}

/// The settings of each page next to the text that marks it.
fn state(snapshot: &Snapshot) -> Result<Vec<(String, SlideSettings)>> {
    let model = snapshot.model();
    let objects = model.page_objects()?;
    model
        .slides()
        .iter()
        .map(|page| {
            let text = EditTarget::Object(objects[page][0]).text(model)?;
            Ok((text.to_owned(), model.slide_settings(*page)?.clone()))
        })
        .collect()
}

fn reopen(bytes: &[u8]) -> Result<Vec<(String, SlideSettings)>> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    session.check_show_comment(id)?;
    state(&session.document(id)?.snapshot()?)
}

/// Every byte of a package that a reader could look at: parts, names and the archive comment.
fn contents(bytes: &[u8]) -> std::result::Result<String, FileError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    let mut all = String::from_utf8_lossy(archive.comment()).into_owned();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        all.push_str(&entry.name()?);
        let mut data = Vec::new();
        entry.read_to_end(&mut data)?;
        all.push_str(&String::from_utf8_lossy(&data));
    }
    Ok(all)
}

fn run(format: FileFormat) -> Result {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let made = doc.edit(blank.version(), |tx| {
        tx.set_slide_size(SlideSize {
            width_emu: 12_192_000,
            height_emu: 6_858_000,
        })?;
        for at in 1..4 {
            tx.insert_slide(at)?;
        }
        for (at, page) in tx.model().slides().to_vec().into_iter().enumerate() {
            tx.insert_on_slide(
                page,
                Drawing {
                    left_emu: 360_000,
                    top_emu: 360_000,
                    width_emu: 3_600_000,
                    height_emu: 720_000,
                    shape: Shape::TextBox(format!("P{at}")),
                },
            )?;
        }
        let pages = tx.model().slides().to_vec();
        tx.set_slide_notes(pages[1], NOTE.into())?;
        tx.set_slide_settings(pages[1], board())?;
        tx.set_slide_settings(pages[2], clock(90))
    })?;
    let bytes = session.encode(&made, SaveTarget::NewFile)?;
    session.close(id)?;

    let id = session.open_bytes(&bytes)?;
    session.check_show_comment(id)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let named = |order: &[usize], seconds| -> Vec<(String, SlideSettings)> {
        order
            .iter()
            .map(|n| {
                let settings = match n {
                    1 => board(),
                    2 => clock(seconds),
                    _ => SlideSettings::default(),
                };
                (format!("P{n}"), settings)
            })
            .collect()
    };
    assert_eq!(state(&start)?, named(&[0, 1, 2, 3], 90));
    let pages: Vec<SlideId> = start.model().slides().to_vec();

    // Each setting follows its page through moving, deleting and undoing.
    let moved = doc.edit(start.version(), |tx| tx.move_slide(pages[2], 0))?;
    assert_eq!(state(&moved)?, named(&[2, 0, 1, 3], 90));
    let removed = doc.edit(moved.version(), |tx| tx.remove_slide(pages[1]))?;
    assert_eq!(state(&removed)?, named(&[2, 0, 3], 90));
    let restored = doc.undo(removed.version())?;
    assert_eq!(state(&restored)?, named(&[2, 0, 1, 3], 90));

    // The countdown changes while the captured version is being written.
    let save = session.begin_save(&restored, SaveTarget::NewFile)?;
    let captured = session.encode(&restored, SaveTarget::NewFile)?;
    let changed = session.document(id)?.edit(restored.version(), |tx| {
        tx.set_slide_settings(pages[2], clock(30))
    })?;
    let written = FileTarget {
        identity: FileIdentity { volume: 1, file: 1 },
        fingerprint: Fingerprint {
            length: captured.len() as u64,
            digest: [1; 32],
        },
    };
    let report = session.finish_save(id, save, SaveOutcome::Committed(written))?;
    assert_eq!(report.saved, restored.version());
    assert_eq!(report.current, changed.version());
    assert!(report.modified);
    assert_eq!(reopen(&captured)?, named(&[2, 0, 1, 3], 90));
    let latest = session.encode(&changed, SaveTarget::NewFile)?;
    assert_eq!(reopen(&latest)?, named(&[2, 0, 1, 3], 30));

    // The audience screen names neither the source of the scores nor the notes.
    let screens = Targets {
        audience: 2,
        presenter: Some(1),
    };
    let show = Show::new(
        &changed,
        Start::Current(pages[1]),
        Mode::Fullscreen,
        screens,
        0,
    )
    .unwrap();
    let shown = show.audience(2).unwrap().1;
    assert!(matches!(shown, Audience::Slide(_)));
    let shown = format!("{shown:?}");
    for secret in ["746183", NOTE] {
        assert!(!shown.contains(secret), "{secret}");
    }

    // After a restart from the captured file, a range without that page keeps its secrets.
    let mut fresh = Session::default();
    let id = fresh.open_bytes(&captured)?;
    let recovered = fresh.document(id)?.snapshot()?;
    let order = recovered.model().slides().to_vec();
    let options = SlideRangeOptions {
        hidden: false,
        notes: true,
        comments: true,
        captions: true,
    };
    let range = fresh.plan_slide_range(&recovered, &[order[0], order[3]], format, options)?;
    let omitted = range.omitted().to_vec();
    let output = range.encode()?;
    let all = contents(&output)?;
    for secret in ["746183", NOTE, "P0", "P1"] {
        assert!(!all.contains(secret), "{format:?} {secret}");
    }
    // A range never carries page settings. The plan names the page that loses them.
    assert!(omitted.contains(&SlideOmission::Settings(order[0])));
    let plain = ["P2", "P3"].map(|page| (page.to_owned(), SlideSettings::default()));
    assert_eq!(reopen(&output)?, plain, "{format:?}");
    assert_eq!(state(&recovered)?, named(&[2, 0, 1, 3], 90));
    Ok(())
}

#[test]
fn a38_settings_follow_their_page_and_a_range_leaks_no_source() -> Result {
    for format in [
        Pptx(Strict),
        Pptx(Transitional),
        Odp(V1_2),
        Odp(V1_3),
        Odp(V1_4),
        Odp(V1_4Extended),
    ] {
        run(format)?;
    }
    Ok(())
}
