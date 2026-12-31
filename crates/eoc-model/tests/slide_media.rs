use eoc_model::{
    Crop, Document, Drawing, MediaBookmark, MediaCaption, MediaKind, MediaSource, MediaStart,
    MediaTrack, Model, ModelError, Object, Picture, PictureData, Shape, SlideMedia,
    TransitionSound,
};

fn drawing(shape: Shape) -> Drawing {
    Drawing {
        left_emu: 200,
        top_emu: 100,
        width_emu: 640_000,
        height_emu: 360_000,
        shape,
    }
}

fn video() -> Result<SlideMedia, ModelError> {
    let mut media = SlideMedia::new(MediaKind::Video, MediaSource::local("../ABC.mp4".into())?);
    media.start = MediaStart::InSequence;
    media.duration_ms = Some(9000);
    media.trim_start_ms = 500;
    media.trim_tail_ms = 1500;
    media.fade_in_ms = 250;
    media.fade_out_ms = 750;
    media.volume = 52_000;
    media.bookmarks.push(MediaBookmark {
        name: "A".into(),
        position_ms: 1450,
    });
    media.captions.push(MediaCaption {
        language: "en".into(),
        webvtt: b"WEBVTT\n\n00:00.000 --> 00:01.000\nABC\n"
            .as_slice()
            .into(),
    });
    media.selected_caption = Some(0);
    Ok(media)
}

#[test]
fn media_history_and_duplicate_keep_their_own_source_and_poster() -> Result<(), ModelError> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let doc = Document::new(model)?;
    let poster = drawing(Shape::Picture(Picture {
        data: PictureData::new([1u8].as_slice().into(), 1, 1)?,
        crop: Crop::default(),
        alt_text: "ABC".into(),
    }));
    let old = video()?;
    let first = doc.edit(doc.snapshot()?.version(), |tx| {
        tx.insert_slide_media(page, poster.clone(), old.clone())?;
        Ok(())
    })?;
    let original = first.model().order()[0];
    let second = doc.edit(first.version(), |tx| tx.duplicate(original).map(|_| ()))?;
    let copy = second.model().order()[1];
    assert_eq!(second.model().slide_media(copy)?, Some(&old));
    let mut updated = old.clone();
    updated.source = MediaSource::local("file:///ABC.mp4".into())?;
    updated.poster_ms = Some(1660);
    updated.loop_playback = true;
    updated.trim_tail_ms = 0;
    updated.trim_end_ms = Some(8000);
    let changed = doc.edit(second.version(), |tx| {
        tx.replace_picture(copy, PictureData::new([2u8].as_slice().into(), 2, 1)?)?;
        tx.crop_picture(copy, Crop::new(2500, 0, 0, 0)?)?;
        tx.set_slide_media(copy, Some(updated.clone()))
    })?;
    assert_eq!(changed.model().slide_media(original)?, Some(&old));
    assert_eq!(changed.model().slide_media(copy)?, Some(&updated));
    assert_eq!(
        changed.model().object(original)?,
        &Object::Drawing(poster.clone())
    );
    assert_ne!(
        changed.model().object(copy)?,
        &Object::Drawing(poster.clone())
    );
    assert_eq!(second.model().slide_media(copy)?, Some(&old));
    let removed = doc.edit(changed.version(), |tx| tx.set_slide_media(copy, None))?;
    assert!(removed.changes().updated.contains(&copy));
    assert!(removed.changes().invalidated.contains(&copy));
    assert_eq!(removed.model().slide_media(copy)?, None);
    assert_eq!(removed.model().object(copy)?, changed.model().object(copy)?);
    let undone = doc.undo(removed.version())?;
    assert_eq!(undone.model().slide_media(copy)?, Some(&updated));
    let first_copy = doc.undo(undone.version())?;
    assert_eq!(first_copy.model().slide_media(copy)?, Some(&old));
    assert_eq!(first_copy.model().object(copy)?, &Object::Drawing(poster));
    let last = doc.redo(first_copy.version())?;
    assert_eq!(last.model().slide_media(copy)?, Some(&updated));
    Ok(())
}

#[test]
fn clip_boundaries_remain_relative_to_the_end_until_duration_is_known() -> Result<(), ModelError> {
    let mut media = video()?;
    media.duration_ms = None;
    assert_eq!(media.clip_end(8000)?, 6500);
    assert_eq!(media.clip_end(9000)?, 7500);
    assert_eq!(media.clip_end(3000)?, 1500);
    for d in [0, 1499, 2000, 2999] {
        assert_eq!(media.clip_end(d), Err(ModelError::InvalidMedia));
    }
    for invalid in [
        SlideMedia {
            trim_end_ms: Some(8000),
            ..media.clone()
        },
        SlideMedia {
            trim_end_ms: Some(500),
            trim_tail_ms: 0,
            ..media.clone()
        },
        SlideMedia {
            duration_ms: Some(1999),
            ..media.clone()
        },
        SlideMedia {
            fade_in_ms: u64::MAX,
            ..media.clone()
        },
        SlideMedia {
            selected_caption: Some(1),
            ..media.clone()
        },
        SlideMedia {
            volume: 100_001,
            ..media.clone()
        },
        SlideMedia {
            track: MediaTrack::Across(0),
            ..media.clone()
        },
        SlideMedia {
            bookmarks: vec![media.bookmarks[0].clone(); 2],
            ..media.clone()
        },
    ] {
        assert_eq!(invalid.validate(), Err(ModelError::InvalidMedia));
    }
    let mut sound = SlideMedia::new(MediaKind::Audio, MediaSource::local("../ABC.mp3".into())?);
    for slides in [0, 1] {
        sound.track = MediaTrack::Across(slides);
        assert_eq!(sound.validate(), Err(ModelError::InvalidMedia));
    }
    sound.track = MediaTrack::Across(2);
    sound.validate()?;
    sound.track = MediaTrack::Slide;
    sound.validate()?;
    Ok(())
}

#[test]
fn imported_addresses_are_inert_and_invalid_edits_do_not_change_the_snapshot()
-> Result<(), ModelError> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let id = model.insert_on_slide(page, drawing(Shape::Rectangle))?;
    let old = SlideMedia::new(
        MediaKind::Video,
        MediaSource::from_link("https://example.invalid/ABC.mp4".into())?,
    );
    model.record_slide_media(id, old.clone())?;
    assert!(matches!(&old.source, MediaSource::Online(_)));
    for link in [
        "//example.invalid/A",
        r"/\example.invalid/A",
        "file://example.invalid/A",
        "file:////example.invalid/A",
        "https://example.invalid/A",
    ] {
        assert_eq!(MediaSource::local(link.into()), Err(ModelError::ReadOnly));
    }
    assert!(matches!(
        MediaSource::local("C:/ABC.mp4".into())?,
        MediaSource::Absolute(_)
    ));
    assert!(matches!(
        MediaSource::local("ABC.mp4".into())?,
        MediaSource::Relative(_)
    ));
    assert!(MediaSource::local("A\0B".into()).is_err());
    let doc = Document::new(model)?;
    let start = doc.snapshot()?;
    assert!(matches!(
        doc.edit(start.version(), |tx| {
            tx.insert_slide_media(page, drawing(Shape::Rectangle), old.clone())
                .map(|_| ())
        }),
        Err(ModelError::ReadOnly)
    ));
    assert!(matches!(
        doc.edit(start.version(), |tx| {
            tx.set_slide_media(id, Some(video()?))?;
            tx.insert_slide_media(page, drawing(Shape::TextBox(String::new())), video()?)
                .map(|_| ())
        }),
        Err(ModelError::InvalidMedia)
    ));
    assert_eq!(doc.snapshot()?.version(), start.version());
    assert_eq!(doc.snapshot()?.model().slide_media(id)?, Some(&old));
    let new = doc.edit(start.version(), |tx| tx.set_slide_media(id, Some(video()?)))?;
    assert_eq!(new.model().slide_media(id)?, Some(&video()?));
    Ok(())
}

#[test]
fn moving_the_document_lists_relative_links_and_rebasing_keeps_their_file() -> Result<(), ModelError>
{
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let place = |link: &str| -> Result<SlideMedia, ModelError> {
        Ok(SlideMedia::new(
            MediaKind::Audio,
            MediaSource::local(link.into())?,
        ))
    };
    let mut ids = Vec::new();
    for link in ["../ABC.mp3", "C:/ABC.mp3", "A/B.mp3"] {
        ids.push(model.insert_slide_media(page, drawing(Shape::Rectangle), place(link)?)?);
    }
    let (from, to) = (r"c:\Show\One\A.pptx", "C:/Show/Two/A.pptx");
    let moved = model.moved_slide_media(from, to)?;
    assert_eq!(moved.len(), 1);
    assert_eq!((moved[0].slide, moved[0].object), (page, ids[2]));
    assert_eq!(moved[0].before, "C:/Show/One/A/B.mp3");
    assert_eq!(moved[0].after, "C:/Show/Two/A/B.mp3");
    assert_eq!(model.moved_slide_media(from, "D:/A.pptx")?.len(), 2);
    let source = &model
        .slide_media(ids[2])?
        .ok_or(ModelError::InvalidMedia)?
        .source;
    let kept = source.rebased(from, to)?;
    assert_eq!(kept, MediaSource::Relative("../One/A/B.mp3".into()));
    assert_eq!(kept.resolved(to)?, source.resolved(from)?);
    assert_eq!(
        source.rebased(from, "//EOC/Share/A.pptx")?,
        MediaSource::Absolute("C:/Show/One/A/B.mp3".into())
    );
    assert_eq!(
        source.resolved("Show/A.pptx"),
        Err(ModelError::InvalidMedia)
    );
    Ok(())
}

#[test]
fn transition_sounds_follow_copies_removal_and_history() -> Result<(), ModelError> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let doc = Document::new(model)?;
    let sound = TransitionSound::Play {
        name: "EOC".into(),
        source: MediaSource::Embedded {
            mime: "audio/wav".into(),
            bytes: [1u8].as_slice().into(),
        },
        looped: true,
    };
    let start = doc.snapshot()?;
    let set = doc.edit(start.version(), |tx| {
        tx.set_slide_sound(page, Some(sound.clone()))
    })?;
    assert!(set.changes().slides.contains(&page));
    let two = doc.edit(set.version(), |tx| tx.duplicate_slide(page).map(|_| ()))?;
    let copy = two.model().slides()[1];
    assert_eq!(two.model().slide_sound(copy)?, Some(&sound));
    let stop = doc.edit(two.version(), |tx| {
        tx.set_slide_sound(copy, Some(TransitionSound::Stop))
    })?;
    assert_eq!(stop.model().slide_sound(page)?, Some(&sound));
    let video = TransitionSound::Play {
        name: String::new(),
        source: MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: [1u8].as_slice().into(),
        },
        looped: false,
    };
    assert!(matches!(
        doc.edit(stop.version(), |tx| tx.set_slide_sound(page, Some(video))),
        Err(ModelError::InvalidMedia)
    ));
    let undone = doc.undo(stop.version())?;
    assert_eq!(undone.model().slide_sound(copy)?, Some(&sound));
    Ok(())
}
