use eoc::model::{
    AnimationEffect, CellAddress, CellValue, Document, DocumentId, Drawing, ObjectId, Scoreboard,
    Shape, SlideAnimation, SlideSettings, SlideSize, Snapshot,
};
use eoc::show::session::{
    Audience, AudiencePage, Checkpoint, Command, Error, MAX_SCORE_COLUMNS, MAX_SCORE_ROWS, Mode,
    ScoreReport, ScoreState, Show, Start, Targets,
};
use eoc::table::{edit, format::Locale, score, score::Grant};
use eoc::{
    Conformance::{Strict, Transitional},
    FileFormat::{self, Odp, Ods, Pptx, Xlsx},
    OdfVersion::{V1_3, V1_4},
    SaveTarget, Session,
};

// Whatever the reader returns must fit the show.
const _: () = assert!(score::MAX_ROWS == MAX_SCORE_ROWS && score::MAX_COLUMNS == MAX_SCORE_COLUMNS);

const PASSWORD: &str = "test-only-show";
const NOTE: &str = "private-note-7F";
const BOOK: &str = "private-book-7F";
const HIDDEN: &str = "outside-table-7F";
const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};

fn encrypt(plain: &[u8], format: FileFormat) -> Vec<u8> {
    if matches!(format, Pptx(_)) {
        let params = msoffice_crypto::EncryptParams {
            spin_count: 1000,
            ..Default::default()
        };
        msoffice_crypto::encrypt_ooxml_with_params(plain, PASSWORD, params).unwrap()
    } else {
        let params = odf_crypto::Argon2Params::new(2, 128, 2).unwrap();
        odf_crypto::encrypt_with_params(plain, PASSWORD, params).unwrap()
    }
}

fn presentation(format: FileFormat) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let first = base.model().slides()[0];
    let edited = doc
        .edit(base.version(), |tx| {
            tx.set_slide_size(SlideSize {
                width_emu: 12_192_000,
                height_emu: 6_858_000,
            })?;
            tx.set_slide_notes(first, NOTE.into())?;
            let object = tx.insert_on_slide(
                first,
                Drawing {
                    left_emu: 100_000,
                    top_emu: 150_000,
                    width_emu: 1_000_000,
                    height_emu: 500_000,
                    shape: Shape::Rectangle,
                },
            )?;
            tx.insert_slide(1)?;
            tx.set_slide_animations(
                first,
                vec![SlideAnimation {
                    duration_ms: 400,
                    ..SlideAnimation::new(object, AnimationEffect::FadeIn)
                }],
            )?;
            tx.set_slide_settings(
                first,
                SlideSettings {
                    score: Some(Scoreboard {
                        path: Some(BOOK.into()),
                        name: BOOK.into(),
                        sheet: "Sheet1".into(),
                    }),
                    timer: None,
                },
            )
        })
        .unwrap();
    session.encode(&edited, SaveTarget::NewFile).unwrap()
}

fn set(doc: &Document, sheet: ObjectId, cells: &[(u32, u32, &str)]) -> Snapshot {
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        for &(row, column, text) in cells {
            let at = CellAddress {
                table: sheet,
                row,
                column,
            };
            edit::set_value(tx, at, CellValue::Text(text.into()))?;
        }
        Ok(())
    })
    .unwrap()
}

fn page(show: &Show) -> AudiencePage {
    match show.audience(2).unwrap().1 {
        Audience::Slide(page) => page,
        output => panic!("{output:?}"),
    }
}

fn begin(snapshot: &Snapshot) -> Show {
    Show::new(snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, 0).unwrap()
}

fn state(session: &Session<'_>, id: DocumentId) -> (Snapshot, u64, bool) {
    let doc = session.document(id).unwrap();
    (
        doc.snapshot().unwrap(),
        doc.saved_revision().unwrap(),
        doc.is_modified().unwrap(),
    )
}

fn unchanged(session: &Session<'_>, id: DocumentId, before: &(Snapshot, u64, bool)) {
    let after = state(session, id);
    assert_eq!(after.0.version(), before.0.version());
    assert_eq!(after.0.content_id(), before.0.content_id());
    assert_eq!((after.1, after.2), (before.1, before.2));
}

#[test]
fn an_encrypted_deck_shows_allowed_scores_and_neither_document_changes() -> Result<(), Error> {
    for (deck, book) in [
        (Pptx(Strict), Xlsx(Strict)),
        (Pptx(Transitional), Ods(V1_3)),
        (Odp(V1_4), Xlsx(Transitional)),
    ] {
        let mut session = Session::default();
        let bytes = encrypt(&presentation(deck), deck);
        let deck = session
            .open_encrypted_bytes(&bytes, PASSWORD.as_bytes())
            .unwrap();
        let book = session.create(book).unwrap();
        let sheet = state(&session, book).0.model().order()[0];
        set(
            session.document(book).unwrap(),
            sheet,
            &[(0, 0, "Lions"), (0, 1, "3"), (2, 0, HIDDEN)],
        );
        let (show_before, book_before) = (state(&session, deck), state(&session, book));
        let first = show_before.0.model().slides()[0];
        let name = &show_before.0.model().slide_settings(first)?.score;
        let grant = Grant::new(&book_before.0, &name.as_ref().unwrap().sheet).unwrap();

        let mut show = begin(&show_before.0);
        show.allow_scores(first)?;
        let request = show.request_scores(first)?;
        let read = grant.read(&book_before.0, Locale::default()).unwrap();
        show.report_scores(
            &request,
            ScoreReport::Rows {
                rows: read.rows,
                settled: read.settled,
            },
        )?;
        show.command(Command::Advance, 10)?;
        let shown = page(&show).scores.unwrap();
        assert_eq!(shown.state, ScoreState::Live);
        assert_eq!(*shown.rows, [vec!["Lions".to_owned(), "3".to_owned()]]);
        let public = format!("{:?}", show.audience(2)?);
        for private in [NOTE, BOOK, HIDDEN] {
            assert!(!public.contains(private), "{private}");
        }
        assert_eq!(show.presenter(1)?.1.notes, NOTE);
        unchanged(&session, deck, &show_before);
        unchanged(&session, book, &book_before);

        // Later edits stay in the editors until the next show and the next read.
        let doc = session.document(deck).unwrap();
        doc.edit(show_before.0.version(), |tx| {
            tx.set_slide_notes(first, "edited".into())
        })
        .unwrap();
        let newer = set(session.document(book).unwrap(), sheet, &[(0, 1, "4")]);
        assert_eq!(show.presenter(1)?.1.notes, NOTE);
        assert_eq!(*page(&show).scores.unwrap().rows, *shown.rows);
        let request = show.request_scores(first)?;
        show.report_scores(&request, ScoreReport::Changed)?;
        assert_eq!(page(&show).scores.unwrap().state, ScoreState::Changed);
        let request = show.request_scores(first)?;
        let read = grant.read(&newer, Locale::default()).unwrap();
        show.report_scores(
            &request,
            ScoreReport::Rows {
                rows: read.rows,
                settled: read.settled,
            },
        )?;
        assert_eq!(page(&show).scores.unwrap().rows[0][1], "4");
        assert_eq!(show.version()?, show_before.0.version());
        let edited = state(&session, deck);
        show.command(Command::Exit, 20)?;
        unchanged(&session, deck, &edited);
        assert_eq!(begin(&edited.0).presenter(1)?.1.notes, "edited");
        let undone = doc.undo(edited.0.version()).unwrap();
        assert_eq!(undone.model().slide_notes(first)?, NOTE);
    }
    Ok(())
}

#[test]
fn a_checkpoint_resumes_after_the_deck_is_saved_and_reopened() -> Result<(), Error> {
    for format in [Pptx(Strict), Pptx(Transitional), Odp(V1_3), Odp(V1_4)] {
        let mut session = Session::default();
        let id = session.open_bytes(&presentation(format)).unwrap();
        let snapshot = state(&session, id).0;
        let mut show = begin(&snapshot);
        show.command(Command::Advance, 100)?;
        show.command(Command::Tick, 300)?;
        let bytes = show.checkpoint(&[])?.encode();
        let saved = session.encode(&snapshot, SaveTarget::NewFile).unwrap();

        let mut later = Session::default();
        let id = later.open_bytes(&saved).unwrap();
        let reopened = state(&later, id).0;
        let record = Checkpoint::decode(&bytes).unwrap();
        let mut copy = Show::restore(&reopened, &record, 0)
            .unwrap_or_else(|error| panic!("{format:?} {error:?}"))
            .show;
        copy.command(Command::Bind(SCREENS), 0)?;
        copy.command(Command::Resume, 0)?;
        assert_eq!(copy.elapsed_ms()?, 300);
        let poses = |show: &Show| page(show).layers.into_values().collect::<Vec<_>>();
        assert_eq!(poses(&copy), poses(&show));
        assert!(poses(&copy)[0].opacity > 0. && poses(&copy)[0].opacity < 1.);
        copy.command(Command::Advance, 500)?;
        assert_eq!(copy.current()?, Some(reopened.model().slides()[1]));
    }
    Ok(())
}
