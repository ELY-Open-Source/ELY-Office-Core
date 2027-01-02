use super::*;
use eoc::doc::{
    FieldCommand, FieldId, PaginationError, PrintOptions, ReferenceError, paginate, refresh_fields,
};
use eoc::export::{DocumentOutput, OutputError, PageSelection};
use eoc::model::{
    BodyField, Document, EditTarget, Model, Page, ParagraphFormat, ParagraphProperties,
    ReferenceKind, Section, TextReference,
};
use eoc::text::{Fonts, TextStyle};
use std::ops::Range;

const FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Latn/font.ttf"
));
const STAGE: &str = "word_fields";

fn fail(error: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: STAGE,
        code: format!("{error:?}"),
    }
}

fn field(bytes: Range<usize>, instruction: impl Into<String>, locked: bool) -> TextReference {
    TextReference {
        bytes,
        kind: ReferenceKind::Field(BodyField {
            instruction: instruction.into(),
            locked,
            dirty: true,
        }),
    }
}

fn fields(value: &str, codes: &[(&str, bool)]) -> Result<Vec<TextReference>, Failure> {
    let mut parts = value.split(' ');
    let mut start = 0;
    let mut entries = Vec::new();
    for &(instruction, locked) in codes {
        let part = parts
            .next()
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(invalid)?;
        let end = start + part.len();
        entries.push(field(start..end, instruction, locked));
        start = end + 1;
    }
    if parts.next().is_some() {
        return Err(invalid());
    }
    Ok(entries)
}

fn document(case: &Case, target: &str) -> Result<(Session<'static>, Snapshot), Failure> {
    let [width, height]: [u16; 2] =
        serde_json::from_value(case.input["body_twips"].clone()).map_err(|_| invalid())?;
    let level = number(&case.input["level"])?;
    if width == 0 || height == 0 || level > 9 {
        return Err(invalid());
    }
    let before = &case.before;
    let contents = text(&before["contents"])?;
    let heading = text(&before["heading"])?;
    let bookmark = text(&before["bookmark"])?;
    let numbers = text(&before["numbers"])?;
    let references = text(&before["references"])?;
    let (title, old) = contents.rsplit_once('\t').ok_or_else(invalid)?;
    if title.is_empty() || old.is_empty() || !old.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let page = Page {
        width: 1440 + u32::from(width),
        height: 1440 + u32::from(height),
        top: 720,
        bottom: 720,
        left: 720,
        right: 720,
        header: 240,
        footer: 240,
        ..Page::default()
    };
    let mut model = Model::default();
    let toc = model.insert(Object::Paragraph(contents.into()))?;
    model.set_paragraph_properties(
        toc,
        ParagraphProperties {
            section: Some(Box::new(Section {
                page,
                ..Section::default()
            })),
            references: vec![
                field(0..contents.len(), "TOC", false),
                field(
                    title.len() + 1..contents.len(),
                    format!("PAGEREF {bookmark}"),
                    false,
                ),
            ],
            ..ParagraphProperties::default()
        },
    )?;
    let values = model.insert(Object::Paragraph(numbers.into()))?;
    model.set_paragraph_properties(
        values,
        ParagraphProperties {
            references: fields(numbers, &[("NUMPAGES", false), ("PAGE", true)])?,
            ..ParagraphProperties::default()
        },
    )?;
    let chapter = model.insert(Object::Paragraph(heading.into()))?;
    model.set_paragraph_format(
        chapter,
        ParagraphFormat {
            heading_level: NonZeroU32::new(level),
            ..ParagraphFormat::default()
        },
    )?;
    model.set_paragraph_properties(
        chapter,
        ParagraphProperties {
            references: vec![TextReference {
                bytes: 0..heading.len(),
                kind: ReferenceKind::Bookmark(bookmark.into()),
            }],
            ..ParagraphProperties::default()
        },
    )?;
    let links = model.insert(Object::Paragraph(references.into()))?;
    model.set_paragraph_properties(
        links,
        ParagraphProperties {
            references: fields(
                references,
                &[
                    ("PAGE", false),
                    (&format!("PAGEREF {target}"), false),
                    (&format!("REF {bookmark}"), false),
                ],
            )?,
            ..ParagraphProperties::default()
        },
    )?;
    let mut session = Session::default();
    let owner = session.add_document(model, None)?;
    let snap = session.document(owner)?.snapshot()?;
    Ok((session, snap))
}

fn value(snapshot: &Snapshot, id: ObjectId) -> Result<&str, Failure> {
    Ok(EditTarget::Object(id).text(snapshot.model())?)
}

fn clean(document: &Document, snapshot: &Snapshot, saved: u64) -> Outcome {
    let current = document.snapshot()?;
    check(
        current.version() == snapshot.version()
            && current.content_id() == snapshot.content_id()
            && document.saved_revision()? == saved
            && !document.is_modified()?
            && !document.can_undo(current.version())?
            && !document.can_redo(current.version())?,
        STAGE,
        "snapshot_and_history",
    )
}

fn lock(case: &Case, snapshot: &Snapshot, id: ObjectId) -> Outcome {
    let props = snapshot.model().paragraph_properties(id)?;
    let reference = props.references.get(1).ok_or_else(invalid)?;
    check(
        matches!(&reference.kind, ReferenceKind::Field(f)
            if f.locked && f.dirty && f.instruction == "PAGE")
            && &value(snapshot, id)?[reference.bytes.clone()] == text(&case.observe["locked"])?,
        STAGE,
        "locked",
    )
}

fn contents(snapshot: &Snapshot, id: ObjectId, expected: &str, key: &'static str) -> Outcome {
    let body = value(snapshot, id)?;
    let refs = &snapshot.model().paragraph_properties(id)?.references;
    check(
        body == expected
            && refs.len() == 2
            && refs[0].bytes == (0..body.len())
            && body
                .rsplit_once('\t')
                .is_some_and(|(_, page)| &body[refs[1].bytes.clone()] == page)
            && refs
                .iter()
                .all(|r| matches!(&r.kind, ReferenceKind::Field(f) if !f.dirty && !f.locked)),
        STAGE,
        key,
    )
}

fn printed(case: &Case, source: &Snapshot, fonts: &mut Fonts, options: &PrintOptions) -> Outcome {
    let pages = paginate(source, fonts, options).map_err(fail)?;
    let &[toc, numbers, heading, links] = source.model().order() else {
        return Err(invalid());
    };
    let total = number(&case.observe["pages"])?;
    check(
        pages.len() == total as usize
            && total > 1
            && pages[0].lines.iter().any(|l| l.object == toc)
            && pages[0].lines.iter().any(|l| l.object == numbers)
            && pages.last().is_some_and(|p| {
                p.lines.iter().any(|l| l.object == heading)
                    && p.lines.iter().any(|l| l.object == links)
            }),
        STAGE,
        "pages",
    )?;
    for page in &pages {
        for item in &page.lines {
            let bytes = item.source.clone().ok_or_else(invalid)?;
            check(
                value(source, item.object)?.get(bytes) == item.text.get(item.line.bytes.clone()),
                STAGE,
                "stored_results",
            )?;
        }
    }
    let mut print = options.clone();
    print.update_fields = true;
    let output = DocumentOutput::new(source, fonts, &print).map_err(fail)?;
    let job = output.select(&PageSelection::default()).map_err(fail)?;
    let computed = job.snapshot();
    check(
        job.pages().len() == pages.len()
            && job
                .pages()
                .iter()
                .zip(output.preview())
                .all(|(a, b)| std::ptr::eq(*a, b))
            && computed.model().order() == source.model().order(),
        STAGE,
        "preview",
    )?;
    let mut values = Vec::new();
    for &id in source.model().order() {
        let mut visible = String::new();
        for line in output
            .preview()
            .iter()
            .flat_map(|p| &p.lines)
            .filter(|l| l.object == id)
        {
            let shown = &line.text[line.line.bytes.clone()];
            let start = visible.len();
            visible.push_str(shown);
            check(line.source == Some(start..visible.len()), STAGE, "source")?;
        }
        check(visible == value(computed, id)?, STAGE, "private_result")?;
        values.push(visible);
    }
    check(json!(values) == case.observe["print"], STAGE, "print")?;
    lock(case, computed, numbers)?;
    contents(computed, toc, text(&case.observe["rebuild"])?, "rebuild")?;
    let pdf = job.pdf(&mut || false).map_err(fail)?;
    const PAGE: &[u8] = b"/Type /Page ";
    let text = crate::plain::plain(&pdf);
    check(
        pdf.starts_with(b"%PDF-")
            && text.windows(PAGE.len()).filter(|&p| p == PAGE).count() == pages.len(),
        STAGE,
        "pdf",
    )
}

fn manual(
    case: &Case,
    doc: &Document,
    original: &Snapshot,
    fonts: &mut Fonts,
    options: &PrintOptions,
) -> Outcome {
    let &[toc, numbers, _, links] = original.model().order() else {
        return Err(invalid());
    };
    let id = FieldId {
        paragraph: toc,
        index: 0,
    };
    let pages = refresh_fields(
        doc,
        original,
        fonts,
        options,
        FieldCommand::ContentsPages(id),
    )
    .map_err(fail)?;
    let page_numbers = text(&case.observe["page_numbers"])?;
    contents(&pages, toc, page_numbers, "page_numbers")?;
    let rebuilt = refresh_fields(
        doc,
        &pages,
        fonts,
        options,
        FieldCommand::RebuildContents(id),
    )
    .map_err(fail)?;
    contents(&rebuilt, toc, text(&case.observe["rebuild"])?, "rebuild")?;
    let locked = FieldId {
        paragraph: numbers,
        index: 1,
    };
    let unchanged = refresh_fields(
        doc,
        &rebuilt,
        fonts,
        options,
        FieldCommand::Update(&[locked]),
    )
    .map_err(fail)?;
    lock(case, &unchanged, numbers)?;
    check(
        unchanged.version() == rebuilt.version()
            && unchanged.content_id() == rebuilt.content_id()
            && value(&rebuilt, numbers)? == text(&case.before["numbers"])?
            && value(&rebuilt, links)? == text(&case.before["references"])?,
        STAGE,
        "selection",
    )?;
    let once = doc.undo(unchanged.version())?;
    let twice = doc.undo(once.version())?;
    check(
        value(&once, toc)? == page_numbers
            && value(&twice, toc)? == text(&case.before["contents"])?
            && value(original, toc)? == value(&twice, toc)?
            && original.model().paragraph_properties(toc)?
                == twice.model().paragraph_properties(toc)?
            && !doc.can_undo(twice.version())?
            && doc.can_redo(twice.version())?
            && !doc.is_modified()?,
        STAGE,
        "undo",
    )
}

fn missing(case: &Case, fonts: &mut Fonts, options: &PrintOptions) -> Outcome {
    let name = text(&case.failure["input"])?;
    let (session, snapshot) = document(case, name)?;
    let doc = session.document(snapshot.version().document)?;
    let saved = doc.saved_revision()?;
    let paragraph = *snapshot.model().order().last().ok_or_else(invalid)?;
    let first = FieldId {
        paragraph,
        index: 0,
    };
    let target = FieldId {
        paragraph,
        index: 1,
    };
    let expected = PaginationError::Reference(ReferenceError::MissingBookmark {
        field: target,
        name: name.into(),
    });
    let result = refresh_fields(
        doc,
        &snapshot,
        fonts,
        options,
        FieldCommand::Update(&[first, target]),
    );
    check(
        matches!(result, Err(e) if e == expected),
        STAGE,
        "missing_bookmark",
    )?;
    clean(doc, &snapshot, saved)?;
    let mut print = options.clone();
    print.update_fields = true;
    check(
        matches!(DocumentOutput::new(&snapshot, fonts, &print), Err(OutputError::Pagination(e)) if e == expected),
        STAGE,
        "print_missing_bookmark",
    )?;
    clean(doc, &snapshot, saved)
}

pub(crate) fn run(case: &Case) -> Outcome {
    if case.failure["reject"] != "MissingBookmark" || case.failure["keep"] != "snapshot_and_history"
    {
        return Err(invalid());
    }
    let family = text(&case.before["font"])?;
    let mut fonts = Fonts::default();
    let face = fonts.add_embedded(FONT.into())?[0];
    check(
        fonts.info(face)?.names.iter().any(|s| s == family),
        STAGE,
        "font",
    )?;
    let options = PrintOptions {
        default_style: TextStyle {
            families: vec![family.into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    let (session, snapshot) = document(case, text(&case.before["bookmark"])?)?;
    let doc = session.document(snapshot.version().document)?;
    let saved = doc.saved_revision()?;
    printed(case, &snapshot, &mut fonts, &options)?;
    clean(doc, &snapshot, saved)?;
    manual(case, doc, &snapshot, &mut fonts, &options)?;
    missing(case, &mut fonts, &options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn replay_checks_real_pages_nested_results_lock_history_and_broken_bookmark_location() -> Outcome
    {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let case = cases
            .iter_mut()
            .find(|c| c.id == "sdk.word_fields")
            .ok_or_else(invalid)?;
        run(case)?;
        let observe = case.observe.clone();
        case.observe["page_numbers"] = json!("B\t2");
        assert_eq!(run(case).unwrap_err().code, "page_numbers");
        case.observe = observe.clone();
        case.observe["locked"] = json!("1");
        assert_eq!(run(case).unwrap_err().code, "locked");
        case.observe = observe;
        case.before["heading"] = json!("C");
        assert_eq!(run(case).unwrap_err().code, "print");
        case.observe["rebuild"] = json!("C\t2");
        case.observe["print"] = json!(["C\t2", "2 7", "C", "2 2 C"]);
        run(case)?;
        case.failure["input"] = case.before["bookmark"].clone();
        assert_eq!(run(case).unwrap_err().code, "missing_bookmark");
        case.input["body_twips"][1] = json!(327);
        assert_eq!(run(case).unwrap_err().code, "pages");
        Ok(())
    }
}
