use std::collections::BTreeMap;

use PlaceholderKind::{Body, Date, Footer, SlideNumber};
use eoc_model::{
    AnimationBuild, AnimationEffect, AnimationStart, BoxDesign, BoxProperties, Document, Drawing,
    EditTarget, Model, ObjectId, PageDesign, Placeholder, PlaceholderKind, Shape, SlideAnimation,
    SlideDesign, SlideId, SlideLayout, SlideMaster, SlideRect, SlideSetup, SlideSize, Snapshot,
};
use eoc_show::session::{Audience, Command, Error, Mode, Show, Start, Targets};
use eoc_show::timeline::{Frame, Part, Timeline};

const SCREENS: Targets = Targets {
    audience: 2,
    presenter: Some(1),
};
const WIDE: SlideSize = SlideSize {
    width_emu: 16_000_000,
    height_emu: 9_000_000,
};
const TALL: SlideSize = SlideSize {
    width_emu: 9_000_000,
    height_emu: 16_000_000,
};
const PRIVATE: &str = "初版往返校验文本";

fn key(kind: PlaceholderKind, index: u32) -> Placeholder {
    Placeholder {
        kind,
        index: Some(index),
    }
}

fn bounds(left: i64) -> SlideRect {
    SlideRect {
        left_emu: left,
        top_emu: 8_000_000,
        width_emu: 1_500_000,
        height_emu: 600_000,
    }
}

fn deck() -> (Model, [SlideId; 2]) {
    let mut model = Model::default();
    let pages = [model.begin_slide().unwrap(), model.begin_slide().unwrap()];
    model.set_slide_size(WIDE).unwrap();
    model
        .set_slide_setup(SlideSetup {
            first_number: 13,
            notes_size: Some(TALL),
        })
        .unwrap();
    let mut master = SlideMaster::default();
    let mut layout = SlideLayout {
        master: "1".into(),
        ..SlideLayout::default()
    };
    for (index, kind, left, text) in [
        (1, Date, 100_000, "2026"),
        (2, Footer, 2_000_000, "EOC"),
        (3, SlideNumber, 6_000_000, "999"),
    ] {
        let slot = key(kind, index);
        let mut properties = BoxProperties::default();
        properties.paragraph.format.bold = Some(true);
        master.layer.placeholders.insert(slot, properties);
        master.layer.placeholder_frames.insert(slot, bounds(left));
        master.layer.placeholder_text.insert(slot, text.into());
        layout
            .layer
            .placeholders
            .insert(key(kind, index + 40), BoxProperties::default());
    }
    let footer = key(Footer, 42);
    layout
        .layer
        .placeholder_frames
        .insert(footer, bounds(3_000_000));
    layout
        .layer
        .placeholders
        .get_mut(&footer)
        .unwrap()
        .paragraph
        .format
        .color_rgb = Some([2, 4, 6]);
    layout.layer.show_master_placeholder_animations = Some(false);
    model
        .set_slide_design(SlideDesign {
            masters: BTreeMap::from([("1".into(), master)]),
            layouts: BTreeMap::from([("2".into(), layout)]),
            ..SlideDesign::default()
        })
        .unwrap();
    for id in pages {
        model
            .set_page_design(
                id,
                PageDesign {
                    layout: Some("2".into()),
                    ..PageDesign::default()
                },
            )
            .unwrap();
    }
    (model, pages)
}

fn show(snapshot: &Snapshot) -> Show {
    Show::new(snapshot, Start::Beginning, Mode::Fullscreen, SCREENS, 0).unwrap()
}

fn frame(snapshot: &Snapshot, id: SlideId, elapsed: u64) -> Frame {
    Timeline::new(snapshot, id)
        .unwrap()
        .sample(elapsed)
        .unwrap()
}

fn compare(show: &Show, expected: &Frame, next: Option<&Frame>) {
    let Audience::Slide(page) = show.audience(2).unwrap().1 else {
        panic!()
    };
    assert_eq!(page.slide, expected.slide);
    assert_eq!(page.size, expected.size);
    assert_eq!(page.display, expected.display);
    assert_eq!(page.fields, expected.fields);
    assert_eq!(page.layers, expected.layers);
    assert_eq!(show.version().unwrap(), expected.version);
    let private = show.presenter(1).unwrap().1;
    assert_eq!(private.current.as_ref(), Some(expected));
    assert_eq!(private.next.as_ref(), next);
}

fn fields(frame: &Frame, number: &str, footer: &str) {
    assert_eq!(frame.fields.len(), 3);
    for (left, text) in [(100_000, "2026"), (3_000_000, footer), (6_000_000, number)] {
        let expected = bounds(left);
        let (_, value) = frame
            .fields
            .iter()
            .find(|(rect, _)| *rect == expected)
            .unwrap();
        assert_eq!(value.text(), text);
        assert_eq!(
            (value.width, value.height),
            (expected.width_emu, expected.height_emu)
        );
        assert_eq!(value.paragraphs[0].format.bold, Some(true));
        if left == 3_000_000 {
            assert_eq!(value.paragraphs[0].format.color_rgb, Some([2, 4, 6]));
        }
    }
}

#[test]
fn two_screens_share_the_timeline_fields_but_only_the_presenter_has_notes() {
    let (mut model, [a, b]) = deck();
    model.set_slide_notes(a, PRIVATE.into()).unwrap();
    let mut page = model.page_design(b).unwrap().clone();
    page.layer.show_master_shapes = Some(false);
    page.layer.show_date = Some(false);
    page.layer.show_slide_number = Some(false);
    page.layer
        .placeholders
        .insert(key(Footer, 42), BoxProperties::default());
    page.layer.placeholder_hidden.insert(key(Footer, 42), true);
    model.set_page_design(b, page).unwrap();
    let source = Document::new(model).unwrap().snapshot().unwrap();
    let first = frame(&source, a, 0);
    let hidden = frame(&source, b, 0);
    assert_eq!(first.size, WIDE);
    assert_eq!(first.version, source.version());
    assert!(first.display.show_master_shapes);
    assert!(!first.display.show_master_placeholder_animations);
    fields(&first, "13", "EOC");
    assert!(!hidden.display.show_master_shapes);
    assert!(!hidden.display.show_master_placeholder_animations);
    assert!(
        !hidden.display.show_date
            && !hidden.display.show_slide_number
            && !hidden.display.show_footer
    );
    assert!(hidden.fields.is_empty());
    let mut running = show(&source);
    compare(&running, &first, Some(&hidden));
    assert_eq!(running.presenter(1).unwrap().1.notes, PRIVATE);
    assert!(!format!("{:?}", running.audience(2).unwrap().1).contains(PRIVATE));
    let view = first.size.fit_screen(1200, 900).unwrap();
    assert_eq!(
        [view.left_px, view.top_px, view.width_px, view.height_px],
        [0., 112.5, 1200., 675.]
    );
    assert!(view.unproject([600., 112.]).is_none());
    assert!(view.unproject([600., 787.5]).is_none());
    compare(&running, &first, Some(&hidden));
    running.command(Command::NextPage, 100).unwrap();
    compare(&running, &hidden, None);
    assert!(running.presenter(1).unwrap().1.notes.is_empty());
}

#[test]
fn reordering_changes_numbers_without_rebinding_an_existing_show_or_local_footer() {
    let (mut model, [a, b]) = deck();
    let mut page = model.page_design(a).unwrap().clone();
    page.layer.placeholder_text.insert(
        Placeholder {
            kind: Footer,
            index: None,
        },
        "形式".into(),
    );
    page.layer.show_master_placeholder_animations = Some(true);
    model.set_page_design(a, page).unwrap();
    let doc = Document::new(model).unwrap();
    let before = doc.snapshot().unwrap();
    let active = show(&before);
    let time = Timeline::new(&before, a).unwrap();
    let old_a = time.sample(0).unwrap();
    let old_b = frame(&before, b, 0);
    fields(&old_a, "13", "形式");
    fields(&old_b, "14", "EOC");
    assert!(old_a.display.show_master_placeholder_animations);
    let changed = doc
        .edit(before.version(), |tx| {
            tx.move_slide(b, 0)?;
            tx.set_slide_size(TALL)?;
            let mut design = tx.model().slide_design().clone();
            design
                .masters
                .get_mut("1")
                .unwrap()
                .layer
                .placeholder_text
                .insert(key(Footer, 2), "形势".into());
            tx.set_slide_design(design)
        })
        .unwrap();
    let new_a = frame(&changed, a, 0);
    let new_b = frame(&changed, b, 0);
    assert_eq!(new_b.size, TALL);
    assert_eq!(new_b.version, changed.version());
    fields(&new_a, "14", "形式");
    fields(&new_b, "13", "形势");
    compare(&show(&changed), &new_b, Some(&new_a));
    compare(&active, &old_a, Some(&old_b));
    assert_eq!(time.sample(0).unwrap(), old_a);
    let undone = doc.undo(changed.version()).unwrap();
    let restored = frame(&undone, a, 0);
    assert_eq!(restored.fields, old_a.fields);
    assert_eq!(restored.size, WIDE);
    assert_ne!(restored.version, old_a.version);
    assert_eq!(frame(&changed, b, 0), new_b);
}

fn local(model: &mut Model, slide: SlideId, index: u32, text: &str, prompt: bool) -> ObjectId {
    let id = model
        .insert_on_slide(
            slide,
            Drawing {
                left_emu: 500_000,
                top_emu: 500_000,
                width_emu: 4_000_000,
                height_emu: 1_000_000,
                shape: Shape::TextBox(text.into()),
            },
        )
        .unwrap();
    model
        .set_box_design(
            id,
            BoxDesign {
                placeholder: Some(key(Body, index)),
                edit_prompt: prompt,
                ..BoxDesign::default()
            },
        )
        .unwrap();
    id
}

fn animation(id: ObjectId, build: AnimationBuild) -> SlideAnimation {
    SlideAnimation {
        start: AnimationStart::WithPrevious,
        build,
        ..SlideAnimation::new(id, AnimationEffect::Appear)
    }
}

#[test]
fn manual_breaks_stay_inside_one_animation_step_on_both_screens() {
    use AnimationBuild::{ListLevel, Paragraph, Paragraphs};
    for (build, ranges) in [
        (Paragraph(1), &[(11, 12)][..]),
        (Paragraphs, &[(0, 10), (11, 12)]),
        (ListLevel(0), &[(0, 10)]),
    ] {
        let (mut model, [slide, next]) = deck();
        let id = model
            .insert_on_slide(
                slide,
                Drawing {
                    left_emu: 0,
                    top_emu: 0,
                    width_emu: 4_000_000,
                    height_emu: 1_000_000,
                    shape: Shape::TextBox("EOC\n形式\n7".into()),
                },
            )
            .unwrap();
        let mut design = BoxDesign::default();
        design.soft_breaks.insert(1);
        design.paragraphs.entry(2).or_default().level = Some(1);
        model.set_box_design(id, design).unwrap();
        let mut effect = animation(id, build);
        effect.delay_ms = 25;
        effect.duration_ms = 0;
        if build == Paragraphs {
            effect.interval_ms = 125;
        }
        model.set_slide_animations(slide, vec![effect]).unwrap();
        let snapshot = Document::new(model).unwrap().snapshot().unwrap();
        let timeline = Timeline::new(&snapshot, slide).unwrap();
        let end = if build == Paragraphs { 150 } else { 25 };
        assert_eq!(timeline.main_end_ms().unwrap(), Some(end));
        let mut running = show(&snapshot);
        let preview = frame(&snapshot, next, 0);
        for at in [24, 25, 149, 150] {
            running.command(Command::Tick, at).unwrap();
            let sample = timeline.sample(at).unwrap();
            assert_eq!(sample.layers.len(), ranges.len());
            for (index, &(start, end)) in ranges.iter().enumerate() {
                let layer = sample.layers[&(id, Part::Text { start, end })];
                assert_eq!(layer.visible, at >= 25 + 125 * index as u64);
            }
            compare(&running, &sample, Some(&preview));
        }
    }
}

#[test]
fn a_prompt_and_a_suppressed_field_are_neither_animated_nor_clickable_until_filled_and_shown() {
    let (mut model, [a, b]) = deck();
    let mut layout = model.slide_design().clone();
    layout
        .layouts
        .get_mut("2")
        .unwrap()
        .layer
        .placeholders
        .insert(key(Body, 70), BoxProperties::default());
    model.set_slide_design(layout).unwrap();
    let mut page = model.page_design(a).unwrap().clone();
    page.layer.show_footer = Some(false);
    model.set_page_design(a, page).unwrap();
    let prompt = local(&mut model, a, 70, PRIVATE, true);
    let footer = local(&mut model, a, 42, "形式", false);
    for id in [prompt, footer] {
        model.set_slide_link(id, Some(b)).unwrap();
    }
    model
        .set_slide_animations(
            a,
            vec![
                animation(prompt, AnimationBuild::Whole),
                animation(footer, AnimationBuild::Characters),
            ],
        )
        .unwrap();
    let doc = Document::new(model).unwrap();
    let before = doc.snapshot().unwrap();
    let mut old = show(&before);
    old.command(Command::Tick, 600).unwrap();
    let hidden = frame(&before, a, 600);
    compare(&old, &hidden, Some(&frame(&before, b, 0)));
    assert!(hidden.layers.is_empty());
    assert!(
        hidden
            .fields
            .iter()
            .all(|(_, field)| field.text() != PRIVATE && field.text() != "形式")
    );
    assert_eq!(
        before.model().effective_box(prompt).unwrap().text(),
        PRIVATE
    );
    for id in [prompt, footer] {
        assert!(before.model().presented_box(id).unwrap().text().is_empty());
        assert_eq!(old.command(Command::Object(id), 600), Err(Error::WrongPage));
        assert_eq!(old.current().unwrap(), Some(a));
    }
    let after = doc
        .edit(before.version(), |tx| {
            tx.replace_utf8(EditTarget::Object(prompt), &[(0..PRIVATE.len(), "EOC")])?;
            let mut page = tx.model().page_design(a)?.clone();
            page.layer.show_footer = Some(true);
            tx.set_page_design(a, page)
        })
        .unwrap();
    let revealed = frame(&after, a, 600);
    assert_eq!(after.model().presented_box(prompt).unwrap().text(), "EOC");
    assert!(revealed.layers[&(prompt, Part::Object)].visible);
    assert!(revealed.layers[&(footer, Part::Text { start: 0, end: 3 })].visible);
    assert!(revealed.layers[&(footer, Part::Text { start: 3, end: 6 })].visible);
    assert_eq!(revealed.fields.len(), 2);
    for id in [prompt, footer] {
        let mut updated = show(&after);
        updated.command(Command::Tick, 600).unwrap();
        compare(&updated, &revealed, Some(&frame(&after, b, 0)));
        assert!(updated.command(Command::Object(id), 600).unwrap());
        assert_eq!(updated.current().unwrap(), Some(b));
    }
    compare(&old, &hidden, Some(&frame(&before, b, 0)));
    let restored = doc.undo(after.version()).unwrap();
    assert!(frame(&restored, a, 600).layers.is_empty());
}

#[test]
fn a_local_number_animates_only_the_digits_in_its_current_page_order() {
    let (mut model, [a, b]) = deck();
    model
        .set_slide_setup(SlideSetup {
            first_number: 99,
            notes_size: Some(TALL),
        })
        .unwrap();
    let number = local(&mut model, a, 43, "999", false);
    model
        .set_slide_animations(a, vec![animation(number, AnimationBuild::Characters)])
        .unwrap();
    let doc = Document::new(model).unwrap();
    let before = doc.snapshot().unwrap();
    let after = doc
        .edit(before.version(), |tx| tx.move_slide(a, 1))
        .unwrap();
    for (snapshot, digits) in [(&before, "99"), (&after, "100")] {
        assert_eq!(
            snapshot.model().effective_box(number).unwrap().text(),
            "999"
        );
        assert_eq!(
            snapshot.model().presented_box(number).unwrap().text(),
            digits
        );
        let local = frame(snapshot, a, 600);
        assert_eq!(local.fields.len(), 2);
        assert!(local.fields.iter().all(|(r, _)| *r != bounds(6_000_000)));
        assert_eq!(local.layers.len(), digits.len());
        for start in 0..digits.len() {
            assert!(
                local.layers[&(
                    number,
                    Part::Text {
                        start,
                        end: start + 1
                    }
                )]
                    .visible
            );
        }
        let mut running = show(snapshot);
        if running.current().unwrap() == Some(b) {
            let inherited = frame(snapshot, b, 0);
            fields(&inherited, "99", "EOC");
            compare(&running, &inherited, Some(&frame(snapshot, a, 0)));
            running.command(Command::NextPage, 0).unwrap();
        }
        running.command(Command::Tick, 600).unwrap();
        let next = (snapshot.model().slides()[0] == a).then(|| frame(snapshot, b, 0));
        compare(&running, &local, next.as_ref());
    }
}
