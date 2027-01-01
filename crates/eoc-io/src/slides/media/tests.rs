use super::*;
use crate::{FileFormat, Input, Package};
use eoc_model::{Crop, Drawing, MediaStart, Object, Picture, Shape};

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const PATH: &str = "ppt/slides/slide1.xml";
pub(crate) const VIDEO_BYTES: &[u8] = include_bytes!("../../../../../tests/fixtures/sync.mp4");
pub(crate) const CAPTION: &[u8] = b"\xef\xbb\xbfWEBVTT\r\n\r\n00:00.250 --> 00:01.125\r\nABC\r\n";
const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";

pub(crate) fn video() -> SlideMedia {
    let mut v = SlideMedia::new(
        MediaKind::Video,
        MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: VIDEO_BYTES.into(),
        },
    );
    v.duration_ms = Some(2000);
    v.trim_start_ms = 125;
    v.trim_end_ms = Some(1625);
    v.fade_in_ms = 100;
    v.fade_out_ms = 300;
    v.volume = 36_375;
    v.loop_playback = true;
    v.full_screen = true;
    v.hide_when_idle = true;
    v.rewind = true;
    v.poster_ms = Some(375);
    v.captions.push(MediaCaption {
        language: "en-US".into(),
        webvtt: CAPTION.into(),
    });
    v.selected_caption = Some(0);
    v.bookmarks.push(MediaBookmark {
        name: "A&B".into(),
        position_ms: 1000,
    });
    v
}

pub(crate) fn audio() -> Result<SlideMedia> {
    let mut m = SlideMedia::new(MediaKind::Audio, MediaSource::local("../ABC.mp3".into())?);
    m.start = MediaStart::Automatic;
    m.track = MediaTrack::Across(3);
    m.mute = true;
    m.volume = 50000;
    Ok(m)
}

pub(crate) fn poster_drawing() -> Result<Drawing> {
    Ok(Drawing {
        left_emu: 635,
        top_emu: 1270,
        width_emu: 1_600_000,
        height_emu: 900_000,
        shape: Shape::Picture(Picture {
            data: eoc_render::picture_data(GIF.into())?,
            crop: Crop::new(1000, 0, 5500, 0)?,
            alt_text: "ABC".into(),
        }),
    })
}

pub(crate) fn fixture(format: FileFormat) -> Result<Vec<u8>> {
    let (pkg, doc) = Package::create(format)?;
    let initial = doc.snapshot()?;
    let slide = initial.model().slides()[0];
    let poster = poster_drawing()?;
    let audio = audio()?;
    let next = doc.edit(initial.version(), |tx| {
        tx.insert_slide_media(slide, poster, video())?;
        tx.insert_slide_media(
            slide,
            Drawing {
                left_emu: 2_000_000,
                top_emu: 800,
                width_emu: 180_000,
                height_emu: 180_000,
                shape: Shape::Rectangle,
            },
            audio,
        )?;
        Ok(())
    })?;
    pkg.encode(&next)
        .inspect_err(|code| eprintln!("stage=media_create format={format:?} code={code:?}"))
}

pub(crate) fn check_pair(m: &Model) -> Result<()> {
    let &[a, b] = m.order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(m.slide_media(a)?, Some(&video()));
    assert_eq!(m.slide_media(b)?, Some(&audio()?));
    assert_eq!(m.object(a)?, &Object::Drawing(poster_drawing()?));
    assert!(matches!(m.object(b)?,Object::Drawing(d) if d.shape==Shape::Rectangle));
    Ok(())
}

pub(crate) fn edit_pair(bytes: &[u8]) -> Result<Vec<u8>> {
    let (pkg, doc) =
        Package::open(bytes).inspect_err(|code| eprintln!("stage=media_reopen code={code:?}"))?;
    let state = doc.snapshot()?;
    check_pair(state.model())?;
    let a = state.model().order()[0];
    let b = state.model().order()[1];
    let mut next = video();
    next.start = MediaStart::InSequence;
    next.trim_end_ms = None;
    next.trim_tail_ms = 250;
    next.poster_ms = Some(500);
    next.volume = 0;
    next.full_screen = false;
    next.rewind = false;
    next.loop_playback = false;
    next.bookmarks[0].position_ms = 1125;
    next.captions.push(MediaCaption {
        language: "zh-CN".into(),
        webvtt: b"WEBVTT\n\n00:00.100 --> 00:00.550\n123\n"
            .as_slice()
            .into(),
    });
    next.selected_caption = Some(1);
    let mut linked = audio()?;
    linked.source = MediaSource::local("file:///ABC.wav".into())?;
    linked.track = MediaTrack::Narration;
    linked.mute = false;
    let crop = Crop::new(0, 1500, 0, 3000)?;
    let poster = eoc_render::picture_data(
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="3"><circle r="1"/></svg>"#
            .as_slice()
            .into(),
    )?;
    let changed = doc.edit(state.version(), |tx| {
        tx.set_slide_media(a, Some(next.clone()))?;
        tx.set_slide_media(b, Some(linked.clone()))?;
        tx.replace_picture(a, poster.clone())?;
        tx.crop_picture(a, crop)
    })?;
    let saved = pkg.encode(&changed).inspect_err(|code| {
        eprintln!("stage=media_changed format={:?} code={code:?}", pkg.input())
    })?;
    let opened = Package::open(&saved)?.1.snapshot()?;
    let key = opened.model().order()[0];
    assert_eq!(opened.model().slide_media(key)?, Some(&next));
    assert_eq!(
        opened.model().slide_media(opened.model().order()[1])?,
        Some(&linked)
    );
    assert!(
        matches!(opened.model().object(key)?,Object::Drawing(Drawing{shape:Shape::Picture(p),..}) if p.crop==crop && p.data==poster)
    );
    let undo = doc.undo(changed.version())?;
    check_pair(undo.model())?;
    let old = Parts::read(bytes)?;
    let recovered = Parts::read(&pkg.encode(&undo)?)?;
    assert!(old.names().eq(recovered.names()));
    for name in old.names() {
        assert_eq!(old.bytes(name)?, recovered.bytes(name)?, "{name}");
    }
    Ok(saved)
}

pub(crate) fn batch(format: FileFormat) -> Result<()> {
    let (pkg, doc) = Package::create(format)?;
    let state = doc.snapshot()?;
    let image = poster_drawing()?;
    let next = doc.edit(state.version(), |tx| {
        let empty = state.model().slides()[0];
        let other = tx.insert_slide(1)?;
        tx.insert_slide_media(other, image.clone(), video())?;
        tx.move_slide(empty, 0)?;
        Ok(())
    })?;
    let bytes = pkg.encode(&next)?;
    let (mut first, opening) = Package::open_first_bytes(&bytes, 1)?;
    assert_eq!(opening.snapshot()?.model().slides().len(), 1);
    assert!(opening.snapshot()?.model().order().is_empty());
    let more = first.prepare_load(1)?.ok_or(Error::Incomplete)?;
    first.publish_load(&opening, more)?;
    let loaded = opening.snapshot()?;
    let key = loaded.model().order()[0];
    assert_eq!(
        loaded.model().slide_of(key)?,
        Some(loaded.model().slides()[1])
    );
    let Some(SlideMedia {
        source: MediaSource::Part { name, .. },
        ..
    }) = loaded.model().slide_media(key)?
    else {
        return Err(Error::InvalidPackage);
    };
    assert!(!first.parts.loaded(name));
    assert_eq!(first.slide_media(&loaded, key)?, Some(video()));
    assert!(first.parts.loaded(name));
    let moved = opening.edit(loaded.version(), |tx| {
        tx.move_slide(loaded.model().slides()[1], 0)
    })?;
    let reordered = Package::open(&first.encode(&moved)?)?.1.snapshot()?;
    let key = reordered.model().order()[0];
    assert_eq!(reordered.model().slide_media(key)?, Some(&video()));
    assert_eq!(
        reordered.model().slide_of(key)?,
        Some(reordered.model().slides()[0])
    );
    Ok(())
}

#[test]
fn media_and_tracks_serialize_to_real_parts_and_timing_before_editing_in_both_profiles()
-> Result<()> {
    for class in CLASSES {
        let bytes = fixture(FileFormat::Pptx(class))?;
        let parts = Parts::read(&bytes)?;
        let doc = parse(parts.text(PATH)?)?;
        let book = Opc::open(&parts)?;
        let link = |ns, tag| {
            doc.descendants()
                .find(|n| n.has_tag_name((ns, tag)))
                .and_then(|n| n.attribute((class.rel(), "embed")))
                .ok_or(Error::InvalidPackage)
        };
        for (key, kind, expected) in [
            (link(P14, "media")?, MS_MEDIA, VIDEO_BYTES),
            (link(P17, "track")?, MS_TRACK, CAPTION),
        ] {
            let rel = &book.links[PATH][key];
            assert_eq!(rel.kind, kind);
            assert_eq!(parts.bytes(&rel.internal(PATH, &parts)?)?, expected);
        }
        let trim = doc
            .descendants()
            .find(|n| n.has_tag_name((P14, "trim")))
            .ok_or(Error::InvalidXml)?;
        assert_eq!(attr(trim, "st"), Some("125"));
        assert_eq!(attr(trim, "end"), Some("375"));
        assert!(
            book.links[PATH]
                .values()
                .any(|r| r.external && r.target == "../ABC.mp3")
        );
        assert_eq!(
            doc.descendants()
                .filter(|n| n.has_tag_name((class.presentation(), "cMediaNode")))
                .count(),
            2
        );
        let saved = edit_pair(&bytes)?;
        let out = Parts::read(&saved)?;
        for name in parts
            .names()
            .filter(|n| n.ends_with(".mp4") || n.ends_with(".vtt"))
        {
            assert_eq!(out.bytes(name)?, parts.bytes(name)?);
        }
        let mut slide = parts;
        slide.set(
            TYPES,
            slide.text(TYPES)?.replace(
                ".presentationml.presentation.main+xml",
                ".presentationml.slideshow.main+xml",
            ),
        )?;
        let (show, viewer) = Package::open(&slide.encode()?)?;
        assert_eq!(show.input(), Input::Slideshow(class));
        assert!(viewer.is_read_only());
        check_pair(viewer.snapshot()?.model())?;
        let (editable, doc) = show.edit_slideshow()?;
        let copy = editable.encode(&doc.snapshot()?)?;
        edit_pair(&copy)?;
    }
    Ok(())
}

#[test]
fn late_media_keeps_its_page_through_loading_and_reorder() -> Result<()> {
    for class in CLASSES {
        batch(FileFormat::Pptx(class))?;
    }
    Ok(())
}

pub(crate) fn copy_and_relink(format: FileFormat) -> Result<()> {
    let bytes = fixture(format)?;
    let original = Parts::read(&bytes)?;
    let (package, doc) = Package::open(&bytes)?;
    let initial = doc.snapshot()?;
    let key = initial.model().order()[0];
    let duplicate = doc.edit(initial.version(), |tx| tx.duplicate(key).map(|_| ()))?;
    let saved = package
        .encode(&duplicate)
        .inspect_err(|code| eprintln!("stage=media_copy format={format:?} code={code:?}"))?;
    let parts = Parts::read(&saved)?;
    if matches!(format, FileFormat::Pptx(_)) {
        let slide = parse(parts.text(PATH)?)?;
        let tracks: BTreeSet<_> = slide
            .descendants()
            .filter(|n| n.has_tag_name((P17, "track")))
            .filter_map(|n| attr(n, "id"))
            .collect();
        assert_eq!(tracks.len(), 2);
    }
    let (package, doc) = Package::open(&saved)?;
    let both = doc.snapshot()?;
    let &[first, audio_id, second] = both.model().order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(both.model().slide_media(first)?, Some(&video()));
    assert_eq!(both.model().slide_media(second)?, Some(&video()));
    assert_eq!(both.model().slide_media(audio_id)?, Some(&audio()?));
    let mut new = video();
    new.source = MediaSource::local("file:///ABC.mp4".into())?;
    new.captions.clear();
    new.selected_caption = None;
    new.mute = true;
    let change = doc.edit(both.version(), |tx| {
        tx.set_slide_media(second, Some(new.clone()))
    })?;
    let saved = package
        .encode(&change)
        .inspect_err(|code| eprintln!("stage=media_relink format={format:?} code={code:?}"))?;
    let opened = Package::open(&saved)?.1.snapshot()?;
    let &[first, audio_id, second] = opened.model().order() else {
        return Err(Error::InvalidPackage);
    };
    assert_eq!(opened.model().slide_media(first)?, Some(&video()));
    assert_eq!(opened.model().slide_media(audio_id)?, Some(&audio()?));
    assert_eq!(opened.model().slide_media(second)?, Some(&new));
    assert_eq!(
        opened.model().object(first)?,
        opened.model().object(second)?
    );
    let parts = Parts::read(&saved)?;
    for name in original
        .names()
        .filter(|n| n.ends_with(".mp4") || n.ends_with(".vtt"))
    {
        assert_eq!(original.bytes(name)?, parts.bytes(name)?);
    }
    Ok(())
}

#[test]
fn copy_assigns_an_independent_track_id_and_relink_keeps_the_original() -> Result<()> {
    for class in CLASSES {
        copy_and_relink(FileFormat::Pptx(class))?;
    }
    Ok(())
}

#[test]
fn missing_video_retains_its_shape_and_can_be_repaired_without_reusing_the_missing_path()
-> Result<()> {
    for class in CLASSES {
        let mut parts = Parts::read(&fixture(FileFormat::Pptx(class))?)?;
        let path = parts
            .names()
            .find(|s| s.ends_with(".mp4"))
            .ok_or(Error::InvalidPackage)?
            .to_owned();
        parts.remove(&path)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[0];
        let source = &state
            .model()
            .slide_media(id)?
            .ok_or(Error::InvalidPackage)?
            .source;
        assert!(matches!(source,MediaSource::Missing(key) if !key.is_empty()));
        assert!(
            state
                .model()
                .diagnostics()
                .any(|d| d.kind == DiagnosticKind::BrokenLink)
        );
        let repaired = doc.edit(state.version(), |tx| tx.set_slide_media(id, Some(video())))?;
        let saved = pkg.encode(&repaired)?;
        check_pair(Package::open(&saved)?.1.snapshot()?.model())?;
        assert!(!Parts::read(&saved)?.contains(&path));
    }
    Ok(())
}

#[test]
fn native_time_offsets_use_end_relative_trim_and_keep_fractional_values_and_private_payloads()
-> Result<()> {
    const CLIP: &str = "ppt/media/clip.mp4";
    const POSTER: &str = "ppt/media/poster.gif";
    const TRACK: &str = "ppt/media/en.vtt";
    for class in CLASSES {
        let mut parts = crate::opc::build(crate::DocumentApp::Show, class, |b| {
            crate::slides::blank(b)?;
            for (name, mime) in [
                (POSTER, "image/gif"),
                (CLIP, "video/mp4"),
                (TRACK, "text/vtt"),
            ] {
                b.part(name, mime, String::new())?;
            }
            for (id, kind, path) in [
                ("av", "video", CLIP),
                ("pic", "image", POSTER),
                ("md", "media", CLIP),
                ("en", "track", TRACK),
            ] {
                b.rel(PATH, id, kind, path)?;
            }
            Ok(())
        })?;
        parts.set_bytes(CLIP, VIDEO_BYTES.to_vec())?;
        parts.set_bytes(POSTER, GIF.to_vec())?;
        parts.set_bytes(TRACK, CAPTION.to_vec())?;
        let (a, r) = (class.drawing(), class.rel());
        let path = relationship::path(PATH);
        parts.set(
            &path,
            parts
                .text(&path)?
                .replace(&format!("{r}/media"), MS_MEDIA)
                .replace(&format!("{r}/track"), MS_TRACK),
        )?;
        let private = r#"<p:ext uri="urn:1"><x:t xmlns:x="urn:2" n="005"/></p:ext>"#;
        let trim = r#"<p14:trim st="125.0625" end="0.375s"/>"#;
        let mark = r#"<p14:bmk name="ABC" time="1000000µs"/>"#;
        let id = "{58629590-4595-4A0B-9644-F7496C3E2AB2}";
        let shape = format!(
            r#"<p:pic xmlns:a="{a}" xmlns:r="{r}"><p:nvPicPr>
<p:cNvPr id="2" name="ABC"><a:hlinkClick r:id="" action="ppaction://media"/></p:cNvPr>
<p:cNvPicPr/><p:nvPr><a:videoFile r:link="av"/><p:extLst><p:ext uri="{VIDEO}">
<p14:media xmlns:p14="{P14}" r:embed="md">{trim}<p14:fade in="100ms" out="300000000ns"/>
<p14:bmkLst>{mark}</p14:bmkLst><p14:extLst><p:ext uri="{TRACKS}"><cc:tracksInfo xmlns:cc="{P17}" displayLoc="media">
<cc:trackLst><cc:track id="{id}" label="ABC" lang="en-US" r:embed="en"/></cc:trackLst>
</cc:tracksInfo></p:ext>{private}</p14:extLst></p14:media></p:ext></p:extLst></p:nvPr></p:nvPicPr>
<p:blipFill><a:blip r:embed="pic"/><a:stretch><a:fillRect/></a:stretch></p:blipFill>
<p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1600000" cy="900000"/></a:xfrm>
<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#
        );
        let timing = r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" nodeType="tmRoot"><p:childTnLst>
<p:video fullScrn="1"><p:cMediaNode><p:cTn id="13" fill="hold" display="0"><p:stCondLst><p:cond delay="0"/></p:stCondLst></p:cTn>
<p:tgtEl><p:spTgt spid="2"/></p:tgtEl></p:cMediaNode></p:video></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#;
        let xml = parts
            .text(PATH)?
            .replace("</p:spTree>", &format!("{shape}</p:spTree>"))
            .replace("</p:sld>", &format!("{timing}</p:sld>"));
        parts.set(PATH, xml)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let loaded = doc.snapshot()?;
        let &[object] = loaded.model().order() else {
            return Err(Error::InvalidPackage);
        };
        let mut old = loaded
            .model()
            .slide_media(object)?
            .ok_or(Error::InvalidPackage)?
            .clone();
        assert_eq!(old.source, video().source);
        assert_eq!(
            (
                old.duration_ms,
                old.trim_end_ms,
                old.trim_start_ms,
                old.trim_tail_ms
            ),
            (None, None, 125, 375)
        );
        assert_eq!(old.clip_end(2000)?, 1625);
        assert_eq!((old.fade_in_ms, old.fade_out_ms), (100, 300));
        assert_eq!(
            (old.start, old.volume, old.full_screen),
            (MediaStart::Automatic, 50_000, true)
        );
        assert_eq!(old.captions, video().captions);
        assert_eq!(
            old.bookmarks,
            [MediaBookmark {
                name: "ABC".into(),
                position_ms: 1000
            }]
        );
        old.volume = 25_375;
        old.mute = true;
        let changed = doc.edit(loaded.version(), |tx| {
            tx.set_slide_media(object, Some(old.clone()))
        })?;
        let bytes = pkg.encode(&changed)?;
        let out = Parts::read(&bytes)?;
        for text in [private, trim, mark, id] {
            assert!(out.text(PATH)?.contains(text), "{text}");
        }
        for name in [CLIP, POSTER, TRACK, &path] {
            assert_eq!(parts.bytes(name)?, out.bytes(name)?);
        }
        let reopened = Package::open(&bytes)?.1.snapshot()?;
        assert_eq!(
            reopened.model().slide_media(reopened.model().order()[0])?,
            Some(&old)
        );
        let original_track =
            format!(r#"<cc:track id="{id}" label="ABC" lang="en-US" r:embed="en"/>"#);
        old.captions.insert(
            0,
            MediaCaption {
                language: "zh-CN".into(),
                webvtt: b"WEBVTT\n\n00:00.000 --> 00:01.000\n123\n"
                    .as_slice()
                    .into(),
            },
        );
        old.selected_caption = Some(1);
        let more = doc.edit(changed.version(), |tx| {
            tx.set_slide_media(object, Some(old.clone()))
        })?;
        let changed_bytes = pkg.encode(&more)?;
        let extended = Parts::read(&changed_bytes)?;
        assert!(extended.text(PATH)?.contains(&original_track));
        assert_eq!(extended.names().filter(|s| s.ends_with(".vtt")).count(), 2);
        let reopened = Package::open(&changed_bytes)?.1.snapshot()?;
        assert_eq!(
            reopened.model().slide_media(reopened.model().order()[0])?,
            Some(&old)
        );
    }
    Ok(())
}

pub(crate) fn linked_media(format: FileFormat) -> Result<()> {
    let mut parts = Parts::read(&fixture(format)?)?;
    let rel = if matches!(format, FileFormat::Pptx(_)) {
        relationship::path(PATH)
    } else {
        crate::odf::CONTENT.into()
    };
    let remote = "https://example.invalid/ABC.mp3";
    let native = if matches!(format, FileFormat::Pptx(_)) {
        "../ABC.mp3"
    } else {
        "../../ABC.mp3"
    };
    let source = parts.text(&rel)?;
    assert!(source.contains(&format!("\"{native}\"")));
    parts.set(&rel, source.replace(native, remote))?;
    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let initial = doc.snapshot()?;
    let &[one, two] = initial.model().order() else {
        return Err(Error::InvalidPackage);
    };
    let raw = initial
        .model()
        .slide_media(two)?
        .ok_or(Error::InvalidPackage)?;
    assert_eq!(raw.source, MediaSource::Online(remote.into()));
    let mut invalid = raw.clone();
    invalid.volume = 70000;
    assert!(matches!(
        doc.edit(initial.version(), |tx| tx
            .set_slide_media(two, Some(invalid))),
        Err(eoc_model::ModelError::ReadOnly)
    ));
    let changed = doc.edit(initial.version(), |tx| {
        tx.set_slide_media(
            one,
            Some(SlideMedia {
                volume: 44555,
                ..video()
            }),
        )
    })?;
    let bytes = pkg.encode(&changed)?;
    let out = Parts::read(&bytes)?;
    assert_eq!(
        out.text(&rel)?.matches(remote).count(),
        parts.text(&rel)?.matches(remote).count()
    );
    let again = Package::open(&bytes)?.1.snapshot()?;
    assert_eq!(
        again.model().slide_media(again.model().order()[1])?,
        Some(raw)
    );
    let local = audio()?;
    let fixed = doc.edit(changed.version(), |tx| {
        tx.set_slide_media(two, Some(local.clone()))
    })?;
    let reopened = Package::open(&pkg.encode(&fixed)?)?.1.snapshot()?;
    assert_eq!(
        reopened.model().slide_media(reopened.model().order()[1])?,
        Some(&local)
    );
    Ok(())
}

#[test]
fn internet_relationships_stay_inert_while_the_selected_item_can_be_relocated() -> Result<()> {
    for class in CLASSES {
        linked_media(FileFormat::Pptx(class))?;
    }
    Ok(())
}

pub(crate) fn detach_and_undo(format: FileFormat) -> Result<()> {
    let bytes = fixture(format)?;
    let (pkg, doc) = Package::open(&bytes)?;
    let state = doc.snapshot()?;
    let &[video, sound] = state.model().order() else {
        return Err(Error::InvalidPackage);
    };
    let changed = doc.edit(state.version(), |tx| {
        tx.set_slide_media(video, None)?;
        tx.set_slide_media(sound, None)
    })?;
    let saved = pkg
        .encode(&changed)
        .inspect_err(|code| eprintln!("stage=media_detach format={format:?} code={code:?}"))?;
    let reopened = Package::open(&saved)?.1.snapshot()?;
    let &[picture, rect] = reopened.model().order() else {
        return Err(Error::InvalidPackage);
    };
    for key in [picture, rect] {
        assert!(reopened.model().slide_media(key)?.is_none());
    }
    assert_eq!(
        reopened.model().object(picture)?,
        state.model().object(video)?
    );
    assert_eq!(reopened.model().object(rect)?, state.model().object(sound)?);
    let original = doc.undo(changed.version())?;
    check_pair(
        Package::open(&pkg.encode(&original)?)?
            .1
            .snapshot()?
            .model(),
    )?;
    Ok(())
}

#[test]
fn removing_media_preserves_its_drawing_and_undo_restores_both_triggers() -> Result<()> {
    for class in CLASSES {
        detach_and_undo(FileFormat::Pptx(class))?;
    }
    Ok(())
}

#[test]
fn first_frame_media_stays_bound_to_its_package_through_edit_copy_and_undo() -> Result<()> {
    for format in [
        FileFormat::Pptx(Conformance::Strict),
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odp(crate::OdfVersion::V1_4),
    ] {
        let bytes = fixture(format)?;
        let (pkg, doc) = Package::open_first_bytes(&bytes, 1)?;
        let initial = doc.snapshot()?;
        let id = initial.model().order()[0];
        let page = initial.model().slides()[0];
        let mut value = initial
            .model()
            .slide_media(id)?
            .ok_or(Error::InvalidPackage)?
            .clone();
        let MediaSource::Part { name, .. } = &value.source else {
            return Err(Error::InvalidPackage);
        };
        assert!(!pkg.parts.loaded(name));
        let (foreign, _) = Package::open_first_bytes(&bytes, 1)?;
        assert_eq!(
            foreign.slide_media(&initial, id),
            Err(Error::Model(eoc_model::ModelError::WrongDocument))
        );
        assert!(!foreign.parts.loaded(name));
        let mut altered = value.clone();
        altered.source = MediaSource::Part {
            mime: "video/mp4".into(),
            name: "other".into(),
        };
        assert_eq!(
            doc.edit(initial.version(), |tx| tx
                .set_slide_media(id, Some(altered)))
                .err(),
            Some(eoc_model::ModelError::ReadOnly)
        );
        value.volume = 12_345;
        let state = doc.edit(initial.version(), |tx| {
            tx.set_slide_media(id, Some(value.clone()))?;
            tx.duplicate_slide(page)?;
            Ok(())
        })?;
        assert!(!pkg.parts.loaded(name));
        let mut expected = video();
        expected.volume = 12_345;
        let saved = pkg.encode(&state)?;
        assert!(pkg.parts.loaded(name));
        let reopened = Package::open(&saved)?.1.snapshot()?;
        assert_eq!(reopened.model().slides().len(), 2);
        for &i in &[0, 2] {
            let key = reopened.model().order()[i];
            assert_eq!(reopened.model().slide_media(key)?, Some(&expected));
        }
        let undo = doc.undo(state.version())?;
        assert_eq!(pkg.slide_media(&undo, id)?, Some(video()));
        assert_eq!(pkg.slide_media(&state, id)?, Some(expected));
    }
    Ok(())
}
