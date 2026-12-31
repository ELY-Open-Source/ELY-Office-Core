use super::*;
use eoc::SlideOmission;
use eoc::model::{MediaTrack, SlideObjectSettings, TransitionSound};

#[test]
fn widening_follows_links_and_flattening_cuts_them() {
    for format in [Pptx(Strict), Odp(V1_4Extended)] {
        let mut session = Session::default();
        let id = create(&mut session, format);
        let doc = session.document(id).unwrap();
        let snap = doc.snapshot().unwrap();
        let [first, hidden, linked, _] = ids(&snap);
        let plan = session
            .plan_slide_range(&snap, &[linked, hidden], other(format), Default::default())
            .unwrap();
        for item in [
            SlideOmission::Notes(linked),
            SlideOmission::Comments(linked),
            SlideOmission::Settings(linked),
        ] {
            assert!(plan.omitted().contains(&item), "{item:?}");
        }
        assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
        let flat = plan.encode_flattened().unwrap();
        check_private(&flat, Default::default());
        let (_, _, copy) = open(&flat, other(format));
        let model = copy.model();
        assert_eq!(model.slides().len(), 1);
        assert_eq!(text(model, model.slides()[0]), TEXT[2]);
        let object = only_object(model, model.slides()[0]);
        assert_eq!(model.slide_link(object).unwrap(), None);
        let wide = plan.widen().unwrap();
        assert_eq!(wide.slides(), [first, linked]);
        let skipped = SlideOmission::HiddenSlide(hidden);
        assert!(plan.omitted().contains(&skipped) && wide.omitted().contains(&skipped));
        assert_eq!(wide.dependencies(), []);
        let live = wide.encode().unwrap();
        check_private(&live, Default::default());
        assert_eq!(doc.snapshot().unwrap().version(), snap.version());
    }
}

#[test]
fn a_flattened_slide_keeps_visible_pixels_and_drops_cut_media_and_hidden_boxes() {
    const SECRET: &str = "746187001";
    for format in [Pptx(Transitional), Odp(V1_4)] {
        let mut session = Session::default();
        let id = session.create(format).unwrap();
        let doc = session.document(id).unwrap();
        let start = doc.snapshot().unwrap();
        let page = start.model().slides()[0];
        let snap = doc
            .edit(start.version(), |tx| {
                let pixels = [[1, 2, 3, 255], [4, 5, 6, 255]];
                let picture = Picture {
                    data: eoc::render::picture_data(scan::png(2, 1, &pixels, SECRET).into())
                        .unwrap(),
                    crop: Crop::new(50_000, 0, 0, 0)?,
                    alt_text: String::new(),
                };
                let mut video = movie();
                video.trim_start_ms = 125;
                tx.insert_slide_media(
                    page,
                    Drawing {
                        shape: Shape::Picture(picture),
                        ..drawing("")
                    },
                    video,
                )?;
                let mut audio =
                    SlideMedia::new(MediaKind::Audio, MediaSource::local("../EOC.mp3".into())?);
                audio.track = MediaTrack::Across(2);
                tx.insert_slide_media(
                    page,
                    Drawing {
                        shape: Shape::Rectangle,
                        ..drawing("")
                    },
                    audio,
                )?;
                let hidden = tx.insert_on_slide(page, drawing(TEXT[3]))?;
                tx.set_slide_object_settings(
                    hidden,
                    SlideObjectSettings {
                        hidden: true,
                        ..Default::default()
                    },
                )?;
                let next = tx.insert_slide(1)?;
                tx.insert_on_slide(next, drawing(TEXT[1]))?;
                Ok(())
            })
            .unwrap();
        let plan = session
            .plan_slide_range(&snap, &[page], format, Default::default())
            .unwrap();
        assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
        let flat = plan.encode_flattened().unwrap();
        scan::absent(&flat, &[SECRET, TEXT[1], TEXT[3], "EOC.mp3", "WEBVTT"]);
        assert_eq!(members(&flat), (0, 0));
        let (_, _, copy) = open(&flat, format);
        let model = copy.model();
        let layers = model.slide_layers(model.slides()[0]).unwrap();
        assert_eq!(layers.len(), 2);
        let Object::Drawing(Drawing {
            shape: Shape::Picture(picture),
            ..
        }) = model.object(layers[0].id).unwrap()
        else {
            panic!()
        };
        let decoded = eoc::render::decode_picture(&picture.data).unwrap();
        assert_eq!(decoded.page.rgba, [4, 5, 6, 255]);
        assert_eq!(doc.snapshot().unwrap().version(), snap.version());
    }
}

const SOUND: &[u8] = b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x02\0\0\0\0\0";

fn sounds(bytes: &[u8]) -> usize {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .filter(|&i| {
            let mut data = Vec::new();
            archive.by_index(i).unwrap().read_to_end(&mut data).unwrap();
            data == SOUND
        })
        .count()
}

fn ring(name: &str, looped: bool) -> TransitionSound {
    TransitionSound::Play {
        name: name.into(),
        source: MediaSource::Embedded {
            mime: "audio/wav".into(),
            bytes: SOUND.into(),
        },
        looped,
    }
}

/// Three slides of text, saved and opened again.
fn pages(
    session: &mut Session<'_>,
    format: FileFormat,
    change: impl FnOnce(
        &mut eoc::model::Transaction<'_>,
        [SlideId; 3],
        [ObjectId; 3],
    ) -> Result<(), eoc::model::ModelError>,
) -> (DocumentId, Snapshot, Vec<u8>) {
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let start = doc.snapshot().unwrap();
    let edited = doc
        .edit(start.version(), |tx| {
            let a = tx.model().slides()[0];
            let slides = [a, tx.insert_slide(1)?, tx.insert_slide(2)?];
            let mut objects = Vec::new();
            for (slide, text) in slides.into_iter().zip(TEXT) {
                objects.push(tx.insert_on_slide(slide, drawing(text))?);
            }
            change(tx, slides, objects.try_into().unwrap())
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let id = session.open_bytes(&bytes).unwrap();
    let snap = session.document(id).unwrap().snapshot().unwrap();
    (id, snap, bytes)
}

#[test]
fn transition_sounds_leave_only_with_their_own_slide() {
    const OWN: &str = "746187002.wav";
    const FOREIGN: &str = "746187003.wav";
    for format in [Pptx(Strict), Pptx(Transitional), Odp(V1_4)] {
        let mut session = Session::default();
        let (_, snap, bytes) = pages(&mut session, format, |tx, [a, b, _], _| {
            tx.set_slide_sound(a, Some(ring(FOREIGN, false)))?;
            tx.set_slide_sound(b, Some(ring(OWN, false)))
        });
        assert!(sounds(&bytes) > 0);
        let named = scan::find(&bytes, FOREIGN).is_some();
        let [_, b, c]: [SlideId; 3] = snap.model().slides().try_into().unwrap();
        for target in [format, other(format)] {
            let export = |slide| {
                let plan = session
                    .plan_slide_range(&snap, &[slide], target, Default::default())
                    .unwrap();
                assert_eq!(plan.dependencies(), []);
                plan.encode().unwrap()
            };
            let own = export(b);
            assert_eq!(sounds(&own), 1);
            scan::absent(&own, &[FOREIGN, TEXT[2]]);
            if named && target == format {
                assert!(scan::find(&own, OWN).is_some());
            }
            let silent = export(c);
            assert_eq!(sounds(&silent), 0);
            scan::absent(&silent, &[FOREIGN, OWN, "RIFF"]);
        }
    }
}

#[test]
fn a_looped_transition_sound_counts_as_a_track_across_slides() {
    use SlideDependencyKind::AcrossSlides;
    for format in [Pptx(Transitional), Odp(V1_4)] {
        let mut session = Session::default();
        let (_, snap, _) = pages(&mut session, format, |tx, [a, _, c], _| {
            tx.set_slide_sound(a, Some(ring("", true)))?;
            tx.set_slide_sound(c, Some(TransitionSound::Stop))
        });
        let [a, b, c]: [SlideId; 3] = snap.model().slides().try_into().unwrap();
        let split = SlideDependency {
            slide: a,
            object: None,
            kind: AcrossSlides(2),
        };
        for (selection, expected) in [
            (&[a][..], &[split][..]),
            (&[b], &[split]),
            (&[c], &[]),
            (&[a, b], &[]),
        ] {
            let plan = session
                .plan_slide_range(&snap, selection, format, Default::default())
                .unwrap();
            assert_eq!(plan.dependencies(), expected);
            let flat = plan.encode_flattened().unwrap();
            assert_eq!(sounds(&flat), usize::from(selection.len() == 2));
            let wide = plan.widen().unwrap();
            assert_eq!(wide.dependencies(), []);
            assert_eq!(wide.slides().len(), if selection == [c] { 1 } else { 2 });
        }
    }
}

#[test]
fn custom_shows_and_their_actions_never_name_an_excluded_page_list() {
    use eoc::model::{ShowAction, ShowPages, ShowSetup};
    for target in [Pptx(Transitional), Odp(V1_4)] {
        let mut session = Session::default();
        let (_, snap, bytes) = pages(
            &mut session,
            Pptx(Transitional),
            |tx, [a, b, _], [x, ..]| {
                tx.set_custom_shows(vec![CustomShow {
                    name: SHOW.into(),
                    slides: vec![b, a],
                }])?;
                tx.set_show_setup(ShowSetup {
                    pages: ShowPages::Custom(SHOW.into()),
                    ..ShowSetup::default()
                })?;
                tx.set_show_action(
                    x,
                    Some(ShowAction::Custom {
                        name: SHOW.into(),
                        returns: true,
                    }),
                )
            },
        );
        assert!(scan::find(&bytes, SHOW).is_some());
        let model = snap.model();
        let [a, _, c]: [SlideId; 3] = model.slides().try_into().unwrap();
        let plan = |slide| {
            session
                .plan_slide_range(&snap, &[slide], target, Default::default())
                .unwrap()
        };
        let linked = plan(a);
        assert_eq!(
            linked.dependencies(),
            [SlideDependency {
                slide: a,
                object: Some(only_object(model, a)),
                kind: SlideDependencyKind::CustomShow,
            }]
        );
        assert!(linked.omitted().contains(&SlideOmission::CustomShows));
        assert!(linked.omitted().contains(&SlideOmission::ShowSetup));
        assert_eq!(linked.encode(), Err(FileError::Unrepresentable));
        for bytes in [
            linked.encode_flattened().unwrap(),
            plan(c).encode().unwrap(),
        ] {
            scan::absent(&bytes, &[SHOW, TEXT[1], "customshow"]);
            let (_, _, copy) = open(&bytes, target);
            let model = copy.model();
            assert!(model.custom_shows().is_empty());
            let object = only_object(model, model.slides()[0]);
            assert_eq!(model.show_action(object).unwrap(), None);
        }
    }
}

#[test]
fn web_addresses_are_listed_and_cut_from_a_flattened_slide() {
    use std::io::Write;
    const SECRET: &str = "746187004.example";
    let mut session = Session::default();
    let (_, _, bytes) = pages(
        &mut session,
        Pptx(Transitional),
        |tx, [_, b, _], [x, ..]| tx.set_slide_link(x, Some(b)),
    );
    let mut source = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut changed = 0;
    for i in 0..source.len() {
        let mut file = source.by_index(i).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut xml = Vec::new();
        file.read_to_end(&mut xml).unwrap();
        let mut xml = String::from_utf8_lossy(&xml).into_owned();
        if name == "ppt/slides/slide1.xml" {
            changed += xml.matches(" action=\"ppaction://hlinksldjump\"").count();
            xml = xml.replace(" action=\"ppaction://hlinksldjump\"", "");
        } else if name == "ppt/slides/_rels/slide1.xml.rels" {
            let doc = roxmltree::Document::parse(&xml).unwrap();
            let link = doc
                .descendants()
                .find(|n| n.attribute("Type").is_some_and(|t| t.ends_with("/slide")))
                .unwrap();
            let id = link.attribute("Id").unwrap();
            let external = format!(
                r#"<Relationship Id="{id}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://{SECRET}/" TargetMode="External" xmlns="http://schemas.openxmlformats.org/package/2006/relationships"/>"#
            );
            let range = link.range();
            drop(doc);
            xml.replace_range(range, &external);
            changed += 1;
        } else {
            drop(file);
            out.raw_copy_file(source.by_index(i).unwrap()).unwrap();
            continue;
        }
        out.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        out.write_all(xml.as_bytes()).unwrap();
    }
    assert_eq!(changed, 2);
    let bytes = out.finish().unwrap().into_inner();
    assert!(scan::find(&bytes, SECRET).is_some());
    let id = session.open_bytes(&bytes).unwrap();
    let snap = session.document(id).unwrap().snapshot().unwrap();
    let page = snap.model().slides()[0];
    for target in [Pptx(Transitional), Odp(V1_4)] {
        let plan = session
            .plan_slide_range(&snap, &[page], target, Default::default())
            .unwrap();
        assert!(
            plan.dependencies()
                .iter()
                .any(|d| matches!(d.kind, SlideDependencyKind::OriginalMarkup(_))),
            "{:?}",
            plan.dependencies()
        );
        assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
        let flat = plan.encode_flattened().unwrap();
        scan::absent(&flat, &[SECRET, TEXT[1], TEXT[2]]);
    }
}
