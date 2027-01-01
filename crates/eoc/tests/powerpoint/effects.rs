//! Every effect that PowerPoint offers, in a deck that it wrote, against what it reports itself.
use eoc::model::{
    AnimationEffect, AnimationStart, DiagnosticKind, SlideAnimation, SlideId, Snapshot,
};
use eoc::show::timeline::{Part, Timeline};
use eoc::{SaveTarget, Session};

const DECK: &[u8] = include_bytes!("../../../../tests/fixtures/powerpoint_effects.pptx");
const ANSWERS: &str = include_str!("effects.tsv");
/// Pages whose effect EOC keeps and reports, but cannot play. They change colours, fonts, lines or
/// underlines of the object, for which its picture would have to be drawn anew. Pages 47 and 48
/// hold Random Effects, whose only behavior names no property.
const UNPLAYED: [usize; 27] = [
    47, 48, 53, 54, 106, 107, 108, 109, 110, 112, 115, 116, 117, 118, 119, 120, 121, 122, 123, 124,
    125, 126, 128, 129, 130, 131, 133,
];

struct Answer<'a> {
    page: usize,
    delay_ms: f64,
    duration_ms: f64,
    repeat: f64,
    reverse: bool,
    line: &'a str,
}

fn answers() -> Vec<Answer<'static>> {
    let lines = ANSWERS.lines().filter(|line| !line.starts_with('#'));
    lines
        .map(|line| {
            let cells: Vec<_> = line.split('\t').collect();
            let number = |at: usize| cells[at].parse::<f64>().unwrap();
            assert_eq!(cells[3], "1", "every effect of the deck waits for a click");
            Answer {
                page: cells[0].parse().unwrap(),
                delay_ms: number(4) * 1000.,
                duration_ms: number(5) * 1000.,
                repeat: number(6),
                reverse: cells[7] == "1",
                line,
            }
        })
        .collect()
}

fn effects(state: &Snapshot, page: SlideId) -> &[SlideAnimation] {
    state.model().slide_animations(page).unwrap()
}

#[test]
fn every_effect_has_the_start_and_the_times_that_powerpoint_reports() {
    let mut session = Session::default();
    let id = session.open_bytes(DECK).unwrap();
    let state = session.document(id).unwrap().snapshot().unwrap();
    let model = state.model();
    let answers = answers();
    assert_eq!((answers.len(), model.slides().len()), (197, 197));
    let mut unplayed = Vec::new();
    let mut wrong = Vec::new();
    for answer in &answers {
        let page = model.slides()[answer.page - 1];
        let [item] = effects(&state, page) else {
            unplayed.push(answer.page);
            continue;
        };
        let near = |a: f64, b: f64| (a - b).abs() <= 1.;
        let endless = matches!(&item.effect, AnimationEffect::Custom(effect)
            if effect.behaviors.iter().any(|behavior| behavior.duration_ms.is_none()));
        let length = if endless {
            f64::INFINITY
        } else {
            item.duration_ms.into()
        };
        let same = item.start == AnimationStart::Click
            && near(item.delay_ms.into(), answer.delay_ms)
            && (length == answer.duration_ms || near(length, answer.duration_ms))
            && item.repeat == Some(answer.repeat)
            && item.auto_reverse == answer.reverse;
        if !same {
            wrong.push(format!(
                "{} | {:?} {} {} {:?} {}",
                answer.line,
                item.start,
                item.delay_ms,
                item.duration_ms,
                item.repeat,
                item.auto_reverse
            ));
        }
        let timeline = Timeline::new(&state, page).unwrap();
        for at in [0, 250, 5000] {
            timeline.sample(at).unwrap();
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(unplayed, UNPLAYED);
    let reported = model
        .diagnostics()
        .filter(|issue| issue.kind == DiagnosticKind::UnsupportedObject)
        .count();
    assert!(reported >= UNPLAYED.len());
}

/// The deck after every effect was delayed by 300 ms, and the effect that each page should hold.
pub fn edited() -> (Vec<u8>, Vec<Option<SlideAnimation>>) {
    let mut session = Session::default();
    let id = session.open_bytes(DECK).unwrap();
    let document = session.document(id).unwrap();
    let state = document.snapshot().unwrap();
    let mut expected = Vec::new();
    let edited = document
        .edit(state.version(), |tx| {
            for page in tx.model().slides().to_vec() {
                let Some(item) = tx.model().slide_animations(page)?.first().cloned() else {
                    expected.push(None);
                    continue;
                };
                let later = SlideAnimation {
                    delay_ms: item.delay_ms + 300,
                    ..item
                };
                tx.replace_animation(page, 0, later.clone())?;
                expected.push(Some(later));
            }
            Ok(())
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    (bytes, expected)
}

#[test]
fn an_edited_effect_of_powerpoint_is_written_as_it_was_read() {
    let (bytes, expected) = edited();
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let saved = session.document(id).unwrap().snapshot().unwrap();
    for (index, expected) in expected.iter().enumerate() {
        let page = saved.model().slides()[index];
        let found = effects(&saved, page).first();
        let times = |item: &SlideAnimation| {
            let look = (item.build, item.split, item.interval_ms, item.direction);
            let part = (look, item.motion.clone());
            (
                item.delay_ms,
                item.duration_ms,
                item.repeat,
                item.exit,
                part,
            )
        };
        assert_eq!(found.map(times), expected.as_ref().map(times), "{index}");
        let effect = |item: &SlideAnimation| -> AnimationEffect { item.effect.clone() };
        assert_eq!(found.map(effect), expected.as_ref().map(effect), "{index}");
    }
}

const PATHS: &str = include_str!("paths.tsv");

#[test]
fn objects_follow_their_paths_as_in_the_film_of_powerpoint() {
    let mut session = Session::default();
    let id = session.open_bytes(DECK).unwrap();
    let state = session.document(id).unwrap().snapshot().unwrap();
    let model = state.model();
    let size = model.slide_size().unwrap();
    let pixel = [size.width_emu as f64 / 960., size.height_emu as f64 / 540.];
    let mut seen = 0;
    for line in PATHS.lines().filter(|line| !line.starts_with('#')) {
        let (page, points) = line.split_once('\t').unwrap();
        let slide = model.slides()[page.parse::<usize>().unwrap() - 1];
        let mut item = effects(&state, slide)[0].clone();
        item.start = AnimationStart::WithPrevious;
        let target = item.target;
        let playing = state
            .preview_edit(|tx| tx.set_slide_animations(slide, vec![item]))
            .unwrap();
        let timeline = Timeline::new(&playing, slide).unwrap();
        for point in points.split(' ') {
            let (at, place) = point.split_once(':').unwrap();
            let (x, y) = place.split_once(',').unwrap();
            let frame = timeline.sample(at.parse().unwrap()).unwrap();
            let moved = frame.layers[&(target, Part::Object)].offset_emu;
            for (axis, text) in [x, y].into_iter().enumerate() {
                let found = moved[axis] / pixel[axis];
                let expected: f64 = text.parse().unwrap();
                assert!(
                    (found - expected).abs() <= 1.5,
                    "{page} at {at}: {found} {expected}"
                );
            }
            seen += 1;
        }
    }
    assert!(seen >= 14 * 4);
}
