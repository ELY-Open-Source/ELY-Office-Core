use super::*;
use eoc_model::{Countdown, SlideSettings, TimerEnding, TimerSound, TimerSpot};

const COMMENT: &str = concat!(
    "ElyShow\n",
    r#"{"version":1,"slides":[{"slide":0,"timer":{"id":1,"seconds":90,"spot":"top"}}]}"#
);

fn deck(format: FileFormat, comment: &[u8]) -> Result<Vec<u8>> {
    let (_, bytes) = blank_and_first(format, ORIGINAL)?;
    let mut archive = ZipWriter::new_append(Cursor::new(bytes))?;
    archive.set_raw_comment(comment.into())?;
    Ok(archive.finish()?.into_inner())
}

fn replace_tail(path: &std::path::Path, bytes: &[u8], before: &str, after: &str) -> Result<()> {
    assert_eq!(before.len(), after.len());
    assert!(bytes.ends_with(before.as_bytes()));
    let mut writer = std::fs::OpenOptions::new().write(true).open(path)?;
    writer.seek(SeekFrom::Start((bytes.len() - before.len()) as u64))?;
    writer.write_all(after.as_bytes())?;
    assert_eq!(writer.metadata()?.len(), bytes.len() as u64);
    Ok(())
}

fn timer(seconds: u64) -> SlideSettings {
    SlideSettings {
        score: None,
        timer: Some(Countdown {
            id: 1,
            seconds,
            spot: TimerSpot::Top,
            at: None,
            ahead: false,
            ending: TimerEnding::None,
            sound: TimerSound::None,
        }),
    }
}

fn check_timer(bytes: &[u8], seconds: u64) -> Result<()> {
    let (package, document) = Package::open(bytes)?;
    package.check_show_comment()?;
    let snapshot = document.snapshot()?;
    let model = snapshot.model();
    assert_eq!(model.slide_settings(model.slides()[0])?, &timer(seconds));
    Ok(())
}

#[test]
fn replacing_only_the_timer_in_place_blocks_original_save_for_both_snapshots() -> Result<()> {
    let replacement = COMMENT.replace("90", "60");
    for format in formats().filter(|f| f.app() == Show) {
        let bytes = deck(format, COMMENT.as_bytes())?;
        with_path(&bytes, |mut file, path| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            session.check_source(id, file)?;
            session.check_show_comment(id)?;
            let document = session.document(id)?;
            let before = document.snapshot()?;
            let slide = before.model().slides()[0];
            assert_eq!(before.model().slide_settings(slide)?, &timer(90));
            let edited = document.edit(before.version(), |tx| {
                tx.set_slide_settings(slide, timer(30))
            })?;
            check_timer(&session.encode(&edited, SaveTarget::Original)?, 30)?;
            assert_eq!(file.stream_position()?, 11);

            replace_tail(path, &bytes, COMMENT, &replacement)?;
            assert_eq!(session.check_source(id, file), Err(Error::SourceChanged));
            assert_eq!(file.stream_position()?, 11);
            for snapshot in [&edited, &before] {
                assert_eq!(
                    session.encode(snapshot, SaveTarget::Original),
                    Err(Error::SourceChanged)
                );
                assert_eq!(file.stream_position()?, 11);
            }
            check_timer(&session.encode(&edited, SaveTarget::NewFile)?, 30)?;
            let old = session.encode(&before, SaveTarget::NewFile)?;
            check_timer(&old, 90)?;
            let archive = ZipArchive::new(Cursor::new(old))?;
            assert_eq!(archive.comment(), COMMENT.as_bytes());

            let offset = bytes.len() - COMMENT.len();
            let on_disk = std::fs::read(path)?;
            assert_eq!(&on_disk[..offset], &bytes[..offset]);
            assert_eq!(&on_disk[offset..], replacement.as_bytes());
            check_timer(&on_disk, 60)?;
            assert_eq!(document.snapshot()?.version(), edited.version());
            assert!(document.is_modified()?);
            assert_eq!(document.saved_revision()?, 0);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn a_foreign_tail_survives_original_encoding_after_a_later_timer_conflict() -> Result<()> {
    let mut comment = vec![0xff; usize::from(u16::MAX)];
    comment[0] = 0;
    for format in [Pptx(Transitional), Odp(OdfVersion::V1_4)] {
        let bytes = deck(format, &comment)?;
        with_file(&bytes, |mut file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            session.check_show_comment(id)?;
            let document = session.document(id)?;
            let before = document.snapshot()?;
            let slide = before.model().slides()[0];
            let (object, revised) = revision(&before, Show)?;
            let edited = document.edit(before.version(), |tx| tx.replace(object, revised))?;
            let conflict = document.edit(edited.version(), |tx| {
                tx.set_slide_settings(slide, timer(30))
            })?;
            assert_eq!(
                session.encode(&conflict, SaveTarget::Original),
                Err(Error::ShowCommentConflict)
            );
            assert_eq!(file.stream_position()?, 11);
            let output = session.encode(&edited, SaveTarget::Original)?;
            verify(&output, format, Some(REVISED))?;
            let archive = ZipArchive::new(Cursor::new(output))?;
            assert_eq!(archive.comment(), comment.as_slice());
            session.check_source(id, file)?;
            assert_eq!(document.snapshot()?.version(), conflict.version());
            assert_eq!(document.saved_revision()?, 0);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn correcting_the_tail_on_disk_does_not_clear_the_loaded_error() -> Result<()> {
    for format in [Pptx(Strict), Odp(OdfVersion::V1_4)] {
        for (comment, error) in [
            (COMMENT.replace('\n', "\r"), Error::InvalidShowComment),
            (
                COMMENT.replace("slide\":0", "slide\":1"),
                Error::InvalidSlideIndex,
            ),
        ] {
            let bytes = deck(format, comment.as_bytes())?;
            with_path(&bytes, |mut file, path| {
                let mut session = Session::default();
                let id = session.open(Source {
                    file,
                    credential: None,
                })?;
                session.check_source(id, file)?;
                assert_eq!(session.check_show_comment(id), Err(error));
                let document = session.document(id)?;
                let snapshot = document.snapshot()?;
                check_contents(&snapshot, Show, Some(ORIGINAL))?;
                assert_eq!(session.encode(&snapshot, SaveTarget::Original), Err(error));
                assert_eq!(file.stream_position()?, 11);
                assert!(!document.is_modified()?);

                replace_tail(path, &bytes, &comment, COMMENT)?;
                let mut current = std::fs::File::open(path)?;
                current.seek(SeekFrom::Start(5))?;
                assert_eq!(
                    session.check_source(id, &current),
                    Err(Error::SourceChanged)
                );
                assert_eq!(current.stream_position()?, 5);
                let (package, reopened) = Package::open_file(&current)?;
                package.check_show_comment()?;
                let fresh = reopened.snapshot()?;
                let model = fresh.model();
                assert_eq!(model.slide_settings(model.slides()[0])?, &timer(90));
                assert_eq!(current.stream_position()?, 5);
                assert_eq!(session.check_show_comment(id), Err(error));
                assert_eq!(session.encode(&snapshot, SaveTarget::NewFile), Err(error));
                Ok(())
            })?;
        }
    }
    Ok(())
}
