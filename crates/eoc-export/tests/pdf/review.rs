use super::*;
use eoc_model::{CommentReply, Page, Section};
use std::collections::BTreeSet;

fn verify_rectangles(file: &File<'_>, index: usize, page: &OutputPage) {
    let stream = file.stream(field(file.objects[&file.pages[index]], "/Contents "));
    let mut expected = page.rects.iter();
    let mut color = [0; 3];
    for line in stream.lines() {
        if let Some(rgb) = line.strip_suffix(" rg") {
            let mut values = rgb.split_ascii_whitespace();
            color = std::array::from_fn(|_| {
                (values.next().unwrap().parse::<f64>().unwrap() * 255.0).round() as u8
            });
            assert!(values.next().is_none());
        }
        let Some(coords) = line.strip_suffix(" re f") else {
            continue;
        };
        let mut values = coords.split_ascii_whitespace();
        let found: [i64; 4] = std::array::from_fn(|_| {
            (values.next().unwrap().parse::<f64>().unwrap() * EMU_PER_PT as f64).round() as i64
        });
        assert!(values.next().is_none());
        let rect = expected.next().unwrap();
        let place = [rect.x, rect.y, rect.width, rect.height];
        let place = places::rectangle(place, [page.width, page.height]);
        assert_eq!((found, color), (place, rect.color));
    }
    assert!(expected.next().is_none());
}

// Check unused character mappings as well as the characters reached from PDF text operators.
fn mapped_characters(file: &File<'_>) -> BTreeSet<char> {
    let mut mapped = BTreeSet::new();
    for object in file.objects.values() {
        for block in object.split(" beginbfchar\n").skip(1) {
            let (items, _) = block.split_once("endbfchar").unwrap();
            for item in items.lines() {
                let hex = item.split_ascii_whitespace().nth(1).unwrap();
                mapped.extend(utf16(&hex[1..hex.len() - 1]).chars());
            }
        }
    }
    mapped
}

fn verify(output: &DocumentOutput<'_>, selection: &PageSelection, expected: &[&str]) -> Vec<u8> {
    let job = output.select(selection).unwrap();
    let bytes = job.pdf(&mut || false).unwrap();
    let file = File::open(&bytes);
    assert_eq!(job.pages().len(), expected.len());
    assert_eq!(file.pages.len(), expected.len());
    assert_eq!(
        mapped_characters(&file),
        expected
            .iter()
            .flat_map(|s| s.chars())
            .collect::<BTreeSet<_>>()
    );
    for (index, (&page, &text)) in job.pages().iter().zip(expected).enumerate() {
        assert!(std::ptr::eq(
            page,
            &output.preview()[page.physical as usize - 1]
        ));
        assert_eq!(file.verify(index, page), text);
        verify_rectangles(&file, index, page);
        let stream = file.stream(field(file.objects[&file.pages[index]], "/Contents "));
        let actual: Vec<_> = stream
            .split("/ActualText <FEFF")
            .skip(1)
            .map(|s| utf16(s.split_once('>').unwrap().0))
            .collect();
        let logical: Vec<_> = page
            .lines
            .iter()
            .filter(|l| l.line.clusters.iter().any(|c| c.rtl))
            .map(|l| &l.text[l.line.bytes.clone()])
            .collect();
        assert_eq!(actual, logical);
    }
    bytes
}

fn hide(model: &mut Model, id: ObjectId, bytes: std::ops::Range<usize>) {
    model
        .set_text_format(
            id,
            bytes,
            Format {
                hidden: Some(true),
                ..Format::default()
            },
        )
        .unwrap();
}

#[test]
fn hidden_link_and_deleted_text_follow_the_view_in_glyphs_actual_text_and_navigation() {
    let mut model = Model::default();
    let id = paragraph(
        &mut model,
        "Aא中בDE",
        vec![
            TextReference {
                bytes: 3..6,
                kind: ReferenceKind::Bookmark("P1".into()),
            },
            TextReference {
                bytes: 3..6,
                kind: ReferenceKind::Hyperlink("https://example.invalid/".into()),
            },
        ],
    );
    hide(&mut model, id, 3..6);
    let doc = Document::new(model).unwrap();
    let snapshot = doc
        .track_text(
            doc.snapshot().unwrap().version(),
            id,
            8..9,
            "F",
            "EOC",
            Some(0),
        )
        .unwrap();
    let revisions = snapshot.model().revisions(id).unwrap();
    assert_eq!(revisions.len(), 2);
    let mut fonts = fonts();
    let mut markup = None;
    for (review, print_revisions, show_hidden, expected) in [
        (ReviewView::Original, false, false, "AאבDE"),
        (ReviewView::Final, false, false, "AאבFE"),
        (ReviewView::Markup, false, false, "AאבDFE"),
        (ReviewView::Original, true, false, "AאבDFE"),
        (ReviewView::Final, false, true, "Aא中בFE"),
        (ReviewView::Final, false, false, "AאבFE"),
    ] {
        let opts = PrintOptions {
            review,
            print_revisions,
            show_hidden,
            ..options()
        };
        let output = DocumentOutput::new(&snapshot, &mut fonts, &opts).unwrap();
        assert_eq!(output.preview().len(), 1);
        let page = &output.preview()[0];
        assert!(page.lines.iter().all(|l| l.text.as_ref() == expected));
        let bytes = verify(&output, &PageSelection::default(), &[expected]);
        let bytes = super::plain::plain(&bytes);
        let source = std::str::from_utf8(&bytes[15..]).unwrap();
        assert!(source.contains("/ActualText <FEFF"));
        for token in [
            "/Outlines ",
            "/Title <FEFF00500031>",
            "/Subtype /Link ",
            "/URI <",
        ] {
            assert_eq!(source.contains(token), show_hidden);
        }
        if opts.review_view() == ReviewView::Markup {
            let area = page.review_area.unwrap();
            let changed: Vec<_> = page.lines.iter().filter(|l| l.revision.is_some()).collect();
            assert_eq!(changed.len(), 2);
            assert_eq!(changed[0].revision, Some(revisions[0].id));
            assert_eq!(changed[1].revision, Some(revisions[1].id));
            assert!(changed[0].source.is_none());
            assert_eq!(changed[1].source, Some(8..9));
            assert!(
                page.rects
                    .iter()
                    .any(|r| r.x >= area.left && r.x + r.width <= area.right)
            );
            for line in changed {
                let top = line.baseline - line.line.ascent;
                let y = top
                    + if line.source.is_none() {
                        line.line.thickness / 2
                    } else {
                        line.line.thickness * 9 / 10
                    };
                assert!(
                    page.rects
                        .iter()
                        .any(|r| r.x == line.x && r.y == y && r.color == line.color)
                );
            }
            if print_revisions {
                assert_eq!(markup.as_ref(), Some(&bytes));
            } else {
                markup = Some(bytes);
            }
        } else {
            assert!(page.rects.is_empty() && page.review_area.is_none());
        }
    }
    let current = doc.snapshot().unwrap();
    assert_eq!(current.version(), snapshot.version());
    assert_eq!(current.content_id(), snapshot.content_id());
    assert_eq!(current.model().revisions(id).unwrap(), revisions);
}

#[test]
fn mirrored_balloon_continuations_follow_the_anchor_and_export_only_selected_visible_text() {
    let mut model = Model::default();
    let id = model.insert(Object::Paragraph("AXYB".into())).unwrap();
    model
        .set_paragraph_properties(
            id,
            ParagraphProperties {
                section: Some(Box::new(Section {
                    page: Page {
                        width: 4440,
                        height: 2094,
                        left: 720,
                        right: 720,
                        top: 720,
                        bottom: 720,
                        header: 240,
                        footer: 240,
                        mirror: true,
                        ..Page::default()
                    },
                    ..Section::default()
                })),
                ..ParagraphProperties::default()
            },
        )
        .unwrap();
    hide(&mut model, id, 2..3);
    let doc = Document::new(model).unwrap();
    let changed = doc
        .track_text(
            doc.snapshot().unwrap().version(),
            id,
            1..2,
            "Z",
            "EOC",
            Some(0),
        )
        .unwrap();
    let snapshot = doc
        .edit(changed.version(), |tx| {
            let note = tx.insert_comment(Comment {
                target: CommentTarget::Text {
                    paragraph: id,
                    bytes: 0..1,
                },
                author: "C".into(),
                created_unix_ms: 1,
                text: "P\nQ\nR".into(),
            })?;
            tx.reply_to_comment(
                note,
                CommentReply {
                    author: "D".into(),
                    created_unix_ms: 2,
                    text: "T".into(),
                    parent: None,
                },
            )?;
            tx.insert_comment(Comment {
                target: CommentTarget::Text {
                    paragraph: id,
                    bytes: 2..3,
                },
                author: "H".into(),
                created_unix_ms: 3,
                text: "J".into(),
            })?;
            Ok(())
        })
        .unwrap();
    let (note, _) = snapshot
        .model()
        .comments()
        .find(|(_, c)| c.author == "C")
        .unwrap();
    let mut fonts = fonts();
    let mut opts = PrintOptions {
        print_revisions: true,
        ..options()
    };
    let plain = DocumentOutput::new(&snapshot, &mut fonts, &opts).unwrap();
    assert_eq!(plain.preview().len(), 1);
    assert!(plain.preview()[0].balloons.is_empty());
    let without_comments = verify(&plain, &PageSelection::default(), &["AXZB"]);

    opts.comments = true;
    let output = DocumentOutput::new(&snapshot, &mut fonts, &opts).unwrap();
    let preview = output.preview();
    assert_eq!(preview.len(), 4);
    let expected = ["AXZBC\tP\n", "Q\n", "R", "D\tT"];
    let all = verify(&output, &PageSelection::default(), &expected);
    let anchor = preview[0].balloons[0].anchor;
    let first = &preview[0].lines[0];
    assert_eq!(first.source, Some(0..1));
    assert_eq!(anchor.left, first.x);
    assert_eq!(anchor.top, first.baseline - first.line.ascent);
    for page in preview {
        let area = page.review_area.unwrap();
        if page.physical.is_multiple_of(2) {
            assert_eq!(area.left, 0);
        } else {
            assert_eq!(area.right, page.width);
        }
        let [balloon] = page.balloons.as_slice() else {
            panic!()
        };
        assert_eq!(balloon.comment, note);
        assert_eq!(balloon.anchor_page, 1);
        assert_eq!(balloon.anchor, anchor);
        assert_eq!(balloon.reply, (page.physical == 4).then_some(0));
        let b = balloon.bounds;
        assert!(area.left <= b.left && b.right <= area.right);
        assert!(area.top <= b.top && b.bottom <= area.bottom);
        assert!(page.rects.iter().any(|r| r.x == b.left
            && r.y == b.top
            && r.width == b.right - b.left
            && r.height == b.bottom - b.top));
        for (index, line) in page.lines.iter().enumerate() {
            if balloon.lines.contains(&index) {
                let top = line.baseline - line.line.ascent;
                assert!(line.source.is_none() && line.revision.is_none());
                assert!(b.left <= line.x && line.x + line.line.advance <= b.right);
                assert!(b.top <= top && top + line.line.thickness <= b.bottom);
            } else {
                assert_eq!(page.physical, 1);
                assert!(line.x + line.line.advance <= area.left);
            }
        }
    }
    let reply = verify(
        &output,
        &PageSelection {
            ranges: std::iter::once(4..=4).collect(),
            ..PageSelection::default()
        },
        &["D\tT"],
    );
    assert_ne!(reply, all);
    verify(
        &output,
        &PageSelection {
            parity: PageParity::Odd,
            ..PageSelection::default()
        },
        &[expected[0], expected[2]],
    );
    assert_eq!(verify(&output, &PageSelection::default(), &expected), all);
    opts.comments = false;
    let restored = DocumentOutput::new(&snapshot, &mut fonts, &opts).unwrap();
    assert_eq!(
        verify(&restored, &PageSelection::default(), &["AXZB"]),
        without_comments
    );
    let current = doc.snapshot().unwrap();
    assert_eq!(current.version(), snapshot.version());
    assert_eq!(current.content_id(), snapshot.content_id());
    assert_eq!(current.model().comments().count(), 2);
    assert_eq!(
        current.model().comment_thread(note).unwrap().replies.len(),
        1
    );
}
