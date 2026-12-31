use eoc_model::{
    AnimationEffect, AnimationStart, BoxDesign, BoxFit, BoxParagraph, BoxProperties, BoxThemeRun,
    Document, Drawing, Fill, Format, MediaKind, MediaSource, Model, ModelError, Object, ObjectId,
    PageDesign, Placeholder, PlaceholderKind, Shape, SlideAnimation, SlideDesign, SlideId,
    SlideLayer, SlideLayout, SlideLossKind, SlideMaster, SlideMedia, SlidePaint, SlideRect,
    SlideReviewSupport, SlideSize, SlideThemeMode, SlideTransfer, Theme, ThemeColor, ThemeFont,
};

const FRAME: SlideRect = SlideRect {
    left_emu: 1_000,
    top_emu: 2_000,
    width_emu: 30_000,
    height_emu: 40_000,
};

fn theme(accent: [u8; 3], font: &str) -> Theme {
    use ThemeColor::*;
    Theme {
        major: font.into(),
        minor: font.into(),
        colors: [
            Dark1,
            Light1,
            Dark2,
            Light2,
            Accent1,
            Accent2,
            Accent3,
            Accent4,
            Accent5,
            Accent6,
            Hyperlink,
            FollowedHyperlink,
        ]
        .into_iter()
        .map(|slot| (slot, if slot == Accent1 { accent } else { [7, 8, 9] }))
        .collect(),
    }
}

fn size(points: u32) -> BoxProperties {
    BoxProperties {
        paragraph: BoxParagraph {
            format: Format {
                font_size_hundredths_pt: std::num::NonZeroU32::new(points * 100),
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    }
}

fn design(accent: [u8; 3], font: &str, frame: SlideRect, points: u32) -> SlideDesign {
    let title = Placeholder {
        kind: PlaceholderKind::Title,
        index: Some(0),
    };
    let mut design = SlideDesign::default();
    design
        .themes
        .insert("theme1.xml".into(), theme(accent, font));
    design.masters.insert(
        "master1.xml".into(),
        SlideMaster {
            theme: Some("theme1.xml".into()),
            layer: SlideLayer {
                background: Some(SlidePaint::Theme(ThemeColor::Accent1)),
                ..Default::default()
            },
        },
    );
    let mut layer = SlideLayer::default();
    layer.placeholders.insert(title, size(points));
    layer.placeholder_frames.insert(title, frame);
    for (key, layer) in [
        ("layout1.xml", SlideLayer::default()),
        ("layout2.xml", layer),
    ] {
        design.layouts.insert(
            key.into(),
            SlideLayout {
                master: "master1.xml".into(),
                layer,
            },
        );
    }
    design
}

fn boxed(frame: SlideRect, text: &str) -> Drawing {
    Drawing {
        left_emu: frame.left_emu,
        top_emu: frame.top_emu,
        width_emu: frame.width_emu,
        height_emu: frame.height_emu,
        shape: Shape::TextBox(text.into()),
    }
}

fn deck(
    accent: [u8; 3],
    font: &str,
    frame: SlideRect,
    points: u32,
) -> Result<(Model, SlideId, ObjectId), ModelError> {
    let mut model = Model::default();
    let page = model.begin_slide()?;
    model.set_slide_size(SlideSize {
        width_emu: 100_000,
        height_emu: 100_000,
    })?;
    model.set_slide_design(design(accent, font, frame, points))?;
    model.set_page_design(
        page,
        PageDesign {
            layout: Some("layout2.xml".into()),
            ..Default::default()
        },
    )?;
    let id = model.insert(Object::Drawing(boxed(frame, "746184010")))?;
    model.set_box_design(
        id,
        BoxDesign {
            placeholder: Some(Placeholder {
                kind: PlaceholderKind::Title,
                index: Some(0),
            }),
            inherit_frame: true,
            theme_runs: vec![BoxThemeRun {
                bytes: 0..3,
                font: Some(ThemeFont::Major),
                east_asian: None,
                complex: None,
                color: Some(ThemeColor::Accent1),
            }],
            ..Default::default()
        },
    )?;
    Ok((model, page, id))
}

fn how(theme: SlideThemeMode) -> SlideTransfer {
    SlideTransfer {
        theme,
        ..Default::default()
    }
}

#[test]
fn theme_modes_resolve_the_same_page_against_different_designs() -> Result<(), ModelError> {
    let own = SlideRect {
        left_emu: 9_000,
        ..FRAME
    };
    let (source, page, id) = deck([200, 0, 0], "One", FRAME, 30)?;
    for mode in [SlideThemeMode::KeepSource, SlideThemeMode::UseDestination] {
        let (host, first, _) = deck([0, 0, 200], "Two", own, 12)?;
        let document = Document::new(host)?;
        let start = document.snapshot()?;
        let mut report = None;
        let edited = document.edit(start.version(), |tx| {
            report = Some(tx.paste_slides(&source, &[page], 0, &how(mode))?);
            Ok(())
        })?;
        let report = report.unwrap();
        assert!(report.losses.is_empty());
        let model = edited.model();
        let copy = report.objects[&id];
        let to = report.slides[0];
        assert_eq!(model.slides(), [to, first]);
        assert_eq!(model.copy_source(copy), None);
        let (accent, font, frame, points) = if mode == SlideThemeMode::KeepSource {
            ([200, 0, 0], "One", FRAME, 3_000)
        } else {
            ([0, 0, 200], "Two", own, 1_200)
        };
        assert_eq!(model.slide_color(to, ThemeColor::Accent1)?, accent);
        let [r, g, b] = accent;
        assert_eq!(
            model.slide_background(to)?,
            Some(Fill::Solid([r, g, b, 255]))
        );
        let value = model.effective_box(copy)?;
        let run = &value.paragraphs[0].formats[0].format;
        assert_eq!(run.color_rgb, Some(accent));
        assert_eq!(run.font_family.as_deref(), Some(font));
        assert_eq!(run.font_size_hundredths_pt.unwrap().get(), points);
        let Object::Drawing(drawing) = model.object(copy)? else {
            unreachable!()
        };
        assert_eq!(SlideRect::from(drawing), frame);
        assert!(model.box_design(copy)?.unwrap().inherit_frame);
        assert_eq!(model.slide_color(first, ThemeColor::Accent1)?, [0, 0, 200]);
        let layouts = model.slide_design().layouts.len();
        assert_eq!(
            layouts,
            if mode == SlideThemeMode::KeepSource {
                3
            } else {
                2
            }
        );
        // An equal design is shared by the next paste.
        let twice = document.edit(edited.version(), |tx| {
            tx.paste_slides(&source, &[page], 0, &how(mode)).map(drop)
        })?;
        assert_eq!(twice.model().slide_design().layouts.len(), layouts);
        let undone = document.undo(twice.version())?;
        let undone = document.undo(undone.version())?;
        assert_eq!(undone.model().slide_design(), start.model().slide_design());
        assert_eq!(undone.model().order(), start.model().order());
    }
    Ok(())
}

#[test]
fn a_destination_without_themes_receives_resolved_values() -> Result<(), ModelError> {
    let (mut source, page, id) = deck([200, 0, 0], "One", FRAME, 30)?;
    let mut local = source.box_design(id)?.unwrap().clone();
    local.properties.fit = Some(BoxFit::Scaled {
        scale: 62_500,
        line_reduction: 10_000,
    });
    source.set_box_design(id, local)?;
    for mode in [SlideThemeMode::KeepSource, SlideThemeMode::UseDestination] {
        let mut host = Model::default();
        host.begin_slide()?;
        let document = Document::new(host)?;
        let start = document.snapshot()?;
        let mut report = None;
        let edited = document.edit(start.version(), |tx| {
            report = Some(tx.paste_slides(&source, &[page], 1, &how(mode))?);
            Ok(())
        })?;
        let report = report.unwrap();
        let model = edited.model();
        let copy = report.objects[&id];
        assert!(model.slide_design().themes.is_empty());
        let stored = model.box_design(copy)?.unwrap();
        assert_eq!(
            stored.properties.fit,
            Some(BoxFit::Shrink { minimum: 1_000 })
        );
        assert!(stored.theme_runs.is_empty());
        let value = model.effective_box(copy)?;
        let run = value.paragraphs[0].formats.first().map(|run| &run.format);
        let color = run.and_then(|format| format.color_rgb);
        let background = model.slide_background(report.slides[0])?;
        if mode == SlideThemeMode::KeepSource {
            assert_eq!(color, Some([200, 0, 0]));
            assert_eq!(background, Some(Fill::Solid([200, 0, 0, 255])));
        } else {
            assert_eq!(color, None);
            assert_eq!(background, None);
        }
    }
    Ok(())
}

#[test]
fn placeholders_without_a_counterpart_are_reported_and_released() -> Result<(), ModelError> {
    let (source, page, id) = deck([200, 0, 0], "One", FRAME, 30)?;
    let (mut host, first, _) = deck([0, 0, 200], "Two", FRAME, 12)?;
    let mut next = host.slide_design().clone();
    let slot = next.layouts.get_mut("layout2.xml").unwrap();
    slot.layer = SlideLayer::default();
    for index in [4, 5] {
        slot.layer.placeholders.insert(
            Placeholder {
                kind: PlaceholderKind::Body,
                index: Some(index),
            },
            BoxProperties::default(),
        );
    }
    let only = host.order()[0];
    host.remove(only)?;
    host.set_slide_design(next)?;
    let document = Document::new(host)?;
    let start = document.snapshot()?;
    let mut report = None;
    let edited = document.edit(start.version(), |tx| {
        report =
            Some(tx.paste_slides(&source, &[page], 1, &how(SlideThemeMode::UseDestination))?);
        Ok(())
    })?;
    let report = report.unwrap();
    assert_eq!(edited.model().slides()[0], first);
    assert_eq!(report.losses.len(), 1);
    assert_eq!(report.losses[0].object, Some(id));
    assert_eq!(
        report.losses[0].kind,
        SlideLossKind::Placeholder(Placeholder {
            kind: PlaceholderKind::Title,
            index: Some(0)
        })
    );
    let stored = edited.model().box_design(report.objects[&id])?.unwrap();
    assert_eq!(stored.placeholder, None);
    assert!(!stored.inherit_frame);
    Ok(())
}

#[test]
fn addresses_and_effect_order_never_attach_to_something_else() -> Result<(), ModelError> {
    let (mut source, page, title) = deck([200, 0, 0], "One", FRAME, 30)?;
    let mut poster = boxed(FRAME, "");
    poster.shape = Shape::Rectangle;
    let clip = source.insert_slide_media(
        page,
        poster,
        SlideMedia::new(MediaKind::Video, MediaSource::Relative("1.mp4".into())),
    )?;
    let mut path = SlideAnimation::new(title, AnimationEffect::Path("M 0 0 L 0.5 0.25".into()));
    path.start = AnimationStart::AfterPrevious;
    source.set_slide_animations(
        page,
        vec![SlideAnimation::new(clip, AnimationEffect::FadeIn), path],
    )?;
    let (mut host, first, own) = deck([0, 0, 200], "Two", FRAME, 12)?;
    host.set_slide_size(SlideSize {
        width_emu: 200_000,
        height_emu: 50_000,
    })?;
    host.set_slide_animations(
        first,
        vec![SlideAnimation::new(own, AnimationEffect::FadeIn)],
    )?;
    let document = Document::new(host)?;
    let start = document.snapshot()?;
    let (mut whole, mut single) = (None, None);
    let edited = document.edit(start.version(), |tx| {
        whole = Some(tx.paste_slides(&source, &[page], 1, &how(SlideThemeMode::KeepSource))?);
        let selection = source.select_objects(page, &[title])?;
        single = Some(tx.paste_slide_objects(
            &source,
            &selection,
            first,
            &how(SlideThemeMode::KeepSource),
        )?);
        Ok(())
    })?;
    let (whole, single) = (whole.unwrap(), single.unwrap());
    let model = edited.model();
    assert_eq!(model.slide_media(whole.objects[&clip])?, None);
    assert!(
        whole.losses.iter().any(|loss| loss.object == Some(clip)
            && loss.kind == SlideLossKind::MediaLink("1.mp4".into()))
    );
    let effects = model.slide_animations(whole.slides[0])?;
    assert_eq!(effects[1].start, AnimationStart::AfterPrevious);
    assert_eq!(
        effects[1].effect,
        AnimationEffect::Path("M 0 0 L 0.25 0.5".into())
    );
    let effects = model.slide_animations(first)?;
    assert_eq!(effects.len(), 2);
    assert_eq!(effects[1].target, single.objects[&title]);
    assert_eq!(effects[1].start, AnimationStart::Click);
    assert!(
        single
            .losses
            .iter()
            .any(|loss| loss.kind == SlideLossKind::AnimationSequence)
    );
    Ok(())
}

#[test]
fn members_taken_out_of_a_turned_group_keep_their_place() -> Result<(), ModelError> {
    let (mut source, page, _) = deck([200, 0, 0], "One", FRAME, 30)?;
    let shape = |left| Drawing {
        left_emu: left,
        shape: Shape::Rectangle,
        ..boxed(FRAME, "")
    };
    let a = source.insert(Object::Drawing(shape(0)))?;
    let b = source.insert(Object::Drawing(shape(50_000)))?;
    let document = Document::new(source)?;
    let start = document.snapshot()?;
    let turned = document.edit(start.version(), |tx| {
        let pair = tx.model().select_objects(page, &[a, b])?;
        let group = tx.group_objects(&pair)?;
        tx.set_drawing_style(
            group,
            eoc_model::DrawingStyle {
                angle: 90 * 60_000,
                ..Default::default()
            },
        )
    })?;
    let expected = turned.model().slide_geometry(b)?.bounds;
    let (host, first, _) = deck([0, 0, 200], "Two", FRAME, 12)?;
    let target = Document::new(host)?;
    let start = target.snapshot()?;
    let mut report = None;
    let edited = target.edit(start.version(), |tx| {
        let picked = turned.model().select_objects(page, &[b])?;
        report = Some(tx.paste_slide_objects(
            turned.model(),
            &picked,
            first,
            &how(SlideThemeMode::UseDestination),
        )?);
        Ok(())
    })?;
    let copy = report.unwrap().objects[&b];
    assert_eq!(edited.model().slide_geometry(copy)?.bounds, expected);
    Ok(())
}

#[test]
fn unsupported_review_data_is_listed() -> Result<(), ModelError> {
    let (mut source, page, _) = deck([200, 0, 0], "One", FRAME, 30)?;
    let comment = eoc_model::Comment {
        target: eoc_model::CommentTarget::Slide {
            slide: page,
            x_emu: 1,
            y_emu: 2,
        },
        author: "EOC".into(),
        created_unix_ms: 0,
        text: "1".into(),
    };
    let key = source.record_comment(
        comment.clone(),
        eoc_model::CommentThread {
            resolved: true,
            replies: Vec::new(),
        },
    )?;
    for (review, count, kind) in [
        (SlideReviewSupport::None, 0, SlideLossKind::Comment(key)),
        (
            SlideReviewSupport::Comments,
            1,
            SlideLossKind::CommentReplies(key),
        ),
    ] {
        let (mut host, _, _) = deck([0, 0, 200], "Two", FRAME, 12)?;
        host.set_slide_notes(host.slides()[0], "2".into())?;
        let document = Document::new(host)?;
        let start = document.snapshot()?;
        let mut report = None;
        let edited = document.edit(start.version(), |tx| {
            let how = SlideTransfer {
                review,
                ..Default::default()
            };
            report = Some(tx.paste_slides(&source, &[page], 0, &how)?);
            Ok(())
        })?;
        assert_eq!(edited.model().comments().count(), count);
        assert_eq!(report.unwrap().losses[0].kind, kind);
    }
    Ok(())
}
