use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::sync::Arc;

use eoc::model::{
    AnimationEffect, AnimationStart, CellAddress, CellRange, CellValue, Chart, ChartKind, Comment,
    CommentReply, CommentTarget, Countdown, Crop, DiagnosticKind, DocumentId, Drawing,
    DrawingStyle, Fill, MediaKind, MediaSource, Model, ModelError, Object, ObjectId, Picture,
    Series, Shape, SlideAnimation, SlideGuide, SlideId, SlideLossKind, SlideMedia, SlidePaste,
    SlideRect, SlideSettings, SlideThemeMode, Snapshot, Stroke, Table, ThemeColor, TimerEnding,
    TimerSound, TimerSpot,
};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError,
    FileFormat::{self, Odp, Pptx},
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    Session, SlidePasteTarget,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use SlideThemeMode::{KeepSource, UseDestination};

#[path = "slide_transfer/features.rs"]
mod features;

const FORMATS: [FileFormat; 6] = [
    Pptx(Strict),
    Pptx(Transitional),
    Odp(V1_2),
    Odp(V1_3),
    Odp(V1_4),
    Odp(V1_4Extended),
];
const NOTE: &str = "746184001";
const REMARK: &str = "746184002";
const TEXT: [&str; 3] = ["746184003", "746184004", "746184005"];

type Test = Result<(), FileError>;

fn drawing(left: i64, shape: Shape) -> Drawing {
    Drawing {
        left_emu: left,
        top_emu: 720_000,
        width_emu: 1_440_000,
        height_emu: 720_000,
        shape,
    }
}

// One pixel. The first palette entry distinguishes the instances.
fn picture(color: u8) -> Picture {
    let mut bytes = b"GIF89a\x01\0\x01\0\x80\0\0".to_vec();
    bytes.extend([color, 2, 3, 255, 255, 255]);
    bytes.extend(b",\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;");
    Picture {
        data: eoc::render::picture_data(bytes.into()).unwrap(),
        crop: Crop::default(),
        alt_text: "1".into(),
    }
}

fn threads(format: FileFormat) -> bool {
    matches!(format, Pptx(_) | Odp(V1_4Extended))
}

fn comments(format: FileFormat) -> bool {
    !matches!(format, Odp(V1_2 | V1_3))
}

struct Sample {
    id: DocumentId,
    snapshot: Snapshot,
    slides: [SlideId; 3],
}

// Object order on the first page: two shapes, a line, a group with two members, a picture, media.
fn sample(session: &mut Session<'_>, format: FileFormat) -> Result<Sample, FileError> {
    let id = session.create(format)?;
    let document = session.document(id)?;
    let start = document.snapshot()?;
    let first = start.model().slides()[0];
    let edited = document.edit(start.version(), |tx| {
        let second = tx.insert_slide(1)?;
        let third = tx.insert_slide(2)?;
        let a = tx.insert_on_slide(first, drawing(0, Shape::TextBox(TEXT[0].into())))?;
        let b = tx.insert_on_slide(first, drawing(3_600_000, Shape::Ellipse))?;
        let line = tx.insert_on_slide(first, drawing(0, Shape::Connector { start: a, end: b }))?;
        for shape in [b, line] {
            tx.set_drawing_style(
                shape,
                DrawingStyle {
                    fill: (shape == b).then_some(Fill::Solid([10, 20, 30, 255])),
                    stroke: Some(Stroke {
                        width_emu: 12_700,
                        rgba: [1, 2, 3, 255],
                    }),
                    ..Default::default()
                },
            )?;
        }
        let c = tx.insert_on_slide(first, drawing(100_000, Shape::Rectangle))?;
        let d = tx.insert_on_slide(first, drawing(2_100_000, Shape::Rectangle))?;
        let pair = tx.model().select_objects(first, &[c, d])?;
        tx.group_objects(&pair)?;
        let mut second_picture = drawing(5_400_000, Shape::Picture(picture(9)));
        second_picture.top_emu = 2_000_000;
        tx.insert_on_slide(first, second_picture)?;
        let mut poster = drawing(5_400_000, Shape::Picture(picture(8)));
        poster.top_emu = 3_600_000;
        let clip = MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: Arc::from([1, 2, 3, 4].as_slice()),
        };
        tx.insert_slide_media(first, poster, SlideMedia::new(MediaKind::Video, clip))?;
        let target = tx.insert_on_slide(second, drawing(0, Shape::TextBox(TEXT[1].into())))?;
        tx.insert_on_slide(third, drawing(0, Shape::TextBox(TEXT[2].into())))?;
        tx.set_slide_link(b, Some(second))?;
        tx.set_slide_link(target, Some(third))?;
        let mut follow = SlideAnimation::new(a, AnimationEffect::FadeIn);
        follow.start = AnimationStart::WithPrevious;
        let mut trigger = SlideAnimation::new(b, AnimationEffect::Appear);
        trigger.start = AnimationStart::Object(a);
        trigger.duration_ms = 0;
        tx.set_slide_animations(
            first,
            vec![
                SlideAnimation::new(b, AnimationEffect::FadeIn),
                follow,
                trigger,
            ],
        )?;
        tx.set_slide_notes(first, NOTE.into())?;
        tx.set_slide_settings(
            first,
            SlideSettings {
                timer: Some(Countdown {
                    id: 1,
                    seconds: 90,
                    spot: TimerSpot::Top,
                    at: None,
                    ahead: false,
                    ending: TimerEnding::None,
                    sound: TimerSound::None,
                }),
                ..Default::default()
            },
        )?;
        if comments(format) {
            let root = tx.insert_comment(Comment {
                target: CommentTarget::Slide {
                    slide: first,
                    x_emu: 12_700,
                    y_emu: 25_400,
                },
                author: "EOC".into(),
                created_unix_ms: 1_714_000_000_000,
                text: REMARK.into(),
            })?;
            if threads(format) {
                let reply = CommentReply {
                    author: "EOC".into(),
                    created_unix_ms: 1_714_000_060_000,
                    text: NOTE.into(),
                    parent: None,
                };
                tx.reply_to_comment(root, reply)?;
            }
        }
        Ok(())
    })?;
    let bytes = session.encode(&edited, eoc::SaveTarget::NewFile)?;
    let id = session.open_bytes(&bytes)?;
    let snapshot = session.document(id)?.snapshot()?;
    let slides = snapshot.model().slides().try_into().unwrap();
    Ok(Sample {
        id,
        snapshot,
        slides,
    })
}

fn paste(slides: &[SlideId], at: usize) -> SlidePasteTarget {
    SlidePasteTarget::Slides {
        slides: slides.to_vec(),
        at,
    }
}

fn reopen(session: &mut Session<'_>, snapshot: &Snapshot) -> Result<Snapshot, FileError> {
    let bytes = session.encode(snapshot, eoc::SaveTarget::NewFile)?;
    let id = session.open_bytes(&bytes)?;
    Ok(session.document(id)?.snapshot()?)
}

fn layers(model: &Model, page: SlideId) -> Vec<ObjectId> {
    model
        .slide_layers(page)
        .unwrap()
        .into_iter()
        .map(|layer| layer.id)
        .collect()
}

fn text(model: &Model, id: ObjectId) -> Option<&str> {
    match model.object(id).unwrap() {
        Object::Drawing(Drawing {
            shape: Shape::TextBox(value),
            ..
        }) => Some(value),
        _ => None,
    }
}

// Every reference must lead to the object at the same position of the copied page.
fn check_page(
    old: &Model,
    from: SlideId,
    new: &Model,
    to: SlideId,
    links: &BTreeMap<SlideId, SlideId>,
) {
    let (a, b) = (layers(old, from), layers(new, to));
    assert_eq!(a.len(), b.len());
    let map: BTreeMap<_, _> = a.iter().copied().zip(b.iter().copied()).collect();
    for (&x, &y) in &map {
        assert_ne!(x, y);
        assert_eq!(text(old, x), text(new, y));
        assert_eq!(
            new.slide_link(y).unwrap(),
            old.slide_link(x)
                .unwrap()
                .and_then(|slide| links.get(&slide).copied())
        );
        match (old.object(x).unwrap(), new.object(y).unwrap()) {
            (Object::Drawing(p), Object::Drawing(q)) => match (&p.shape, &q.shape) {
                (Shape::Connector { start, end }, Shape::Connector { start: s, end: e }) => {
                    assert_eq!((map[start], map[end]), (*s, *e));
                }
                (Shape::Group(p), Shape::Group(q)) => {
                    assert_eq!(p.iter().map(|id| map[id]).collect::<Vec<_>>(), *q);
                }
                (Shape::Picture(p), Shape::Picture(q)) => assert_eq!(p, q),
                (p, q) => assert_eq!(std::mem::discriminant(p), std::mem::discriminant(q)),
            },
            (p, q) => assert_eq!(std::mem::discriminant(p), std::mem::discriminant(q)),
        }
        assert_eq!(
            old.slide_media(x).unwrap().map(|m| m.kind),
            new.slide_media(y).unwrap().map(|m| m.kind)
        );
        let (p, q) = (old.drawing_style(x).unwrap(), new.drawing_style(y).unwrap());
        assert_eq!(
            p.and_then(|s| s.fill.as_ref()),
            q.and_then(|s| s.fill.as_ref())
        );
    }
    let effects: Vec<_> = old
        .slide_animations(from)
        .unwrap()
        .iter()
        .map(|effect| effect.rebound(&map).unwrap())
        .collect();
    let saved = new.slide_animations(to).unwrap();
    assert_eq!(effects.len(), saved.len());
    for (p, q) in effects.iter().zip(saved) {
        assert_eq!(
            (p.target, &p.start, &p.effect),
            (q.target, &q.start, &q.effect)
        );
    }
    assert_eq!(old.slide_notes(from).unwrap(), new.slide_notes(to).unwrap());
}

fn remarks(model: &Model, page: SlideId) -> Vec<&str> {
    model
        .comments()
        .filter(|(_, c)| matches!(c.target, CommentTarget::Slide { slide, .. } if slide == page))
        .map(|(_, c)| c.text.as_str())
        .collect()
}

// Both files use the same timer number, so the copy needs another one.
fn check_timers(model: &Model) {
    let [own, copy] = [0, 1].map(|index| {
        let settings = model.slide_settings(model.slides()[index]).unwrap();
        settings.timer.unwrap()
    });
    assert_eq!((own.seconds, copy.seconds), (90, 90));
    assert_ne!(own.id, copy.id);
}

fn replies(model: &Model, page: SlideId) -> Vec<&str> {
    model
        .comments()
        .filter(|(_, c)| matches!(c.target, CommentTarget::Slide { slide, .. } if slide == page))
        .flat_map(|(id, _)| &model.comment_thread(id).unwrap().replies)
        .map(|reply| reply.text.as_str())
        .collect()
}

fn transfer(source: FileFormat, target: FileFormat, theme: SlideThemeMode) -> Test {
    let mut session = Session::default();
    let donor = sample(&mut session, source)?;
    let host = sample(&mut session, target)?;
    let document = session.document(host.id)?;
    let before = host.snapshot.version();
    let (pasted, report) = session.paste_slides(
        before,
        &donor.snapshot,
        &paste(&donor.slides[..2], 1),
        theme,
    )?;
    let model = pasted.model();
    assert_eq!(report.slides.len(), 2);
    assert_eq!(model.slides().len(), 5);
    assert_eq!(&model.slides()[1..3], report.slides);
    let links = donor
        .slides
        .iter()
        .copied()
        .zip(report.slides.iter().copied())
        .collect();
    for (&from, &to) in donor.slides[..2].iter().zip(&report.slides) {
        check_page(donor.snapshot.model(), from, model, to, &links);
    }
    // The link to the page that was left out is reported and removed.
    assert!(
        report
            .losses
            .iter()
            .any(|loss| loss.kind == SlideLossKind::SlideLink(donor.slides[2]))
    );
    check_timers(model);
    let kept = comments(source) && comments(target);
    assert_eq!(remarks(model, report.slides[0]).len(), usize::from(kept));
    let answers: &[&str] = if threads(source) && threads(target) {
        &[NOTE]
    } else {
        &[]
    };
    assert_eq!(replies(model, report.slides[0]), answers);
    let dropped = report
        .losses
        .iter()
        .any(|loss| matches!(loss.kind, SlideLossKind::CommentReplies(_)));
    assert_eq!(dropped, threads(source) && target == Odp(V1_4));
    if comments(source) && !comments(target) {
        assert!(
            report
                .losses
                .iter()
                .any(|loss| matches!(loss.kind, SlideLossKind::Comment(_)))
        );
    }
    let undone = document.undo(pasted.version())?;
    assert!(undone.model().slides() == host.slides);
    assert_eq!(undone.model().order(), host.snapshot.model().order());
    assert!(!document.can_undo(undone.version())?);
    let again = document.redo(undone.version())?;
    let saved = reopen(&mut session, &again)?;
    let model = saved.model();
    assert_eq!(model.slides().len(), 5);
    let links = donor
        .slides
        .iter()
        .copied()
        .zip(model.slides()[1..3].iter().copied())
        .collect();
    for (&from, &to) in donor.slides[..2].iter().zip(&model.slides()[1..3]) {
        check_page(donor.snapshot.model(), from, model, to, &links);
    }
    let links = host
        .slides
        .iter()
        .copied()
        .zip([0, 3, 4].map(|index| model.slides()[index]))
        .collect();
    for (&from, to) in host.slides.iter().zip([0, 3, 4]) {
        check_page(
            host.snapshot.model(),
            from,
            model,
            model.slides()[to],
            &links,
        );
    }
    assert_eq!(remarks(model, model.slides()[1]).len(), usize::from(kept));
    assert_eq!(replies(model, model.slides()[1]), answers);
    check_timers(model);
    Ok(())
}

#[test]
fn slides_keep_every_reference_in_each_format_with_the_source_theme() -> Test {
    for format in FORMATS {
        transfer(format, format, KeepSource)?;
    }
    Ok(())
}

#[test]
fn slides_keep_every_reference_in_each_format_with_the_destination_theme() -> Test {
    for format in FORMATS {
        transfer(format, format, UseDestination)?;
    }
    Ok(())
}

#[test]
fn slides_move_between_profiles_and_formats() -> Test {
    for theme in [KeepSource, UseDestination] {
        transfer(Pptx(Strict), Pptx(Transitional), theme)?;
        transfer(Pptx(Transitional), Pptx(Strict), theme)?;
        transfer(Pptx(Transitional), Odp(V1_2), theme)?;
        transfer(Pptx(Strict), Odp(V1_4Extended), theme)?;
        transfer(Pptx(Transitional), Odp(V1_4), theme)?;
        transfer(Odp(V1_3), Pptx(Strict), theme)?;
        transfer(Odp(V1_4), Pptx(Transitional), theme)?;
        transfer(Odp(V1_4Extended), Odp(V1_2), theme)?;
    }
    Ok(())
}

fn rewrite(bytes: &[u8], change: impl Fn(&str, String) -> String) -> Vec<u8> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        if name.ends_with(".xml") || name.ends_with(".rels") {
            data = change(&name, String::from_utf8(data).unwrap()).into_bytes();
        }
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(&data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn part(bytes: &[u8], name: &str) -> String {
    let mut text = String::new();
    ZipArchive::new(Cursor::new(bytes))
        .unwrap()
        .by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    text
}

fn names(bytes: &[u8]) -> Vec<String> {
    ZipArchive::new(Cursor::new(bytes))
        .unwrap()
        .file_names()
        .map(|name| name.unwrap().into_owned())
        .collect()
}

// One page with a themed fill, an outside link, a master logo and a different accent.
fn branded(session: &mut Session<'_>, format: FileFormat) -> Result<Sample, FileError> {
    let class = match format {
        Pptx(class) => class,
        _ => unreachable!(),
    };
    let (a, r) = match class {
        Strict => (
            "http://purl.oclc.org/ooxml/drawingml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Transitional => (
            "http://schemas.openxmlformats.org/drawingml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    };
    let base = sample(session, format)?;
    let bytes = session.encode(&base.snapshot, eoc::SaveTarget::NewFile)?;
    let shape = |id: u32, fill: &str| {
        format!(
            r#"<p:sp xmlns:a="{a}" xmlns:r="{r}"><p:nvSpPr><p:cNvPr id="{id}" name="{id}"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="360000" cy="360000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom>{fill}</p:spPr></p:sp></p:spTree>"#
        )
    };
    let gradient = r#"<a:gradFill><a:gsLst><a:gs pos="0"><a:schemeClr val="accent1"/></a:gs><a:gs pos="100000"><a:srgbClr val="FFFFFF"/></a:gs></a:gsLst></a:gradFill>"#;
    let bytes = rewrite(&bytes, |name, text| {
        match name {
        "ppt/slides/slide1.xml" => text.replace("</p:spTree>", &shape(900, gradient)).replacen(
            "<a:t>",
            &format!(r#"<a:rPr><a:hlinkClick xmlns:r="{r}" r:id="rIdOut"/></a:rPr><a:t>"#),
            1,
        ),
        "ppt/slides/_rels/slide1.xml.rels" => text.replace(
            "</Relationships>",
            &format!(r#"<Relationship Id="rIdOut" Type="{r}/hyperlink" Target="https://example.invalid/1" TargetMode="External"/></Relationships>"#),
        ),
        "ppt/slideMasters/slideMaster1.xml" => text.replace(
            "</p:spTree>",
            &shape(901, r#"<a:solidFill><a:srgbClr val="123456"/></a:solidFill>"#),
        ),
        "ppt/theme/theme1.xml" => text.replace("00756B", "AB12CD"),
        _ => text,
    }
    });
    let id = session.open_bytes(&bytes)?;
    let snapshot = session.document(id)?.snapshot()?;
    let slides = snapshot.model().slides().try_into().unwrap();
    Ok(Sample {
        id,
        snapshot,
        slides,
    })
}

#[test]
fn a_page_with_its_own_theme_keeps_markup_or_adopts_the_destination() -> Test {
    for class in [Strict, Transitional] {
        let format = Pptx(class);
        for theme in [KeepSource, UseDestination] {
            let mut session = Session::default();
            let donor = branded(&mut session, format)?;
            let host = sample(&mut session, format)?;
            let own = host
                .snapshot
                .model()
                .slide_color(host.slides[0], ThemeColor::Accent1)?;
            let brand = donor
                .snapshot
                .model()
                .slide_color(donor.slides[0], ThemeColor::Accent1)?;
            assert_eq!(brand, [0xAB, 0x12, 0xCD]);
            assert_ne!(own, brand);
            let target = paste(&donor.slides[..1], 3);
            let (first, report) =
                session.paste_slides(host.snapshot.version(), &donor.snapshot, &target, theme)?;
            assert!(!report.losses.iter().any(|loss| matches!(
                loss.kind,
                SlideLossKind::Markup { .. } | SlideLossKind::MasterGraphics
            )));
            let (second, _) =
                session.paste_slides(first.version(), &donor.snapshot, &target, theme)?;
            let expected = if theme == KeepSource { brand } else { own };
            for &page in &second.model().slides()[3..] {
                assert_eq!(
                    second.model().slide_color(page, ThemeColor::Accent1)?,
                    expected
                );
            }
            let bytes = session.encode(&second, eoc::SaveTarget::NewFile)?;
            let slides: Vec<_> = names(&bytes)
                .into_iter()
                .filter(|name| name.starts_with("ppt/slides/slide"))
                .collect();
            assert_eq!(slides.len(), 5);
            let gradients = slides
                .iter()
                .filter(|name| part(&bytes, name).contains("gradFill"))
                .count();
            assert_eq!(gradients, 2);
            let links = slides
                .iter()
                .map(|name| name.replace("slides/", "slides/_rels/") + ".rels")
                .filter(|name| part(&bytes, name).contains("https://example.invalid/1"))
                .count();
            assert_eq!(links, 2);
            let masters: Vec<_> = names(&bytes)
                .into_iter()
                .filter(|name| name.starts_with("ppt/slideMasters/slideMaster"))
                .collect();
            let logos = masters
                .iter()
                .filter(|name| part(&bytes, name).contains("123456"))
                .count();
            assert_eq!(masters.len(), if theme == KeepSource { 2 } else { 1 });
            assert_eq!(logos, usize::from(theme == KeepSource));
            let id = session.open_bytes(&bytes)?;
            let saved = session.document(id)?.snapshot()?;
            for (index, &page) in saved.model().slides().iter().enumerate() {
                assert_eq!(
                    saved.model().slide_color(page, ThemeColor::Accent1)?,
                    if index < 3 { own } else { expected }
                );
            }
            // A deleted copy leaves none of its parts behind.
            let removed = session.document(host.id)?.edit(second.version(), |tx| {
                for (id, comment) in second.model().comments() {
                    if matches!(comment.target, CommentTarget::Slide { slide, .. }
                        if second.model().slides()[3..].contains(&slide))
                    {
                        tx.remove_comment(id)?;
                    }
                }
                for &page in &second.model().slides()[3..] {
                    tx.remove_slide(page)?;
                }
                Ok(())
            })?;
            let bytes = session.encode(&removed, eoc::SaveTarget::NewFile)?;
            assert_eq!(
                names(&bytes)
                    .iter()
                    .filter(|name| name.starts_with("ppt/slides/slide"))
                    .count(),
                3
            );
        }
    }
    Ok(())
}

#[test]
fn markup_outside_the_model_is_reported_when_it_cannot_travel() -> Test {
    let mut session = Session::default();
    let donor = branded(&mut session, Pptx(Transitional))?;
    for format in [Pptx(Strict), Odp(V1_4)] {
        let host = sample(&mut session, format)?;
        let (_, report) = session.preview_slide_paste(
            host.snapshot.version(),
            &donor.snapshot,
            &paste(&donor.slides[..1], 0),
            KeepSource,
        )?;
        let has = |test: &dyn Fn(&SlideLossKind) -> bool| {
            report.losses.iter().any(|loss| test(&loss.kind))
        };
        assert!(has(
            &|kind| matches!(kind, SlideLossKind::Markup { name, .. } if name == "gradFill")
        ));
        assert!(has(&|kind| matches!(kind, SlideLossKind::MasterGraphics)));
        assert!(has(&|kind| matches!(
            kind,
            SlideLossKind::Diagnostic(DiagnosticKind::ExternalReference, _)
        )));
        let current = session.document(host.id)?.snapshot()?;
        assert_eq!(current.version(), host.snapshot.version());
    }
    Ok(())
}

fn objects(
    session: &Session<'_>,
    donor: &Sample,
    host: &Sample,
    ids: &[ObjectId],
    theme: SlideThemeMode,
) -> Result<(Snapshot, SlidePaste), FileError> {
    let selection = donor
        .snapshot
        .model()
        .select_objects(donor.slides[0], ids)?;
    session.paste_slides(
        session.document(host.id)?.snapshot()?.version(),
        &donor.snapshot,
        &SlidePasteTarget::Objects {
            selection,
            slide: host.slides[1],
        },
        theme,
    )
}

#[test]
fn selected_objects_release_references_to_objects_that_stay_behind() -> Test {
    for format in FORMATS {
        for theme in [KeepSource, UseDestination] {
            let mut session = Session::default();
            let donor = sample(&mut session, format)?;
            let host = sample(&mut session, format)?;
            let ids = layers(donor.snapshot.model(), donor.slides[0]);
            let [a, b, line, group, ..] = ids[..] else {
                unreachable!()
            };
            let points = donor.snapshot.model().connector_points(line)?;
            let (pasted, report) = objects(&session, &donor, &host, &[b, line, group], theme)?;
            let model = pasted.model();
            let copies = &layers(model, host.slides[1])[1..];
            assert_eq!(copies.len(), 5);
            assert_eq!(copies[0], report.objects[&b]);
            let Object::Drawing(free) = model.object(report.objects[&line])? else {
                unreachable!()
            };
            assert!(matches!(free.shape, Shape::Path(_)));
            assert_eq!(free.left_emu, points[0][0].min(points[1][0]).round() as i64);
            assert_eq!(
                free.width_emu,
                (points[0][0] - points[1][0]).abs().round() as u64
            );
            let kinds: Vec<_> = report.losses.iter().map(|loss| &loss.kind).collect();
            assert!(kinds.contains(&&SlideLossKind::ConnectorStart(a)));
            assert!(kinds.contains(&&SlideLossKind::ConnectorEnd(b)));
            assert!(kinds.contains(&&SlideLossKind::AnimationTrigger(a)));
            assert!(kinds.contains(&&SlideLossKind::SlideLink(donor.slides[1])));
            let effects = model.slide_animations(host.slides[1])?;
            assert_eq!(effects.len(), 1);
            assert_eq!(effects[0].target, report.objects[&b]);
            assert_eq!(model.slide_link(report.objects[&b])?, None);
            let saved = reopen(&mut session, &pasted)?;
            let page = saved.model().slides()[1];
            assert_eq!(layers(saved.model(), page).len(), 6);
            assert_eq!(saved.model().slide_animations(page)?.len(), 1);
        }
    }
    Ok(())
}

#[test]
fn replacing_one_picture_or_clip_leaves_every_other_instance_alone() -> Test {
    for format in FORMATS {
        let mut session = Session::default();
        let donor = sample(&mut session, format)?;
        let host = sample(&mut session, format)?;
        let ids = layers(donor.snapshot.model(), donor.slides[0]);
        let chosen = &ids[ids.len() - 2..];
        let (_, first) = objects(&session, &donor, &host, chosen, KeepSource)?;
        let (twice, second) = objects(&session, &donor, &host, chosen, UseDestination)?;
        let (image, clip) = (chosen[0], chosen[1]);
        let edited = session.document(host.id)?.edit(twice.version(), |tx| {
            let id = first.objects[&image];
            let Object::Drawing(mut value) = tx.model().object(id)?.clone() else {
                return Err(ModelError::InvalidLocation);
            };
            value.shape = Shape::Picture(picture(77));
            tx.replace(id, Object::Drawing(value))?;
            let id = first.objects[&clip];
            let mut media = tx.model().slide_media(id)?.unwrap().clone();
            media.source = MediaSource::Embedded {
                mime: "video/mp4".into(),
                bytes: Arc::from([9, 9].as_slice()),
            };
            tx.set_slide_media(id, Some(media))
        })?;
        let position = |id| {
            layers(edited.model(), host.slides[1])
                .iter()
                .position(|item| *item == id)
                .unwrap()
        };
        let places = [&first, &second].map(|report| {
            chosen
                .iter()
                .map(|id| position(report.objects[id]))
                .collect::<Vec<_>>()
        });
        let saved = reopen(&mut session, &edited)?;
        let model = saved.model();
        let page = layers(model, model.slides()[1]);
        let image = |index: usize| match model.object(page[index]).unwrap() {
            Object::Drawing(Drawing {
                shape: Shape::Picture(value),
                ..
            }) => value.data.bytes().to_vec(),
            _ => unreachable!(),
        };
        assert_eq!(image(places[0][0]), picture(77).data.bytes());
        assert_eq!(image(places[1][0]), picture(9).data.bytes());
        for (place, expected) in [
            (places[0][1], &[9, 9][..]),
            (places[1][1], &[1, 2, 3, 4][..]),
        ] {
            let document = saved.version().document;
            assert_eq!(document, saved.version().document);
            let media = session.slide_media(&saved, page[place])?.unwrap();
            assert!(
                matches!(media.source, MediaSource::Embedded { bytes, .. } if *bytes == *expected)
            );
        }
        let source = session.document(donor.id)?.snapshot()?;
        assert_eq!(source.version(), donor.snapshot.version());
    }
    Ok(())
}

#[test]
fn charts_bring_their_data_and_shared_guides_stay_behind() -> Test {
    for format in FORMATS {
        let mut session = Session::default();
        let id = session.create(format)?;
        let document = session.document(id)?;
        let start = document.snapshot()?;
        let page = start.model().slides()[0];
        let edited = document.edit(start.version(), |tx| {
            let mut table = Table::new(3, 2).map_err(|_| ModelError::InvalidLocation)?;
            for (row, column, value) in [
                (0, 1, CellValue::Text("1".into())),
                (1, 0, CellValue::Text("A".into())),
                (2, 0, CellValue::Text("B".into())),
                (1, 1, CellValue::Number(1.5)),
                (2, 1, CellValue::Number(2.5)),
            ] {
                table
                    .set_value(row, column, value)
                    .map_err(|_| ModelError::InvalidLocation)?;
            }
            let data = tx.insert(Object::Table(table))?;
            let range = CellRange {
                table: data,
                first_row: 1,
                first_column: 1,
                row_count: 2,
                column_count: 1,
            };
            let rect = SlideRect {
                left_emu: 0,
                top_emu: 0,
                width_emu: 3_600_000,
                height_emu: 2_400_000,
            };
            let mut series = Series::new("1".into(), ChartKind::Column, range);
            series.categories = Some(CellRange {
                first_column: 0,
                ..range
            });
            series.name_cell = Some(CellAddress {
                table: data,
                row: 0,
                column: 1,
            });
            tx.insert_slide_structure(
                page,
                rect,
                Object::Chart(Chart::new("1".into(), vec![series])),
            )?;
            tx.set_slide_guides(page, vec![SlideGuide::Vertical(914_400)])
        })?;
        let bytes = session.encode(&edited, eoc::SaveTarget::NewFile)?;
        let donor = session.open_bytes(&bytes)?;
        let source = session.document(donor)?.snapshot()?;
        let other = match format {
            Pptx(_) => Odp(V1_3),
            _ => Pptx(Transitional),
        };
        for (target, theme) in [
            (format, KeepSource),
            (format, UseDestination),
            (other, KeepSource),
            (other, UseDestination),
        ] {
            let host = sample(&mut session, target)?;
            let (pasted, report) = session.paste_slides(
                host.snapshot.version(),
                &source,
                &paste(source.model().slides(), 0),
                theme,
            )?;
            let saved = reopen(&mut session, &pasted)?;
            let model = saved.model();
            let page = model.slides()[0];
            let chart = layers(model, page)
                .into_iter()
                .find_map(|id| match model.object(id).unwrap() {
                    Object::Chart(chart) => Some(chart.clone()),
                    _ => None,
                })
                .unwrap();
            let Object::Table(table) = model.object(chart.series[0].values.unwrap().table)? else {
                unreachable!()
            };
            assert_eq!(table.value(2, 1), CellValue::Number(2.5));
            assert!(
                report
                    .losses
                    .iter()
                    .any(|loss| loss.kind == SlideLossKind::Guides)
            );
            assert!(model.slide_guides(page)?.is_empty());
        }
    }
    Ok(())
}

#[test]
fn new_pages_show_the_guides_of_their_master_and_of_the_destination() -> Test {
    let [first, second, third] = [914_400, 1_828_800, 2_743_200].map(SlideGuide::Vertical);
    for class in [Strict, Transitional] {
        for theme in [KeepSource, UseDestination] {
            let mut session = Session::default();
            let base = sample(&mut session, Pptx(class))?;
            let edited = session
                .document(base.id)?
                .edit(base.snapshot.version(), |tx| {
                    for page in base.slides {
                        tx.set_slide_guides(page, vec![second])?;
                    }
                    Ok(())
                })?;
            let bytes = session.encode(&edited, eoc::SaveTarget::NewFile)?;
            let bytes = rewrite(&bytes, |name, text| {
                if name == "ppt/slideMasters/slideMaster1.xml" {
                    text.replace("</p:sldMaster>", r#"<p:extLst><p:ext uri="{27BBF7A9-308A-43DC-89C8-2F10F3537804}"><p15:sldGuideLst xmlns:p15="http://schemas.microsoft.com/office/powerpoint/2012/main"><p15:guide id="1" pos="576"/></p15:sldGuideLst></p:ext></p:extLst></p:sldMaster>"#)
                } else {
                    text
                }
            });
            let id = session.open_bytes(&bytes)?;
            let source = session.document(id)?.snapshot()?;
            let page = source.model().slides()[0];
            assert_eq!(source.model().slide_guides(page)?, [first, second]);
            let host = sample(&mut session, Pptx(class))?;
            let current = session
                .document(host.id)?
                .edit(host.snapshot.version(), |tx| {
                    for page in host.slides {
                        tx.set_slide_guides(page, vec![third])?;
                    }
                    Ok(())
                })?;
            let (pasted, report) =
                session.paste_slides(current.version(), &source, &paste(&[page], 0), theme)?;
            assert!(
                report
                    .losses
                    .iter()
                    .any(|loss| loss.kind == SlideLossKind::Guides)
            );
            let saved = reopen(&mut session, &pasted)?;
            let model = saved.model();
            let expected: &[_] = if theme == KeepSource {
                &[first, third]
            } else {
                &[third]
            };
            assert_eq!(model.slide_guides(model.slides()[0])?, expected);
            assert_eq!(model.slide_guides(model.slides()[1])?, [third]);
        }
    }
    Ok(())
}

#[test]
fn a_failed_paste_changes_nothing() -> Test {
    let mut session = Session::default();
    let donor = sample(&mut session, Pptx(Transitional))?;
    let host = sample(&mut session, Odp(V1_4))?;
    let bytes = session.encode(&donor.snapshot, eoc::SaveTarget::NewFile)?;
    let opaque = r#"<p:sp><p:nvSpPr><p:cNvPr id="950" name="950"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr/></p:sp></p:spTree>"#;
    let bytes = rewrite(&bytes, |name, text| {
        if name == "ppt/slides/slide1.xml" {
            text.replace("</p:spTree>", opaque)
        } else {
            text
        }
    });
    let id = session.open_bytes(&bytes)?;
    let source = session.document(id)?.snapshot()?;
    let version = host.snapshot.version();
    let result = session.paste_slides(
        version,
        &source,
        &paste(&source.model().slides()[..1], 0),
        UseDestination,
    );
    assert!(matches!(
        result,
        Err(FileError::Model(ModelError::Restricted {
            reason: DiagnosticKind::UnsupportedObject,
            ..
        }))
    ));
    for (target, expected) in [
        (
            paste(&donor.slides[..1], 9),
            ModelError::InvalidPosition { index: 9, len: 3 },
        ),
        (paste(&[], 0), ModelError::InvalidLocation),
        (
            paste(&host.slides[..1], 0),
            ModelError::MissingSlide(host.slides[0]),
        ),
    ] {
        assert_eq!(
            session
                .paste_slides(version, &donor.snapshot, &target, KeepSource)
                .err(),
            Some(FileError::Model(expected))
        );
    }
    let current = session.document(host.id)?.snapshot()?;
    assert_eq!(current.version(), version);
    assert!(!session.document(host.id)?.can_undo(version)?);
    // The same opaque page can travel inside one file format.
    let native = sample(&mut session, Pptx(Transitional))?;
    let (pasted, _) = session.paste_slides(
        native.snapshot.version(),
        &source,
        &paste(&source.model().slides()[..1], 0),
        KeepSource,
    )?;
    let bytes = session.encode(&pasted, eoc::SaveTarget::NewFile)?;
    assert!(
        names(&bytes)
            .iter()
            .filter(|name| name.starts_with("ppt/slides/slide"))
            .any(|name| part(&bytes, name).contains(r#"name="950""#))
    );
    Ok(())
}

#[test]
fn splitting_a_group_moves_its_link_and_reports_the_rest() -> Test {
    for format in FORMATS {
        let mut session = Session::default();
        let host = sample(&mut session, format)?;
        let document = session.document(host.id)?;
        let page = host.slides[0];
        let ids = layers(host.snapshot.model(), page);
        let [a, _, line, group, c, d, ..] = ids[..] else {
            unreachable!()
        };
        let mut report = None;
        let prepared = document.edit(host.snapshot.version(), |tx| {
            tx.set_slide_link(group, Some(host.slides[2]))?;
            let Object::Drawing(mut value) = tx.model().object(line)?.clone() else {
                return Err(ModelError::InvalidLocation);
            };
            value.shape = Shape::Connector { start: a, end: c };
            tx.replace(line, Object::Drawing(value))?;
            let mut effects = tx.model().slide_animations(page)?.to_vec();
            effects.push(SlideAnimation::new(group, AnimationEffect::FadeOut));
            effects.push(SlideAnimation::new(c, AnimationEffect::FadeOut));
            tx.set_slide_animations(page, effects)
        })?;
        let count = prepared.model().slide_animations(page)?.len();
        let split = document.edit(prepared.version(), |tx| {
            let selected = tx.model().select_objects(page, &[group])?;
            report = Some(tx.split_groups(&selected)?);
            Ok(())
        })?;
        let report = report.unwrap();
        assert_eq!(report.objects, [c, d]);
        assert_eq!(report.losses.len(), 1);
        assert_eq!(report.losses[0].kind, SlideLossKind::AnimationTarget(group));
        let model = split.model();
        assert_eq!(model.slide_link(c)?, Some(host.slides[2]));
        assert_eq!(model.slide_link(d)?, Some(host.slides[2]));
        assert_eq!(model.slide_animations(page)?.len(), count - 1);
        assert!(matches!(model.object(line)?, Object::Drawing(Drawing {
            shape: Shape::Connector { start, end }, ..
        }) if (*start, *end) == (a, c)));
        let joined = document.edit(split.version(), |tx| {
            let selected = tx.model().select_objects(page, &[c, d])?;
            tx.group_objects(&selected).map(drop)
        })?;
        let saved = reopen(&mut session, &joined)?;
        let model = saved.model();
        let page = model.slides()[0];
        let ids = layers(model, page);
        assert_eq!(model.slide_link(ids[4])?, Some(model.slides()[2]));
        assert!(matches!(model.object(ids[2])?, Object::Drawing(Drawing {
            shape: Shape::Connector { start, end }, ..
        }) if (*start, *end) == (ids[0], ids[4])));
        // Files store main steps before interactive sequences.
        let effects = model.slide_animations(page)?;
        let main = effects.iter().rfind(|effect| effect.start.main()).unwrap();
        assert_eq!(
            (main.target, &main.effect),
            (ids[4], &AnimationEffect::FadeOut)
        );
        assert_eq!(effects.len(), count - 1);
    }
    Ok(())
}

fn attribute<'a>(text: &'a str, key: &str) -> &'a str {
    let start = text.find(&format!(r#"{key}=""#)).unwrap() + key.len() + 2;
    let rest = &text[start..];
    &rest[..rest.find('"').unwrap()]
}

// Slide part names in presentation order.
fn slide_parts(bytes: &[u8]) -> Vec<String> {
    let main = part(bytes, "ppt/presentation.xml");
    let rels = part(bytes, "ppt/_rels/presentation.xml.rels");
    let list = &main[main.find("sldIdLst").unwrap()..main.rfind("sldIdLst").unwrap()];
    list.split("<p:sldId ")
        .skip(1)
        .map(|entry| {
            let id = attribute(entry, "r:id");
            let link = rels
                .split("<Relationship ")
                .skip(1)
                .find(|link| attribute(link, "Id") == id)
                .unwrap();
            let target = attribute(link, "Target");
            let name = target.rsplit_once('/').unwrap().1;
            format!("ppt/slides/{name}")
        })
        .collect()
}

#[test]
fn text_links_lead_to_the_copy_made_by_the_same_paste() -> Test {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let base = sample(&mut session, Pptx(class))?;
        let bytes = session.encode(&base.snapshot, eoc::SaveTarget::NewFile)?;
        let (first, second) = {
            let parts = slide_parts(&bytes);
            (parts[0].clone(), parts[1].clone())
        };
        let rel = match class {
            Strict => "http://purl.oclc.org/ooxml/officeDocument/relationships",
            Transitional => "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        };
        let rels = first.replace("slides/", "slides/_rels/") + ".rels";
        let bytes = rewrite(&bytes, |name, text| {
            if name == first {
                text.replacen(
                    "<a:t>",
                    &format!(
                        r#"<a:rPr><a:hlinkClick xmlns:r="{rel}" r:id="rIdText" action="ppaction://hlinksldjump"/></a:rPr><a:t>"#
                    ),
                    1,
                )
            } else if name == rels {
                text.replace(
                    "</Relationships>",
                    &format!(
                        r#"<Relationship Id="rIdText" Type="{rel}/slide" Target="/{second}"/></Relationships>"#
                    ),
                )
            } else {
                text
            }
        });
        let id = session.open_bytes(&bytes)?;
        let source = session.document(id)?.snapshot()?;
        let pages = source.model().slides().to_vec();
        let host = sample(&mut session, Pptx(class))?;
        let mut current = host.snapshot.clone();
        for at in [3, 5] {
            let (next, report) = session.paste_slides(
                current.version(),
                &source,
                &paste(&pages[..2], at),
                KeepSource,
            )?;
            assert!(
                !report
                    .losses
                    .iter()
                    .any(|loss| matches!(loss.kind, SlideLossKind::Markup { .. }))
            );
            current = next;
        }
        let saved = session.encode(&current, eoc::SaveTarget::NewFile)?;
        let parts = slide_parts(&saved);
        assert_eq!(parts.len(), 7);
        for (from, to) in [(3, 4), (5, 6)] {
            let links = part(
                &saved,
                &(parts[from].replace("slides/", "slides/_rels/") + ".rels"),
            );
            let link = links
                .split("<Relationship ")
                .find(|link| link.contains(r#"Id="rIdText""#))
                .unwrap();
            assert_eq!(attribute(link, "Target"), format!("/{}", parts[to]));
        }
        // Without its target the link is reported and removed.
        let host = sample(&mut session, Pptx(class))?;
        let (alone, report) = session.paste_slides(
            host.snapshot.version(),
            &source,
            &paste(&pages[..1], 0),
            KeepSource,
        )?;
        assert!(report.losses.iter().any(|loss| matches!(
            &loss.kind,
            SlideLossKind::Markup { name, .. } if name == "hlinkClick"
        )));
        let saved = session.encode(&alone, eoc::SaveTarget::NewFile)?;
        let copy = &slide_parts(&saved)[0];
        assert!(!part(&saved, copy).contains("rIdText"));
        assert!(
            !part(
                &saved,
                &(copy.replace("slides/", "slides/_rels/") + ".rels")
            )
            .contains("rIdText")
        );
    }
    Ok(())
}

#[test]
fn a_pasted_page_can_be_edited_and_copied_after_its_source_is_closed() -> Test {
    for format in FORMATS {
        for theme in [KeepSource, UseDestination] {
            let mut session = Session::default();
            let donor = sample(&mut session, format)?;
            let host = sample(&mut session, format)?;
            let (pasted, report) = session.paste_slides(
                host.snapshot.version(),
                &donor.snapshot,
                &paste(&donor.slides[..1], 0),
                theme,
            )?;
            session.close(donor.id)?;
            let page = report.slides[0];
            let changed = "746184020";
            let edited = session.document(host.id)?.edit(pasted.version(), |tx| {
                let copy = tx.duplicate_slide(page)?;
                let id = layers(tx.model(), copy)[0];
                let Object::Drawing(mut value) = tx.model().object(id)?.clone() else {
                    return Err(ModelError::InvalidLocation);
                };
                value.shape = Shape::TextBox(changed.into());
                tx.replace(id, Object::Drawing(value))?;
                tx.set_slide_notes(copy, changed.into())
            })?;
            let saved = reopen(&mut session, &edited)?;
            let model = saved.model();
            assert_eq!(model.slides().len(), 5);
            for (index, expected, note) in [(0, TEXT[0], NOTE), (1, changed, changed)] {
                let page = model.slides()[index];
                let ids = layers(model, page);
                assert_eq!(text(model, ids[0]), Some(expected));
                assert_eq!(model.slide_notes(page)?, note);
                assert_eq!(model.slide_animations(page)?.len(), 3);
                assert_eq!(remarks(model, page).len(), usize::from(comments(format)));
                assert!(matches!(model.object(ids[2])?, Object::Drawing(Drawing {
                    shape: Shape::Connector { start, end }, ..
                }) if (*start, *end) == (ids[0], ids[1])));
            }
        }
    }
    Ok(())
}
