use super::*;
use eoc::doc::{OutputPage, OverflowCause, PrintOptions};
use eoc::export::{DocumentOutput, OutputError, PageSelection};
use eoc::model::{
    Cell, CellAddress, Column, EMU_PER_TWIP, Model, Note, Page, ParagraphProperties, ReferenceKind,
    RowLayout, Section, SectionBreak, Table, TableLayout, TextReference,
};
use eoc::text::{Fonts, TextStyle};

const FONT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/fonts/Latn/font.ttf"
));
const STAGE: &str = "word_pagination";

fn fail(error: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: STAGE,
        code: format!("{error:?}"),
    }
}

fn multiline(value: &Value) -> Result<&str, Failure> {
    value
        .as_str()
        .filter(|s| s.contains('\n') && !s.contains('\r') && s.split('\n').all(|v| !v.is_empty()))
        .ok_or_else(invalid)
}

fn cell(value: &str) -> Cell {
    Cell {
        text: value.into(),
        ..Cell::default()
    }
}

fn document(case: &Case) -> Result<(Session<'static>, Snapshot), Failure> {
    let [width, height]: [u16; 2] =
        serde_json::from_value(case.input["body_twips"].clone()).map_err(|_| invalid())?;
    let gap = number(&case.input["gap_twips"])?;
    let usable = u32::from(width).checked_sub(gap).ok_or_else(invalid)?;
    if height == 0 || usable < 2 || !usable.is_multiple_of(2) {
        return Err(invalid());
    }
    let start = match text(&case.input["start"])? {
        "EvenPage" => SectionBreak::EvenPage,
        "OddPage" => SectionBreak::OddPage,
        _ => return Err(invalid()),
    };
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
    let lead = model.insert(Object::Paragraph(text(&case.before["lead"])?.into()))?;
    model.set_paragraph_properties(
        lead,
        ParagraphProperties {
            section: Some(Box::new(Section {
                page,
                columns: vec![
                    Column {
                        width: usable / 2,
                        gap_after: gap,
                    },
                    Column {
                        width: usable / 2,
                        gap_after: 0,
                    },
                ],
                ..Section::default()
            })),
            ..ParagraphProperties::default()
        },
    )?;
    let mut table = Table::new(2, 1)?;
    table.set(0, 0, cell(text(&case.before["header"])?))?;
    table.set(1, 0, cell(multiline(&case.before["body"])?))?;
    table.set_document_layout(TableLayout {
        header_rows: 1,
        ..TableLayout::default()
    })?;
    model.insert(Object::Table(table))?;

    let anchor = text(&case.before["anchor"])?;
    let id = model.insert(Object::Paragraph(anchor.into()))?;
    model.set_paragraph_properties(
        id,
        ParagraphProperties {
            section: Some(Box::new(Section {
                page,
                start,
                ..Section::default()
            })),
            references: vec![TextReference {
                bytes: anchor.len()..anchor.len(),
                kind: ReferenceKind::Footnote(Note {
                    citation: None,
                    body: text(&case.before["note"])?.into(),
                    format: Default::default(),
                }),
            }],
            ..ParagraphProperties::default()
        },
    )?;
    let mut kept = Table::new(1, 1)?;
    kept.set(0, 0, cell(multiline(&case.before["kept"])?))?;
    kept.set_document_layout(TableLayout {
        rows: [(
            0,
            RowLayout {
                keep_together: true,
                ..RowLayout::default()
            },
        )]
        .into(),
        ..TableLayout::default()
    })?;
    model.insert(Object::Table(kept))?;
    let mut session = Session::default();
    let owner = session.add_document(model, None)?;
    let snapshot = session.document(owner)?.snapshot()?;
    Ok((session, snapshot))
}

fn columns(case: &Case, pages: &[OutputPage], snapshot: &Snapshot) -> Outcome {
    let &[lead, table, anchor, _] = snapshot.model().order() else {
        return Err(invalid());
    };
    let section = snapshot
        .model()
        .paragraph_properties(lead)?
        .section
        .as_deref()
        .ok_or_else(invalid)?;
    let [left, right] = section.columns.as_slice() else {
        return Err(invalid());
    };
    let x = i64::from(section.page.left) * EMU_PER_TWIP;
    let second = x + i64::from(left.width + left.gap_after) * EMU_PER_TWIP;
    let mut parts = Vec::new();
    let mut copies = 0;
    let mut anchors = 0;
    let mut end = 0;
    for page in pages
        .iter()
        .filter(|page| page.section == Some(lead) && !page.parity_blank)
    {
        let mut cells = [String::new(), String::new()];
        for line in page.lines.iter().filter(|line| line.object == table) {
            let shown = &line.text[line.line.bytes.clone()];
            let (index, width) = if line.x == x {
                (0, left.width)
            } else if line.x == second {
                (1, right.width)
            } else {
                return Err(Failure::assertion(STAGE, "column_origin"));
            };
            check(
                line.line.advance <= i64::from(width) * EMU_PER_TWIP && line.path.is_empty(),
                STAGE,
                "column_width",
            )?;
            if line.repeated {
                check(
                    line.cell.is_none()
                        && line.source.is_none()
                        && shown == text(&case.before["header"])?,
                    STAGE,
                    "repeated",
                )?;
                copies += 1;
            } else if line.cell
                == Some(CellAddress {
                    table,
                    row: 0,
                    column: 0,
                })
            {
                check(shown == text(&case.before["header"])?, STAGE, "header")?;
                anchors += 1;
            } else {
                check(
                    line.cell
                        == Some(CellAddress {
                            table,
                            row: 1,
                            column: 0,
                        })
                        && line.line.bytes.start == end,
                    STAGE,
                    "source",
                )?;
                end = line.line.bytes.end;
                cells[index].push_str(shown);
            }
        }
        parts.push(cells);
    }
    check(
        parts.len() > 1
            && parts.iter().flatten().all(|s| !s.is_empty())
            && parts
                .iter()
                .flatten()
                .map(String::as_str)
                .collect::<String>()
                == multiline(&case.before["body"])?
            && json!(parts) == case.observe["columns"],
        STAGE,
        "columns",
    )?;
    check(
        anchors == 1 && copies == parts.len() * 2 - 1 && case.observe["copies"] == copies,
        STAGE,
        "copies",
    )?;
    let blanks: Vec<_> = pages.iter().filter(|page| page.parity_blank).collect();
    check(
        matches!(blanks.as_slice(),[page] if page.lines.is_empty() && page.rects.is_empty()
        && case.observe["blank"]==page.physical),
        STAGE,
        "blank",
    )?;
    let note = pages
        .iter()
        .find(|page| page.section == Some(anchor))
        .ok_or_else(invalid)?;
    let rows: Vec<_> = note.lines.iter().filter(|l| l.object == anchor).collect();
    let [source, mark, body] = rows.as_slice() else {
        return Err(Failure::assertion(STAGE, "footnote"));
    };
    let shown = &body.text[body.line.bytes.clone()];
    check(
        note.physical == blanks[0].physical + 1
            && note.in_section == 1
            && note.rects.len() == 1
            && source.source == Some(0..text(&case.before["anchor"])?.len())
            && mark.source.is_none()
            && body.source.is_none()
            && &mark.text[mark.line.bytes.clone()] == "1"
            && mark.baseline == source.baseline
            && note.rects[0].y > source.baseline
            && note.rects[0].y < body.baseline
            && shown == format!("1 {}", text(&case.before["note"])?)
            && json!([note.physical, shown]) == case.observe["footnote"],
        STAGE,
        "footnote",
    )
}

fn output(
    case: &Case,
    snapshot: &Snapshot,
    printed: &DocumentOutput<'_>,
    full: bool,
) -> Result<Vec<u8>, Failure> {
    let pages = printed.preview();
    columns(case, pages, snapshot)?;
    let table = *snapshot.model().order().last().ok_or_else(invalid)?;
    let address = CellAddress {
        table,
        row: 0,
        column: 0,
    };
    let original = multiline(&case.before["kept"])?;
    let visible: String = pages
        .iter()
        .flat_map(|p| &p.lines)
        .filter(|l| l.cell == Some(address))
        .map(|l| &l.text[l.line.bytes.clone()])
        .collect();
    let mut selection = PageSelection::default();
    let key = if full {
        "full_pages"
    } else {
        "confirmed_pages"
    };
    if full {
        check(
            visible == original && pages.iter().all(|page| page.overflow.is_empty()),
            STAGE,
            "full",
        )?;
    } else {
        let Err(OutputError::BodyOverflow {
            physical, first, ..
        }) = printed.select(&selection)
        else {
            return Err(Failure::assertion(STAGE, "unattended"));
        };
        let hidden: Vec<_> = pages.iter().flat_map(|p| &p.overflow).collect();
        check(
            hidden == [&first]
                && first.object == table
                && first.cell == Some(address)
                && first.cause == OverflowCause::UnsplitRow
                && first.path.is_empty()
                && first.bytes == (visible.len()..original.len())
                && original.starts_with(&visible)
                && !visible.is_empty()
                && !first.bytes.is_empty()
                && json!([physical, first.bytes.start, first.bytes.end]) == case.observe["hidden"],
            STAGE,
            "hidden",
        )?;
        let prefix = printed
            .select(&PageSelection {
                ranges: std::iter::once(1..=physical - 1).collect(),
                ..PageSelection::default()
            })
            .map_err(fail)?;
        check(
            prefix.pages().len() + 1 == pages.len()
                && prefix.pages().iter().all(|p| p.overflow.is_empty()),
            STAGE,
            "safe_range",
        )?;
        selection.allow_clipping = true;
    }
    let job = printed.select(&selection).map_err(fail)?;
    check(
        job.snapshot().version() == snapshot.version()
            && job.pages().len() == pages.len()
            && job
                .pages()
                .iter()
                .zip(pages)
                .all(|(selected, page)| std::ptr::eq(*selected, page))
            && printed.statistics()?.pages == Some(pages.len() as u32)
            && case.observe[key] == pages.len(),
        STAGE,
        key,
    )?;
    let pdf = job.pdf(&mut || false).map_err(fail)?;
    const PAGE: &[u8] = b"/Type /Page ";
    let text = crate::plain::plain(&pdf);
    check(
        pdf.starts_with(b"%PDF-")
            && text.windows(PAGE.len()).filter(|&p| p == PAGE).count() == pages.len(),
        STAGE,
        "pdf",
    )?;
    Ok(pdf)
}

pub(crate) fn run(case: &Case) -> Outcome {
    if case.failure
        != json!({"input":"unattended","reject":"BodyOverflow","keep":"snapshot_and_history"})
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
    let mut options = PrintOptions {
        default_style: TextStyle {
            families: vec![family.into()],
            ..TextStyle::default()
        },
        ..PrintOptions::default()
    };
    let (session, snapshot) = document(case)?;
    let doc = session.document(snapshot.version().document)?;
    let saved = doc.saved_revision()?;
    let clipped = output(
        case,
        &snapshot,
        &DocumentOutput::new(&snapshot, &mut fonts, &options).map_err(fail)?,
        false,
    )?;
    options.show_full_content = true;
    let complete = output(
        case,
        &snapshot,
        &DocumentOutput::new(&snapshot, &mut fonts, &options).map_err(fail)?,
        true,
    )?;
    check(clipped != complete, STAGE, "full_pdf")?;
    let current = doc.snapshot()?;
    let kept = *current.model().order().last().ok_or_else(invalid)?;
    let original = multiline(&case.before["kept"])?;
    check(
        matches!(current.model().object(kept)?,Object::Table(table)
            if table.cell(0,0).is_some_and(|c|c.text==original)
            && table.document_layout().is_some_and(|l|l.rows.get(&0).is_some_and(|r|r.keep_together)))
            && current.version() == snapshot.version()
            && current.content_id() == snapshot.content_id()
            && doc.saved_revision()? == saved
            && !doc.is_modified()?
            && !doc.can_undo(current.version())?
            && !doc.can_redo(current.version())?,
        STAGE,
        "snapshot_and_history",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ACTIVE, catalog};

    #[test]
    fn the_replay_checks_column_text_parity_footnotes_and_the_exact_hidden_range() -> Outcome {
        let mut cases = catalog(ACTIVE, &[]).ok_or_else(invalid)?;
        let case = cases
            .iter_mut()
            .find(|c| c.id == "sdk.word_pagination")
            .ok_or_else(invalid)?;
        run(case)?;
        let baseline = case.observe.clone();
        case.observe["columns"][1][0] = json!("A");
        assert_eq!(run(case).unwrap_err().code, "columns");
        case.observe = baseline.clone();
        case.input["start"] = json!("OddPage");
        assert_eq!(run(case).unwrap_err().code, "blank");
        case.input["start"] = json!("EvenPage");
        case.before["note"] = json!("Q");
        assert_eq!(run(case).unwrap_err().code, "footnote");
        case.observe["footnote"][1] = json!("1 Q");
        run(case)?;
        case.observe["hidden"][1] = json!(4);
        assert_eq!(run(case).unwrap_err().code, "hidden");
        case.observe = baseline;
        case.before["note"] = json!("T");
        case.input["gap_twips"] = json!(2520);
        assert_eq!(run(case).unwrap_err().stage, "manifest");
        Ok(())
    }
}
