//! Acceptance flow A27: a page inserted near the end takes a document from 99 to 100 pages.

#[path = "../../eoc-export/tests/support/plain.rs"]
mod plain;
use eoc::doc::{
    FieldCommand, FieldId, OutputPage, Pagination, PrintOptions, ReviewView, paginate,
    refresh_fields,
};
use eoc::export::{DocumentOutput, PageSelection};
use eoc::model::{
    BodyField, Document, EditTarget, Model, Object, ObjectId, Page, ParagraphFlow, ParagraphFormat,
    ParagraphProperties, ReferenceKind, Section, Snapshot, TextReference,
};
use eoc::text::{Fonts, TextStyle};
use eoc::{FileError, Session};

type Result<T = ()> = std::result::Result<T, FileError>;

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    fonts
        .add_embedded(
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
                .as_slice()
                .into(),
        )
        .unwrap();
    fonts
}

fn options(review: ReviewView) -> PrintOptions {
    PrintOptions {
        review,
        default_style: TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    }
}

fn field(bytes: std::ops::Range<usize>, instruction: &str, locked: bool) -> TextReference {
    TextReference {
        bytes,
        kind: ReferenceKind::Field(BodyField {
            instruction: instruction.into(),
            locked,
            dirty: true,
        }),
    }
}

fn paged() -> ParagraphProperties {
    ParagraphProperties {
        flow: ParagraphFlow {
            page_break_before: Some(true),
            ..ParagraphFlow::default()
        },
        ..ParagraphProperties::default()
    }
}

struct Book {
    model: Model,
    contents: ObjectId,
    counts: ObjectId,
    last: ObjectId,
}

/// Contents on page 1, one paragraph on each other page and headings on pages 2, 60 and 99.
fn book() -> Result<Book> {
    let mut model = Model::default();
    let contents = model.insert(Object::Paragraph("C".into()))?;
    let page = Page {
        width: 6000,
        height: 6000,
        ..Page::default()
    };
    model.set_paragraph_properties(
        contents,
        ParagraphProperties {
            section: Some(Box::new(Section {
                page,
                ..Section::default()
            })),
            references: vec![field(0..1, "TOC", false)],
            ..ParagraphProperties::default()
        },
    )?;
    let mut last = contents;
    for number in 2..=99 {
        last = model.insert(Object::Paragraph(format!("P{number}")))?;
        model.set_paragraph_properties(last, paged())?;
        if matches!(number, 2 | 60 | 99) {
            model.set_paragraph_format(
                last,
                ParagraphFormat {
                    heading_level: std::num::NonZeroU32::new(1),
                    ..ParagraphFormat::default()
                },
            )?;
        }
    }
    let mut props = paged();
    props.references = vec![TextReference {
        bytes: 0..3,
        kind: ReferenceKind::Bookmark("End".into()),
    }];
    model.set_paragraph_properties(last, props)?;
    // Total, locked total, page of the last heading and its text.
    let counts = model.insert(Object::Paragraph("0 99 0 x".into()))?;
    model.set_paragraph_properties(
        counts,
        ParagraphProperties {
            references: vec![
                field(0..1, "NUMPAGES", false),
                field(2..4, "NUMPAGES", true),
                field(5..6, "PAGEREF End", false),
                field(7..8, "REF End", false),
            ],
            ..ParagraphProperties::default()
        },
    )?;
    Ok(Book {
        model,
        contents,
        counts,
        last,
    })
}

fn text(snapshot: &Snapshot, id: ObjectId) -> Result<String> {
    Ok(EditTarget::Object(id).text(snapshot.model())?.to_owned())
}

/// Page number and text of every line.
fn lines(pages: &[OutputPage]) -> Vec<(u32, String)> {
    pages
        .iter()
        .flat_map(|page| {
            page.lines.iter().map(|line| {
                let text = &line.text[line.line.bytes.clone()];
                (page.physical, text.to_owned())
            })
        })
        .collect()
}

/// The incremental result, a fresh one, the preview, the print job and the PDF are the same pages.
fn agree(cache: &mut Pagination, snapshot: &Snapshot, options: &PrintOptions, count: usize) {
    let mut faces = fonts();
    let fresh = paginate(snapshot, &mut faces, options).unwrap();
    assert_eq!(fresh.len(), count);
    let kept = cache.finish(snapshot, &mut faces, options).unwrap();
    assert!(kept == fresh.as_slice());
    let output = DocumentOutput::new(snapshot, &mut faces, options).unwrap();
    assert!(output.preview() == fresh.as_slice());
    let job = output.select(&PageSelection::default()).unwrap();
    assert_eq!(job.pages().len(), count);
    for (printed, shown) in job.pages().iter().zip(output.preview()) {
        assert!(std::ptr::eq(*printed, shown));
    }
    let pdf = job.pdf(&mut || false).unwrap();
    let pdf = plain::plain(&pdf);
    let pdf = String::from_utf8_lossy(&pdf);
    assert!(pdf.contains(&format!("/Count {count} ")));
}

fn refresh(doc: &Document, at: &Snapshot, command: FieldCommand<'_>) -> Snapshot {
    refresh_fields(doc, at, &mut fonts(), &options(ReviewView::Final), command).unwrap()
}

#[test]
fn a27_page_100_reaches_numbers_contents_and_references_but_no_locked_field() -> Result {
    let Book {
        model,
        contents,
        counts,
        last,
    } = book()?;
    let mut session = Session::default();
    let id = session.add_document(model, None)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let view = options(ReviewView::Final);
    let mut cache = Pagination::default();
    agree(&mut cache, &start, &view, 99);

    let toc = FieldId {
        paragraph: contents,
        index: 0,
    };
    let [total, locked, page, name] = [0, 1, 2, 3].map(|index| FieldId {
        paragraph: counts,
        index,
    });
    let built = refresh(doc, &start, FieldCommand::RebuildContents(toc));
    assert_eq!(text(&built, contents)?, "P2\t2\nP60\t60\nP99\t99");
    let all = [total, locked, page, name];
    let filled = refresh(doc, &built, FieldCommand::Update(&all));
    assert_eq!(text(&filled, counts)?, "99 99 99 P99");
    agree(&mut cache, &filled, &view, 99);

    // A page before the last one, and a heading whose text changes at the same time.
    let grown = doc.edit(filled.version(), |tx| {
        let new = tx.insert(Object::Paragraph("N".into()))?;
        tx.set_paragraph_properties(new, paged())?;
        let at = tx.model().order().iter().position(|id| *id == last);
        tx.move_to(new, at.unwrap())?;
        tx.replace(last, Object::Paragraph("E99".into()))
    })?;
    agree(&mut cache, &grown, &view, 100);
    // Nothing changes by itself.
    assert_eq!(text(&grown, contents)?, text(&built, contents)?);
    assert_eq!(text(&grown, counts)?, "99 99 99 P99");

    let numbered = refresh(doc, &grown, FieldCommand::ContentsPages(toc));
    assert_eq!(text(&numbered, contents)?, "P2\t2\nP60\t60\nP99\t100");
    let rebuilt = refresh(doc, &numbered, FieldCommand::RebuildContents(toc));
    assert_eq!(text(&rebuilt, contents)?, "P2\t2\nP60\t60\nE99\t100");
    let updated = refresh(doc, &rebuilt, FieldCommand::Update(&all));
    assert_eq!(text(&updated, counts)?, "100 99 100 E99");
    let kept = &updated.model().paragraph_properties(counts)?.references[1];
    assert!(matches!(&kept.kind, ReferenceKind::Field(f) if f.locked && f.dirty));
    agree(&mut cache, &updated, &view, 100);
    let printed = lines(&paginate(&updated, &mut fonts(), &view).unwrap());
    assert!(printed.contains(&(100, "E99".into())));
    assert!(printed.contains(&(99, "N".into())));

    // Each review view has its own pages. Going back gives the same ones again.
    let tracked = doc.track_text(updated.version(), last, 0..3, "W99", "u1", None)?;
    for (review, shown, hidden) in [
        (ReviewView::Final, "W99", "E99"),
        (ReviewView::Original, "E99", "W99"),
        (ReviewView::Final, "W99", "E99"),
    ] {
        let view = options(review);
        agree(&mut cache, &tracked, &view, 100);
        let seen = lines(&paginate(&tracked, &mut fonts(), &view).unwrap());
        assert!(seen.contains(&(100, shown.into())), "{review:?}");
        assert!(!seen.contains(&(100, hidden.into())), "{review:?}");
    }
    let mut back = tracked;
    while doc.can_undo(back.version())? {
        back = doc.undo(back.version())?;
    }
    assert_eq!(back.content_id(), start.content_id());
    agree(&mut cache, &back, &view, 99);
    Ok(())
}
