use eoc_model::{
    AnimationEffect, CustomShow, Document, Drawing, FormatLoss, Impact, Shape, ShowSetup,
    SlideTransition, Snapshot, Transaction,
};

use super::*;
use crate::{Conformance, OdfVersion, Parts, odf, opc};

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const VERSIONS: [OdfVersion; 4] = [
    OdfVersion::V1_2,
    OdfVersion::V1_3,
    OdfVersion::V1_4,
    OdfVersion::V1_4Extended,
];
const RELATIVE: [ShowAction; 6] = [
    ShowAction::Next,
    ShowAction::Previous,
    ShowAction::First,
    ShowAction::Last,
    ShowAction::LastViewed,
    ShowAction::End,
];

fn custom(returns: bool) -> ShowAction {
    ShowAction::Custom {
        name: "A & B".into(),
        returns,
    }
}

type Edited<T> = std::result::Result<T, eoc_model::ModelError>;

fn shapes(tx: &mut Transaction<'_>, page: SlideId, count: i64) -> Edited<Vec<ObjectId>> {
    (0..count)
        .map(|i| {
            tx.insert_on_slide(
                page,
                Drawing {
                    left_emu: i * 200_000,
                    top_emu: 100_000,
                    width_emu: 100_000,
                    height_emu: 100_000,
                    shape: if i % 2 == 0 {
                        Shape::Rectangle
                    } else {
                        Shape::TextBox(format!("{i}"))
                    },
                },
            )
        })
        .collect()
}

fn draft(format: FileFormat, count: i64) -> Result<(Package, Document, Snapshot)> {
    let (package, doc) = Package::create(format)?;
    let first = doc.snapshot()?;
    let page = first.model().slides()[0];
    let state = doc.edit(first.version(), |tx| {
        let two = tx.insert_slide(1)?;
        tx.insert_slide(2)?;
        shapes(tx, page, count)?;
        tx.set_custom_shows(vec![CustomShow {
            name: "A & B".into(),
            slides: vec![two, page, two],
        }])
    })?;
    Ok((package, doc, state))
}

fn actions(model: &Model) -> Result<Vec<Option<ShowAction>>> {
    let mut found = Vec::new();
    for &id in model.order() {
        found.push(model.show_action(id)?.cloned());
    }
    Ok(found)
}

fn kinds(found: &[ShowConflict]) -> Vec<ShowConflictKind> {
    found.iter().map(|c| c.kind).collect()
}

fn slideshow(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut parts = Parts::read(bytes)?;
    let types = parts.text(opc::TYPES)?.replace(
        ".presentationml.presentation.main+xml",
        ".presentationml.slideshow.main+xml",
    );
    parts.set(opc::TYPES, types)?;
    parts.encode()
}

#[test]
fn pptx_and_ppsx_keep_show_options_and_every_action_through_repeated_saves() -> Result<()> {
    for class in CLASSES {
        let (package, doc, state) = draft(FileFormat::Pptx(class), 8)?;
        let mut wanted: Vec<_> = RELATIVE.into_iter().map(Some).collect();
        wanted.extend([Some(custom(true)), Some(custom(false))]);
        let setup = ShowSetup {
            kind: ShowKind::Kiosk { restart_ms: 7000 },
            pages: ShowPages::Custom("A & B".into()),
            timings: false,
            narration: false,
            ..Default::default()
        };
        let state = doc.edit(state.version(), |tx| {
            for (&id, action) in state.model().order().iter().zip(&wanted) {
                tx.set_show_action(id, action.clone())?;
            }
            tx.set_show_setup(setup.clone())
        })?;
        let bytes = package.encode(&state)?;
        let (_, reopened) = Package::open(&bytes)?;
        let loaded = reopened.snapshot()?;
        assert_eq!(actions(loaded.model())?, wanted);
        assert_eq!(loaded.model().show_setup(), &setup);
        assert_eq!(loaded.model().diagnostics().count(), 0);

        let (show, frozen) = Package::open(&slideshow(&bytes)?)?;
        assert_eq!(show.input(), Input::Slideshow(class));
        assert_eq!(actions(frozen.snapshot()?.model())?, wanted);
        assert_eq!(frozen.snapshot()?.model().show_setup(), &setup);
        let (copy, doc) = show.edit_slideshow()?;
        let state = doc.snapshot()?;
        let order = state.model().order().to_vec();
        let last = state.model().slides()[2];
        let next = ShowSetup {
            kind: ShowKind::Window { scrollbar: true },
            pages: ShowPages::Range {
                first: 2,
                last: Some(3),
            },
            repeat: true,
            ..Default::default()
        };
        let edited = doc.edit(state.version(), |tx| {
            tx.set_slide_link(order[0], Some(last))?;
            tx.set_show_action(order[1], None)?;
            tx.set_show_action(order[6], Some(ShowAction::End))?;
            tx.set_show_action(order[7], Some(ShowAction::Next))?;
            tx.set_custom_shows(Vec::new())?;
            tx.set_show_setup(next.clone())
        })?;
        let (package, doc) = Package::open(&copy.encode(&edited)?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        assert_eq!(model.show_setup(), &next);
        assert_eq!(model.slide_link(model.order()[0])?, Some(model.slides()[2]));
        assert_eq!(model.show_action(model.order()[1])?, None);
        assert_eq!(model.show_action(model.order()[6])?, Some(&ShowAction::End));
        let back = doc.edit(state.version(), |tx| {
            tx.set_show_action(model.order()[0], Some(ShowAction::First))
        })?;
        let (_, doc) = Package::open(&package.encode(&back)?)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[0];
        assert_eq!(state.model().show_action(id)?, Some(&ShowAction::First));
    }
    Ok(())
}

#[test]
fn a_morph_in_an_open_document_presentation_is_a_conflict_of_its_slide() -> Result<()> {
    let (_, _, state) = draft(FileFormat::Odp(Default::default()), 2)?;
    let page = state.model().slides()[1];
    let morph = SlideTransition {
        effect: eoc_model::TransitionEffect::Morph(eoc_model::MorphMode::Word),
        ..Default::default()
    };
    // No edit of the file, which refuses it.
    let pictured = state.project(|tx| tx.set_slide_transition(page, morph))?;
    let found = listed(pictured.model(), true, false, false)?;
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].slide, found[0].kind),
        (Some(page), ShowConflictKind::Morph)
    );
    Ok(())
}

#[test]
fn unmodelled_show_properties_and_text_links_survive_or_block_the_save() -> Result<()> {
    let class = Conformance::Transitional;
    let (p, a) = (class.presentation(), class.drawing());
    let (package, doc, state) = draft(FileFormat::Pptx(class), 2)?;
    let state = doc.edit(state.version(), |tx| {
        tx.set_show_setup(ShowSetup {
            repeat: true,
            ..Default::default()
        })
    })?;
    let mut parts = Parts::read(&package.encode(&state)?)?;
    let path = "ppt/presProps1.xml";
    let pen = format!(r#"<p:penClr><a:srgbClr xmlns:a="{a}" val="123456"/></p:penClr>"#);
    let props = format!(
        r#"<p:presentationPr xmlns:p="{p}"><p:showPr loop="1">{pen}</p:showPr></p:presentationPr>"#
    );
    parts.set(path, props)?;
    let slide = "ppt/slides/slide1.xml";
    let run = r#"<a:rPr><a:hlinkClick xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" r:id="" action="ppaction://customshow?id=0&amp;return=true"/></a:rPr>"#;
    let text = parts.text(slide)?;
    let at = text.find("<a:t>1").ok_or(Error::InvalidXml)?;
    let old = text[..at].rfind("<a:r>").ok_or(Error::InvalidXml)? + 5;
    let text = format!("{}{run}{}", &text[..old], &text[at..]);
    parts.set(slide, text)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    assert!(state.model().show_setup().repeat && !state.model().show_setup().narration);
    let edited = doc.edit(state.version(), |tx| {
        tx.set_show_setup(ShowSetup {
            kind: ShowKind::Window { scrollbar: false },
            ..Default::default()
        })
    })?;
    let saved = Parts::read(&package.encode(&edited)?)?;
    let xml = saved.text(path)?;
    assert!(xml.contains(&pen) && xml.contains(r#"showScrollbar="0""#));
    assert!(xml.find("sldAll") < xml.find("penClr"));
    let removed = doc.edit(edited.version(), |tx| tx.set_custom_shows(Vec::new()))?;
    assert_eq!(package.encode(&removed).err(), Some(Error::Unrepresentable));
    let pause = ShowSetup {
        repeat: true,
        pause_ms: 5,
        ..Default::default()
    };
    let paused = doc.edit(removed.version(), |tx| tx.set_show_setup(pause.clone()));
    assert_eq!(paused.err(), Some(FormatLoss::ShowPause.into()));
    assert_eq!(doc.snapshot()?.version(), removed.version());
    let (other, doc, state) = draft(FileFormat::Odp(Default::default()), 2)?;
    let paused = doc.edit(state.version(), |tx| tx.set_show_setup(pause))?;
    let found = other.show_conflicts(&paused, FileFormat::Pptx(class))?;
    assert_eq!(kinds(&found), [ShowConflictKind::Pause]);

    let xml = parts
        .text(path)?
        .replace(&pen, &format!(r#"<p:sldRg st="2" end="9"/>{pen}"#));
    parts.set(path, xml)?;
    let (_, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    assert_eq!(state.model().show_setup().pages, ShowPages::All);
    assert!(state.model().diagnostics().any(|d| {
        d.kind == DiagnosticKind::InvalidAction
            && matches!(&d.location, Location::Source { part, .. } if &**part == path)
    }));
    Ok(())
}

#[test]
fn every_odp_version_keeps_its_own_show_options_and_click_listeners() -> Result<()> {
    for version in VERSIONS {
        let (package, doc, state) = draft(FileFormat::Odp(version), 6)?;
        let setup = ShowSetup {
            kind: ShowKind::Window { scrollbar: false },
            pages: ShowPages::Range {
                first: 2,
                last: None,
            },
            repeat: true,
            pause_ms: 1250,
            timings: false,
            ..Default::default()
        };
        let state = doc.edit(state.version(), |tx| {
            for (&id, action) in state.model().order().iter().zip(RELATIVE) {
                tx.set_show_action(id, Some(action))?;
            }
            tx.set_show_setup(setup.clone())
        })?;
        let bytes = package.encode(&state)?;
        let xml = Parts::read(&bytes)?.text(odf::CONTENT)?.to_owned();
        assert!(xml.contains(r#"endless="true""#) && xml.contains(r#""PT1.250S""#));
        assert_eq!(xml.matches("event-listener ").count(), 6);
        let (package, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        let model = state.model();
        assert_eq!(actions(model)?, RELATIVE.map(Some));
        assert_eq!(model.show_setup(), &setup);
        assert_eq!(model.diagnostics().count(), 0);
        let (order, pages) = (model.order().to_vec(), model.slides().to_vec());
        let edited = doc.edit(state.version(), |tx| {
            tx.set_slide_link(order[0], Some(pages[2]))?;
            tx.set_slide_link(order[1], Some(pages[1]))?;
            tx.set_show_action(order[2], None)?;
            tx.set_show_setup(ShowSetup {
                pages: ShowPages::Custom("A & B".into()),
                ..Default::default()
            })
        })?;
        let (package, doc) = Package::open(&package.encode(&edited)?)?;
        let state = doc.snapshot()?;
        let model = state.model();
        let order = model.order().to_vec();
        assert_eq!(model.slide_link(order[0])?, Some(model.slides()[2]));
        assert_eq!(model.slide_link(order[1])?, Some(model.slides()[1]));
        assert_eq!(model.show_action(order[2])?, None);
        assert_eq!(model.show_setup().pages, ShowPages::Custom("A & B".into()));
        assert!(model.show_setup().timings && !model.show_setup().repeat);
        let linked = doc.edit(state.version(), |tx| {
            tx.set_slide_link(order[3], Some(model.slides()[0]))?;
            tx.set_show_action(order[0], Some(ShowAction::End))
        })?;
        let (package, doc) = Package::open(&package.encode(&linked)?)?;
        let state = doc.snapshot()?;
        let order = state.model().order().to_vec();
        assert_eq!(state.model().show_action(order[0])?, Some(&ShowAction::End));
        let unlinked = doc.edit(state.version(), |tx| {
            tx.set_slide_link(order[2], Some(state.model().slides()[0]))
        })?;
        let (package, doc) = Package::open(&package.encode(&unlinked)?)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[2];
        let swapped = doc.edit(state.version(), |tx| {
            tx.set_show_action(id, Some(ShowAction::Next))
        })?;
        let (_, doc) = Package::open(&package.encode(&swapped)?)?;
        let state = doc.snapshot()?;
        let id = state.model().order()[2];
        assert_eq!(state.model().show_action(id)?, Some(&ShowAction::Next));
    }
    Ok(())
}

#[test]
fn a_start_page_follows_its_number_when_pages_are_inserted_before_it() -> Result<()> {
    let format = FileFormat::Odp(OdfVersion::V1_4);
    let (package, doc, state) = draft(format, 0)?;
    let state = doc.edit(state.version(), |tx| {
        tx.set_show_setup(ShowSetup {
            pages: ShowPages::Range {
                first: 2,
                last: None,
            },
            ..Default::default()
        })
    })?;
    let (package, doc) = Package::open(&package.encode(&state)?)?;
    let state = doc.snapshot()?;
    let grown = doc.edit(state.version(), |tx| tx.insert_slide(0).map(drop))?;
    let (_, doc) = Package::open(&package.encode(&grown)?)?;
    assert_eq!(
        doc.snapshot()?.model().show_setup().pages,
        ShowPages::Range {
            first: 2,
            last: None
        }
    );
    Ok(())
}

#[test]
fn conversion_conflicts_name_each_page_and_object_and_clear_once_fixed() -> Result<()> {
    use ShowConflictKind::*;
    let odp = FileFormat::Odp(OdfVersion::V1_4);
    for class in CLASSES {
        let pptx = FileFormat::Pptx(class);
        let (package, doc, state) = draft(pptx, 2)?;
        let ids = state.model().order().to_vec();
        let pages = state.model().slides().to_vec();
        let level = SlideAnimation {
            build: AnimationBuild::ListLevel(0),
            ..SlideAnimation::new(ids[1], AnimationEffect::Appear)
        };
        let clean = doc.edit(state.version(), |tx| {
            tx.set_show_action(ids[0], Some(ShowAction::LastViewed))?;
            tx.set_show_setup(ShowSetup {
                repeat: true,
                timings: false,
                pages: ShowPages::Range {
                    first: 2,
                    last: Some(3),
                },
                ..Default::default()
            })
        })?;
        assert_eq!(package.show_conflicts(&clean, odp)?, []);
        let mixed = doc.edit(clean.version(), |tx| {
            tx.set_show_action(ids[1], Some(custom(true)))?;
            tx.set_slide_animations(pages[0], vec![level])?;
            tx.set_slide_transition(
                pages[2],
                SlideTransition {
                    advance_click: Some(false),
                    ..Default::default()
                },
            )?;
            tx.set_show_setup(ShowSetup {
                kind: ShowKind::Kiosk { restart_ms: 1 },
                pages: ShowPages::Range {
                    first: 1,
                    last: Some(2),
                },
                animations: false,
                narration: false,
                ..Default::default()
            })
        })?;
        let found = package.show_conflicts(&mixed, odp)?;
        assert_eq!(
            kinds(&found),
            [
                Kiosk,
                PageRange,
                AnimationsOff,
                NarrationOff,
                Animation(0),
                MixedAdvanceClick,
                CustomShowAction
            ]
        );
        assert_eq!(
            (found[4].slide, found[4].object),
            (Some(pages[0]), Some(ids[1]))
        );
        assert_eq!(found[5].slide, Some(pages[2]));
        assert_eq!(
            (found[6].slide, found[6].object),
            (Some(pages[0]), Some(ids[1]))
        );
        let plan = package.plan_conversion(&mixed, odp)?;
        assert_eq!(shown(&plan), found);
        let (_, doc) = Package::open(&plan.encode_confirmed()?)?;
        let saved = doc.snapshot()?;
        let setup = ShowSetup {
            repeat: true,
            ..Default::default()
        };
        assert!(saved.model().show_setup().equivalent(&setup, 3));
        assert_eq!(
            actions(saved.model())?,
            [Some(ShowAction::LastViewed), None]
        );
        let bytes = package.plan_conversion(&clean, odp)?.encode_confirmed()?;
        let (package, doc) = Package::open(&bytes)?;
        let state = doc.snapshot()?;
        let model = state.model();
        assert!(model.show_setup().equivalent(clean.model().show_setup(), 3));
        assert_eq!(actions(model)?, [Some(ShowAction::LastViewed), None]);
        let back = package.plan_conversion(&state, pptx)?.encode_confirmed()?;
        let (_, doc) = Package::open(&back)?;
        let state = doc.snapshot()?;
        assert_eq!(state.model().show_setup(), clean.model().show_setup());
        assert_eq!(
            actions(state.model())?,
            [Some(ShowAction::LastViewed), None]
        );
    }
    Ok(())
}

#[test]
fn an_unknown_effect_is_left_out_of_a_conversion_and_reports_its_source_range() -> Result<()> {
    let class = Conformance::Transitional;
    let mut parts = opc::blank(DocumentApp::Show, class)?;
    let path = "ppt/slides/slide1.xml";
    let xml = parts.text(path)?.replace(
        "</p:sld>",
        r#"<p:transition><p:newsflash/></p:transition></p:sld>"#,
    );
    parts.set(path, xml)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let target = FileFormat::Odp(OdfVersion::V1_4);
    let found = package.show_conflicts(&state, target)?;
    assert_eq!(found.len(), 2);
    let page = Some(state.model().slides()[0]);
    assert!(found.iter().all(|c| c.slide == page));
    let Some(Location::Source { part, bytes, .. }) = &found[1].source else {
        panic!()
    };
    assert!(parts.text(part)?[bytes.clone()].starts_with("<p:transition"));
    let plan = package.plan_conversion(&state, target)?;
    assert_eq!(shown(&plan), found[..1]);
    assert_eq!(plan.encode().err(), Some(Error::ConfirmationRequired));
    let (_, doc) = Package::open(&plan.encode_confirmed()?)?;
    let saved = doc.snapshot()?;
    let page = saved.model().slides()[0];
    let transition = saved.model().slide_transition(page)?;
    assert_eq!(transition.effect, TransitionEffect::None);
    let own = package.show_conflicts(&state, FileFormat::Pptx(class))?;
    assert_eq!(own, []);
    Ok(())
}

#[test]
fn a_fill_that_is_not_drawn_is_listed_and_does_not_block_conversion() -> Result<()> {
    let class = Conformance::Transitional;
    let a = class.drawing();
    let mut parts = opc::blank(DocumentApp::Show, class)?;
    let path = "ppt/slides/slide1.xml";
    let fill = r#"<a:gradFill><a:gsLst><a:gs pos="0"><a:srgbClr val="FF0000"/></a:gs><a:gs pos="100000"><a:srgbClr val="0000FF"/></a:gs></a:gsLst><a:path path="circle"/></a:gradFill>"#;
    let shape = format!(
        r#"<p:sp xmlns:a="{a}"><p:nvSpPr><p:cNvPr id="2" name="2"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="635000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>{fill}</p:spPr><p:txBody><a:bodyPr/><a:p><a:r><a:t>EOC</a:t></a:r></a:p></p:txBody></p:sp></p:spTree>"#
    );
    let xml = parts.text(path)?.replace("</p:spTree>", &shape);
    parts.set(path, xml)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let issues: Vec<_> = state.model().diagnostics().cloned().collect();
    let [issue] = issues.as_slice() else {
        panic!("{issues:?}")
    };
    assert_eq!(issue.impact, Impact::PaintIncomplete);
    let Location::Source { bytes, .. } = &issue.location else {
        panic!()
    };
    assert_eq!(&parts.text(path)?[bytes.clone()], fill);
    let target = FileFormat::Odp(OdfVersion::V1_4);
    assert_eq!(package.show_conflicts(&state, target)?, []);
    let model = state.model();
    for format in [FileFormat::Pptx(class), target] {
        let range = package.plan_slide_range(&state, model.slides(), format, Default::default())?;
        assert_eq!(range.dependencies(), []);
        let id = model.order()[0];
        assert!(range.omitted().contains(&crate::SlideOmission::Paint(id)));
        let saved = Package::open(&range.encode()?)?.1.snapshot()?;
        let content = saved.model().effective_box(saved.model().order()[0])?;
        assert_eq!((content.text(), &content.style.fill), ("EOC", &None));
    }
    let plan = package.plan_conversion(&state, target)?;
    assert!(plan.differences().contains(&ConversionDifference {
        subject: ConversionSubject::Diagnostic(issue.location.clone()),
        effect: ConversionEffect::Discard,
    }));
    let saved = Package::open(&plan.encode_confirmed()?)?.1.snapshot()?;
    let model = saved.model();
    let content = model.effective_box(model.order()[0])?;
    assert_eq!((content.text(), content.style.fill.clone()), ("EOC", None));
    Ok(())
}

#[test]
fn gradients_patterns_and_outlines_reach_opendocument_plain_and_listed() -> Result<()> {
    use crate::{SlideOmission, SlidePasteTarget, SlideRangeOptions};
    use eoc_model::{
        ColorStop, DrawingStyle, Fill, Form, FormPath, FormStep,
        FormatProperty::{MixedFill, Outline},
        SlideLossKind, SlidePaint, SlideThemeMode,
    };
    let pptx = FileFormat::Pptx(Conformance::Transitional);
    let odp = FileFormat::Odp(OdfVersion::V1_4);
    let (package, doc, state) = draft(pptx, 2)?;
    let ids = state.model().order().to_vec();
    let page = state.model().slide_of(ids[0])?.unwrap();
    let stop = |offset, rgba| ColorStop { offset, rgba };
    let gradient = Fill::Linear {
        angle: 0,
        stops: vec![stop(0, [200, 0, 0, 255]), stop(100_000, [0, 0, 100, 255])],
    };
    let pattern = Fill::Pattern {
        rows: [0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55, 0xAA, 0x55],
        foreground: [200, 0, 0, 255],
        background: [0, 0, 100, 255],
        unit_emu: 9_525,
    };
    let mut form = Form::default();
    let [l, t, r, b] = ["l", "t", "r", "b"].map(|name| form.operand(name).unwrap());
    form.paths = vec![FormPath {
        steps: vec![
            FormStep::Move([l, t]),
            FormStep::Line([r, t]),
            FormStep::Line([r, b]),
            FormStep::Close,
        ],
        ..Default::default()
    }];
    let state = doc.edit(state.version(), |tx| {
        for (&id, fill) in ids.iter().zip([&gradient, &pattern]) {
            let style = DrawingStyle {
                fill: Some(fill.clone()),
                form: (id == ids[1]).then(|| form.clone().into()),
                ..Default::default()
            };
            tx.set_drawing_style(id, style)?;
        }
        let mut design = state.model().page_design(page)?.clone();
        design.layer.background = Some(SlidePaint::Fill(gradient.clone()));
        tx.set_page_design(page, design)
    })?;
    let plain = Some(Fill::Solid([100, 0, 50, 255]));
    let check = |model: &Model, page: SlideId, objects: &[ObjectId]| -> Result<()> {
        assert_eq!(objects.len(), 2);
        for &id in objects {
            let style = model.drawing_style(id)?.unwrap();
            assert_eq!((&style.fill, &style.form), (&plain, &None));
        }
        assert_eq!(model.slide_background(page)?, plain);
        Ok(())
    };
    let first = |bytes: &[u8]| -> Result<Snapshot> { Ok(Package::open(bytes)?.1.snapshot()?) };

    let plan = package.plan_conversion(&state, odp)?;
    for (object, property) in [
        (None, MixedFill),
        (Some(ids[0]), MixedFill),
        (Some(ids[1]), MixedFill),
        (Some(ids[1]), Outline),
    ] {
        let wanted = ConversionDifference {
            subject: ConversionSubject::TextProperty { object, property },
            effect: ConversionEffect::Flatten,
        };
        assert!(
            plan.differences().contains(&wanted),
            "{object:?} {property:?}"
        );
    }
    let saved = first(&plan.encode_confirmed()?)?;
    let model = saved.model();
    let at = state
        .model()
        .slides()
        .iter()
        .position(|&p| p == page)
        .unwrap();
    let copy = model.slides()[at];
    check(model, copy, &model.page_objects()?[&copy])?;

    let range = package.plan_slide_range(&state, &[page], odp, SlideRangeOptions::default())?;
    assert!(range.omitted().contains(&SlideOmission::TextProperty {
        object: Some(ids[0]),
        property: MixedFill,
    }));
    let saved = first(&range.encode()?)?;
    let model = saved.model();
    check(model, model.slides()[0], model.order())?;

    let (host, target) = Package::create(odp)?;
    let now = target.snapshot()?;
    let (pasted, report) = host.paste_slides(
        &target,
        now.version(),
        Some(&package),
        &state,
        &SlidePasteTarget::Slides {
            slides: vec![page],
            at: 0,
        },
        SlideThemeMode::KeepSource,
    )?;
    assert!(
        report
            .losses
            .iter()
            .any(|loss| loss.kind == SlideLossKind::TextProperty(MixedFill))
    );
    let saved = first(&host.encode(&pasted)?)?;
    let model = saved.model();
    let copy = model.slides()[0];
    check(model, copy, &model.page_objects()?[&copy])?;

    // The same deck stays as it is in its own format.
    let saved = first(&package.encode(&state)?)?;
    let fills: Vec<_> = saved.model().order()[..2]
        .iter()
        .map(|&id| Ok(saved.model().drawing_style(id)?.unwrap().fill.clone()))
        .collect::<Result<_>>()?;
    assert_eq!(fills, [Some(gradient), Some(pattern)]);
    Ok(())
}

#[test]
fn a_page_range_reports_custom_show_links_and_drops_show_options() -> Result<()> {
    use crate::{SlideDependencyKind, SlideRangeOptions};
    let format = FileFormat::Pptx(Conformance::Transitional);
    let (package, doc, state) = draft(format, 2)?;
    let ids = state.model().order().to_vec();
    let pages = state.model().slides().to_vec();
    let state = doc.edit(state.version(), |tx| {
        tx.set_show_action(ids[0], Some(custom(true)))?;
        tx.set_show_action(ids[1], Some(ShowAction::Next))?;
        tx.set_show_setup(ShowSetup {
            kind: ShowKind::Kiosk { restart_ms: 9 },
            pages: ShowPages::Custom("A & B".into()),
            ..Default::default()
        })
    })?;
    let options = SlideRangeOptions::default();
    let range = package.plan_slide_range(&state, &pages[..1], format, options)?;
    let kinds: Vec<_> = range.dependencies().iter().map(|d| d.kind).collect();
    assert_eq!(kinds, [SlideDependencyKind::CustomShow]);
    let bytes = package
        .plan_slide_range(&state, &pages[1..], format, options)?
        .encode()?;
    let (_, doc) = Package::open(&bytes)?;
    let state = doc.snapshot()?;
    assert_eq!(state.model().show_setup(), &ShowSetup::default());
    assert!(state.model().custom_shows().is_empty());
    Ok(())
}

#[test]
fn each_animation_and_media_limit_is_listed_and_left_out_of_a_conversion() -> Result<()> {
    use eoc_model::{MediaBookmark, MediaKind, SlideMedia};
    let pptx = FileFormat::Pptx(Conformance::Transitional);
    let odp = FileFormat::Odp(OdfVersion::V1_4);
    let drawing = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 100_000,
        height_emu: 100_000,
        shape: Shape::Rectangle,
    };
    for (name, allowed) in [("part one", true), ("a;b", false), ("a(b)", false)] {
        let (package, doc, state) = draft(pptx, 1)?;
        let page = state.model().slides()[0];
        let target = state.model().order()[0];
        let state = doc.edit(state.version(), |tx| {
            let mut media =
                SlideMedia::new(MediaKind::Video, MediaSource::Relative("1.mp4".into()));
            media.bookmarks.push(MediaBookmark {
                name: name.into(),
                position_ms: 10,
            });
            let media = tx.insert_slide_media(page, drawing.clone(), media)?;
            let item = SlideAnimation {
                start: AnimationStart::Bookmark {
                    media,
                    name: name.into(),
                },
                ..SlideAnimation::new(target, AnimationEffect::Appear)
            };
            tx.set_slide_animations(page, vec![item])
        })?;
        assert_eq!(package.show_conflicts(&state, pptx)?, []);
        let found = package.show_conflicts(&state, odp)?;
        let plan = package.plan_conversion(&state, odp)?;
        assert_eq!(shown(&plan), found);
        let (_, doc) = Package::open(&plan.encode_confirmed()?)?;
        let saved = doc.snapshot()?;
        let page = saved.model().slides()[0];
        let count = saved.model().slide_animations(page)?.len();
        if allowed {
            assert_eq!((found.len(), count), (0, 1));
        } else {
            assert_eq!(kinds(&found), [ShowConflictKind::Animation(0)]);
            assert_eq!(count, 0);
        }
    }

    let (package, doc, state) = draft(pptx, 1)?;
    let page = state.model().slides()[0];
    let target = state.model().order()[0];
    let state = doc.edit(state.version(), |tx| {
        let item = SlideAnimation {
            repeat: Some(1. / 3.),
            ..SlideAnimation::new(target, AnimationEffect::FadeIn)
        };
        tx.set_slide_animations(page, vec![item])
    })?;
    let found = package.show_conflicts(&state, pptx)?;
    assert_eq!(kinds(&found), [ShowConflictKind::Animation(0)]);
    assert_eq!(package.encode(&state).err(), Some(Error::Unrepresentable));

    let (package, doc, state) = draft(pptx, 0)?;
    let page = state.model().slides()[0];
    let state = doc.edit(state.version(), |tx| {
        let media = SlideMedia::new(MediaKind::Video, MediaSource::Relative("1.mp4".into()));
        tx.insert_slide_media(page, drawing, media).map(drop)
    })?;
    assert_eq!(package.show_conflicts(&state, odp)?, []);
    let mut parts = Parts::read(&package.encode(&state)?)?;
    let rels = "ppt/slides/_rels/slide1.xml.rels";
    let xml = parts
        .text(rels)?
        .replace("\"1.mp4\"", "\"https://example.invalid/1.mp4\"");
    parts.set(rels, xml)?;
    let (package, doc) = Package::open(&parts.encode()?)?;
    let state = doc.snapshot()?;
    let object = state.model().order()[0];
    let media = state
        .model()
        .slide_media(object)?
        .ok_or(Error::InvalidPackage)?;
    assert!(matches!(media.source, MediaSource::Online(_)));
    assert_eq!(package.show_conflicts(&state, pptx)?, []);
    let found = package.show_conflicts(&state, odp)?;
    assert_eq!(kinds(&found), [ShowConflictKind::MediaSource]);
    assert_eq!(found[0].object, Some(object));
    let plan = package.plan_conversion(&state, odp)?;
    assert_eq!(shown(&plan), found);
    plan.encode_confirmed()?;
    Ok(())
}

/// The conflicts that a conversion names.
fn shown(plan: &crate::Conversion<'_>) -> Vec<ShowConflict> {
    let all = plan.differences().iter();
    all.filter_map(|change| match &change.subject {
        crate::ConversionSubject::Show(conflict) => Some(conflict.clone()),
        _ => None,
    })
    .collect()
}

#[test]
fn show_options_are_read_with_the_last_batch_and_not_for_the_first_slide() -> Result<()> {
    let (package, doc, state) = draft(FileFormat::Pptx(Conformance::Transitional), 1)?;
    let setup = ShowSetup {
        repeat: true,
        pages: ShowPages::Custom("A & B".into()),
        ..Default::default()
    };
    let state = doc.edit(state.version(), |tx| tx.set_show_setup(setup.clone()))?;
    let bytes = package.encode(&state)?;
    let (mut package, doc) = Package::open_first_bytes(&bytes, 1)?;
    let read = |package: &Package| {
        let mut parts = package.parts();
        parts.any(|part| part.name == "ppt/presProps1.xml" && part.loaded)
    };
    assert!(!read(&package));
    assert_eq!(doc.snapshot()?.model().show_setup(), &ShowSetup::default());
    while let Some(batch) = package.prepare_load(1)? {
        package.publish_load(&doc, batch)?;
    }
    assert!(read(&package));
    assert_eq!(doc.snapshot()?.model().show_setup(), &setup);
    Ok(())
}

#[test]
fn opendocument_keeps_place_and_color_of_a_shadow_and_the_rest_is_named() -> Result<()> {
    let pptx = FileFormat::Pptx(Conformance::Transitional);
    let odp = FileFormat::Odp(OdfVersion::V1_4);
    let (package, doc) = Package::create(pptx)?;
    let first = doc.snapshot()?;
    let page = first.model().slides()[0];
    let soft = Shadow {
        offset_emu: [25_400, 12_700],
        blur_emu: 50_800,
        rgba: [1, 2, 3, 102],
        turns: false,
        ..Shadow::default()
    };
    let sharp = Shadow {
        offset_emu: soft.offset_emu,
        rgba: soft.rgba,
        ..Shadow::default()
    };
    let state = doc.edit(first.version(), |tx| {
        for (id, shadow) in shapes(tx, page, 4)?.into_iter().zip([soft, sharp]) {
            let style = eoc_model::DrawingStyle {
                fill: Some(eoc_model::Fill::Solid([9, 9, 9, 255])),
                shadow: Some(shadow),
                ..Default::default()
            };
            tx.set_drawing_style(id, style)?;
        }
        Ok(())
    })?;
    let plan = package.plan_conversion(&state, odp)?;
    let found = shown(&plan);
    assert_eq!(kinds(&found), [ShowConflictKind::Shadow]);
    assert_eq!(found[0].object, Some(state.model().order()[0]));
    let (_, copy) = Package::open(&plan.encode_confirmed()?)?;
    let copy = copy.snapshot()?;
    let model = copy.model();
    for &id in &model.order()[..2] {
        let shadow = model.drawing_style(id)?.and_then(|style| style.shadow);
        let shadow = shadow.ok_or(Error::InvalidPackage)?;
        assert_eq!((shadow.blur_emu, shadow.rgba), (0, sharp.rgba));
        for axis in 0..2 {
            let moved = shadow.offset_emu[axis].abs_diff(sharp.offset_emu[axis]);
            assert!(moved < 360, "{shadow:?}");
        }
    }
    Ok(())
}

#[test]
fn opendocument_names_glow_and_other_effects_and_keeps_the_rest_of_the_shape() -> Result<()> {
    let pptx = FileFormat::Pptx(Conformance::Transitional);
    let (package, doc) = Package::create(pptx)?;
    let first = doc.snapshot()?;
    let page = first.model().slides()[0];
    let fill = Some(eoc_model::Fill::Solid([9, 9, 9, 255]));
    let state = doc.edit(first.version(), |tx| {
        let id = shapes(tx, page, 1)?[0];
        let style = eoc_model::DrawingStyle {
            fill: fill.clone(),
            effects: eoc_model::Effects {
                soft_edge_emu: 12_700,
                ..Default::default()
            },
            ..Default::default()
        };
        tx.set_drawing_style(id, style)
    })?;
    let plan = package.plan_conversion(&state, FileFormat::Odp(OdfVersion::V1_4))?;
    let found = shown(&plan);
    assert_eq!(kinds(&found), [ShowConflictKind::Effects]);
    assert_eq!(found[0].object, Some(state.model().order()[0]));
    let (_, copy) = Package::open(&plan.encode_confirmed()?)?;
    let copy = copy.snapshot()?;
    let style = copy.model().drawing_style(copy.model().order()[0])?;
    assert_eq!(style.and_then(|style| style.fill.clone()), fill);
    Ok(())
}
