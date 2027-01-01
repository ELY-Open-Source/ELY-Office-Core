//! Maps selected physical pages back to the document content printed on them.
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_doc::{OutputPage, PaginationError, ReviewView, list_labels};
use eoc_io::{
    DocumentContent, DocumentPart, DocumentSelection, NotePages, SectionPages, SplitCell,
};
use eoc_model::{CellAddress, Model, Object, ObjectId, Table};

use super::{DocumentOutput, OutputError, PageSelection};

type Result<T> = std::result::Result<T, OutputError>;

fn geometry() -> OutputError {
    OutputError::Pagination(PaginationError::InvalidGeometry)
}

fn failed(error: eoc_model::ModelError) -> OutputError {
    OutputError::Pagination(error.into())
}

struct Shown {
    page: usize,
    source: Option<Range<usize>>,
}

/// Lines of each paragraph on every page, without notes.
fn lines(pages: &[OutputPage]) -> Result<BTreeMap<ObjectId, Vec<Shown>>> {
    let mut out = BTreeMap::<_, Vec<_>>::new();
    for (page, source) in pages.iter().enumerate() {
        for flow in source.flow.iter().filter(|f| f.note.is_none()) {
            let runs = source.lines.get(flow.runs.clone()).ok_or_else(geometry)?;
            let mut span: Option<Range<usize>> = None;
            for bytes in runs.iter().filter_map(|r| r.source.clone()) {
                span = Some(match span {
                    Some(s) => s.start.min(bytes.start)..s.end.max(bytes.end),
                    None => bytes,
                });
            }
            out.entry(flow.object)
                .or_default()
                .push(Shown { page, source: span });
        }
    }
    Ok(out)
}

fn paragraph(text: &str, lines: &[Shown], run: &Range<usize>) -> Result<Option<Range<usize>>> {
    let inside = |line: &&Shown| run.contains(&line.page);
    let (Some(first), Some(last)) = (
        lines.iter().position(|l| inside(&l)),
        lines.iter().rposition(|l| inside(&l)),
    ) else {
        return Ok(None);
    };
    let known = |lines: &[Shown], end: bool| {
        let mut found = lines.iter().filter_map(|l| l.source.as_ref());
        if end {
            found.map(|r| r.end).max()
        } else {
            found.next().map(|r| r.start)
        }
    };
    let start = if first == 0 {
        0
    } else {
        known(&lines[first..=first], false)
            .or_else(|| known(&lines[..first], true))
            .ok_or_else(geometry)?
    };
    let end = if last + 1 == lines.len() {
        text.len()
    } else {
        known(&lines[last..=last], true)
            .or_else(|| known(&lines[last + 1..], false))
            .ok_or_else(geometry)?
    };
    if start > end || text.get(start..end).is_none() {
        return Err(geometry());
    }
    Ok(Some(start..end))
}

/// Consecutive selected pages and the lines of every paragraph in the document.
struct Run<'a> {
    model: &'a Model,
    pages: &'a [OutputPage],
    lines: &'a BTreeMap<ObjectId, Vec<Shown>>,
    physical: &'a Range<usize>,
}

/// What these pages show of one block.
fn content(run: &Run<'_>, object: ObjectId) -> Result<Option<DocumentContent>> {
    Ok(match run.model.object(object).map_err(failed)? {
        Object::Paragraph(text) => run
            .lines
            .get(&object)
            .map(|lines| paragraph(text, lines, run.physical))
            .transpose()?
            .flatten()
            .map(DocumentContent::Paragraph),
        Object::Table(table) => rows(run, object, table)?,
        _ => run
            .pages
            .iter()
            .any(|p| {
                p.images.iter().any(|i| i.object == object)
                    || p.equations.iter().any(|e| e.object == object)
            })
            .then_some(DocumentContent::Whole),
    })
}

fn rows(run: &Run<'_>, id: ObjectId, table: &Table) -> Result<Option<DocumentContent>> {
    let pages = run.pages;
    let mut rows = BTreeSet::new();
    let mut state = BTreeMap::<(u32, u32), (bool, bool)>::new();
    for part in pages.iter().flat_map(|p| &p.fragments) {
        if part.address.table != id || !part.path.is_empty() {
            continue;
        }
        let at = (part.address.row, part.address.column);
        let seen = state.entry(at).or_default();
        seen.0 |= !part.continued;
        seen.1 |= part.complete;
        // The first row of a continued merge may be on an earlier page.
        if !part.continued || table.cell(at.0, at.1).is_none_or(|c| c.row_span == 1) {
            rows.insert(at.0);
        }
    }
    if rows.is_empty() {
        return Ok(None);
    }
    let mut anchors: BTreeSet<_> = table.cells().map(|(at, _)| at).collect();
    if let Some(layout) = table.document_layout() {
        anchors.extend(layout.cells.keys());
    }
    let mut split = Vec::new();
    for (row, column) in anchors {
        let span = table.cell(row, column).map_or(1, |c| c.row_span);
        if rows.range(row..row + span).next().is_none()
            || state.get(&(row, column)) == Some(&(true, true))
        {
            continue;
        }
        let cell = CellAddress {
            table: id,
            row,
            column,
        };
        let story = table.story(row, column);
        if !story.is_empty() {
            let mut blocks = Vec::new();
            for &object in story {
                if let Some(content) = content(run, object)? {
                    blocks.push(DocumentPart {
                        object,
                        content,
                        after_gap: false,
                    });
                }
            }
            split.push(SplitCell {
                cell,
                bytes: None,
                blocks,
            });
            continue;
        }
        let text = table.cell(row, column).map_or("", |c| c.text.as_str());
        let mut bytes = Some(0..0);
        let mut any = false;
        for line in pages.iter().flat_map(|p| &p.lines) {
            if line.cell != Some(cell) || !line.path.is_empty() {
                continue;
            }
            if *line.text != *text {
                bytes = None;
                break;
            }
            let part = &line.line.bytes;
            bytes = Some(match bytes {
                Some(b) if any => b.start.min(part.start)..b.end.max(part.end),
                _ => part.clone(),
            });
            any = true;
        }
        split.push(SplitCell {
            cell,
            bytes,
            blocks: Vec::new(),
        });
    }
    Ok(Some(DocumentContent::Rows {
        rows: rows.into_iter().collect(),
        split,
    }))
}

fn notes(pages: &[OutputPage], chosen: &BTreeSet<usize>) -> Result<Vec<NotePages>> {
    let mut found = BTreeMap::<(ObjectId, usize), (bool, String)>::new();
    for (index, page) in pages.iter().enumerate() {
        for flow in &page.flow {
            let Some(note) = flow.note else { continue };
            let entry = found
                .entry((flow.object, note))
                .or_insert((true, String::new()));
            if !chosen.contains(&index) {
                entry.0 = false;
                continue;
            }
            for run in page.lines.get(flow.runs.clone()).ok_or_else(geometry)? {
                entry
                    .1
                    .push_str(run.text.get(run.line.bytes.clone()).ok_or_else(geometry)?);
            }
        }
    }
    Ok(found
        .into_iter()
        .filter(|(_, (_, text))| !text.is_empty())
        .map(|((paragraph, index), (complete, text))| NotePages {
            paragraph,
            index,
            complete,
            text,
        })
        .collect())
}

fn sections(
    model: &Model,
    pages: &[OutputPage],
    chosen: &BTreeSet<usize>,
) -> Result<BTreeMap<Option<ObjectId>, SectionPages>> {
    let mut out = BTreeMap::<_, SectionPages>::new();
    let mut number = 0u32;
    for (index, page) in pages.iter().enumerate() {
        let section = match page.section {
            Some(id) => model
                .paragraph_properties(id)
                .map_err(failed)?
                .section
                .as_deref(),
            None => None,
        };
        number = number.checked_add(1).ok_or(OutputError::Limit)?;
        if page.in_section == 1
            && let Some(start) = section.and_then(|s| s.number_start)
        {
            number = start;
        }
        if !chosen.contains(&index) {
            continue;
        }
        let owner = section.and(page.section);
        let entry = out.entry(owner).or_insert(SectionPages {
            number,
            ..SectionPages::default()
        });
        let first = page.in_section == 1 && section.is_some_and(|s| s.different_first);
        let even = page.physical.is_multiple_of(2) && section.is_some_and(|s| s.different_even);
        entry.first |= first;
        entry.even |= even && !first;
        entry.odd |= !even && !first;
    }
    Ok(out)
}

impl DocumentOutput<'_> {
    /// Lists the content of the pages for `Session::plan_document_range`. Clipped text is refused.
    pub fn range(&self, selection: &PageSelection) -> Result<DocumentSelection> {
        if self.review != ReviewView::Final {
            return Err(OutputError::ReviewMarkup);
        }
        let job = self.select(&PageSelection {
            allow_clipping: false,
            ..selection.clone()
        })?;
        let chosen: BTreeSet<_> = job
            .pages()
            .iter()
            .map(|page| page.physical as usize - 1)
            .collect();
        let mut runs: Vec<Range<usize>> = Vec::new();
        for &page in &chosen {
            match runs.last_mut() {
                Some(run) if run.end == page => run.end += 1,
                _ => runs.push(page..page + 1),
            }
        }
        let model = self.snapshot.model();
        let lines = lines(&self.pages)?;
        let mut parts = Vec::new();
        for (index, run) in runs.iter().enumerate() {
            let shown = Run {
                model,
                pages: &self.pages[run.clone()],
                lines: &lines,
                physical: run,
            };
            let mut after_gap = index > 0;
            for &object in model.order() {
                if let Some(content) = content(&shown, object)? {
                    parts.push(DocumentPart {
                        object,
                        content,
                        after_gap: std::mem::take(&mut after_gap),
                    });
                }
            }
        }
        Ok(DocumentSelection {
            version: self.snapshot.version(),
            parts,
            sections: sections(model, &self.pages, &chosen)?,
            notes: notes(&self.pages, &chosen)?,
            labels: list_labels(model)
                .map_err(failed)?
                .into_iter()
                .map(|l| (l.paragraph, (l.text, l.counters)))
                .collect(),
        })
    }
}
