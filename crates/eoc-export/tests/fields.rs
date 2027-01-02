#[path = "support/places.rs"]
mod places;
#[path = "support/plain.rs"]
mod plain;
use std::{collections::BTreeMap, fmt::Write, num::NonZeroU32, ops::Range};

use eoc_doc::{
    FieldCommand, FieldId, OutputPage, Pagination, PaginationError, PrintOptions, ReferenceError,
    ReviewView, paginate, reference_index, refresh_fields,
};
use eoc_export::{DocumentOutput, OutputError, PageSelection};
use eoc_model::{
    BodyField, Break, Document, EMU_PER_PT, EditTarget, Model, Object, ObjectId, ParagraphFlow,
    ParagraphFormat, ParagraphProperties, ReferenceKind, Section, Snapshot, TextReference,
};
use eoc_text::{Fonts, TextStyle};

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    let font = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice();
    fonts.add_embedded(font.into()).unwrap();
    fonts
}

fn options() -> PrintOptions {
    PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    }
}

fn id(paragraph: ObjectId, index: usize) -> FieldId {
    FieldId { paragraph, index }
}

fn field(bytes: Range<usize>, instruction: &str, locked: bool) -> TextReference {
    TextReference {
        bytes,
        kind: ReferenceKind::Field(BodyField {
            instruction: instruction.into(),
            locked,
            dirty: true,
        }),
    }
}

fn bookmark(bytes: Range<usize>) -> TextReference {
    TextReference {
        bytes,
        kind: ReferenceKind::Bookmark("_A".into()),
    }
}

fn properties(page: bool, references: Vec<TextReference>) -> ParagraphProperties {
    ParagraphProperties {
        flow: ParagraphFlow {
            page_break_before: page.then_some(true),
            ..ParagraphFlow::default()
        },
        references,
        ..ParagraphProperties::default()
    }
}

fn paragraph(model: &mut Model, value: &str, properties: ParagraphProperties) -> ObjectId {
    let id = model.insert(Object::Paragraph(value.into())).unwrap();
    model.set_paragraph_properties(id, properties).unwrap();
    id
}

fn text(snapshot: &Snapshot, paragraph: ObjectId) -> &str {
    EditTarget::Object(paragraph)
        .text(snapshot.model())
        .unwrap()
}

fn references(snapshot: &Snapshot, paragraph: ObjectId) -> &[TextReference] {
    &snapshot
        .model()
        .paragraph_properties(paragraph)
        .unwrap()
        .references
}

const CACHED: &str = "1/99/97/A0/99/88";
const UPDATED: &str = "1/100/97/A1/100/88";
const TOC: &str = r#"TOC \o "1-1" \h \z"#;

struct Report {
    document: Document,
    before: Snapshot,
    after: Snapshot,
    contents: ObjectId,
    summary: ObjectId,
    locked: ObjectId,
    revision: ObjectId,
    heading: ObjectId,
    tail: ObjectId,
}

fn report() -> Report {
    let mut model = Model::default();
    let contents = paragraph(
        &mut model,
        "X\t99",
        properties(
            false,
            vec![
                field(0..4, TOC, false),
                TextReference {
                    bytes: 0..1,
                    kind: ReferenceKind::Hyperlink("#_A".into()),
                },
                field(2..4, r"PAGEREF _A \h", false),
            ],
        ),
    );
    let summary = paragraph(
        &mut model,
        CACHED,
        properties(
            false,
            vec![
                field(0..1, "PAGE", false),
                field(2..4, "NUMPAGES", false),
                field(5..7, "SECTIONPAGES", false),
                field(8..10, r"REF _A \h", false),
                field(11..13, r"PAGEREF _A \h", false),
                field(14..16, "NUMPAGES", true),
            ],
        ),
    );
    // A locked result also protects its unresolved nested field.
    let locked = paragraph(
        &mut model,
        "9/77",
        properties(
            false,
            vec![
                field(0..4, "REF _A", true),
                field(2..4, "PAGEREF _B", false),
            ],
        ),
    );
    for page in 2..=97 {
        paragraph(&mut model, &page.to_string(), properties(true, vec![]));
    }
    let revision = paragraph(
        &mut model,
        "98X",
        ParagraphProperties {
            section: Some(Box::new(Section::default())),
            ..ParagraphProperties::default()
        },
    );
    let heading = paragraph(
        &mut model,
        "A0",
        properties(
            true,
            vec![bookmark(0..2), field(1..2, r"SEQ X \s 1", false)],
        ),
    );
    model
        .set_paragraph_format(
            heading,
            ParagraphFormat {
                heading_level: NonZeroU32::new(1),
                ..ParagraphFormat::default()
            },
        )
        .unwrap();
    // PAGE and its parent PAGEREF share the same displayed digits on the target page.
    let tail = paragraph(
        &mut model,
        "99/99/2",
        properties(
            false,
            vec![
                field(0..2, "PAGEREF _A", false),
                field(0..2, "PAGE", false),
                field(3..5, "NUMPAGES", false),
                field(6..7, "SECTIONPAGES", false),
            ],
        ),
    );
    let position = model.order().iter().position(|&p| p == heading).unwrap();
    let document = Document::new(model).unwrap();
    let before = document
        .track_text(
            document.snapshot().unwrap().version(),
            revision,
            2..3,
            "Y",
            "EOC",
            Some(1234),
        )
        .unwrap();
    let after = document
        .edit(before.version(), |tx| {
            let inserted = tx.insert(Object::Paragraph("99".into()))?;
            tx.set_paragraph_properties(inserted, properties(true, vec![]))?;
            tx.move_to(inserted, position)
        })
        .unwrap();
    Report {
        document,
        before,
        after,
        contents,
        summary,
        locked,
        revision,
        heading,
        tail,
    }
}

fn token<'a>(record: &'a str, key: &str) -> &'a str {
    record
        .split_once(key)
        .unwrap()
        .1
        .split_ascii_whitespace()
        .next()
        .unwrap()
}

// Follow the actual page tree and selected text operators, including the tab in the TOC.
fn verify_pdf(bytes: &[u8], preview: &[OutputPage]) {
    let bytes = plain::plain(bytes);
    assert!(bytes.starts_with(b"%PDF-1.7\n%"));
    let objects: BTreeMap<_, _> = std::str::from_utf8(&bytes[15..])
        .unwrap()
        .split("\nendobj\n")
        .filter_map(|part| part.split_once(" 0 obj\n"))
        .collect();
    let tree = objects
        .values()
        .find(|s| s.contains("/Type /Pages "))
        .unwrap();
    let kids: Vec<_> = tree
        .split_once("/Kids [")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0
        .split_ascii_whitespace()
        .collect();
    assert_eq!(kids.len(), preview.len() * 3);
    let destination = format!("/Dest [{} 0 R /XYZ ", kids[kids.len() - 3]);
    let link = objects
        .values()
        .find(|s| s.contains("/Subtype /Link "))
        .unwrap();
    assert!(link.contains(&format!("/P {} 0 R ", kids[0])));
    assert!(link.contains(&destination));
    let emu = |value: &str| (value.parse::<f64>().unwrap() * EMU_PER_PT as f64).round() as i64;
    for (child, expected) in kids.as_chunks::<3>().0.iter().zip(preview) {
        assert_eq!(child[1..], ["0", "R"]);
        let page = objects[child[0]];
        let stream = objects[token(page, "/Contents ")];
        let mut glyphs = expected.lines.iter().flat_map(|line| {
            let clusters = line.line.clusters.iter();
            let starts = places::starts(
                expected.width,
                clusters.clone().map(|c| {
                    let look = (c.font, c.x_size_emu, c.size_emu);
                    let drawn = c.glyphs.iter().map(|glyph| glyph.x_advance).sum();
                    let place = [line.x + c.start, c.advance, c.x_size_emu, drawn];
                    (place, &line.text[c.bytes.clone()], look, c.rtl)
                }),
            );
            clusters
                .zip(starts)
                .map(move |(cluster, start)| (line, cluster, start))
        });
        let mut map = "";
        for op in stream.lines() {
            if op.ends_with(" Tf") {
                let name = op.split_ascii_whitespace().next().unwrap();
                let font = objects[token(page, &format!("{name} "))];
                map = objects[token(font, "/ToUnicode ")];
            } else if op.ends_with(" Tj") {
                let fields: Vec<_> = op.split_ascii_whitespace().collect();
                let (line, cluster, start) = glyphs.next().unwrap();
                let value = &line.text[cluster.bytes.clone()];
                let mut mapping = format!("{} <", fields[7]);
                for unit in value.encode_utf16() {
                    write!(mapping, "{unit:04X}").unwrap();
                }
                mapping.push('>');
                assert!(map.lines().any(|row| row == mapping));
                assert_eq!(fields[6], "Tm");
                assert_eq!(emu(fields[4]), start);
                let down = places::baseline(
                    line.baseline,
                    line.line.ascent,
                    line.line.thickness,
                    expected.height,
                );
                assert_eq!(emu(fields[5]), expected.height - down);
            }
        }
        assert!(glyphs.next().is_none());
    }
}

fn verify_layout(pages: &[OutputPage], fresh: &[OutputPage]) {
    assert_eq!(pages.len(), fresh.len());
    for (page, full) in pages.iter().zip(fresh) {
        assert_eq!(page, full, "{}", full.physical);
    }
}

fn verify_incremental(
    cache: &mut Pagination,
    faces: &mut Fonts,
    settings: &PrintOptions,
    fresh: &DocumentOutput<'_>,
) {
    let selection = PageSelection::default();
    let expected = fresh.select(&selection).unwrap();
    let snapshot = expected.snapshot();
    // A print-only refresh has already produced its own snapshot.
    let ordinary = PrintOptions {
        update_fields: false,
        ..settings.clone()
    };
    verify_layout(
        cache.finish(snapshot, faces, &ordinary).unwrap(),
        fresh.preview(),
    );
    let output = DocumentOutput::from_pagination(cache, snapshot, faces, &ordinary).unwrap();
    verify_layout(output.preview(), fresh.preview());
    assert_eq!(output.metrics(), fresh.metrics());
    assert_eq!(output.statistics().unwrap(), fresh.statistics().unwrap());
    let job = output.select(&selection).unwrap();
    assert_eq!(job.snapshot().version(), snapshot.version());
    assert_eq!(job.snapshot().content_id(), snapshot.content_id());
    assert_eq!(job.pages().len(), expected.pages().len());
    for ((&page, preview), &full) in job
        .pages()
        .iter()
        .zip(output.preview())
        .zip(expected.pages())
    {
        assert!(std::ptr::eq(page, preview));
        assert_eq!(page, full, "{}", full.physical);
    }
    let pdf = job.pdf(&mut || false).unwrap();
    verify_pdf(&pdf, fresh.preview());
    assert!(pdf == expected.pdf(&mut || false).unwrap());
    let refresh = PrintOptions {
        update_fields: true,
        ..ordinary
    };
    assert!(DocumentOutput::from_pagination(cache, snapshot, faces, &refresh).is_err());
}

fn compare_report(
    cache: &mut Pagination,
    faces: &mut Fonts,
    snapshot: &Snapshot,
    settings: &PrintOptions,
) {
    assert!(!settings.update_fields);
    let mut cold = fonts();
    let fresh = DocumentOutput::new(snapshot, &mut cold, settings).unwrap();
    verify_incremental(cache, faces, settings, &fresh);
}

fn verify_report(pages: &[OutputPage], view: ReviewView, updated: bool) {
    let total = pages.len();
    assert!(matches!(total, 99 | 100));
    assert!(!updated || total == 100);
    for (i, page) in pages.iter().enumerate() {
        let number = i + 1;
        assert_eq!(page.physical as usize, number);
        assert_eq!(page.displayed, number.to_string());
        assert_eq!(
            page.in_section as usize,
            if number > 97 { number - 97 } else { number }
        );
        let actual: String = page
            .lines
            .iter()
            .map(|line| &line.text[line.line.bytes.clone()])
            .collect();
        let expected = match number {
            1 if updated => format!("A1\t100{UPDATED}9/77"),
            1 => format!("X\t99{CACHED}9/77"),
            98 => match view {
                ReviewView::Original => "98X",
                ReviewView::Final => "98Y",
                ReviewView::Markup => "98XY",
            }
            .to_owned(),
            n if n == total && updated => "A1100/100/3".into(),
            n if n == total => "A099/99/2".into(),
            _ => number.to_string(),
        };
        assert_eq!(actual, expected, "{number}");
    }
}

fn verify_locked(report: &Report, snapshot: &Snapshot) {
    let original = &report.after;
    assert_eq!(text(snapshot, report.locked), "9/77");
    assert_eq!(
        references(snapshot, report.locked),
        references(original, report.locked)
    );
    let locked = &references(snapshot, report.summary)[5];
    assert_eq!(locked.kind, references(original, report.summary)[5].kind);
    assert_eq!(&text(snapshot, report.summary)[locked.bytes.clone()], "88");
    let index = reference_index(snapshot.model()).unwrap();
    assert_eq!(index.parents[&id(report.locked, 1)], id(report.locked, 0));
    assert_eq!(index.parents[&id(report.tail, 1)], id(report.tail, 0));
    assert_eq!(
        index.parents[&id(report.contents, 2)],
        id(report.contents, 0)
    );
}

fn verify_updated(report: &Report, snapshot: &Snapshot) {
    assert_eq!(text(snapshot, report.contents), "A1\t100");
    assert_eq!(text(snapshot, report.summary), UPDATED);
    assert_eq!(text(snapshot, report.heading), "A1");
    assert_eq!(text(snapshot, report.tail), "100/100/3");
    verify_locked(report, snapshot);
    let original = &report.after;
    for paragraph in [report.contents, report.summary, report.tail, report.heading] {
        let old = references(original, paragraph);
        let new = references(snapshot, paragraph);
        assert_eq!(old.len(), new.len());
        for (before, after) in old.iter().zip(new) {
            let mut kind = before.kind.clone();
            if let ReferenceKind::Field(body) = &mut kind
                && !body.locked
            {
                body.dirty = false;
            }
            assert_eq!(after.kind, kind);
        }
    }
    let contents = references(snapshot, report.contents);
    assert_eq!(contents[0].bytes, 0..6);
    assert_eq!(contents[1].bytes, 0..2);
    assert_eq!(contents[2].bytes, 3..6);
    let tail = references(snapshot, report.tail);
    assert_eq!(tail[0].bytes, 0..3);
    assert_eq!(tail[1].bytes, 0..3);
    assert_eq!(tail[2].bytes, 4..7);
    assert_eq!(tail[3].bytes, 8..9);
    let summary = references(snapshot, report.summary);
    assert_eq!(summary[3].bytes, 9..11);
    assert_eq!(summary[4].bytes, 12..15);
}

#[test]
fn cached_and_private_printing_survive_the_hundredth_page_and_review_switches() {
    let report = report();
    let mut faces = fonts();
    let mut cache = Pagination::default();
    let ordinary = options();
    assert!(DocumentOutput::from_pagination(&cache, &report.before, &faces, &ordinary).is_err());
    let previous = paginate(&report.before, &mut fonts(), &ordinary).unwrap();
    assert_eq!(previous.len(), 99);
    verify_report(&previous, ReviewView::Final, false);
    compare_report(&mut cache, &mut faces, &report.before, &ordinary);
    let after = &report.after;
    assert!(DocumentOutput::from_pagination(&cache, after, &faces, &ordinary).is_err());
    compare_report(&mut cache, &mut faces, after, &ordinary);
    let original = PrintOptions {
        review: ReviewView::Original,
        ..ordinary.clone()
    };
    assert!(DocumentOutput::from_pagination(&cache, after, &faces, &original).is_err());
    let mut replacement = fonts();
    assert!(DocumentOutput::from_pagination(&cache, after, &replacement, &ordinary).is_ok());
    replacement.alias("EOC-Latn", "EOC-Absent").unwrap();
    assert!(DocumentOutput::from_pagination(&cache, after, &replacement, &ordinary).is_err());
    let refresh = PrintOptions {
        update_fields: true,
        ..ordinary.clone()
    };
    let cached = cache.finish(after, &mut faces, &refresh).unwrap();
    verify_layout(cached, &paginate(after, &mut fonts(), &refresh).unwrap());
    verify_report(cached, ReviewView::Final, false);
    assert!(DocumentOutput::from_pagination(&cache, after, &faces, &refresh).is_err());
    let revisions = after.model().revisions(report.revision).unwrap();
    assert_eq!(revisions.len(), 2);
    for update_fields in [false, true] {
        for (review, print_revisions, effective) in [
            (ReviewView::Original, false, ReviewView::Original),
            (ReviewView::Markup, false, ReviewView::Markup),
            (ReviewView::Final, true, ReviewView::Markup),
            (ReviewView::Final, false, ReviewView::Final),
        ] {
            let settings = PrintOptions {
                review,
                print_revisions,
                update_fields,
                ..options()
            };
            let mut cold = fonts();
            let output = DocumentOutput::new(after, &mut cold, &settings).unwrap();
            let preview = output.preview();
            assert_eq!(preview.len(), 100);
            verify_report(preview, effective, update_fields);
            let job = output.select(&PageSelection::default()).unwrap();
            assert_eq!(job.pages().len(), preview.len());
            for (&page, same) in job.pages().iter().zip(preview) {
                assert!(std::ptr::eq(page, same));
            }
            let printed = job.snapshot();
            if update_fields {
                assert_ne!(printed.content_id(), after.content_id());
                verify_updated(&report, printed);
            } else {
                assert_eq!(printed.content_id(), after.content_id());
                assert_eq!(text(printed, report.summary), CACHED);
                assert_eq!(text(printed, report.tail), "99/99/2");
                verify_locked(&report, printed);
            }
            assert_eq!(
                printed.model().revisions(report.revision).unwrap(),
                revisions
            );
            let full = paginate(printed, &mut fonts(), &settings).unwrap();
            verify_layout(preview, &full);
            verify_incremental(&mut cache, &mut faces, &settings, &output);
            if update_fields {
                let source = PrintOptions {
                    update_fields: false,
                    ..settings
                };
                assert!(DocumentOutput::from_pagination(&cache, after, &faces, &source).is_err());
            }
            let current = report.document.snapshot().unwrap();
            assert_eq!(current.version(), after.version());
            assert_eq!(current.content_id(), after.content_id());
            assert_eq!(
                current.model().revisions(report.revision).unwrap(),
                revisions
            );
            assert_eq!(text(&current, report.summary), CACHED);
            assert_eq!(text(&current, report.contents), "X\t99");
        }
    }
    let undone = report.document.undo(after.version()).unwrap();
    assert_eq!(undone.content_id(), report.before.content_id());
    compare_report(&mut cache, &mut faces, &undone, &ordinary);
    verify_layout(
        &paginate(&undone, &mut faces, &options()).unwrap(),
        &previous,
    );
    let restored = report.document.redo(undone.version()).unwrap();
    assert_eq!(restored.content_id(), after.content_id());
    assert_eq!(text(&restored, report.tail), "99/99/2");
    compare_report(&mut cache, &mut faces, &restored, &ordinary);
}

#[test]
fn contents_page_numbers_reference_refresh_and_rebuild_are_distinct_undoable_commands() {
    let report = report();
    let doc = &report.document;
    let mut faces = fonts();
    let mut cache = Pagination::default();
    let settings = options();
    let toc = id(report.contents, 0);
    let after = &report.after;
    compare_report(&mut cache, &mut faces, &report.before, &settings);
    compare_report(&mut cache, &mut faces, after, &settings);
    let unchanged = refresh_fields(
        doc,
        after,
        &mut faces,
        &settings,
        FieldCommand::Update(&[id(report.locked, 1), id(report.summary, 5)]),
    )
    .unwrap();
    assert_eq!(unchanged.version(), after.version());
    verify_locked(&report, &unchanged);
    compare_report(&mut cache, &mut faces, &unchanged, &settings);
    let numbers = refresh_fields(
        doc,
        after,
        &mut faces,
        &settings,
        FieldCommand::ContentsPages(toc),
    )
    .unwrap();
    assert_eq!(text(&numbers, report.contents), "X\t100");
    let entries = references(&numbers, report.contents);
    assert_eq!(entries[0].bytes, 0..5);
    assert_eq!(entries[1].bytes, 0..1);
    assert_eq!(entries[2].bytes, 2..5);
    assert!(matches!(&entries[2].kind, ReferenceKind::Field(body) if !body.dirty));
    assert_eq!(text(&numbers, report.summary), CACHED);
    assert_eq!(text(&numbers, report.tail), "99/99/2");
    verify_locked(&report, &numbers);
    compare_report(&mut cache, &mut faces, &numbers, &settings);

    let index = reference_index(numbers.model()).unwrap();
    let ids: Vec<_> = index
        .fields
        .into_iter()
        .filter(|field| *field != toc)
        .collect();
    let updated = refresh_fields(
        doc,
        &numbers,
        &mut faces,
        &settings,
        FieldCommand::Update(&ids),
    )
    .unwrap();
    assert_eq!(text(&updated, report.contents), "X\t100");
    assert_eq!(text(&updated, report.summary), UPDATED);
    assert_eq!(text(&updated, report.heading), "A1");
    assert_eq!(text(&updated, report.tail), "100/100/3");
    verify_locked(&report, &updated);
    compare_report(&mut cache, &mut faces, &updated, &settings);
    let rebuilt = refresh_fields(
        doc,
        &updated,
        &mut faces,
        &settings,
        FieldCommand::RebuildContents(toc),
    )
    .unwrap();
    verify_updated(&report, &rebuilt);
    compare_report(&mut cache, &mut faces, &rebuilt, &settings);
    let full = paginate(&rebuilt, &mut fonts(), &settings).unwrap();
    verify_report(&full, ReviewView::Final, true);
    let private = DocumentOutput::new(
        after,
        &mut faces,
        &PrintOptions {
            update_fields: true,
            ..settings.clone()
        },
    )
    .unwrap();
    verify_layout(private.preview(), &full);
    let mut current = rebuilt.clone();
    for previous in [&updated, &numbers, after, &report.before] {
        current = doc.undo(current.version()).unwrap();
        assert_eq!(current.content_id(), previous.content_id());
        assert_eq!(
            text(&current, report.contents),
            text(previous, report.contents)
        );
        assert_eq!(
            references(&current, report.summary),
            references(previous, report.summary)
        );
        verify_locked(&report, &current);
        compare_report(&mut cache, &mut faces, &current, &settings);
    }
    for next in [after, &numbers, &updated, &rebuilt] {
        current = doc.redo(current.version()).unwrap();
        assert_eq!(current.content_id(), next.content_id());
        for p in [report.contents, report.summary, report.heading, report.tail] {
            assert_eq!(text(&current, p), text(next, p));
            assert_eq!(references(&current, p), references(next, p));
        }
        verify_locked(&report, &current);
        compare_report(&mut cache, &mut faces, &current, &settings);
    }
    verify_updated(&report, &current);
}

#[test]
fn page_and_pageref_use_the_actual_byte_position_within_a_split_paragraph() {
    let mut model = Model::default();
    let first = paragraph(
        &mut model,
        "0/0",
        ParagraphProperties {
            section: Some(Box::new(Section {
                number_start: Some(99),
                ..Section::default()
            })),
            references: vec![
                field(0..1, "PAGEREF _A", false),
                field(2..3, "REF _A", false),
            ],
            ..ParagraphProperties::default()
        },
    );
    let split = paragraph(
        &mut model,
        "0\n0/0",
        ParagraphProperties {
            breaks: vec![(1, Break::Page)],
            references: vec![
                field(0..1, "PAGE", false),
                bookmark(2..3),
                field(2..3, "PAGE", false),
                field(4..5, "NUMPAGES", false),
            ],
            ..ParagraphProperties::default()
        },
    );
    let document = Document::new(model).unwrap();
    let before = document.snapshot().unwrap();
    let ids = reference_index(before.model()).unwrap().fields;
    let snapshot = refresh_fields(
        &document,
        &before,
        &mut fonts(),
        &options(),
        FieldCommand::Update(&ids),
    )
    .unwrap();
    assert_eq!(text(&snapshot, first), "100/100");
    assert_eq!(text(&snapshot, split), "99\n100/2");
    assert_eq!(references(&snapshot, split)[1], bookmark(3..6));
    assert_eq!(
        snapshot.model().paragraph_properties(split).unwrap().breaks,
        [(2, Break::Page)]
    );
    let pages = paginate(&snapshot, &mut fonts(), &options()).unwrap();
    assert_eq!(pages.len(), 2);
    assert_eq!(pages[0].displayed, "99");
    assert_eq!(pages[1].displayed, "100");
    assert_eq!(pages[1].lines[0].source, Some(3..8));
    let undone = document.undo(snapshot.version()).unwrap();
    assert_eq!(undone.content_id(), before.content_id());
}

#[test]
fn broken_bookmarks_are_located_only_when_evaluated_and_leave_no_partial_update() {
    for code in ["REF _B", "PAGEREF _B"] {
        let mut model = Model::default();
        let p = paragraph(
            &mut model,
            "9/77",
            properties(
                false,
                vec![field(0..1, "PAGE", false), field(2..4, code, false)],
            ),
        );
        let doc = Document::new(model).unwrap();
        let snapshot = doc.snapshot().unwrap();
        let mut faces = fonts();
        let settings = options();
        let output = DocumentOutput::new(&snapshot, &mut faces, &settings).unwrap();
        assert_eq!(output.preview()[0].lines[0].text.as_ref(), "9/77");
        let error = PaginationError::Reference(ReferenceError::MissingBookmark {
            field: id(p, 1),
            name: "_B".into(),
        });
        let result = refresh_fields(
            &doc,
            &snapshot,
            &mut faces,
            &settings,
            FieldCommand::Update(&[id(p, 0), id(p, 1)]),
        );
        assert_eq!(result.err(), Some(error.clone()));
        let updated = PrintOptions {
            update_fields: true,
            ..settings
        };
        assert!(matches!(
            DocumentOutput::new(&snapshot, &mut faces, &updated),
            Err(OutputError::Pagination(actual)) if actual == error
        ));
        assert_eq!(doc.snapshot().unwrap().version(), snapshot.version());
        assert!(!doc.can_undo(snapshot.version()).unwrap());
        let partial = refresh_fields(
            &doc,
            &snapshot,
            &mut faces,
            &updated,
            FieldCommand::Update(&[id(p, 0)]),
        )
        .unwrap();
        assert_eq!(text(&partial, p), "1/77");
        assert_eq!(references(&partial, p)[1], references(&snapshot, p)[1]);
    }
}

#[test]
fn unlocked_contents_rebuilds_around_a_locked_page_result_without_clearing_its_dirty_flag() {
    let report = report();
    let doc = &report.document;
    let mut cache = Pagination::default();
    let mut faces = fonts();
    let settings = options();
    compare_report(&mut cache, &mut faces, &report.after, &settings);
    let p = report.contents;
    let mut properties = report
        .after
        .model()
        .paragraph_properties(p)
        .unwrap()
        .clone();
    let child = field(2..4, r"PAGEREF _A \h", true);
    properties.references[2] = child.clone();
    let locked = doc
        .edit(report.after.version(), |tx| {
            tx.set_paragraph_properties(p, properties)
        })
        .unwrap();
    compare_report(&mut cache, &mut faces, &locked, &settings);
    let numbers = refresh_fields(
        doc,
        &locked,
        &mut faces,
        &settings,
        FieldCommand::ContentsPages(id(p, 0)),
    )
    .unwrap();
    assert_eq!(text(&numbers, p), "X\t99");
    assert_eq!(references(&numbers, p)[2], child);
    compare_report(&mut cache, &mut faces, &numbers, &settings);
    let rebuilt = refresh_fields(
        doc,
        &numbers,
        &mut faces,
        &settings,
        FieldCommand::RebuildContents(id(p, 0)),
    )
    .unwrap();
    assert_eq!(text(&rebuilt, p), "A0\t99");
    let moved = TextReference {
        bytes: 3..5,
        ..child
    };
    assert_eq!(references(&rebuilt, p)[2], moved);
    compare_report(&mut cache, &mut faces, &rebuilt, &settings);
    let mut cold = fonts();
    let refresh = PrintOptions {
        update_fields: true,
        ..settings.clone()
    };
    let output = DocumentOutput::new(&rebuilt, &mut cold, &refresh).unwrap();
    let job = output.select(&PageSelection::default()).unwrap();
    assert_eq!(text(job.snapshot(), p), "A1\t99");
    assert_eq!(references(job.snapshot(), p)[2], moved);
    assert_eq!(text(job.snapshot(), report.tail), "100/100/3");
    verify_incremental(&mut cache, &mut faces, &refresh, &output);
    assert_eq!(doc.snapshot().unwrap().content_id(), rebuilt.content_id());
    let undone = doc.undo(rebuilt.version()).unwrap();
    assert_eq!(undone.content_id(), numbers.content_id());
    assert_eq!(references(&undone, p), references(&numbers, p));
    compare_report(&mut cache, &mut faces, &undone, &settings);
    let redone = doc.redo(undone.version()).unwrap();
    assert_eq!(redone.content_id(), rebuilt.content_id());
    assert_eq!(references(&redone, p)[2], moved);
    compare_report(&mut cache, &mut faces, &redone, &settings);
}
