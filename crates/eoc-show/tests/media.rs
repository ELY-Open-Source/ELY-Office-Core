use eoc_model::{
    Document, Drawing, MediaBookmark, MediaCaption, MediaKind, MediaSource, Model, ModelError,
    ObjectId, Shape, SlideId, SlideMedia,
};
use eoc_show::media::{Command::*, Crossing, Error, Failure, LocalMedia, Player, State};

const MP4: &[u8] = include_bytes!("../../../tests/fixtures/sync.mp4");
const VTT: &str = "\u{feff}WEBVTT\r\n\r\nNOTE EOC\r\n\r\nA\r\n00:00.100 --> 00:00.400 line:90%\r\n形式\r\n\r\n00:00:00.250 --> 00:00:00.300\r\n形势\r\n";

fn clip() -> SlideMedia {
    let mut m = SlideMedia::new(
        MediaKind::Video,
        MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: MP4.into(),
        },
    );
    m.duration_ms = Some(2000);
    m.trim_start_ms = 100;
    m.trim_tail_ms = 400;
    m.volume = 60000;
    m.fade_in_ms = 200;
    m.fade_out_ms = 100;
    m.hide_when_idle = true;
    m.bookmarks = [50, 100, 250, 1500, 1600, 1999]
        .into_iter()
        .map(|position_ms| MediaBookmark {
            name: position_ms.to_string(),
            position_ms,
        })
        .collect();
    m.captions.push(MediaCaption {
        language: "zh-CN".into(),
        webvtt: VTT.as_bytes().into(),
    });
    m.selected_caption = Some(0);
    m
}

fn deck(media: SlideMedia) -> Result<(Document, SlideId, ObjectId), ModelError> {
    let mut m = Model::default();
    let p = m.begin_slide()?;
    let id = m.insert_on_slide(
        p,
        Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 640000,
            height_emu: 360000,
            shape: Shape::Rectangle,
        },
    )?;
    m.record_slide_media(id, media)?;
    Ok((Document::new(m)?, p, id))
}

fn play(media: SlideMedia) -> Result<Player, Error> {
    let (doc, p, id) = deck(media).unwrap();
    Player::open(&doc.snapshot().unwrap(), p, id, 2000, None)
}

#[test]
fn presentation_clock_clips_both_streams_and_discards_stale_callbacks() -> Result<(), Error> {
    let mut p = play(clip())?;
    assert_eq!(p.data(), MP4);
    assert!(!p.status().visible);
    let start = p.command(Play, 1000)?;
    assert_eq!(start.position_ms, 100);
    assert_eq!(
        start.crossings,
        [Crossing {
            bookmark: 1,
            first_cycle: 0,
            count: 1
        }]
    );
    assert_eq!(start.gain, 0.);
    let req = p.request();
    assert_eq!((req.position_ms(), req.end_ms()), (100, 1600));
    for origin in [-2_000_000, 0, 5_000_000] {
        assert_eq!(
            p.presentation_offset_us(&req, origin + 99_999, origin)?,
            None
        );
        assert_eq!(
            p.presentation_offset_us(&req, origin + 100_000, origin)?,
            Some(0)
        );
        assert_eq!(
            p.presentation_offset_us(&req, origin + 1_599_999, origin)?,
            Some(1_499_999)
        );
        assert_eq!(
            p.presentation_offset_us(&req, origin + 1_600_000, origin)?,
            None
        );
    }
    assert_eq!(p.command(Tick, 1100)?.gain, 0.3);
    assert_eq!(p.presentation_offset_us(&req, 150_000, 0)?, Some(-50_000));
    let paused = p.command(Pause, 1200)?;
    assert_eq!(paused.state, State::Paused);
    assert_eq!(paused.gain, 0.);
    assert!(paused.visible);
    assert_eq!(
        paused.crossings,
        [Crossing {
            bookmark: 2,
            first_cycle: 0,
            count: 1
        }]
    );
    assert_eq!(p.command(Tick, 8000)?.position_ms, 300);
    assert_eq!(
        p.presentation_offset_us(&req, 300_000, 0)
            .unwrap_err()
            .reason,
        Failure::Stale
    );
    assert_eq!(p.presentation_offset_us(&p.request(), 300_000, 0)?, None);
    assert_eq!(p.command(Play, 8000)?.gain, 0.6);
    let old = p.request();
    let seek = p.command(Seek(1550), 8000)?;
    assert!(seek.crossings.is_empty());
    assert_eq!(seek.gain, 0.3);
    assert_eq!(
        p.fail(&old, Failure::Corrupt).unwrap_err().reason,
        Failure::Stale
    );
    let end = p.command(Tick, 8050)?;
    assert_eq!(
        (end.state, end.position_ms, end.gain, end.visible),
        (State::Ended, 1600, 0., false)
    );
    assert!(end.crossings.is_empty());
    assert_eq!(p.command(Play, 9000)?.position_ms, 100);
    assert_eq!(p.command(Stop, 9100)?.state, State::Stopped);
    Ok(())
}

#[test]
fn skipped_loops_count_bookmarks_without_emitting_trimmed_markers() -> Result<(), Error> {
    let mut p = play(SlideMedia {
        loop_playback: true,
        ..clip()
    })?;
    p.command(Play, 0)?;
    let old = p.request();
    let laps = 1_000_000_000;
    let s = p.command(Tick, 1500 * laps + 150)?;
    assert_eq!((s.cycle, s.position_ms), (laps, 250));
    assert_eq!(
        s.crossings,
        [
            Crossing {
                bookmark: 2,
                first_cycle: 0,
                count: laps + 1
            },
            Crossing {
                bookmark: 3,
                first_cycle: 0,
                count: laps
            },
            Crossing {
                bookmark: 1,
                first_cycle: 1,
                count: laps
            },
        ]
    );
    assert_eq!(
        p.presentation_offset_us(&old, 150000, 0)
            .unwrap_err()
            .reason,
        Failure::Stale
    );
    let s = p.command(Tick, 1500 * (laps + 1))?;
    assert_eq!((s.cycle, s.position_ms), (laps + 1, 100));
    assert_eq!(
        s.crossings,
        [
            Crossing {
                bookmark: 3,
                first_cycle: laps,
                count: 1
            },
            Crossing {
                bookmark: 1,
                first_cycle: laps + 1,
                count: 1
            },
        ]
    );
    assert!(p.command(Pause, 1500 * (laps + 1))?.crossings.is_empty());
    assert!(p.command(Play, 1500 * (laps + 1))?.crossings.is_empty());
    Ok(())
}

#[test]
fn captions_use_source_time_and_keep_the_selected_track_on_error() -> Result<(), Error> {
    let mut m = clip();
    m.captions.push(MediaCaption {
        language: "en".into(),
        webvtt: b"WEBVTT\n\n00:60.000 --> 00:61.000\nA".as_slice().into(),
    });
    let mut p = play(m)?;
    let texts = |p: &Player| p.captions().map(|c| c.text.clone()).collect::<Vec<_>>();
    assert_eq!(p.captions().count(), 0);
    p.command(Play, 0)?;
    let cue = p.captions().next().unwrap();
    assert_eq!(cue.identifier.as_deref(), Some("A"));
    assert_eq!(cue.settings, "line:90%");
    p.command(Tick, 150)?;
    assert_eq!(texts(&p), ["形式", "形势"]);
    for i in [1, 2] {
        assert_eq!(
            p.select_caption(Some(i)).unwrap_err().reason,
            Failure::Caption
        );
        assert_eq!(texts(&p), ["形式", "形势"]);
    }
    p.command(Pause, 200)?;
    assert_eq!(texts(&p), ["形式"]);
    p.select_caption(None)?;
    assert_eq!(p.captions().count(), 0);
    p.select_caption(Some(0))?;
    p.command(Seek(400), 300)?;
    assert_eq!(p.captions().count(), 0);
    p.command(Seek(250), 300)?;
    assert_eq!(texts(&p), ["形式", "形势"]);
    p.command(Stop, 300)?;
    assert_eq!(p.captions().count(), 0);
    Ok(())
}

#[test]
fn host_grants_are_specific_to_the_link_snapshot_and_object() -> Result<(), ModelError> {
    let mut media = clip();
    media.source = MediaSource::local("sync.mp4".into())?;
    let (doc, page, id) = deck(media.clone())?;
    let a = doc.snapshot()?;
    let grant = LocalMedia::authorize(&a, page, id, MP4.into()).unwrap();
    assert_eq!(
        Player::open(&a, page, id, 2000, None).err(),
        Some(Error {
            page,
            object: id,
            reason: Failure::Unauthorized
        })
    );
    assert_eq!(
        Player::open(&a, page, id, 2000, Some(&grant))
            .unwrap()
            .data(),
        MP4
    );
    let b = doc.edit(a.version(), |tx| tx.duplicate(id).map(|_| ()))?;
    let other = b.model().order()[1];
    let updated = LocalMedia::authorize(&b, page, id, MP4.into()).unwrap();
    for (object, token) in [(id, &grant), (other, &updated)] {
        assert_eq!(
            Player::open(&b, page, object, 2000, Some(token)).err(),
            Some(Error {
                page,
                object,
                reason: Failure::Unauthorized
            })
        );
    }
    for (source, reason) in [
        (
            MediaSource::from_link("https://example.invalid/sync.mp4".into())?,
            Failure::Online,
        ),
        (MediaSource::Missing("sync.mp4".into()), Failure::Missing),
    ] {
        let (doc, page, object) = deck(SlideMedia {
            source,
            ..media.clone()
        })?;
        let s = doc.snapshot()?;
        assert_eq!(
            LocalMedia::authorize(&s, page, object, MP4.into())
                .err()
                .unwrap()
                .reason,
            Failure::Unauthorized
        );
        assert_eq!(
            Player::open(&s, page, object, 2000, Some(&grant)).err(),
            Some(Error {
                page,
                object,
                reason
            })
        );
    }
    Ok(())
}

#[test]
fn invalid_commands_are_atomic_and_decoder_errors_identify_the_target() -> Result<(), Error> {
    let mut p = play(SlideMedia {
        mute: true,
        rewind: true,
        ..clip()
    })?;
    p.command(Play, 300)?;
    assert_eq!(p.command(Tick, 700)?.gain, 0.);
    let saved = p.status();
    let req = p.request();
    for (cmd, t) in [(Tick, 699), (Seek(99), 800), (Seek(1600), 900)] {
        assert_eq!(p.command(cmd, t).unwrap_err().reason, Failure::InvalidTime);
        assert_eq!(p.status(), saved);
    }
    let e = p.fail(&req, Failure::DecoderUnavailable)?;
    assert_eq!(
        (e.page, e.object, e.reason),
        (p.page(), p.object(), Failure::DecoderUnavailable)
    );
    assert_eq!(p.command(Play, 800), Err(e));
    assert_eq!(p.status().state, State::Failed(e.reason));
    assert_eq!(
        p.fail(&req, Failure::Corrupt).unwrap_err().reason,
        Failure::Stale
    );
    p.command(Stop, 800)?;
    p.command(Play, 800)?;
    let end = p.command(Tick, 2300)?;
    assert_eq!((end.state, end.position_ms), (State::Ended, 100));
    assert_eq!(end.crossings.len(), 2);
    Ok(())
}
