//! Small decks written through the public API, one per area that PowerPoint judges.
use std::num::NonZeroU32;
use std::sync::Arc;

use eoc::model::{
    Alignment, AnimatedProperty, AnimationBranch, AnimationBuild, AnimationDirection,
    AnimationEffect, AnimationEnd, AnimationStart, Behavior, BehaviorChange, BehaviorKey,
    BoxDesign, BoxFit, BoxParagraph, BoxProperties, BoxVertical, BoxWriting, CellAddress,
    CellLayout, CellRange, CellValue, Chart, ChartKind, Comment, CommentReply, CommentTarget, Crop,
    CustomEffect, CustomShow, DataLabels, Drawing, DrawingStyle, EffectClass, Fill, Format,
    LegendPosition, MediaBookmark, MediaCall, MediaCaption, MediaKind, MediaSource, MediaStart,
    MediaTrack, ModelError, MorphMode, MotionGuide, MotionOrigin, Object, ObjectId, PageMove,
    ParagraphFlow, Picture, RevealPattern, Series, Shape, ShowAction, ShowKind, ShowPages,
    ShowSetup, SlideAnimation, SlideId, SlideMedia, SlideObjectSettings, SlideRect, SlideSection,
    SlideSetup, SlideSize, SlideThemeMode, SlideTransition, Snapshot, Stroke, Table, TableLayout,
    Transaction, TransitionEffect, TransitionSound, TransitionSpeed, Trendline, VerticalAlign,
};
use eoc::{Conformance, FileFormat, SaveTarget, Session, SlidePasteTarget, SlideRangeOptions};

type Edit = Result<(), ModelError>;

const PPTX: FileFormat = FileFormat::Pptx(Conformance::Transitional);
const CLIP: &[u8] = include_bytes!("../../../../tests/fixtures/sync.mp4");
const MM: i64 = 36_000;
const BLUE: [u8; 4] = [32, 79, 132, 255];
const AMBER: [u8; 4] = [209, 166, 41, 255];

fn rect([x, y, w, h]: [i64; 4]) -> SlideRect {
    SlideRect {
        left_emu: x * MM,
        top_emu: y * MM,
        width_emu: (w * MM) as u64,
        height_emu: (h * MM) as u64,
    }
}

/// A drawing with its position and size in millimetres.
fn place(area: [i64; 4], shape: Shape) -> Drawing {
    let r = rect(area);
    Drawing {
        left_emu: r.left_emu,
        top_emu: r.top_emu,
        width_emu: r.width_emu,
        height_emu: r.height_emu,
        shape,
    }
}

fn paint(color: [u8; 4]) -> DrawingStyle {
    DrawingStyle {
        fill: Some(Fill::Solid(color)),
        stroke: Some(Stroke {
            width_emu: 12_700,
            rgba: [20, 20, 20, 255],
        }),
        ..Default::default()
    }
}

fn block(
    tx: &mut Transaction<'_>,
    page: SlideId,
    area: [i64; 4],
    shape: Shape,
    style: DrawingStyle,
) -> Result<ObjectId, ModelError> {
    let id = tx.insert_on_slide(page, place(area, shape))?;
    tx.set_drawing_style(id, style)?;
    Ok(id)
}

fn note(
    tx: &mut Transaction<'_>,
    page: SlideId,
    area: [i64; 4],
    text: &str,
) -> Result<ObjectId, ModelError> {
    block(
        tx,
        page,
        area,
        Shape::TextBox(text.into()),
        paint([225, 236, 232, 255]),
    )
}

/// The first page and as many further pages as asked for.
fn pages(tx: &mut Transaction<'_>, count: usize) -> Result<Vec<SlideId>, ModelError> {
    while tx.model().slides().len() < count {
        let at = tx.model().slides().len();
        tx.insert_slide(at)?;
    }
    Ok(tx.model().slides().to_vec())
}

fn edited(session: &mut Session<'_>, edit: impl FnOnce(&mut Transaction<'_>) -> Edit) -> Snapshot {
    let id = session.create(PPTX).unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    document
        .edit(start.version(), |tx| {
            tx.set_slide_size(SlideSize {
                width_emu: 12_192_000,
                height_emu: 6_858_000,
            })?;
            edit(tx)
        })
        .unwrap()
}

fn deck(edit: impl FnOnce(&mut Transaction<'_>) -> Edit) -> Vec<u8> {
    let mut session = Session::default();
    let snapshot = edited(&mut session, edit);
    session.encode(&snapshot, SaveTarget::NewFile).unwrap()
}

pub fn directions(effect: &AnimationEffect) -> Vec<Option<AnimationDirection>> {
    use AnimationDirection::*;
    use AnimationEffect::*;
    let sides = [Left, Right, Up, Down].map(Some);
    let corners = [UpLeft, UpRight, DownLeft, DownRight].map(Some);
    match effect {
        FlyIn | FlyOut | FloatIn | FloatOut => [vec![None], sides.into(), corners.into()].concat(),
        WipeIn | WipeOut => [vec![None], sides.into()].concat(),
        _ => vec![None],
    }
}

/// One page per preset, with one shape per direction, each after its own click.
fn presets() -> Vec<u8> {
    deck(|tx| {
        let pages = pages(tx, AnimationEffect::PRESETS.len())?;
        for (page, effect) in pages.into_iter().zip(AnimationEffect::PRESETS) {
            let mut items = Vec::new();
            for (n, direction) in (0..).zip(directions(&effect)) {
                let text = format!("{effect:?} {direction:?}");
                let area = [10 + n % 3 * 108, 15 + n / 3 * 55, 100, 40];
                let mut item = SlideAnimation::new(note(tx, page, area, &text)?, effect.clone());
                item.direction = direction;
                item.duration_ms = 750;
                items.push(item);
            }
            tx.set_slide_animations(page, items)?;
        }
        Ok(())
    })
}

fn timing() -> Vec<u8> {
    deck(|tx| {
        let pages = pages(tx, 3)?;
        let mut ids = Vec::new();
        for n in 0..12 {
            let page = pages[n as usize / 6];
            let area = [10 + n % 3 * 108, 20 + n % 6 / 3 * 80, 100, 60];
            ids.push(note(tx, page, area, &format!("节点 {n}"))?);
        }
        let item = |n: usize, effect: AnimationEffect, start: AnimationStart| {
            let mut item = SlideAnimation::new(ids[n], effect);
            item.start = start;
            item
        };
        use AnimationEffect::*;
        use AnimationStart::{AfterPrevious, Click, WithBlock, WithPrevious};
        let mut first = item(0, FadeIn, WithPrevious);
        first.delay_ms = 250;
        let mut second = item(1, GrowShrink, WithPrevious);
        second.duration_ms = 1_200;
        second.auto_reverse = true;
        let mut third = item(2, FlyIn, AfterPrevious);
        third.delay_ms = 300;
        third.accelerate = 0.3;
        third.decelerate = 0.4;
        let mut fourth = item(3, Blink, Click);
        fourth.repeat = Some(3.);
        let mut fifth = item(4, GrowShrink, WithPrevious);
        fifth.repeat = None;
        fifth.stop_on_click = true;
        let mut sixth = item(5, GrowShrink, WithBlock);
        sixth.repeat = None;
        sixth.repeat_for_ms = Some(4_000);
        tx.set_slide_animations(pages[0], vec![first, second, third, fourth, fifth, sixth])?;
        let ends = [
            AnimationEnd::Hold,
            AnimationEnd::Reset,
            AnimationEnd::Hide,
            AnimationEnd::HideOnClick,
        ];
        let items = (6..).zip(ends).map(|(n, exit)| {
            let mut item = item(n, FadeIn, Click);
            item.exit = exit;
            item
        });
        tx.set_slide_animations(pages[1], items.collect())?;
        // Later effects on the same object, and an exit after its entrance.
        let id = note(tx, pages[2], [40, 40, 120, 60], "同一对象")?;
        let mut leave = SlideAnimation::new(id, FadeOut);
        leave.start = AfterPrevious;
        leave.delay_ms = 1_000;
        tx.set_slide_animations(
            pages[2],
            vec![
                SlideAnimation::new(id, WipeIn),
                leave,
                SlideAnimation::new(id, ZoomIn),
            ],
        )
    })
}

fn list(level: u8) -> BoxParagraph {
    BoxParagraph {
        level: Some(level),
        ..Default::default()
    }
}

fn targets() -> Vec<u8> {
    deck(|tx| {
        let pages = pages(tx, 3)?;
        let page = pages[0];
        let body = note(
            tx,
            page,
            [20, 20, 140, 120],
            "一级 one\n二级 two\n二级 three\n一级 four",
        )?;
        let levels = [0, 1, 1, 0].map(list);
        tx.set_box_design(
            body,
            BoxDesign {
                paragraphs: (0..).zip(levels).collect(),
                ..Default::default()
            },
        )?;
        let other = note(tx, page, [180, 20, 140, 120], "Several words\nin two lines")?;
        let effect = |id, build, interval| {
            let mut item = SlideAnimation::new(id, AnimationEffect::FadeIn);
            item.build = build;
            item.interval_ms = interval;
            item
        };
        let single = (0..4).map(|n| effect(body, AnimationBuild::Paragraph(n), 0));
        tx.set_slide_animations(page, single.collect())?;
        let page = pages[1];
        let mut items = Vec::new();
        for (n, (build, interval)) in (0..).zip([
            (AnimationBuild::Background, 0),
            (AnimationBuild::Words, 100),
            (AnimationBuild::Characters, 50),
        ]) {
            let id = note(
                tx,
                page,
                [10 + n * 108, 20, 100, 60],
                "Several words 与文字",
            )?;
            items.push(effect(id, build, interval));
        }
        tx.set_slide_animations(page, items)?;
        let _ = other;
        let page = pages[2];
        let chart = plot(
            tx,
            page,
            [20, 20, 200, 130],
            &[ChartKind::Column, ChartKind::Column],
        )?;
        tx.set_slide_animations(
            page,
            vec![SlideAnimation::new(chart, AnimationEffect::WipeIn)],
        )
    })
}

fn clip(kind: MediaKind) -> MediaSource {
    let (mime, bytes) = match kind {
        MediaKind::Video => ("video/mp4", Arc::from(CLIP)),
        MediaKind::Audio => ("audio/wav", Arc::from(tone(2_000))),
    };
    MediaSource::Embedded {
        mime: mime.into(),
        bytes,
    }
}

/// A quiet 440 Hz tone as 16-bit mono PCM.
fn tone(ms: u32) -> Vec<u8> {
    const RATE: u32 = 8_000;
    let count = RATE * ms / 1_000;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + count * 2).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16_u32.to_le_bytes());
    out.extend([1_u16, 1].map(u16::to_le_bytes).concat());
    out.extend([RATE, RATE * 2].map(u32::to_le_bytes).concat());
    out.extend([2_u16, 16].map(u16::to_le_bytes).concat());
    out.extend(b"data");
    out.extend((count * 2).to_le_bytes());
    for n in 0..count {
        let turn = f64::from(n) * 440. / f64::from(RATE) * std::f64::consts::TAU;
        out.extend(((turn.sin() * 6_000.) as i16).to_le_bytes());
    }
    out
}

/// Two by two pixels in four colours, so that flips and crops show.
fn picture(crop: Crop) -> Picture {
    let mut bytes = b"GIF89a\x02\0\x02\0\x81\0\0".to_vec();
    bytes.extend([200, 30, 30, 30, 160, 60, 40, 70, 200, 240, 200, 40]);
    bytes.extend(b",\0\0\0\0\x02\0\x02\0\0\x02\x03D4\x05\0;");
    Picture {
        data: eoc::render::picture_data(bytes.into()).unwrap(),
        crop,
        alt_text: "四色".into(),
    }
}

fn film(
    tx: &mut Transaction<'_>,
    page: SlideId,
    area: [i64; 4],
    media: SlideMedia,
) -> Result<ObjectId, ModelError> {
    let poster = place(area, Shape::Picture(picture(Crop::default())));
    tx.insert_slide_media(page, poster, media)
}

fn marked() -> SlideMedia {
    let mut media = SlideMedia::new(MediaKind::Video, clip(MediaKind::Video));
    media.start = MediaStart::InSequence;
    media.bookmarks = vec![MediaBookmark {
        name: "要点".into(),
        position_ms: 400,
    }];
    media
}

fn triggers() -> Vec<u8> {
    deck(|tx| {
        let pages = pages(tx, 2)?;
        let button = note(tx, pages[0], [20, 20, 80, 30], "按钮")?;
        let answer = note(tx, pages[0], [120, 20, 80, 30], "回答")?;
        let more = note(tx, pages[0], [220, 20, 80, 30], "补充")?;
        let mut first = SlideAnimation::new(answer, AnimationEffect::FadeIn);
        first.start = AnimationStart::Object(button);
        let mut second = SlideAnimation::new(more, AnimationEffect::ZoomIn);
        second.start = AnimationStart::AfterPrevious;
        let click = SlideAnimation::new(button, AnimationEffect::GrowShrink);
        tx.set_slide_animations(pages[0], vec![click, first, second])?;
        let video = film(tx, pages[1], [20, 20, 160, 90], marked())?;
        let text = note(tx, pages[1], [200, 20, 100, 30], "书签内容")?;
        let mut item = SlideAnimation::new(text, AnimationEffect::FadeIn);
        item.start = AnimationStart::Bookmark {
            media: video,
            name: "要点".into(),
        };
        // The clip already has its own call in the list.
        let mut items = tx.model().slide_animations(pages[1])?.to_vec();
        items.push(item);
        tx.set_slide_animations(pages[1], items)
    })
}

fn call(id: ObjectId, call: MediaCall, start: AnimationStart, delay_ms: u32) -> SlideAnimation {
    SlideAnimation {
        start,
        delay_ms,
        duration_ms: if call.plays() { 2_000 } else { 1 },
        ..SlideAnimation::new(id, AnimationEffect::Media(call))
    }
}

/// Media calls between other effects, on other shapes, on the clip itself and on a bookmark.
fn calls() -> Vec<u8> {
    use AnimationStart::{AfterPrevious, Bookmark, Click, Object, WithPrevious};
    use MediaCall::{Pause, Play, PlayFrom, Stop, Toggle};
    deck(|tx| {
        let pages = pages(tx, 4)?;
        let mut ids = Vec::new();
        for &page in &pages {
            let mut media = marked();
            media.start = MediaStart::OnClick;
            let video = film(tx, page, [20, 20, 160, 90], media)?;
            ids.push((video, note(tx, page, [200, 20, 100, 30], "说明")?));
        }
        let fade = |id, start| SlideAnimation {
            start,
            ..SlideAnimation::new(id, AnimationEffect::FadeIn)
        };
        let (video, text) = ids[0];
        let first = vec![
            fade(text, Click),
            call(video, PlayFrom(0), WithPrevious, 700),
            call(video, Toggle, AfterPrevious, 300),
            call(video, Stop, Click, 0),
            call(video, PlayFrom(1_250), Click, 0),
            call(video, Pause, AfterPrevious, 0),
        ];
        tx.set_slide_animations(pages[0], first)?;
        let (video, text) = ids[1];
        tx.set_slide_animations(
            pages[1],
            vec![
                call(video, PlayFrom(0), AfterPrevious, 1_200),
                fade(text, Object(video)),
            ],
        )?;
        let (video, text) = ids[2];
        tx.set_slide_animations(
            pages[2],
            vec![
                call(video, Play, Object(text), 0),
                SlideAnimation {
                    branch: AnimationBranch::Continued,
                    ..call(video, Stop, Object(text), 0)
                },
            ],
        )?;
        let (video, text) = ids[3];
        let mark = || Bookmark {
            media: video,
            name: "要点".into(),
        };
        tx.set_slide_animations(
            pages[3],
            vec![
                call(video, PlayFrom(0), WithPrevious, 0),
                call(video, Toggle, mark(), 0),
                fade(text, WithPrevious),
            ],
        )
    })
}

/// Effects described by their behaviors: formulas, sums, turns, uneven sizes and other scales.
fn behaviors() -> Vec<u8> {
    use AnimatedProperty::{Width, X, Y};
    let key = |at, value: &str, formula: Option<&str>| BehaviorKey {
        at,
        value: value.into(),
        formula: formula.map(Into::into),
    };
    let keys = |property, keys| BehaviorChange::Keys {
        property,
        keys,
        discrete: false,
    };
    let scale = |x, y| BehaviorChange::Scale {
        from: None,
        to: Some([x, y]),
        by: None,
    };
    let turn = BehaviorChange::Turn {
        from: None,
        to: None,
        by: Some(21_600_000),
    };
    let sum = Behavior {
        adds: true,
        accumulates: true,
        repeat: 3_000,
        ..Behavior::new(
            BehaviorChange::Between {
                property: X,
                from: Some("0".into()),
                to: Some("0.1".into()),
                by: None,
            },
            500,
        )
    };
    let rise = keys(
        Y,
        vec![key(0, "#ppt_y+1", None), key(100_000, "#ppt_y", None)],
    );
    let swing = vec![
        key(0, "0", Some("#ppt_w*sin(2.5*pi*$)")),
        key(100_000, "1", None),
    ];
    let shown = Behavior::new(BehaviorChange::Visible(true), 1);
    let effects = [
        (
            EffectClass::Entrance,
            "37",
            vec![shown.clone(), Behavior::new(rise, 1_000)],
        ),
        (
            EffectClass::Entrance,
            "45",
            vec![shown, Behavior::new(keys(Width, swing), 2_000)],
        ),
        (EffectClass::Emphasis, "8", vec![Behavior::new(turn, 2_000)]),
        (
            EffectClass::Emphasis,
            "6",
            vec![Behavior::new(scale(200_000, 200_000), 2_000)],
        ),
        (
            EffectClass::Emphasis,
            "6",
            vec![Behavior::new(scale(200_000, 100_000), 2_000)],
        ),
        (EffectClass::Emphasis, "0", vec![sum]),
    ];
    deck(|tx| {
        let pages = pages(tx, effects.len())?;
        for (&page, (class, preset, behaviors)) in pages.iter().zip(effects) {
            let id = note(tx, page, [120, 70, 100, 40], preset)?;
            let effect = CustomEffect {
                class,
                preset: (preset != "0").then(|| preset.to_owned()),
                variant: None,
                behaviors,
            };
            let mut item = SlideAnimation::new(id, AnimationEffect::Appear);
            item.duration_ms = effect.length_ms() as u32;
            item.effect = AnimationEffect::Custom(Arc::new(effect));
            tx.set_slide_animations(page, vec![item])?;
        }
        Ok(())
    })
}

/// Motion paths of plain, grouped, turned and mirrored objects.
fn paths() -> Vec<u8> {
    const LINE: &str = "M 0 0 L 0.25 0.1 E";
    const CURVE: &str = "M 0 0 C 0.05 -0.2 0.2 -0.2 0.25 0 E";
    const LOOP: &str = "M 0 0 L 0.2 0 L 0.2 0.2 L 0 0.2 Z E";
    deck(|tx| {
        let pages = pages(tx, 3)?;
        let mut items = Vec::new();
        for (n, path) in (0..).zip([LINE, CURVE, LOOP]) {
            let id = note(tx, pages[0], [20 + n * 90, 70, 60, 30], "路径")?;
            items.push(SlideAnimation::new(id, AnimationEffect::Path(path.into())));
        }
        items[1].motion = MotionGuide {
            points: "AAAA".into(),
            center: Some([12_500, -7_500]),
            ..Default::default()
        };
        items[2].motion.fixed = true;
        tx.set_slide_animations(pages[0], items)?;
        // The same path relative to the parent, for an object on the slide and one in a group.
        let page = pages[1];
        let free = note(tx, page, [20, 20, 60, 30], "页面")?;
        let a = note(tx, page, [120, 60, 60, 30], "组内")?;
        let b = block(tx, page, [200, 110, 60, 30], Shape::Ellipse, paint(BLUE))?;
        let pair = tx.model().select_objects(page, &[a, b])?;
        tx.group_objects(&pair)?;
        let parent = |id| {
            let path = "M 0.1 0.1 L 0.4 0.3 E".to_owned();
            let mut item = SlideAnimation::new(id, AnimationEffect::Path(path));
            item.motion.origin = MotionOrigin::Parent;
            item
        };
        tx.set_slide_animations(page, vec![parent(free), parent(a)])?;
        let page = pages[2];
        let mut items = Vec::new();
        for (n, (angle, flip_x)) in (0..).zip([(45, false), (0, true), (90, true)]) {
            let style = DrawingStyle {
                angle: angle * 60_000,
                flip_x,
                ..paint(AMBER)
            };
            let shape = Shape::TextBox("转向".into());
            let id = block(tx, page, [30 + n * 90, 70, 60, 30], shape, style)?;
            items.push(SlideAnimation::new(id, AnimationEffect::Path(LINE.into())));
        }
        tx.set_slide_animations(page, items)
    })
}

/// Effects that start by themselves and last two seconds, so that a video shows their course.
pub fn playback() -> Vec<u8> {
    use AnimationDirection::*;
    use AnimationEffect::*;
    deck(|tx| {
        let pages = pages(tx, 6)?;
        let run = |tx: &mut Transaction<'_>, page, items: Vec<SlideAnimation>| {
            let items = items.into_iter().map(|mut item| {
                item.start = AnimationStart::WithPrevious;
                item.duration_ms = 2_000;
                item
            });
            tx.set_slide_animations(page, items.collect())
        };
        let sides = [Left, Right, Up, Down];
        let rows = [[WipeIn, WipeOut], [FlyIn, FlyOut], [FloatIn, FloatOut]];
        for (&page, effects) in pages.iter().zip(rows) {
            let mut items = Vec::new();
            for (row, effect) in (0..).zip(effects) {
                for (n, direction) in (0..).zip(sides) {
                    let area = [20 + n * 78, 40 + row * 70, 60, 40];
                    let id = block(tx, page, area, Shape::Rectangle, solid(n))?;
                    let mut item = SlideAnimation::new(id, effect.clone());
                    item.direction = Some(direction);
                    items.push(item);
                }
            }
            run(tx, page, items)?;
        }
        let mut items = Vec::new();
        for (n, effect) in (0..).zip([Blink, GrowShrink, ZoomIn, ZoomOut]) {
            let area = [20 + n * 78, 70, 60, 40];
            let id = block(tx, pages[3], area, Shape::Rectangle, solid(n))?;
            items.push(SlideAnimation::new(id, effect));
        }
        run(tx, pages[3], items)?;
        // The same path for a plain, a grouped, a scaled, a turned and a mirrored object.
        for (&page, origin) in pages[4..]
            .iter()
            .zip([MotionOrigin::Layout, MotionOrigin::Parent])
        {
            let line = |id| {
                let path = match origin {
                    MotionOrigin::Layout => "M 0 0 L 0.2 0.3 E",
                    MotionOrigin::Parent => "M 0.1 0.1 L 0.3 0.4 E",
                };
                let mut item = SlideAnimation::new(id, Path(path.into()));
                item.motion.origin = origin;
                item
            };
            let plain = block(tx, page, [20, 20, 30, 20], Shape::Rectangle, solid(0))?;
            let mut items = vec![line(plain)];
            let member = block(tx, page, [70, 20, 30, 20], Shape::Rectangle, solid(1))?;
            let other = block(tx, page, [110, 50, 10, 10], Shape::Ellipse, solid(4))?;
            let pair = tx.model().select_objects(page, &[member, other])?;
            tx.group_objects(&pair)?;
            items.push(line(member));
            let member = block(tx, page, [150, 20, 30, 20], Shape::Rectangle, solid(2))?;
            let other = block(tx, page, [190, 50, 10, 10], Shape::Ellipse, solid(4))?;
            let pair = tx.model().select_objects(page, &[member, other])?;
            let group = tx.group_objects(&pair)?;
            let style = DrawingStyle {
                angle: 90 * 60_000,
                flip_x: true,
                ..Default::default()
            };
            tx.set_drawing_style(group, style)?;
            items.push(line(member));
            let style = DrawingStyle {
                angle: 45 * 60_000,
                ..solid(3)
            };
            items.push(line(block(
                tx,
                page,
                [230, 20, 30, 20],
                Shape::Rectangle,
                style,
            )?));
            run(tx, page, items)?;
        }
        Ok(())
    })
}

/// A plain fill that a video frame can be searched for.
fn solid(n: i64) -> DrawingStyle {
    let color = [
        [255, 0, 0, 255],
        [0, 160, 0, 255],
        [0, 0, 255, 255],
        [255, 0, 255, 255],
        [128, 128, 128, 255],
    ][n as usize];
    DrawingStyle {
        fill: Some(Fill::Solid(color)),
        ..Default::default()
    }
}

/// Every transition option, then Morph, then the timing and sound variants.
fn transitions() -> Vec<u8> {
    use TransitionEffect::*;
    deck(|tx| {
        let modes = [MorphMode::Object, MorphMode::Word, MorphMode::Character].map(Morph);
        let effects = [TransitionEffect::PRESETS.as_slice(), &modes].concat();
        let total = effects.len() + 5;
        let pages = pages(tx, total)?;
        for (n, &page) in pages.iter().enumerate() {
            let left = 20 + (n as i64 % 2) * 120;
            let id = note(tx, page, [left, 40, 120, 40], "Morph these words")?;
            let mut settings = tx.model().slide_object_settings(id)?.clone();
            settings.name = "!!same".into();
            tx.set_slide_object_settings(id, settings)?;
        }
        for (&page, &effect) in pages.iter().zip(&effects) {
            tx.set_slide_transition(
                page,
                SlideTransition {
                    effect,
                    duration_ms: (effect != None).then_some(700),
                    ..Default::default()
                },
            )?;
        }
        let rest = &pages[effects.len()..];
        for (&page, value) in rest.iter().zip([
            SlideTransition {
                effect: PushUp,
                speed: Some(TransitionSpeed::Slow),
                advance_after_ms: Some(0),
                ..Default::default()
            },
            SlideTransition {
                effect: FadeSmoothly,
                duration_ms: Some(1_250),
                advance_click: Some(false),
                advance_after_ms: Some(3_500),
                ..Default::default()
            },
            SlideTransition {
                advance_after_ms: Some(2_000),
                ..Default::default()
            },
            SlideTransition {
                effect: WipeRight,
                speed: Some(TransitionSpeed::Fast),
                ..Default::default()
            },
        ]) {
            tx.set_slide_transition(page, value)?;
        }
        tx.set_slide_sound(
            rest[4],
            Some(TransitionSound::Play {
                name: "tone.wav".into(),
                source: clip(MediaKind::Audio),
                looped: true,
            }),
        )
    })
}

/// The moves and shapes of PowerPoint's older transitions that have no preset here.
fn reveals() -> Vec<u8> {
    use AnimationDirection::*;
    use TransitionEffect::{CutThroughBlack, Move, Reveal};
    let corners = [UpLeft, UpRight, DownLeft, DownRight];
    let sides = [Left, Up, Right, Down];
    let mut effects = vec![CutThroughBlack];
    effects.extend(sides.map(|way| Move(PageMove::Push, way)));
    for kind in [PageMove::Cover, PageMove::Uncover] {
        effects.extend(sides.into_iter().chain(corners).map(|way| Move(kind, way)));
    }
    effects.extend(sides.map(|edge| Reveal(RevealPattern::Wipe(edge))));
    effects.extend(corners.map(|corner| Reveal(RevealPattern::Strips(corner))));
    for on in [false, true] {
        effects.extend([false, true].map(|out| Reveal(RevealPattern::Barn { vertical: on, out })));
        effects.push(Reveal(RevealPattern::Box { out: on }));
        effects.push(Reveal(RevealPattern::RandomBars { vertical: on }));
    }
    effects.extend(
        [
            RevealPattern::Circle { out: true },
            RevealPattern::Diamond { out: true },
            RevealPattern::Plus { out: true },
            RevealPattern::Wedge,
        ]
        .map(Reveal),
    );
    effects.extend(RevealPattern::SPOKES.map(|spokes| Reveal(RevealPattern::Wheel { spokes })));
    deck(|tx| {
        for (page, effect) in pages(tx, effects.len())?.into_iter().zip(effects) {
            let transition = SlideTransition {
                effect,
                duration_ms: Some(900),
                ..Default::default()
            };
            tx.set_slide_transition(page, transition)?;
        }
        Ok(())
    })
}

fn media() -> Vec<u8> {
    deck(|tx| {
        let pages = pages(tx, 5)?;
        let video = |start| {
            let mut media = SlideMedia::new(MediaKind::Video, clip(MediaKind::Video));
            media.start = start;
            media
        };
        let mut trimmed = video(MediaStart::Automatic);
        trimmed.trim_start_ms = 200;
        trimmed.trim_tail_ms = 300;
        trimmed.fade_in_ms = 100;
        trimmed.fade_out_ms = 150;
        trimmed.volume = 50_000;
        trimmed.loop_playback = true;
        trimmed.rewind = true;
        film(tx, pages[0], [20, 20, 160, 90], trimmed)?;
        let mut captioned = marked();
        captioned.captions = vec![MediaCaption {
            language: "zh-CN".into(),
            webvtt: Arc::from("WEBVTT\n\n00:00:00.000 --> 00:00:01.000\n字幕\n".as_bytes()),
        }];
        captioned.selected_caption = Some(0);
        film(tx, pages[1], [20, 20, 160, 90], captioned)?;
        let mut full = video(MediaStart::OnClick);
        full.full_screen = true;
        full.hide_when_idle = true;
        full.mute = true;
        film(tx, pages[2], [20, 20, 160, 90], full)?;
        let sound = |start, track| {
            let mut media = SlideMedia::new(MediaKind::Audio, clip(MediaKind::Audio));
            media.start = start;
            media.track = track;
            media
        };
        let across = sound(MediaStart::Automatic, MediaTrack::Across(3));
        film(tx, pages[3], [20, 20, 20, 20], across)?;
        let narration = sound(MediaStart::Automatic, MediaTrack::Narration);
        film(tx, pages[4], [20, 20, 20, 20], narration)?;
        Ok(())
    })
}

fn turned(degrees: i32, flip_x: bool, flip_y: bool, color: [u8; 4]) -> DrawingStyle {
    DrawingStyle {
        angle: degrees * 60_000,
        flip_x,
        flip_y,
        ..paint(color)
    }
}

/// A group of a text box and an ellipse, scaled into a frame that differs from its child space.
fn scaled(
    tx: &mut Transaction<'_>,
    page: SlideId,
    area: [i64; 4],
    style: DrawingStyle,
) -> Result<ObjectId, ModelError> {
    let [x, y, w, h] = area;
    let text = Shape::TextBox("镜像 Text".into());
    let a = block(
        tx,
        page,
        [x, y, w / 2, h / 2],
        text,
        turned(15, false, false, AMBER),
    )?;
    let half = [x + w / 2, y + h / 2, w / 2, h / 2];
    let b = block(tx, page, half, Shape::Ellipse, turned(0, true, false, BLUE))?;
    let pair = tx.model().select_objects(page, &[a, b])?;
    let group = tx.group_objects(&pair)?;
    let Object::Drawing(mut drawing) = tx.model().object(group)?.clone() else {
        return Err(ModelError::InvalidLocation);
    };
    drawing.width_emu = drawing.width_emu * 3 / 2;
    drawing.height_emu = drawing.height_emu * 3 / 2;
    tx.replace(group, Object::Drawing(drawing))?;
    tx.set_drawing_style(
        group,
        DrawingStyle {
            fill: None,
            stroke: None,
            ..style
        },
    )?;
    Ok(group)
}

/// Mirrored and turned text.
fn flips() -> Vec<u8> {
    deck(|tx| {
        let page = tx.model().slides()[0];
        for (n, (angle, x, y)) in (0..).zip([
            (0, false, false),
            (0, true, false),
            (0, false, true),
            (0, true, true),
            (90, false, false),
            (30, true, false),
        ]) {
            let text = Shape::TextBox("镜像 Text".into());
            let area = [15 + n % 3 * 108, 30 + n / 3 * 80, 80, 36];
            block(tx, page, area, text, turned(angle, x, y, AMBER))?;
        }
        Ok(())
    })
}

/// Scaled, mirrored and turned groups, then a group in a group.
fn groups() -> Vec<u8> {
    deck(|tx| {
        let pages = pages(tx, 2)?;
        let page = pages[0];
        scaled(tx, page, [20, 20, 80, 40], turned(0, false, false, BLUE))?;
        scaled(tx, page, [180, 20, 80, 40], turned(0, true, false, BLUE))?;
        scaled(tx, page, [20, 100, 80, 40], turned(20, false, false, BLUE))?;
        scaled(tx, page, [180, 100, 80, 40], turned(0, false, true, BLUE))?;
        let page = pages[1];
        let inner = scaled(tx, page, [40, 30, 80, 40], turned(0, true, false, BLUE))?;
        let edge = block(tx, page, [200, 40, 40, 40], Shape::Rectangle, paint(AMBER))?;
        let pair = tx.model().select_objects(page, &[inner, edge])?;
        let outer = tx.group_objects(&pair)?;
        tx.set_drawing_style(
            outer,
            DrawingStyle {
                angle: 25 * 60_000,
                flip_y: true,
                ..Default::default()
            },
        )
    })
}

fn connectors() -> Vec<u8> {
    deck(|tx| {
        let page = tx.model().slides()[0];
        let a = block(tx, page, [20, 20, 60, 30], Shape::Rectangle, paint(AMBER))?;
        let b = block(tx, page, [200, 100, 60, 40], Shape::Ellipse, paint(BLUE))?;
        let c = block(
            tx,
            page,
            [30, 120, 50, 30],
            Shape::Rectangle,
            turned(30, false, false, AMBER),
        )?;
        for (start, end) in [(a, b), (b, c), (c, a)] {
            let line = tx.connect_objects(start, end)?;
            tx.set_drawing_style(
                line,
                DrawingStyle {
                    stroke: paint(BLUE).stroke,
                    ..Default::default()
                },
            )?;
        }
        Ok(())
    })
}

/// A group that is taken apart again keeps what its members looked like.
fn released() -> Vec<u8> {
    deck(|tx| {
        let page = tx.model().slides()[0];
        let split = scaled(tx, page, [60, 40, 100, 50], turned(0, true, false, BLUE))?;
        let selection = tx.model().select_objects(page, &[split])?;
        tx.split_groups(&selection)?;
        Ok(())
    })
}

/// A cropped picture. EOC refuses to write shadows, gradients and object opacity to PPTX.
fn looks() -> Vec<u8> {
    deck(|tx| {
        let page = tx.model().slides()[0];
        let crop = Crop::new(25_000, 0, 0, 50_000)?;
        let cropped = place([240, 110, 60, 30], Shape::Picture(picture(crop)));
        tx.insert_on_slide(page, cropped)?;
        Ok(())
    })
}

pub fn text() -> Vec<u8> {
    const LONG: &str = "The quick brown fox jumps over the lazy dog. 敏捷的棕色狐狸跳过懒狗。 ";
    deck(|tx| {
        let pages = pages(tx, 4)?;
        let fits = [
            BoxFit::None,
            BoxFit::Scaled {
                scale: 62_500,
                line_reduction: 20_000,
            },
            BoxFit::ResizeShape,
        ];
        for (n, fit) in (0..).zip(fits) {
            let id = note(tx, pages[0], [10 + n * 108, 20, 100, 60], &LONG.repeat(3))?;
            tx.set_box_design(
                id,
                BoxDesign {
                    properties: BoxProperties {
                        fit: Some(fit),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )?;
        }
        let writings = [
            BoxWriting::Horizontal,
            BoxWriting::Vertical,
            BoxWriting::Vertical270,
            BoxWriting::EastAsianVertical,
        ];
        for (n, writing) in (0..).zip(writings) {
            let id = note(
                tx,
                pages[1],
                [10 + n * 82, 20, 76, 70],
                "Text 文字方向\nsecond 第二段",
            )?;
            tx.set_box_design(
                id,
                BoxDesign {
                    properties: BoxProperties {
                        writing: Some(writing),
                        vertical: Some(BoxVertical::Center),
                        margins: [Some(180_000), Some(90_000), Some(0), Some(270_000)],
                        ..Default::default()
                    },
                    ..Default::default()
                },
            )?;
        }
        let alignments = [
            Alignment::Start,
            Alignment::Center,
            Alignment::End,
            Alignment::Justify,
            Alignment::Distribute,
        ];
        let id = note(tx, pages[2], [10, 10, 150, 170], &[LONG; 5].join("\n"))?;
        let paragraph = |alignment, start, first| BoxParagraph {
            alignment: Some(alignment),
            flow: ParagraphFlow {
                start: Some(start),
                first_line: Some(first),
                before: Some(120),
                line: Some(eoc::model::LineSpacing::Auto(288)),
                ..Default::default()
            },
            ..Default::default()
        };
        let rows = (0..)
            .zip(alignments)
            .map(|(n, a)| (n, paragraph(a, 360, -180)));
        tx.set_box_design(
            id,
            BoxDesign {
                paragraphs: rows.collect(),
                ..Default::default()
            },
        )?;
        let id = note(tx, pages[2], [170, 10, 150, 80], &LONG.repeat(2))?;
        tx.set_box_design(
            id,
            BoxDesign {
                properties: BoxProperties {
                    columns: Some(2),
                    column_gap: Some(180_000),
                    ..Default::default()
                },
                ..Default::default()
            },
        )?;
        let words = "Bold italic large red 中文字体";
        let id = note(tx, pages[3], [20, 20, 200, 60], words)?;
        let styles = [
            Format {
                bold: Some(true),
                ..Default::default()
            },
            Format {
                italic: Some(true),
                ..Default::default()
            },
            Format {
                font_size_hundredths_pt: NonZeroU32::new(3_200),
                ..Default::default()
            },
            Format {
                color_rgb: Some([200, 30, 30]),
                ..Default::default()
            },
            Format {
                font_family: Some("SimHei".into()),
                ..Default::default()
            },
        ];
        let mut at = 0;
        for (word, format) in words.split(' ').zip(styles) {
            tx.set_text_format(id, at..at + word.len(), format)?;
            at += word.len() + 1;
        }
        Ok(())
    })
}

fn invalid<E>(_: E) -> ModelError {
    ModelError::InvalidLocation
}

/// A chart over its own embedded table, one column per series.
fn plot(
    tx: &mut Transaction<'_>,
    page: SlideId,
    area: [i64; 4],
    kinds: &[ChartKind],
) -> Result<ObjectId, ModelError> {
    let count = kinds.len() as u32;
    let mut table = Table::new(5, count + 1).map_err(invalid)?;
    let mut put = |row, column, value| table.set_value(row, column, value).map_err(invalid);
    for row in 1..5 {
        let label = if kinds[0] == ChartKind::Scatter {
            CellValue::Number(f64::from(row) * 1.5)
        } else {
            CellValue::Text(format!("{row}季度"))
        };
        put(row, 0, label)?;
        for column in 1..=count {
            put(
                row,
                column,
                CellValue::Number(f64::from(row * 7 % 5 + column * 3)),
            )?;
        }
    }
    for column in 1..=count {
        put(0, column, CellValue::Text(format!("系列{column}")))?;
    }
    let data = tx.insert(Object::Table(table))?;
    let column = |first_column| CellRange {
        table: data,
        first_row: 1,
        first_column,
        row_count: 4,
        column_count: 1,
    };
    let series = (1..).zip(kinds).map(|(n, &kind)| {
        let mut series = Series::new(format!("系列{n}"), kind, column(n));
        series.name_cell = Some(CellAddress {
            table: data,
            row: 0,
            column: n,
        });
        series.categories = Some(column(0));
        series
    });
    let chart = Chart::new("销量".into(), series.collect());
    tx.insert_slide_structure(page, rect(area), Object::Chart(chart))
}

fn charts() -> Vec<u8> {
    use ChartKind::*;
    deck(|tx| {
        let pages = pages(tx, 9)?;
        let kinds = [Column, Bar, Line, Area, Scatter, Pie, Doughnut];
        for (&page, kind) in pages.iter().zip(kinds) {
            let single = matches!(kind, Pie | Doughnut);
            let kinds = if single { vec![kind] } else { vec![kind; 2] };
            plot(tx, page, [30, 20, 260, 150], &kinds)?;
        }
        let id = plot(tx, pages[7], [30, 20, 260, 150], &[Column, Line])?;
        let Object::Chart(mut chart) = tx.model().object(id)?.clone() else {
            return Err(ModelError::InvalidLocation);
        };
        chart.series[0].labels = DataLabels {
            value: true,
            ..Default::default()
        };
        chart.series[0].trendline = Some(Trendline::Linear);
        chart.series[1].secondary = true;
        chart.primary.x.title = "季度".into();
        chart.primary.y.title = "数量".into();
        chart.legend = Some(LegendPosition::Bottom);
        tx.replace(id, Object::Chart(chart))?;
        let mut table = Table::new(4, 3).map_err(invalid)?;
        for row in 0..4 {
            for column in 0..3 {
                let text = CellValue::Text(format!("第{row}行 {column}"));
                table.set_value(row, column, text).map_err(invalid)?;
            }
        }
        table.merge(0, 0, 1, 3).map_err(invalid)?;
        table.merge(2, 0, 2, 1).map_err(invalid)?;
        let mut layout = TableLayout::default();
        layout.cells.insert(
            (0, 0),
            CellLayout {
                vertical: VerticalAlign::Center,
                fill: Some([32, 79, 132]),
                ..Default::default()
            },
        );
        table.set_document_layout(layout).map_err(invalid)?;
        tx.insert_slide_structure(pages[8], rect([30, 20, 240, 100]), Object::Table(table))?;
        Ok(())
    })
}

/// Notes, comments, links, sections, custom shows, hidden pages and show options.
fn structure() -> Vec<u8> {
    deck(|tx| {
        tx.set_slide_setup(SlideSetup {
            first_number: 5,
            ..tx.model().slide_setup()
        })?;
        let pages = pages(tx, 5)?;
        for (n, &page) in pages.iter().enumerate() {
            note(tx, page, [20, 20, 200, 30], &format!("第 {} 页", n + 1))?;
            tx.set_slide_notes(page, format!("备注 {}\n第二行", n + 1))?;
        }
        let actions = [
            ShowAction::Next,
            ShowAction::Previous,
            ShowAction::First,
            ShowAction::Last,
            ShowAction::LastViewed,
            ShowAction::End,
            ShowAction::Custom {
                name: "摘要".into(),
                returns: true,
            },
        ];
        tx.set_slide_sections(vec![
            SlideSection {
                name: "开始".into(),
                first: pages[0],
            },
            SlideSection {
                name: "结束".into(),
                first: pages[3],
            },
        ])?;
        tx.set_custom_shows(vec![CustomShow {
            name: "摘要".into(),
            slides: vec![pages[3], pages[0], pages[3]],
        }])?;
        for (n, action) in (0..).zip(actions) {
            let id = note(
                tx,
                pages[0],
                [20 + n % 4 * 75, 70 + n / 4 * 40, 60, 25],
                "动作",
            )?;
            tx.set_show_action(id, Some(action))?;
        }
        let link = note(tx, pages[1], [20, 70, 60, 25], "跳转")?;
        tx.set_slide_link(link, Some(pages[4]))?;
        tx.set_slide_hidden(pages[2], true)?;
        let root = tx.insert_comment(Comment {
            target: CommentTarget::Slide {
                slide: pages[1],
                x_emu: 914_400,
                y_emu: 457_200,
            },
            author: "EOC".into(),
            created_unix_ms: 1_714_000_000_000,
            text: "请核对".into(),
        })?;
        tx.reply_to_comment(
            root,
            CommentReply {
                author: "EOC".into(),
                created_unix_ms: 1_714_000_060_000,
                text: "已核对".into(),
                parent: None,
            },
        )?;
        let id = note(tx, pages[1], [120, 70, 60, 25], "隐藏")?;
        tx.set_slide_object_settings(
            id,
            SlideObjectSettings {
                name: "隐藏对象".into(),
                hidden: true,
                ..Default::default()
            },
        )?;
        tx.set_show_setup(ShowSetup {
            kind: ShowKind::Window { scrollbar: false },
            pages: ShowPages::Range {
                first: 2,
                last: Some(4),
            },
            repeat: true,
            narration: false,
            ..Default::default()
        })
    })
}

/// One page pasted into another deck with each theme mode, then a range of the result.
fn pasted() -> (Vec<u8>, Vec<u8>) {
    let mut session = Session::default();
    let source = edited(&mut session, |tx| {
        let page = tx.model().slides()[0];
        let a = note(tx, page, [20, 20, 80, 30], "来源")?;
        let b = block(tx, page, [160, 90, 60, 40], Shape::Ellipse, paint(BLUE))?;
        tx.connect_objects(a, b)?;
        plot(tx, page, [180, 10, 140, 70], &[ChartKind::Column])?;
        tx.set_slide_notes(page, "来源备注".into())?;
        let mut item = SlideAnimation::new(b, AnimationEffect::FlyIn);
        item.start = AnimationStart::Object(a);
        tx.set_slide_animations(
            page,
            vec![SlideAnimation::new(a, AnimationEffect::FadeIn), item],
        )
    });
    let host = edited(&mut session, |tx| {
        let page = tx.model().slides()[0];
        note(tx, page, [20, 20, 80, 30], "目标").map(drop)
    });
    let slides = source.model().slides().to_vec();
    let mut current = host;
    for theme in [SlideThemeMode::KeepSource, SlideThemeMode::UseDestination] {
        let at = current.model().slides().len();
        let target = SlidePasteTarget::Slides {
            slides: slides.clone(),
            at,
        };
        current = session
            .paste_slides(current.version(), &source, &target, theme)
            .unwrap()
            .0;
    }
    let whole = session.encode(&current, SaveTarget::NewFile).unwrap();
    let id = session.open_bytes(&whole).unwrap();
    let opened = session.document(id).unwrap().snapshot().unwrap();
    let picked = &opened.model().slides()[1..];
    let options = SlideRangeOptions {
        notes: true,
        ..Default::default()
    };
    let plan = session
        .plan_slide_range(&opened, picked, PPTX, options)
        .unwrap();
    (whole, plan.encode().unwrap())
}

type Author = fn() -> Vec<u8>;

/// Every deck by name.
pub const ALL: [(&str, Author); 22] = [
    ("presets", presets),
    ("timing", timing),
    ("targets", targets),
    ("triggers", triggers),
    ("calls", calls),
    ("behaviors", behaviors),
    ("paths", paths),
    ("playback", playback),
    ("transitions", transitions),
    ("reveals", reveals),
    ("effects", || super::effects::edited().0),
    ("media", media),
    ("flips", flips),
    ("groups", groups),
    ("connectors", connectors),
    ("released", released),
    ("looks", looks),
    ("text", text),
    ("charts", charts),
    ("structure", structure),
    ("pasted", || pasted().0),
    ("range", || pasted().1),
];
