//! Media calls keep their place among the other effects through both formats.
use super::*;
use crate::slides::media::tests::{audio, poster_drawing, video};
use crate::{FileFormat, OdfVersion, Package};
use eoc_model::{Drawing, MediaCall as Call, MediaStart, Shape};

const FORMATS: [FileFormat; 6] = [
    FileFormat::Pptx(Conformance::Strict),
    FileFormat::Pptx(Conformance::Transitional),
    FileFormat::Odp(OdfVersion::V1_2),
    FileFormat::Odp(OdfVersion::V1_3),
    FileFormat::Odp(OdfVersion::V1_4),
    FileFormat::Odp(OdfVersion::V1_4Extended),
];

fn call(target: ObjectId, call: Call, start: Start, delay_ms: u32) -> EffectNode {
    EffectNode {
        start,
        delay_ms,
        duration_ms: 1,
        ..EffectNode::new(target, Effect::Media(call))
    }
}

/// A clip, a sound and a text, with every call at a place of its own.
fn calls(ids: [ObjectId; 3]) -> Vec<EffectNode> {
    use Start::{AfterPrevious, Click, Object, WithPrevious};
    let [clip, sound, text] = ids;
    vec![
        call(sound, Call::PlayFrom(0), WithPrevious, 1200),
        EffectNode::new(text, Effect::FadeIn),
        EffectNode {
            duration_ms: 2000,
            ..call(clip, Call::PlayFrom(1250), WithPrevious, 700)
        },
        call(sound, Call::Toggle, AfterPrevious, 300),
        call(clip, Call::Stop, Click, 0),
        EffectNode {
            repeat: Some(3.),
            exit: End::Reset,
            duration_ms: 1500,
            ..call(clip, Call::Play, Click, 0)
        },
        call(clip, Call::PlayFrom(0), Object(text), 0),
        call(
            sound,
            Call::Stop,
            Start::Bookmark {
                media: clip,
                name: "A&B".into(),
            },
            0,
        ),
    ]
}

fn build(format: FileFormat) -> Result<(Vec<u8>, Vec<EffectNode>)> {
    let (pkg, doc) = Package::create(format)?;
    let state = doc.snapshot()?;
    let page = state.model().slides()[0];
    let (poster, sound) = (poster_drawing()?, audio()?);
    let shape = |left_emu, shape| Drawing {
        left_emu,
        top_emu: 0,
        width_emu: 720_000,
        height_emu: 360_000,
        shape,
    };
    let mut items = Vec::new();
    let next = doc.edit(state.version(), |tx| {
        let clip = tx.insert_slide_media(page, poster, video())?;
        let sound = tx.insert_slide_media(page, shape(2_000_000, Shape::Rectangle), sound)?;
        let text = tx.insert_on_slide(page, shape(3_000_000, Shape::TextBox("EOC".into())))?;
        items = calls([clip, sound, text]);
        tx.set_slide_animations(page, items.clone())
    })?;
    Ok((pkg.encode(&next)?, items))
}

#[test]
fn calls_reopen_at_their_place_and_one_edit_keeps_the_others() -> Result<()> {
    for format in FORMATS {
        let (bytes, _) = build(format)?;
        let (pkg, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let page = model.slides()[0];
        let &[clip, sound, text] = model.order() else {
            panic!("{format:?}")
        };
        let expected = calls([clip, sound, text]);
        assert_eq!(model.slide_animations(page)?, expected, "{format:?}");
        let start = |model: &Model, id| -> Result<_> {
            Ok(model.slide_media(id)?.map(|media| media.start))
        };
        assert_eq!(start(model, clip)?, Some(MediaStart::InSequence));
        assert_eq!(start(model, sound)?, Some(MediaStart::Automatic));
        assert_eq!(
            model
                .diagnostics()
                .filter(|d| d.kind == eoc_model::DiagnosticKind::UnsupportedObject)
                .count(),
            0
        );

        let edited = doc.edit(state.version(), |tx| {
            tx.move_animation(page, 4, 5)?;
            let mut delayed = tx.model().slide_animations(page)?[2].clone();
            delayed.delay_ms = 900;
            tx.replace_animation(page, 2, delayed)
        })?;
        let saved = Package::open(&pkg.encode(&edited)?)?.1.snapshot()?;
        let same = |a: &[EffectNode], b: &[EffectNode]| {
            a.iter().zip(b).all(|(a, b)| {
                (&a.effect, a.delay_ms, a.repeat) == (&b.effect, b.delay_ms, b.repeat)
            }) && a.len() == b.len()
        };
        let page_after = saved.model().slides()[0];
        assert!(
            same(
                saved.model().slide_animations(page_after)?,
                edited.model().slide_animations(page)?
            ),
            "{format:?}"
        );
        let undone = doc.undo(edited.version())?;
        assert_eq!(
            Parts::read(&pkg.encode(&undone)?)?.names().count(),
            Parts::read(&bytes)?.names().count()
        );
        assert_eq!(undone.model().slide_animations(page)?, expected);
    }
    Ok(())
}

/// The tree PowerPoint 16.0.20625 writes for a video that a click on itself also plays.
const POWERPOINT: &str = r#"<p:timing><p:tnLst><p:par><p:cTn id="1" dur="indefinite" restart="never" nodeType="tmRoot"><p:childTnLst><p:seq concurrent="1" nextAc="seek"><p:cTn id="2" dur="indefinite" nodeType="mainSeq"><p:childTnLst><p:par><p:cTn id="3" fill="hold"><p:stCondLst><p:cond delay="indefinite"/><p:cond evt="onBegin" delay="0"><p:tn val="2"/></p:cond></p:stCondLst><p:childTnLst><p:par><p:cTn id="4" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="5" presetID="1" presetClass="mediacall" presetSubtype="0" fill="hold" nodeType="afterEffect"><p:stCondLst><p:cond delay="1200"/></p:stCondLst><p:childTnLst><p:cmd type="call" cmd="CALL"><p:cBhvr><p:cTn id="6" dur="2000" fill="hold"/><p:tgtEl><p:spTgt spid="SHAPE"/></p:tgtEl></p:cBhvr></p:cmd></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn><p:prevCondLst><p:cond evt="onPrev" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:prevCondLst><p:nextCondLst><p:cond evt="onNext" delay="0"><p:tgtEl><p:sldTgt/></p:tgtEl></p:cond></p:nextCondLst></p:seq><p:seq concurrent="1" nextAc="seek"><p:cTn id="7" restart="whenNotActive" fill="hold" evtFilter="cancelBubble" nodeType="interactiveSeq"><p:stCondLst><p:cond evt="onClick" delay="0"><p:tgtEl><p:spTgt spid="SHAPE"/></p:tgtEl></p:cond></p:stCondLst><p:endSync evt="end" delay="0"><p:rtn val="all"/></p:endSync><p:childTnLst><p:par><p:cTn id="8" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="9" fill="hold"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:par><p:cTn id="10" presetID="2" presetClass="mediacall" presetSubtype="0" fill="hold" nodeType="clickEffect"><p:stCondLst><p:cond delay="0"/></p:stCondLst><p:childTnLst><p:cmd type="call" cmd="togglePause"><p:cBhvr><p:cTn id="11" dur="1" fill="hold"/><p:tgtEl><p:spTgt spid="SHAPE"/></p:tgtEl></p:cBhvr></p:cmd></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn></p:par></p:childTnLst></p:cTn><p:nextCondLst><p:cond evt="onClick" delay="0"><p:tgtEl><p:spTgt spid="SHAPE"/></p:tgtEl></p:cond></p:nextCondLst></p:seq><p:video><p:cMediaNode vol="80000"><p:cTn id="12" fill="hold" display="0"><p:stCondLst><p:cond delay="indefinite"/></p:stCondLst></p:cTn><p:tgtEl><p:spTgt spid="SHAPE"/></p:tgtEl></p:cMediaNode></p:video></p:childTnLst></p:cTn></p:par></p:tnLst></p:timing>"#;

/// A deck with one clip whose timing is replaced by the one PowerPoint writes.
fn authored(command: &str) -> Result<(Parts, String)> {
    let class = Conformance::Transitional;
    let (pkg, doc) = Package::create(FileFormat::Pptx(class))?;
    let state = doc.snapshot()?;
    let page = state.model().slides()[0];
    let poster = poster_drawing()?;
    let next = doc.edit(state.version(), |tx| {
        tx.insert_slide_media(page, poster, video()).map(drop)
    })?;
    let mut parts = Parts::read(&pkg.encode(&next)?)?;
    let source = parts.text(PATH)?.to_owned();
    let xml = parse(&source)?;
    let p = class.presentation();
    let old = timing(xml.root_element(), p)?.ok_or(Error::InvalidXml)?;
    let shape = old
        .descendants()
        .find_map(|n| n.attribute("spid"))
        .ok_or(Error::InvalidXml)?;
    let tree = POWERPOINT.replace("SHAPE", shape).replace("CALL", command);
    let mut edits = Edits::default();
    edits.replace(old.range(), tree.clone());
    parts.set(PATH, edits.apply(&source)?)?;
    Ok((parts, tree))
}

#[test]
fn powerpoint_calls_are_read_and_its_click_control_is_no_effect() -> Result<()> {
    for (command, expected) in [
        ("playFrom(0.0)", Call::PlayFrom(0)),
        ("playFrom(1.25)", Call::PlayFrom(1250)),
        ("play", Call::Play),
        ("pause", Call::Pause),
        ("togglePause", Call::Toggle),
        ("stop", Call::Stop),
    ] {
        let (parts, tree) = authored(command)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let (page, clip) = (model.slides()[0], model.order()[0]);
        let mut item = call(clip, expected, Start::AfterPrevious, 1200);
        item.duration_ms = 2000;
        assert_eq!(model.slide_animations(page)?, [item], "{command}");
        // A change elsewhere leaves the tree alone.
        let mut media = model
            .slide_media(clip)?
            .ok_or(Error::InvalidPackage)?
            .clone();
        media.mute = true;
        let muted = doc.edit(state.version(), |tx| tx.set_slide_media(clip, Some(media)))?;
        let saved = Parts::read(&pkg.encode(&muted)?)?;
        let main = |text: &str| text[..text.find("<p:video").unwrap_or(0)].to_owned();
        let kept = main(&tree);
        assert!(saved.text(PATH)?.contains(&kept), "{command}");
        // Removing the call keeps the control and the clip.
        let quiet = doc.edit(muted.version(), |tx| {
            tx.set_slide_animations(page, Vec::new())
        })?;
        let saved = Parts::read(&pkg.encode(&quiet)?)?;
        let text = saved.text(PATH)?;
        assert_eq!(text.matches("mediacall").count(), 1);
        assert!(text.contains("togglePause") && text.contains("cMediaNode"));
    }
    Ok(())
}

/// PowerPoint 16.0.20625 keeps a start at a bookmark for itself and gives older versions the time.
#[test]
fn a_start_at_a_bookmark_keeps_its_name_and_the_fallback_of_powerpoint() -> Result<()> {
    let (mut parts, tree) = authored("playFromBookmark(A&amp;B)")?;
    let tree = tree.replacen(r#"presetID="1""#, r#"presetID="4""#, 1);
    let backup = tree
        .replacen(r#"presetID="4""#, r#"presetID="1""#, 1)
        .replace("playFromBookmark(A&amp;B)", "playFrom(1.000)");
    let source = parts.text(PATH)?;
    let at = source.find("<p:timing").ok_or(Error::InvalidXml)?;
    let end = source.find("</p:timing>").ok_or(Error::InvalidXml)? + "</p:timing>".len();
    let wrapped = format!(
        r#"<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:p14="{P14}" Requires="p14">{tree}</mc:Choice><mc:Fallback>{backup}</mc:Fallback></mc:AlternateContent>"#
    );
    let (before, after) = (source[..at].to_owned(), source[end..].to_owned());
    parts.set(PATH, before + &wrapped + &after)?;

    let (pkg, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let model = state.model();
    let (page, clip) = (model.slides()[0], model.order()[0]);
    let expected = EffectNode {
        start: Start::AfterPrevious,
        delay_ms: 1200,
        duration_ms: 2000,
        ..EffectNode::new(clip, Effect::PlayBookmark("A&B".into()))
    };
    assert_eq!(
        model.slide_animations(page)?,
        std::slice::from_ref(&expected)
    );
    assert!(
        Parts::read(&pkg.encode(&state)?)?
            .text(PATH)?
            .contains(&wrapped)
    );

    let later = EffectNode {
        delay_ms: 300,
        ..expected
    };
    let edited = doc.edit(state.version(), |tx| {
        tx.replace_animation(page, 0, later.clone())
    })?;
    let bytes = pkg.encode(&edited)?;
    let saved = Parts::read(&bytes)?;
    let text = saved.text(PATH)?;
    for (command, count) in [("playFromBookmark(A&amp;B)", 1), ("playFrom(1.000)", 1)] {
        assert_eq!(text.matches(command).count(), count, "{command}");
    }
    assert_eq!(text.matches(r#"presetID="4""#).count(), 1);
    let again = Package::open(&bytes)?.1.snapshot()?;
    let model = again.model();
    let found = model.slide_animations(model.slides()[0])?;
    assert_eq!(found.len(), 1);
    assert_eq!((&found[0].effect, found[0].delay_ms), (&later.effect, 300));

    let mut media = model_media(&edited, clip)?;
    media.bookmarks.clear();
    let gone = doc.edit(edited.version(), |tx| tx.set_slide_media(clip, Some(media)));
    assert!(gone.is_err(), "the call would name a bookmark that is gone");
    Ok(())
}

fn model_media(state: &eoc_model::Snapshot, clip: ObjectId) -> Result<eoc_model::SlideMedia> {
    let media = state.model().slide_media(clip)?;
    Ok(media.ok_or(Error::InvalidPackage)?.clone())
}

#[test]
fn calls_outside_the_supported_set_stay_in_the_file_and_are_reported() -> Result<()> {
    for command in ["resume", "playFrom(A)", "playFrom(-1)", "verb"] {
        let (parts, tree) = authored(command)?;
        let (pkg, doc) = Package::open(&parts.encode()?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        assert!(model.slide_animations(model.slides()[0])?.is_empty());
        let clip = model.slide_media(model.order()[0])?;
        assert_eq!(clip.map(|m| m.start), Some(MediaStart::OnClick));
        assert!(
            model
                .diagnostics()
                .any(|d| d.kind == eoc_model::DiagnosticKind::UnsupportedObject),
            "{command}"
        );
        let saved = Parts::read(&pkg.encode(&state)?)?;
        assert!(saved.text(PATH)?.contains(&tree), "{command}");
    }
    Ok(())
}
