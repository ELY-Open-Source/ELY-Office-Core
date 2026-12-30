use super::*;
use eoc_model::{CustomShow, DrawingStyle, Fill, SlideSize};

mod inheritance;

fn deck() -> Result<Model> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    let object = model.insert(Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 360000,
        height_emu: 720000,
        shape: Shape::Ellipse,
    }))?;
    let blank = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: 9144000,
        height_emu: 6858000,
    })?;
    model.set_slide_hidden(page, true)?;
    model.set_slide_link(object, Some(blank))?;
    model.set_custom_shows(vec![CustomShow {
        name: "ABC".into(),
        slides: vec![blank, page, blank],
    }])?;
    Ok(model)
}

#[test]
fn independent_ids_bind_in_display_order_but_different_destinations_are_rejected() -> Result<()> {
    let expected = deck()?;
    let mut saved = deck()?;
    assert_ne!(expected.slides(), saved.slides());
    verify(&expected, &saved, true)?;
    let page = saved.slides()[0];
    let blank = saved.slides()[1];
    let object = saved.order()[0];
    saved.set_slide_link(object, Some(page))?;
    assert_eq!(verify(&expected, &saved, true), Err(Error::Unrepresentable));
    saved.set_slide_link(object, Some(blank))?;
    saved.set_custom_shows(vec![CustomShow {
        name: "ABC".into(),
        slides: vec![blank, blank, page],
    }])?;
    assert_eq!(
        verify(&expected, &saved, false),
        Err(Error::Unrepresentable)
    );
    saved.set_custom_shows(vec![CustomShow {
        name: "ABC".into(),
        slides: vec![blank, page, blank],
    }])?;
    saved.set_slide_hidden(page, false)?;
    assert_eq!(verify(&expected, &saved, true), Err(Error::Unrepresentable));
    saved.set_slide_hidden(page, true)?;
    saved.set_slide_size(SlideSize {
        width_emu: 6858000,
        height_emu: 9144000,
    })?;
    assert_eq!(
        verify(&expected, &saved, false),
        Err(Error::Unrepresentable)
    );
    Ok(())
}

#[test]
fn position_and_paint_are_checked_even_when_the_page_counts_match() -> Result<()> {
    let expected = deck()?;
    for odp in [true, false] {
        let mut saved = deck()?;
        verify(&expected, &saved, odp)?;
        let id = saved.order()[0];
        let Object::Drawing(mut shape) = saved.object(id)?.clone() else {
            panic!()
        };
        shape.top_emu += 1;
        saved.replace(id, Object::Drawing(shape.clone()))?;
        assert_eq!(verify(&expected, &saved, odp), Err(Error::Unrepresentable));
        shape.top_emu -= 1;
        saved.replace(id, Object::Drawing(shape))?;
        verify(&expected, &saved, odp)?;
        saved.set_drawing_style(
            id,
            DrawingStyle {
                fill: Some(Fill::Solid([17, 34, 51, 128])),
                ..Default::default()
            },
        )?;
        assert_eq!(verify(&expected, &saved, odp), Err(Error::Unrepresentable));
    }
    Ok(())
}

#[test]
fn only_differently_formatted_paragraphs_break_a_styled_odf_line() -> Result<()> {
    use eoc_model::{Alignment, BoxDesign, Document, Format};
    let mut model = Model::default();
    model.begin_slide()?;
    let id = model.insert(Object::Drawing(Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 360000,
        height_emu: 720000,
        shape: Shape::TextBox("A\nB\nC".into()),
    }))?;
    model.record_text_formats(
        id,
        &[TextFormat {
            bytes: 0..5,
            format: Format {
                bold: Some(true),
                ..Format::default()
            },
        }],
    )?;
    let center = BoxParagraph {
        alignment: Some(Alignment::Center),
        ..BoxParagraph::default()
    };
    model.set_box_design(
        id,
        BoxDesign {
            paragraphs: BTreeMap::from([(0, center.clone()), (1, center)]),
            ..BoxDesign::default()
        },
    )?;
    let source = Document::new(model)?.snapshot()?;
    let mut differences = Vec::new();
    assert!(imported(&source, false, &mut differences)?.is_none());
    assert!(differences.is_empty());
    let saved = imported(&source, true, &mut differences)?.unwrap();
    assert_eq!(differences.len(), 1);
    assert_eq!(
        saved
            .model()
            .text_formats(id)?
            .iter()
            .map(|f| f.bytes.clone())
            .collect::<Vec<_>>(),
        [0..3, 4..5]
    );
    assert_eq!(source.model().text_formats(id)?[0].bytes, 0..5);
    Ok(())
}

#[test]
fn media_and_bookmark_targets_follow_new_object_ids_in_both_directions() -> Result<()> {
    use crate::{Conformance, FileFormat, OdfVersion, Package, slides::media::tests::video};
    use eoc_model::{AnimationEffect, AnimationStart, SlideAnimation};
    for class in [Conformance::Strict, Conformance::Transitional] {
        let format = FileFormat::Pptx(class);
        let (pkg, document) = Package::create(format)?;
        let first = document.snapshot()?;
        let page = first.model().slides()[0];
        let edited = document.edit(first.version(), |tx| {
            let drawing = |left_emu, shape| Drawing {
                left_emu,
                top_emu: 360_000,
                width_emu: 1_440_000,
                height_emu: 720_000,
                shape,
            };
            let media = tx.insert_slide_media(page, drawing(360_000, Shape::Rectangle), video())?;
            let target =
                tx.insert_on_slide(page, drawing(1_980_000, Shape::TextBox("EOC".into())))?;
            tx.set_slide_animations(
                page,
                vec![
                    SlideAnimation {
                        start: AnimationStart::Bookmark {
                            media,
                            name: "A&B".into(),
                        },
                        ..SlideAnimation::new(target, AnimationEffect::FadeIn)
                    },
                    SlideAnimation {
                        start: AnimationStart::Object(media),
                        ..SlideAnimation::new(target, AnimationEffect::Blink)
                    },
                    SlideAnimation {
                        start: AnimationStart::AfterPrevious,
                        ..SlideAnimation::new(
                            target,
                            AnimationEffect::Path("M 0 0 L .2 .1 E".into()),
                        )
                    },
                ],
            )
        })?;
        let (src, doc) = Package::open(&pkg.encode(&edited)?)?;
        let start = doc.snapshot()?;
        verify(edited.model(), start.model(), false)?;
        for version in [
            OdfVersion::V1_2,
            OdfVersion::V1_3,
            OdfVersion::V1_4,
            OdfVersion::V1_4Extended,
        ] {
            let raw = src
                .plan_conversion(&start, FileFormat::Odp(version))?
                .encode_confirmed()?;
            let (middle, doc) = Package::open(&raw)?;
            let state = doc.snapshot()?;
            let saved = middle.plan_conversion(&state, format)?.encode_confirmed()?;
            let (_, doc) = Package::open(&saved)?;
            let final_state = doc.snapshot()?;
            verify(edited.model(), final_state.model(), false)?;
            let m = final_state.model();
            let page = m.slides()[0];
            let media = m.order()[0];
            let target = m.order()[1];
            assert_ne!(edited.model().order()[0], media);
            assert_eq!(m.slide_media(media)?, Some(&video()));
            let effects = m.slide_animations(page)?;
            assert_eq!(effects.len(), 3);
            assert!(effects.iter().all(|e| e.target == target));
            assert_eq!(
                effects[0].start,
                AnimationStart::Bookmark {
                    media,
                    name: "A&B".into()
                }
            );
            assert_eq!(effects[1].start, AnimationStart::Object(media));
            let changed = doc.edit(final_state.version(), |tx| {
                tx.remove_animation(page, 1).map(|_| ())
            })?;
            assert_eq!(
                verify(edited.model(), changed.model(), false),
                Err(Error::Unrepresentable)
            );
        }
    }
    Ok(())
}
