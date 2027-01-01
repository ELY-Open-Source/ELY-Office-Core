use super::*;
use eoc::doc::{FieldCommand, FieldId, OutputPage, PaginationError, TextPosition, refresh_fields};
use eoc::export::DocumentOutput;
use eoc::{Affinity, DropAction, Position, SelectMode};

/// The drawing data of one page in a form the driver can read without the SDK.
fn encode_page(page: &OutputPage, out: &mut Vec<u8>) {
    let mut numbers = |values: &[i64], text: &str| {
        for value in values {
            out.extend(value.to_le_bytes());
        }
        out.extend(text.as_bytes());
    };
    numbers(&[i64::from(page.physical), page.width, page.height], "");
    for line in &page.lines {
        let shown = &line.text[line.line.bytes.clone()];
        numbers(&[line.x, line.baseline, shown.len() as i64], shown);
        for cluster in &line.line.clusters {
            numbers(&[cluster.bytes.start as i64, cluster.bytes.end as i64], "");
        }
    }
    for rect in &page.rects {
        numbers(&[rect.x, rect.y, rect.width, rect.height], "");
    }
    for image in &page.images {
        numbers(&[image.x, image.y, image.width, image.height], "");
    }
}

fn place(session: &Session<'_>, open: &Open, job: &Job) -> Result<(EditTarget, usize)> {
    let snapshot = open.snapshot(session)?;
    let id = target_object(&snapshot, job.index("paragraph"))?;
    Ok((EditTarget::Object(id), job.index("byte")))
}

fn before_layout(open: &mut Open, job: &Job) {
    if job.settings.get("layout_cache") == Some(&json!(false)) {
        open.pagination = Pagination::default();
    }
}

/// Lays out as far as the position and no further.
fn locate(
    session: &Session<'_>,
    open: &mut Open,
    (target, byte): (EditTarget, usize),
) -> Result<TextPosition> {
    let snapshot = open.snapshot(session)?;
    let anchor = snapshot
        .anchor_utf8(target, byte, Affinity::After)
        .map_err(code)?;
    let mut through = 1;
    loop {
        let progress = open
            .pagination
            .through(&snapshot, &mut open.fonts, &open.options, through)
            .map_err(code)?;
        match open.pagination.locate(&snapshot, &anchor) {
            Ok(Some(at)) => return Ok(at),
            Err(PaginationError::IncompleteLayout) => {
                through = progress.confirmed.max(through) + 8;
            }
            Ok(None) => return wrong("caret"),
            Err(error) => return Err(code(error)),
        }
    }
}

fn reply(session: &Session<'_>, open: &Open, at: TextPosition) -> Outcome {
    let snapshot = open.snapshot(session)?;
    let page = open.pagination.page(&snapshot, at.page).map_err(code)?;
    let mut payload = Vec::new();
    encode_page(page, &mut payload);
    let progress = open.pagination.progress();
    let reused = progress.reused_prefix + progress.reused_suffix;
    Ok(Reply {
        artifact: Some(Artifact::Instructions),
        facts: facts([
            ("page", json!(at.page)),
            ("byte", json!(at.byte)),
            ("pages", json!(progress.total)),
        ]),
        path: facts([
            ("layout_cache", json!(reused > 0)),
            ("reused_pages", json!(reused)),
            ("reflowed_objects", json!(progress.reflowed_objects)),
        ]),
        payload,
    })
}

fn view_caret(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
    let caret = match open.caret {
        Some(caret) => caret,
        None => place(session, open, job)?,
    };
    before_layout(open, job);
    let at = locate(session, open, caret)?;
    reply(session, open, at)
}

/// Pixels of one page at 100 percent zoom. Only a finished layout can be painted.
fn pixels(session: &Session<'_>, open: &Open, page: u32) -> Outcome {
    let snapshot = open.snapshot(session)?;
    let output =
        DocumentOutput::from_pagination(&open.pagination, &snapshot, &open.fonts, &open.options)
            .map_err(code)?;
    // A view clips what an export has to refuse.
    let selection = PageSelection {
        ranges: std::iter::once(page..=page).collect(),
        allow_clipping: true,
        ..PageSelection::default()
    };
    let options = ImageOptions {
        dpi: 96,
        ..ImageOptions::default()
    };
    let image = PageSet::document(&output, &selection)
        .and_then(|mut pages| pages.image(0, &options, &mut || false))
        .map_err(code)?;
    Ok(Reply {
        artifact: Some(Artifact::Pixels),
        facts: facts([
            ("width", json!(image.width)),
            ("height", json!(image.height)),
        ]),
        payload: image.pixels,
        ..Reply::default()
    })
}

/// Lays out every page, then paints the page with the caret.
fn view_all(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
    let snapshot = open.snapshot(session)?;
    before_layout(open, job);
    let pages = open
        .pagination
        .finish(&snapshot, &mut open.fonts, &open.options)
        .map_err(code)?;
    if pages.last().is_none_or(|p| p.lines.is_empty()) {
        return wrong("last_page");
    }
    let caret = match open.caret {
        Some(caret) => caret,
        None => place(session, open, job)?,
    };
    let at = locate(session, open, caret)?;
    let mut result = reply(session, open, at)?;
    let painted = pixels(session, open, at.page)?;
    result.artifact = painted.artifact;
    result.facts.extend(painted.facts);
    result.payload = painted.payload;
    Ok(result)
}

fn select(
    session: &Session<'_>,
    open: &mut Open,
    (target, byte): (EditTarget, usize),
    length: usize,
) -> Result<()> {
    let version = open.snapshot(session)?.version();
    for (at, mode) in [
        (byte, SelectMode::Replace),
        (byte + length, SelectMode::Extend),
    ] {
        if mode == SelectMode::Extend && length == 0 {
            break;
        }
        session
            .select_text(&mut open.view, version, target, Position::Utf8(at), mode)
            .map_err(code)?;
    }
    Ok(())
}

pub(super) fn type_at_caret(session: &Session<'_>, open: &mut Open, job: &Job) -> Result<()> {
    let text = job.text("text")?;
    let (target, byte) = match open.caret {
        Some(caret) => caret,
        None => place(session, open, job)?,
    };
    if open.caret.is_none() {
        select(session, open, (target, byte), 0)?;
    }
    let version = open.snapshot(session)?.version();
    session
        .type_text(&mut open.view, version, text)
        .map_err(code)?;
    open.caret = Some((target, byte + text.len()));
    Ok(())
}

/// A visible page, a hit on it, an edit there and the updated page.
fn first_screen(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
    let place = place(session, open, job)?;
    let at = locate(session, open, place)?;
    let shown = reply(session, open, at)?;
    let version = open.snapshot(session)?.version();
    let hit = session
        .point_page(
            &mut open.view,
            version,
            &open.pagination,
            at.page,
            (at.x, at.y + 1),
            SelectMode::Replace,
        )
        .map_err(code)?;
    if hit.is_none_or(|h| h.target != place.0) {
        return wrong("hit");
    }
    type_at_caret(session, open, job)?;
    let edited = view_caret(session, open, job)?;
    if edited.payload == shown.payload {
        return wrong("unchanged_view");
    }
    Ok(edited)
}

pub(super) fn setup(session: &Session<'_>, open: &mut Open, job: &Job) -> Result<()> {
    use Operation::*;
    // A cold full layout has no pages yet, and writing a file does not read them.
    if !matches!(job.operation, CommandReflow | Save | SaveAs | Reopen) {
        let snapshot = open.snapshot(session)?;
        open.pagination
            .finish(&snapshot, &mut open.fonts, &open.options)
            .map_err(code)?;
    }
    match job.operation {
        Save | SaveAs | Reopen | Undo | Redo => type_at_caret(session, open, job)?,
        Drag => {
            let from = place(session, open, job)?;
            select(session, open, from, job.need("length")? as usize)?;
        }
        _ => {}
    }
    if job.operation == Redo {
        step(session, open, true)?;
    }
    Ok(())
}

pub(super) fn step(session: &Session<'_>, open: &mut Open, undo: bool) -> Result<()> {
    let document = session.document(open.id).map_err(code)?;
    let version = document.snapshot().map_err(code)?.version();
    if undo {
        document.undo(version)
    } else {
        document.redo(version)
    }
    .map_err(code)?;
    open.caret = None;
    Ok(())
}

pub(super) fn run(session: &Session<'_>, open: &mut Open, job: &Job) -> Outcome {
    use Operation::*;
    match job.operation {
        New | Open | Reopen => first_screen(session, open, job),
        FullyAvailable => {
            let mut result = view_all(session, open, job)?;
            let found = matches(session, open, job)?;
            result.facts.insert("matches".into(), json!(found));
            Ok(result)
        }
        Type | LocalReflow => {
            type_at_caret(session, open, job)?;
            view_caret(session, open, job)
        }
        Select => {
            let from = place(session, open, job)?;
            select(session, open, from, job.need("length")? as usize)?;
            let length: usize = session
                .selected_text(&open.view)
                .map_err(code)?
                .iter()
                .map(String::len)
                .sum();
            let mut result = view_caret(session, open, job)?;
            result.facts.insert("selected".into(), json!(length));
            Ok(result)
        }
        Paste => {
            let from = place(session, open, job)?;
            select(session, open, from, 0)?;
            let text = job.text("text")?;
            let version = open.snapshot(session)?.version();
            session
                .paste_text(&mut open.view, version, &[text])
                .map_err(code)?;
            open.caret = Some((from.0, from.1 + text.len()));
            view_caret(session, open, job)
        }
        Drag => {
            let snapshot = open.snapshot(session)?;
            let to = target_object(&snapshot, job.need("to_paragraph")? as usize)?;
            let at = job.index("to_byte");
            session
                .drop_text(
                    &mut open.view,
                    snapshot.version(),
                    EditTarget::Object(to),
                    Position::Utf8(at),
                    DropAction::Move,
                )
                .map_err(code)?;
            open.caret = Some((EditTarget::Object(to), at));
            view_caret(session, open, job)
        }
        Undo | Redo => {
            step(session, open, job.operation == Undo)?;
            view_caret(session, open, job)
        }
        EditReflow => {
            type_at_caret(session, open, job)?;
            view_all(session, open, job)
        }
        ReplaceAll => {
            let version = open.snapshot(session)?.version();
            let search = search(job)?;
            let text = job.text("text")?;
            let (_, count) = session
                .replace_all(version, &search, FindScope::Document, text, || false)
                .map_err(code)?;
            let mut result = view_all(session, open, job)?;
            result.facts.insert("count".into(), json!(count));
            Ok(result)
        }
        CommandReflow => {
            open.pagination = Pagination::default();
            view_all(session, open, job)
        }
        PageNumbers | RebuildContents | UpdateField => {
            let snapshot = open.snapshot(session)?;
            let field = FieldId {
                paragraph: target_object(&snapshot, job.need("field_paragraph")? as usize)?,
                index: job.index("field_index"),
            };
            let selected = [field];
            let command = match job.operation {
                PageNumbers => FieldCommand::ContentsPages(field),
                RebuildContents => FieldCommand::RebuildContents(field),
                _ => FieldCommand::Update(&selected),
            };
            let document = session.document(open.id).map_err(code)?;
            let next = refresh_fields(document, &snapshot, &mut open.fonts, &open.options, command)
                .map_err(code)?;
            let text = EditTarget::Object(field.paragraph)
                .text(next.model())
                .map_err(code)?
                .to_owned();
            let mut result = view_all(session, open, job)?;
            result.facts.insert("field_text".into(), json!(text));
            Ok(result)
        }
        ExportPdf => {
            let snapshot = open.snapshot(session)?;
            let options = open.options.clone();
            portable(&snapshot, &open.fonts, Content::Document { options }, job)
        }
        ExportImage | PrintLayout => {
            let snapshot = open.snapshot(session)?;
            let output =
                DocumentOutput::new(&snapshot, &mut open.fonts, &open.options).map_err(code)?;
            if job.operation != PrintLayout {
                return picture(
                    PageSet::document(&output, &exported(job)).map_err(code)?,
                    job,
                );
            }
            let selected = output.select(&PageSelection::default()).map_err(code)?;
            let count = facts([("pages", json!(selected.pages().len()))]);
            let mut payload = Vec::new();
            for page in selected.pages() {
                encode_page(page, &mut payload);
            }
            Ok(Reply {
                artifact: Some(Artifact::Instructions),
                facts: count,
                payload,
                ..Reply::default()
            })
        }
        _ => refuse("operation"),
    }
}
