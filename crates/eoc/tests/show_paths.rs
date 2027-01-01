use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use eoc::model::{
    AnimationEffect, AnimationStart, Drawing, Location, ObjectId, Shape, SlideAnimation, SlideId,
    SlideSize, Snapshot,
};
use eoc::render::SlideHitMap;
use eoc::show::preflight::{Kind, inspect};
use eoc::show::session::{Audience, Click, Command, Input, Mode, Response, Show, Start, Targets};
use eoc::show::timeline::Part;
use eoc::text::Fonts;
use eoc::{Conformance, FileFormat, OdfVersion, SaveTarget, Session};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

const SLIDE: &str = "ppt/slides/slide1.xml";
const TITLE: [f32; 2] = [0.2, 0.1];
const BACKGROUND: [f32; 2] = [0.95, 0.95];

fn author(
    session: &mut Session,
    format: FileFormat,
    make: impl FnOnce(ObjectId, ObjectId) -> Vec<SlideAnimation>,
) -> Vec<u8> {
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let blank = doc.snapshot().unwrap();
    let page = blank.model().slides()[0];
    let state = doc
        .edit(blank.version(), |tx| {
            tx.set_slide_size(SlideSize {
                width_emu: 12_192_000,
                height_emu: 6_858_000,
            })?;
            let frame = |left_emu, width_emu, shape| Drawing {
                left_emu,
                top_emu: 360_000,
                width_emu,
                height_emu: 720_000,
                shape,
            };
            let title = tx.insert_on_slide(page, frame(720_000, 7_200_000, Shape::Rectangle))?;
            let body = tx.insert_on_slide(page, frame(9_000_000, 1_800_000, Shape::Rectangle))?;
            tx.set_slide_animations(page, make(title, body))
        })
        .unwrap();
    let bytes = session.encode(&state, SaveTarget::NewFile).unwrap();
    session.close(id).unwrap();
    bytes
}

fn first(state: &Snapshot) -> (SlideId, ObjectId, ObjectId) {
    let &[title, body] = state.model().order() else {
        panic!()
    };
    (state.model().slides()[0], title, body)
}

fn title_left(show: &Show, title: ObjectId) -> f64 {
    let Audience::Slide(page) = show.audience(1).unwrap().1 else {
        panic!()
    };
    page.layers[&(title, Part::Object)].offset_emu[0]
}

#[test]
fn an_eased_path_on_its_own_click_trigger_plays_alike_after_saving_in_every_format() {
    let line = |title, body| {
        let mut path = SlideAnimation::new(title, AnimationEffect::Path("M 0 0 L 0.05 0".into()));
        path.start = AnimationStart::Object(title);
        path.duration_ms = 1000;
        path.accelerate = 0.5;
        path.decelerate = 0.5;
        // Files keep independent branches after the main sequence.
        vec![SlideAnimation::new(body, AnimationEffect::Appear), path]
    };
    for format in [
        FileFormat::Pptx(Conformance::Strict),
        FileFormat::Pptx(Conformance::Transitional),
        FileFormat::Odp(OdfVersion::V1_2),
        FileFormat::Odp(OdfVersion::V1_3),
        FileFormat::Odp(OdfVersion::V1_4),
        FileFormat::Odp(OdfVersion::V1_4Extended),
    ] {
        let mut session = Session::default();
        let bytes = author(&mut session, format, line);
        let id = session.open_bytes(&bytes).unwrap();
        let doc = session.document(id).unwrap();
        let state = doc.snapshot().unwrap();
        let (page, title, body) = first(&state);
        assert_eq!(
            state.model().slide_animations(page).unwrap(),
            line(title, body),
            "{format:?}"
        );
        let screens = Targets {
            audience: 1,
            presenter: None,
        };
        let map = SlideHitMap::new(&state, page, &mut Fonts::default()).unwrap();
        let click = |point| {
            Input::Click(Click {
                point,
                map: &map,
                tolerance_emu: 0.,
            })
        };
        let mut show = Show::new(&state, Start::Beginning, Mode::Window, screens, 0).unwrap();
        assert_eq!(show.input(click(TITLE), 0).unwrap(), Response::Handled);
        // PowerPoint 16.0.20625 speeds up and slows down along a cosine.
        let early = 609_600. * 0.5 * (0.5 - std::f64::consts::FRAC_1_PI);
        for (at, left) in [
            (0, 0.),
            (250, early),
            (500, 304_800.),
            (750, 609_600. - early),
            (1000, 609_600.),
        ] {
            show.command(Command::Tick, at).unwrap();
            assert!((title_left(&show, title) - left).abs() < 1., "{format:?}");
        }
        // The trigger spent no main click, so the background click still reveals the body.
        assert_eq!(
            show.input(click(BACKGROUND), 1100).unwrap(),
            Response::Handled
        );
        assert_eq!(show.current().unwrap(), Some(page));
        let Audience::Slide(last) = show.audience(1).unwrap().1 else {
            panic!()
        };
        assert!(last.layers[&(body, Part::Object)].visible);
        assert_eq!(doc.snapshot().unwrap().version(), state.version());
    }
}

fn slide(bytes: &[u8]) -> String {
    let mut text = String::new();
    ZipArchive::new(Cursor::new(bytes))
        .unwrap()
        .by_name(SLIDE)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

fn with_slide(bytes: &[u8], text: &str) -> Vec<u8> {
    let mut source = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..source.len() {
        let mut item = source.by_index(i).unwrap();
        let name = item.name().unwrap().into_owned();
        out.start_file(&name, SimpleFileOptions::default()).unwrap();
        if name == SLIDE {
            out.write_all(text.as_bytes()).unwrap();
        } else {
            std::io::copy(&mut item, &mut out).unwrap();
        }
    }
    out.finish().unwrap().into_inner()
}

#[test]
fn an_unknown_effect_is_listed_by_preflight_and_kept_when_another_effect_changes() {
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut session = Session::default();
        let bytes = author(&mut session, FileFormat::Pptx(class), |title, body| {
            vec![
                SlideAnimation::new(title, AnimationEffect::FadeIn),
                SlideAnimation::new(body, AnimationEffect::FadeOut),
            ]
        });
        let known = slide(&bytes);
        let altered = known.replacen(
            r#"presetClass="exit" presetID="10""#,
            r#"presetClass="exit" presetID="999""#,
            1,
        );
        let altered = altered.replacen(
            r#"transition="out" filter="fade""#,
            r#"transition="out" filter="pixelate""#,
            1,
        );
        assert!(altered.contains("pixelate"));
        assert_ne!(altered, known);
        let id = session.open_bytes(&with_slide(&bytes, &altered)).unwrap();
        let doc = session.document(id).unwrap();
        let state = doc.snapshot().unwrap();
        let (page, title, _) = first(&state);
        let fade = SlideAnimation::new(title, AnimationEffect::FadeIn);
        assert_eq!(
            state.model().slide_animations(page).unwrap(),
            std::slice::from_ref(&fade)
        );
        let issues = inspect(&state, &BTreeMap::new(), &[]).unwrap();
        let issue = issues
            .iter()
            .find(|issue| issue.kind() == Kind::UnsupportedObject)
            .unwrap();
        assert_eq!(issue.slide(), page);
        assert_eq!(issue.effect(), Some("exit 999"));
        let Location::Source { part, bytes, .. } = issue.location() else {
            panic!()
        };
        assert_eq!(part.as_ref(), SLIDE);
        let effect = &altered[bytes.clone()];
        assert!(effect.contains(r#"presetID="999""#) && effect.contains("<p:spTgt"));
        let edited = doc
            .edit(state.version(), |tx| {
                let mut item = fade;
                item.duration_ms = 900;
                tx.replace_animation(page, 0, item)
            })
            .unwrap();
        let saved = slide(&session.encode(&edited, SaveTarget::NewFile).unwrap());
        assert!(saved.contains(effect));
        assert!(saved.contains(r#"dur="900""#));
    }
}
