use std::io::{Cursor, Read};

use eoc::model::{
    Comment, CommentTarget, Crop, CustomShow, DocumentId, Drawing, MediaCaption, MediaKind,
    MediaSource, Model, Object, ObjectId, Picture, Scoreboard, Shape, SlideId, SlideMedia,
    SlideSection, SlideSettings, Snapshot,
};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError,
    FileFormat::{self, Odp, Pptx},
    Input,
    OdfVersion::{V1_2, V1_3, V1_4, V1_4Extended},
    SaveTarget, Session, SlideDependency, SlideDependencyKind, SlideRangeOptions,
};
use zip::ZipArchive;

#[path = "slide_range/copies.rs"]
mod copies;
#[path = "slide_range/notes.rs"]
mod notes;
#[path = "range_support/scan.rs"]
mod scan;

const FORMATS: [FileFormat; 6] = [
    Pptx(Strict),
    Pptx(Transitional),
    Odp(V1_2),
    Odp(V1_3),
    Odp(V1_4),
    Odp(V1_4Extended),
];
const TEXT: [&str; 4] = ["EOC", "形势", "形式", "初版往返校验文本"];
const NOTE: &str = "746183901";
const COMMENT: &str = "746183902";
const PRIVATE_NOTE: &str = "746183903";
const PRIVATE_COMMENT: &str = "746183904";
const SECTION: &str = "746183905";
const SHOW: &str = "746183906";
const REVISED: &str = "746183907";
const HIDDEN_COMMENT: &str = "746183909";
const PRIVATE_AUTHOR: &str = "746183910";
const PRIVATE_REPLY: &str = "746183911";
const PRIVATE_CHILD: &str = "746183912";
const SCORE: &str = "analysis.xlsx";

fn other(format: FileFormat) -> FileFormat {
    match format {
        Pptx(Strict) => Odp(V1_2),
        Pptx(Transitional) => Odp(V1_4Extended),
        Odp(V1_2 | V1_4) => Pptx(Strict),
        Odp(V1_3 | V1_4Extended) => Pptx(Transitional),
        _ => unreachable!(),
    }
}

fn drawing(value: &str) -> Drawing {
    Drawing {
        left_emu: 180_000,
        top_emu: 360_000,
        width_emu: 3_600_000,
        height_emu: 720_000,
        shape: Shape::TextBox(value.into()),
    }
}

fn comment(slide: SlideId, text: &str) -> Comment {
    Comment {
        target: CommentTarget::Slide {
            slide,
            x_emu: 12_700,
            y_emu: 9525,
        },
        author: "EOC".into(),
        text: text.into(),
        created_unix_ms: 1_714_000_000_000,
    }
}

fn create(session: &mut Session<'_>, format: FileFormat) -> DocumentId {
    let comments = !matches!(format, Odp(V1_2 | V1_3));
    let id = session.create(format).unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let first = start.model().slides()[0];
    let edited = document
        .edit(start.version(), |tx| {
            tx.insert_on_slide(first, drawing(TEXT[0]))?;
            let hidden = tx.insert_slide(1)?;
            tx.insert_on_slide(hidden, drawing(TEXT[1]))?;
            tx.set_slide_hidden(hidden, true)?;
            let linked = tx.insert_slide(2)?;
            let object = tx.insert_on_slide(linked, drawing(TEXT[2]))?;
            tx.set_slide_link(object, Some(first))?;
            tx.set_slide_notes(linked, NOTE.into())?;
            if comments {
                tx.insert_comment(comment(linked, COMMENT))?;
            }
            tx.set_slide_settings(
                linked,
                SlideSettings {
                    score: Some(Scoreboard {
                        path: Some(SCORE.into()),
                        name: "1".into(),
                        sheet: "Sheet1".into(),
                    }),
                    ..Default::default()
                },
            )?;
            let private = tx.insert_slide(3)?;
            tx.insert_on_slide(private, drawing(TEXT[3]))?;
            tx.set_slide_notes(private, PRIVATE_NOTE.into())?;
            if comments {
                tx.insert_comment(comment(private, PRIVATE_COMMENT))?;
            }
            if matches!(format, Pptx(_)) {
                tx.set_slide_sections(vec![SlideSection {
                    name: SECTION.into(),
                    first,
                }])?;
            }
            tx.set_custom_shows(vec![CustomShow {
                name: SHOW.into(),
                slides: vec![linked, private, hidden],
            }])
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let archive = ZipArchive::new(Cursor::new(&bytes)).unwrap();
    assert!(
        std::str::from_utf8(archive.comment())
            .unwrap()
            .contains(SCORE)
    );
    let opened = session.open_bytes(&bytes).unwrap();
    let source = session.document(opened).unwrap().snapshot().unwrap();
    let model = source.model();
    let [a, b, c, _] = ids(&source);
    assert!(model.slide_hidden(b).unwrap());
    assert_eq!(model.slide_link(only_object(model, c)).unwrap(), Some(a));
    assert_eq!(
        model
            .slide_settings(c)
            .unwrap()
            .score
            .as_ref()
            .unwrap()
            .path
            .as_deref(),
        Some(SCORE)
    );
    assert_eq!(model.slide_notes(c).unwrap(), NOTE);
    assert_eq!(model.comments().count(), if comments { 2 } else { 0 });
    assert_eq!(model.custom_shows().len(), 1);
    assert_eq!(
        model.slide_sections().len(),
        usize::from(matches!(format, Pptx(_)))
    );
    session.close(id).unwrap();
    opened
}

fn ids(source: &Snapshot) -> [SlideId; 4] {
    source.model().slides().try_into().unwrap()
}

fn only_object(model: &Model, page: SlideId) -> ObjectId {
    let layers = model.slide_layers(page).unwrap();
    assert_eq!(layers.len(), 1);
    layers[0].id
}

fn text(model: &Model, page: SlideId) -> &str {
    let Object::Drawing(Drawing {
        shape: Shape::TextBox(value),
        ..
    }) = model.object(only_object(model, page)).unwrap()
    else {
        panic!()
    };
    value
}

fn check_private(bytes: &[u8], options: SlideRangeOptions) {
    let mut banned = vec![
        SCORE,
        TEXT[3],
        PRIVATE_NOTE,
        PRIVATE_COMMENT,
        SECTION,
        SHOW,
        "EOC.mp3",
        HIDDEN_COMMENT,
        PRIVATE_AUTHOR,
        PRIVATE_REPLY,
        PRIVATE_CHILD,
    ];
    if !options.notes {
        banned.push(NOTE);
    }
    if !options.comments {
        banned.push(COMMENT);
    }
    if !options.hidden {
        banned.push(TEXT[1]);
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert!(archive.comment().is_empty());
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).unwrap();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        let name = file.name().unwrap();
        assert!(![GIF, MOVIE, TRACK].contains(&data.as_slice()));
        let content = String::from_utf8_lossy(&data);
        for &value in &banned {
            assert!(!name.contains(value) && !content.contains(value), "{value}");
        }
    }
}

fn open(bytes: &[u8], target: FileFormat) -> (Session<'static>, DocumentId, Snapshot) {
    scan::own_numbers(bytes);
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    assert_eq!(session.input(id).unwrap(), Input::Document(target));
    let snap = session.document(id).unwrap().snapshot().unwrap();
    (session, id, snap)
}

fn check_selected(snap: &Snapshot, options: SlideRangeOptions, linked_text: &str) {
    let model = snap.model();
    let pages = model.slides();
    let expected = if options.hidden {
        vec![linked_text, TEXT[1], TEXT[0]]
    } else {
        vec![linked_text, TEXT[0]]
    };
    assert_eq!(
        pages.iter().map(|&p| text(model, p)).collect::<Vec<_>>(),
        expected
    );
    let linked = pages[0];
    let target = *pages.last().unwrap();
    assert_eq!(
        model.slide_link(only_object(model, linked)).unwrap(),
        Some(target)
    );
    assert!(model.custom_shows().is_empty());
    assert!(model.slide_sections().is_empty());
    for (i, &page) in pages.iter().enumerate() {
        assert_eq!(model.slide_hidden(page).unwrap(), options.hidden && i == 1);
        assert_eq!(
            model.slide_notes(page).unwrap(),
            if options.notes && i == 0 { NOTE } else { "" }
        );
        assert!(model.slide_settings(page).unwrap().score.is_none());
    }
    let comments = model.comments().map(|(_, entry)| entry).collect::<Vec<_>>();
    if options.comments {
        assert_eq!(comments, [&comment(linked, COMMENT)]);
    } else {
        assert!(comments.is_empty());
    }
}

fn selected(
    session: &Session<'_>,
    snap: &Snapshot,
    target: FileFormat,
    options: SlideRangeOptions,
) -> Vec<u8> {
    let [first, hidden, linked, _] = ids(snap);
    let plan = session
        .plan_slide_range(snap, &[linked, hidden, first], target, options)
        .unwrap();
    let expected = if options.hidden {
        vec![linked, hidden, first]
    } else {
        vec![linked, first]
    };
    assert_eq!(plan.slides(), expected);
    assert!(plan.dependencies().is_empty());
    let bytes = plan.encode().unwrap();
    check_private(&bytes, options);
    bytes
}

#[test]
fn excluded_pages_can_link_to_each_other_without_leaking_either_discussion() {
    use eoc::model::{CommentId, CommentReply, CommentThread};

    fn key(model: &Model, page: SlideId) -> CommentId {
        model
            .comments()
            .find_map(|(id, entry)| {
                matches!(entry.target,
            CommentTarget::Slide{slide,..} if slide==page)
                .then_some(id)
            })
            .unwrap()
    }

    fn discussion(author: &str, reply: &str, child: &str) -> CommentThread {
        CommentThread {
            resolved: true,
            replies: vec![
                CommentReply {
                    author: author.into(),
                    text: reply.into(),
                    created_unix_ms: 1_714_000_000_125,
                    parent: None,
                },
                CommentReply {
                    author: author.into(),
                    text: child.into(),
                    created_unix_ms: 1_714_000_000_250,
                    parent: Some(0),
                },
            ],
        }
    }

    let mut session = Session::default();
    let format = Pptx(Transitional);
    let id = create(&mut session, format);
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let [_, hidden, linked, private] = ids(&base);
    let kept = discussion("EOC", "746183913", "746183914");
    let discarded = discussion(PRIVATE_AUTHOR, PRIVATE_REPLY, PRIVATE_CHILD);
    let edited = doc
        .edit(base.version(), |tx| {
            tx.set_slide_link(only_object(base.model(), hidden), Some(private))?;
            tx.set_slide_link(only_object(base.model(), private), Some(hidden))?;
            let extra = tx.insert_comment(comment(hidden, HIDDEN_COMMENT))?;
            for (id, thread) in [
                (extra, &discarded),
                (key(base.model(), private), &discarded),
                (key(base.model(), linked), &kept),
            ] {
                for reply in &thread.replies {
                    tx.reply_to_comment(id, reply.clone())?;
                }
                tx.set_comment_resolved(id, true)?;
            }
            Ok(())
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let (source, id, original) = open(&bytes, format);
    let model = original.model();
    let [first, hidden, linked, private] = ids(&original);
    assert_eq!(model.comments().count(), 3);
    for (page, other) in [(hidden, private), (private, hidden)] {
        assert_eq!(
            model.slide_link(only_object(model, page)).unwrap(),
            Some(other)
        );
        assert_eq!(model.comment_thread(key(model, page)).unwrap(), &discarded);
    }
    assert_eq!(model.comment_thread(key(model, linked)).unwrap(), &kept);
    let options = SlideRangeOptions {
        notes: true,
        comments: true,
        ..Default::default()
    };
    let target = Odp(V1_4Extended);
    let plan = source
        .plan_slide_range(&original, &[linked, first], target, options)
        .unwrap();
    assert_eq!(plan.slides(), [linked, first]);
    assert!(plan.dependencies().is_empty());
    let copy = plan.encode().unwrap();
    check_private(&copy, options);
    let (_, _, reopened) = open(&copy, target);
    check_selected(&reopened, options, TEXT[2]);
    let output = reopened.model();
    assert_eq!(
        output
            .comment_thread(key(output, output.slides()[0]))
            .unwrap(),
        &kept
    );
    let doc = source.document(id).unwrap();
    assert_eq!(doc.snapshot().unwrap().version(), original.version());
    assert!(!doc.needs_write(&original).unwrap());
}

#[test]
fn editable_range_reorders_rebinds_and_sanitizes_native_and_cross_format_packages() {
    for source in FORMATS {
        let mut session = Session::default();
        let id = create(&mut session, source);
        let doc = session.document(id).unwrap();
        let snap = doc.snapshot().unwrap();
        let saved = doc.saved_revision().unwrap();
        let options = SlideRangeOptions::default();
        for target in [source, other(source)] {
            let bytes = selected(&session, &snap, target, options);
            let (copy, id, opened) = open(&bytes, target);
            check_selected(&opened, options, TEXT[2]);
            let sender = only_object(opened.model(), opened.model().slides()[0]);
            let changed = copy
                .document(id)
                .unwrap()
                .edit(opened.version(), |tx| {
                    tx.replace(sender, Object::Drawing(drawing(REVISED)))
                })
                .unwrap();
            let revised = copy.encode(&changed, SaveTarget::NewFile).unwrap();
            check_private(&revised, options);
            let (_, _, again) = open(&revised, target);
            check_selected(&again, options, REVISED);
        }
        assert_eq!(doc.snapshot().unwrap().version(), snap.version());
        assert_eq!(doc.saved_revision().unwrap(), saved);
        assert!(!doc.needs_write(&snap).unwrap());
        assert!(!doc.can_undo(snap.version()).unwrap());
        assert!(!doc.can_redo(snap.version()).unwrap());
    }
}

#[test]
fn notes_comments_and_hidden_pages_are_independent_filters_before_and_after_conversion() {
    for source in FORMATS {
        let mut session = Session::default();
        let id = create(&mut session, source);
        let original = session.document(id).unwrap().snapshot().unwrap();
        let comments = !matches!(source, Odp(V1_2 | V1_3));
        let target = if source == Pptx(Strict) {
            Odp(V1_4)
        } else {
            other(source)
        };
        for (target, options) in [
            (
                source,
                SlideRangeOptions {
                    notes: true,
                    ..Default::default()
                },
            ),
            (
                target,
                SlideRangeOptions {
                    hidden: true,
                    comments,
                    ..Default::default()
                },
            ),
        ] {
            let bytes = selected(&session, &original, target, options);
            let (_, _, snap) = open(&bytes, target);
            check_selected(&snap, options, TEXT[2]);
        }
    }
}

#[test]
fn comments_on_the_selected_page_require_a_target_with_native_annotations() {
    let mut session = Session::default();
    let id = create(&mut session, Pptx(Strict));
    let doc = session.document(id).unwrap();
    let original = doc.snapshot().unwrap();
    let [first, _, linked, _] = ids(&original);
    let options = SlideRangeOptions {
        notes: true,
        comments: true,
        ..Default::default()
    };
    for target in [Odp(V1_2), Odp(V1_3)] {
        let plan = session
            .plan_slide_range(&original, &[linked, first], target, options)
            .unwrap();
        assert_eq!(
            plan.dependencies(),
            [SlideDependency {
                slide: linked,
                object: None,
                kind: SlideDependencyKind::UnsupportedComment
            }]
        );
        assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
        let without = SlideRangeOptions {
            comments: false,
            ..options
        };
        let bytes = selected(&session, &original, target, without);
        let (_, _, opened) = open(&bytes, target);
        check_selected(&opened, without, TEXT[2]);
    }
    assert_eq!(doc.snapshot().unwrap().version(), original.version());
    assert_eq!(original.model().comments().count(), 2);
    assert!(!doc.needs_write(&original).unwrap());
}

#[test]
fn a_planned_copy_uses_the_exact_revision_while_changes_and_history_stay_in_the_source() {
    for format in [Pptx(Strict), Odp(V1_4)] {
        let mut session = Session::default();
        let id = create(&mut session, format);
        let document = session.document(id).unwrap();
        let original = document.snapshot().unwrap();
        let saved = document.saved_revision().unwrap();
        let [a, _, c, _] = ids(&original);
        let options = SlideRangeOptions::default();
        let target = other(format);
        let plan = session
            .plan_slide_range(&original, &[c, a], target, options)
            .unwrap();
        assert_eq!(plan.snapshot().version(), original.version());
        assert_eq!(plan.target(), target);
        let sender = only_object(original.model(), c);
        let edited = document
            .edit(original.version(), |tx| {
                tx.replace(sender, Object::Drawing(drawing(REVISED)))
            })
            .unwrap();
        assert!(document.needs_write(&edited).unwrap());
        let old = plan.encode().unwrap();
        check_private(&old, options);
        let (_, _, frozen) = open(&old, target);
        check_selected(&frozen, options, TEXT[2]);
        let current = selected(&session, &edited, target, options);
        let (_, _, live) = open(&current, target);
        check_selected(&live, options, REVISED);
        assert_eq!(document.saved_revision().unwrap(), saved);
        assert_eq!(document.snapshot().unwrap().version(), edited.version());
        assert!(document.can_undo(edited.version()).unwrap());
        assert!(document.needs_write(&edited).unwrap());
        let undone = document.undo(edited.version()).unwrap();
        assert_eq!(text(undone.model(), c), TEXT[2]);
        assert!(!document.needs_write(&undone).unwrap());
        let redone = document.redo(undone.version()).unwrap();
        assert_eq!(text(redone.model(), c), REVISED);
        assert!(document.needs_write(&redone).unwrap());
    }
}

#[test]
fn invalid_ranges_and_unresolved_jump_targets_cannot_publish_or_mutate_the_source() {
    for format in [Pptx(Transitional), Odp(V1_3)] {
        let mut session = Session::default();
        let id = create(&mut session, format);
        let document = session.document(id).unwrap();
        let source = document.snapshot().unwrap();
        let saved = document.saved_revision().unwrap();
        let [first, hidden, owner, _] = ids(&source);
        let options = SlideRangeOptions::default();
        for selection in [
            &[][..],
            &[hidden],
            &[first, first],
            &[hidden, first, hidden],
        ] {
            assert!(matches!(
                session.plan_slide_range(&source, selection, format, options),
                Err(FileError::InvalidRange)
            ));
        }
        let invalid = Model::default().begin_slide().unwrap();
        assert!(
            matches!(session.plan_slide_range(&source,&[invalid],format,options),
            Err(FileError::Model(eoc::model::ModelError::MissingSlide(id))) if id==invalid)
        );
        assert!(matches!(
            session.plan_slide_range(&source, &[first], FileFormat::Xlsx(Strict), options),
            Err(FileError::Unsupported)
        ));
        let plan = session
            .plan_slide_range(&source, &[owner], other(format), options)
            .unwrap();
        assert_eq!(plan.slides(), [owner]);
        assert_eq!(
            plan.dependencies(),
            [SlideDependency {
                slide: owner,
                object: Some(only_object(source.model(), owner)),
                kind: SlideDependencyKind::LinkedSlide(first)
            }]
        );
        assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
        assert_eq!(document.saved_revision().unwrap(), saved);
        assert_eq!(document.snapshot().unwrap().version(), source.version());
        assert!(!document.needs_write(&source).unwrap());
        assert!(!document.can_undo(source.version()).unwrap());
        assert!(!document.can_redo(source.version()).unwrap());
        let bytes = selected(&session, &source, other(format), options);
        let (_, _, copy) = open(&bytes, other(format));
        check_selected(&copy, options, TEXT[2]);
    }
}

const MOVIE: &[u8] = include_bytes!("../../../tests/fixtures/sync.mp4");
const TRACK: &[u8] = b"WEBVTT\r\n\r\n00:00.250 --> 00:01.125\r\nEOC\r\n";
const GIF: &[u8] =
    b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\0\0,\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0;";

fn movie() -> SlideMedia {
    let mut media = SlideMedia::new(
        MediaKind::Video,
        MediaSource::Embedded {
            mime: "video/mp4".into(),
            bytes: MOVIE.into(),
        },
    );
    media.duration_ms = Some(2000);
    media.captions.push(MediaCaption {
        language: "en-US".into(),
        webvtt: TRACK.into(),
    });
    media.selected_caption = Some(0);
    media
}

fn poster() -> Drawing {
    Drawing {
        shape: Shape::Picture(Picture {
            data: eoc::render::picture_data(GIF.into()).unwrap(),
            crop: Crop::default(),
            alt_text: "EOC".into(),
        }),
        ..drawing("")
    }
}

fn members(bytes: &[u8]) -> (usize, usize) {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    assert!(archive.comment().is_empty());
    let mut video = 0;
    let mut track = 0;
    for i in 0..archive.len() {
        let mut data = Vec::new();
        archive.by_index(i).unwrap().read_to_end(&mut data).unwrap();
        video += usize::from(data.as_slice() == MOVIE);
        track += usize::from(data.as_slice() == TRACK);
    }
    (video, track)
}

#[test]
fn captions_require_opt_in_and_an_unselected_movie_leaves_no_binary_or_caption_part() {
    for format in [Pptx(Strict), Odp(V1_4Extended)] {
        let mut session = Session::default();
        let id = session.create(format).unwrap();
        let doc = session.document(id).unwrap();
        let before = doc.snapshot().unwrap();
        let first = before.model().slides()[0];
        let source = doc
            .edit(before.version(), |tx| {
                tx.insert_slide_media(first, poster(), movie())?;
                let second = tx.insert_slide(1)?;
                tx.insert_on_slide(second, drawing(TEXT[2]))?;
                Ok(())
            })
            .unwrap();
        let bytes = session.encode(&source, SaveTarget::NewFile).unwrap();
        assert_eq!(members(&bytes), (1, 1));
        let id = session.open_bytes(&bytes).unwrap();
        let source = session.document(id).unwrap().snapshot().unwrap();
        let slides = source.model().slides();
        for (index, captions) in [(0, false), (0, true), (1, true)] {
            let options = SlideRangeOptions {
                captions,
                ..Default::default()
            };
            let plan = session
                .plan_slide_range(&source, &[slides[index]], other(format), options)
                .unwrap();
            assert!(plan.dependencies().is_empty());
            let bytes = plan.encode().unwrap();
            assert_eq!(
                members(&bytes),
                (usize::from(index == 0), usize::from(index == 0 && captions))
            );
            let (_, _, output) = open(&bytes, other(format));
            let m = output.model();
            assert_eq!(m.slides().len(), 1);
            let media = m.slide_media(only_object(m, m.slides()[0])).unwrap();
            if index == 0 {
                let video = media.unwrap();
                assert_eq!(video.kind, MediaKind::Video);
                assert_eq!(video.selected_caption, captions.then_some(0));
                if captions {
                    assert_eq!(video.captions, movie().captions);
                } else {
                    assert!(video.captions.is_empty());
                }
            } else {
                assert!(media.is_none());
                check_private(&bytes, options);
            }
        }
    }
}

#[test]
fn a_foreign_zip_tail_stays_with_the_original_even_when_the_whole_deck_is_selected() {
    let tail: &[u8] = b"\xff\0\x80\xfe746183908";
    for format in [Pptx(Transitional), Odp(V1_2)] {
        let mut session = Session::default();
        let id = session.create(format).unwrap();
        let doc = session.document(id).unwrap();
        let initial = doc.snapshot().unwrap();
        let first = initial.model().slides()[0];
        let edited = doc
            .edit(initial.version(), |tx| {
                tx.insert_on_slide(first, drawing(TEXT[0]))?;
                Ok(())
            })
            .unwrap();
        let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
        let mut writer = zip::ZipWriter::new_append(Cursor::new(bytes)).unwrap();
        writer.set_raw_comment(tail.into()).unwrap();
        let source = writer.finish().unwrap().into_inner();
        let id = session.open_bytes(&source).unwrap();
        let snap = session.document(id).unwrap().snapshot().unwrap();
        for target in [format, other(format)] {
            let plan = session
                .plan_slide_range(&snap, snap.model().slides(), target, Default::default())
                .unwrap();
            assert!(plan.dependencies().is_empty());
            let copy = plan.encode().unwrap();
            assert!(
                ZipArchive::new(Cursor::new(&copy))
                    .unwrap()
                    .comment()
                    .is_empty()
            );
            assert!(!copy.windows(tail.len()).any(|v| v == tail));
            let (_, _, reopened) = open(&copy, target);
            assert_eq!(
                text(reopened.model(), reopened.model().slides()[0]),
                TEXT[0]
            );
        }
        let original = session.encode(&snap, SaveTarget::NewFile).unwrap();
        assert_eq!(
            ZipArchive::new(Cursor::new(&original)).unwrap().comment(),
            tail
        );
    }
}

#[test]
fn cropped_or_trimmed_sources_and_both_sides_of_a_split_soundtrack_are_identified() {
    use SlideDependencyKind::{
        AcrossSlides, ExternalMedia, HiddenContent, OriginalImage, TrimmedMedia,
    };
    use eoc::model::{MediaTrack, SlideObjectSettings};
    let mut session = Session::default();
    let id = session.create(Pptx(Strict)).unwrap();
    let doc = session.document(id).unwrap();
    let initial = doc.snapshot().unwrap();
    let a = initial.model().slides()[0];
    let source = doc
        .edit(initial.version(), |tx| {
            let mut video = movie();
            video.trim_start_ms = 125;
            let mut image = poster();
            let Shape::Picture(picture) = &mut image.shape else {
                unreachable!()
            };
            picture.crop = Crop::new(1_000, 0, 0, 0)?;
            tx.insert_slide_media(a, image, video)?;
            let mut audio =
                SlideMedia::new(MediaKind::Audio, MediaSource::local("../EOC.mp3".into())?);
            audio.track = MediaTrack::Across(2);
            tx.insert_slide_media(
                a,
                Drawing {
                    shape: Shape::Rectangle,
                    ..drawing("")
                },
                audio,
            )?;
            let hidden = tx.insert_on_slide(a, drawing(TEXT[3]))?;
            tx.set_slide_object_settings(
                hidden,
                SlideObjectSettings {
                    hidden: true,
                    ..Default::default()
                },
            )?;
            let b = tx.insert_slide(1)?;
            tx.insert_on_slide(b, drawing(TEXT[1]))?;
            let c = tx.insert_slide(2)?;
            tx.insert_on_slide(c, drawing(TEXT[2]))?;
            Ok(())
        })
        .unwrap();
    let [_, b, c]: [SlideId; 3] = source.model().slides().try_into().unwrap();
    let layers = source.model().slide_layers(a).unwrap();
    let [video, audio, hidden] = [layers[0].id, layers[1].id, layers[2].id];
    let dependency = |object, kind| SlideDependency {
        slide: a,
        object: Some(object),
        kind,
    };
    let split = dependency(audio, AcrossSlides(2));
    let target = Odp(V1_4);
    for pages in [&[a][..], &[a, c, b], &[a, b]] {
        let plan = session
            .plan_slide_range(&source, pages, target, Default::default())
            .unwrap();
        let deps = plan.dependencies();
        for item in [
            dependency(video, OriginalImage),
            dependency(video, TrimmedMedia),
            dependency(audio, ExternalMedia),
            dependency(hidden, HiddenContent),
        ] {
            assert!(deps.contains(&item), "{deps:?}");
        }
        assert_eq!(deps.contains(&split), pages.get(1) != Some(&b));
        assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
    }
    let incoming = session
        .plan_slide_range(&source, &[b], target, Default::default())
        .unwrap();
    assert_eq!(incoming.dependencies(), [split]);
    assert_eq!(incoming.encode(), Err(FileError::Unrepresentable));
    let safe = session
        .plan_slide_range(&source, &[c], target, Default::default())
        .unwrap();
    assert!(safe.dependencies().is_empty());
    let bytes = safe.encode().unwrap();
    assert_eq!(members(&bytes), (0, 0));
    check_private(&bytes, Default::default());
    let (_, _, clean) = open(&bytes, target);
    assert_eq!(text(clean.model(), clean.model().slides()[0]), TEXT[2]);
    assert_eq!(doc.snapshot().unwrap().version(), source.version());
    assert!(doc.needs_write(&source).unwrap());
}

#[test]
fn a_linked_transition_sound_is_reported_for_its_selected_page_only() {
    use eoc::model::TransitionSound;
    let mut session = Session::default();
    let id = session.create(Odp(V1_4)).unwrap();
    let doc = session.document(id).unwrap();
    let initial = doc.snapshot().unwrap();
    let a = initial.model().slides()[0];
    let source = doc
        .edit(initial.version(), |tx| {
            tx.insert_on_slide(a, drawing(TEXT[0]))?;
            tx.set_slide_sound(
                a,
                Some(TransitionSound::Play {
                    name: String::new(),
                    source: MediaSource::local("EOC.wav".into())?,
                    looped: false,
                }),
            )?;
            let b = tx.insert_slide(1)?;
            tx.insert_on_slide(b, drawing(TEXT[1]))?;
            Ok(())
        })
        .unwrap();
    let b = source.model().slides()[1];
    let plan = session
        .plan_slide_range(&source, &[a, b], Odp(V1_4), Default::default())
        .unwrap();
    assert_eq!(
        plan.dependencies(),
        [SlideDependency {
            slide: a,
            object: None,
            kind: SlideDependencyKind::ExternalMedia,
        }]
    );
    assert_eq!(plan.encode(), Err(FileError::Unrepresentable));
    let clean = session
        .plan_slide_range(&source, &[b], Odp(V1_4), Default::default())
        .unwrap();
    assert!(clean.dependencies().is_empty());
    let (_, _, copy) = open(&clean.encode().unwrap(), Odp(V1_4));
    assert_eq!(
        copy.model().slide_sound(copy.model().slides()[0]).unwrap(),
        None
    );
}
