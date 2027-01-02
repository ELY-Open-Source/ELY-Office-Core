//! Pages of a Word file in the form that the page styles of ODT hold.
use eoc_model::{
    Field, FieldCode, HeaderFooter, HeaderRun, Model, NoteSettings, NumberFormat, Object, Page,
    PageAlignment, Section, SectionBreak, Snapshot,
};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::odf::{self, Columns};
use crate::word::{RunningText, running_texts};
use crate::{OdfVersion, Parts, Result};

const NUMBERS: [NumberFormat; 5] = [
    NumberFormat::Decimal,
    NumberFormat::UpperRoman,
    NumberFormat::LowerRoman,
    NumberFormat::UpperLetter,
    NumberFormat::LowerLetter,
];

/// Turns the fields that ODT does not have into their last text.
fn fields(part: &mut HeaderFooter, version: OdfVersion) -> bool {
    let mut lost = false;
    let slots = [&mut part.odd, &mut part.even, &mut part.first];
    for run in slots.into_iter().flatten().flatten() {
        let HeaderRun::Field(field) = run else {
            continue;
        };
        if let Field::Stored {
            field: stored,
            complex,
            ..
        } = field
        {
            // Word writes the same field in two forms. ODT always counts pages anew.
            *complex = false;
            stored.dirty &= stored.locked;
            let plain = match stored.code() {
                Some(FieldCode::Page) => Some(Field::Page),
                Some(FieldCode::NumPages) => Some(Field::NumPages),
                _ => None,
            };
            if !stored.locked
                && stored.number_format().is_none()
                && let Some(plain) = plain
            {
                *field = plain;
            }
        }
        if !odf::holds_running_field(field, version.as_str()) {
            let text = match field {
                Field::Stored { result, .. } => std::mem::take(result),
                _ => String::new(),
            };
            *run = HeaderRun::Text(text);
            lost = true;
        }
    }
    lost
}

/// Gives each paragraph of a header its own run, as the ODT reader does. A break inside a paragraph
/// looks the same here and becomes a paragraph too.
fn lines(part: &mut HeaderFooter) {
    let slots = [&mut part.odd, &mut part.even, &mut part.first];
    for runs in slots.into_iter().flatten() {
        let split = |run: HeaderRun| match run {
            HeaderRun::Text(text) if text.len() > 1 && text.contains('\n') => text
                .split_inclusive('\n')
                .flat_map(|line| match line.strip_suffix('\n') {
                    Some("") => vec!["\n"],
                    Some(line) => vec![line, "\n"],
                    None => vec![line],
                })
                .map(|line| HeaderRun::Text(line.to_owned()))
                .collect(),
            run => vec![run],
        };
        *runs = std::mem::take(runs).into_iter().flat_map(split).collect();
    }
}

/// A page style of ODT does not take over headers from the one before.
fn link(part: &mut HeaderFooter, before: &HeaderFooter) {
    for (own, other) in [
        (&mut part.odd, &before.odd),
        (&mut part.even, &before.even),
        (&mut part.first, &before.first),
    ] {
        if own.is_none() {
            own.clone_from(other);
        }
    }
}

/// The body starts below the header, which Word can also state the other way round.
fn distances(edge: &mut i32, distance: &mut u32, present: bool) -> bool {
    if !present {
        *distance = Page::default().header;
        return false;
    }
    let body = edge.unsigned_abs().max(*distance);
    let same = i64::from(*edge) == i64::from(body);
    *edge = i32::try_from(body).unwrap_or(i32::MAX);
    !same
}

fn hold(section: &mut Section, version: OdfVersion) -> Vec<&'static str> {
    let mut lost = Vec::new();
    section.grid = None;
    if std::mem::take(&mut section.vertical_alignment) != PageAlignment::Top {
        lost.push("page-alignment");
    }
    if std::mem::take(&mut section.notes) != NoteSettings::default() {
        lost.push("note-settings");
    }
    if section.borders.take().is_some() {
        lost.push("page-borders");
    }
    if section.line_numbers.take().is_some() {
        lost.push("line-numbers");
    }
    let sided = matches!(
        section.start,
        SectionBreak::OddPage | SectionBreak::EvenPage
    );
    if sided && (section.page.mirror || section.different_first && version != OdfVersion::V1_2) {
        section.start = SectionBreak::NextPage;
        lost.push("section-start");
    }
    if !matches!(version, OdfVersion::V1_4 | OdfVersion::V1_4Extended) && section.page.gutter > 0 {
        section.page.left += std::mem::take(&mut section.page.gutter);
        lost.push("gutter");
    }
    if !NUMBERS.contains(&section.number_format) {
        section.number_format = NumberFormat::Decimal;
        lost.push("number-format");
    }
    let mut unused = false;
    for part in [&mut section.header, &mut section.footer] {
        if !section.different_even {
            unused |= part.even.take().is_some();
        }
        if !section.different_first {
            unused |= part.first.take().is_some();
        }
    }
    if unused {
        lost.push("unused-header");
    }
    lines(&mut section.header);
    lines(&mut section.footer);
    if fields(&mut section.header, version) | fields(&mut section.footer, version) {
        lost.push("field");
    }
    let shown =
        |part: &HeaderFooter| part.odd.is_some() || part.even.is_some() || part.first.is_some();
    let page = &mut section.page;
    if distances(&mut page.top, &mut page.header, shown(&section.header))
        | distances(&mut page.bottom, &mut page.footer, shown(&section.footer))
    {
        lost.push("header-distance");
    }
    if !fit_columns(section) {
        lost.push("columns");
    }
    lost
}

/// Columns that are wider together than the page have no form in ODT.
fn fit_columns(section: &mut Section) -> bool {
    let Some(last) = section.columns.last_mut() else {
        return true;
    };
    last.gap_after = 0;
    let used: u64 = section
        .columns
        .iter()
        .map(|c| u64::from(c.width) + u64::from(c.gap_after))
        .sum();
    let room = section.page.content_size().map_or(0, |(width, _)| width);
    let fits = used <= u64::from(room);
    if !fits {
        section.columns = Vec::new();
        section.separator = false;
    }
    fits
}

/// Whether a list goes on over the start of this block, so that no section can begin there.
fn inside_list(model: &Model, index: usize) -> Result<bool> {
    let list = |index: usize| -> Result<Option<String>> {
        let Some(&id) = model.order().get(index) else {
            return Ok(None);
        };
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            return Ok(None);
        }
        let flow = model.resolved_paragraph(id)?.1;
        Ok(flow.numbering.map(|number| number.instance))
    };
    let Some(before) = index.checked_sub(1) else {
        return Ok(false);
    };
    let own = list(index)?;
    Ok(own.is_some() && own == list(before)?)
}

/// The columns of the blocks from `start` on, until the next section ends them.
fn begin(all: &mut Vec<Columns>, start: usize, section: &Section) {
    if section.columns.len() > 1 || section.separator {
        all.push(Columns {
            blocks: start..usize::MAX,
            section: section.clone(),
        });
    }
}

fn end(all: &mut [Columns], at: usize) {
    if let Some(last) = all.last_mut()
        && last.blocks.end == usize::MAX
    {
        last.blocks.end = at;
    }
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    version: OdfVersion,
    differences: &mut Vec<ConversionDifference>,
) -> Result<(Option<Snapshot>, Vec<Columns>)> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let mut starts = Vec::new();
    for (index, &id) in model.order().iter().enumerate() {
        if matches!(model.object(id)?, Object::Paragraph(_))
            && let Some(section) = model.paragraph_properties(id)?.section.as_deref()
        {
            starts.push((index, id, section.clone()));
        }
    }
    let flows = |section: &Section| {
        matches!(
            section.start,
            SectionBreak::Continuous | SectionBreak::NextColumn
        )
    };
    let mut changed = Vec::new();
    let mut columns = Vec::new();
    let mut before: Option<Section> = None;
    for (place, (index, id, old)) in starts.iter().enumerate() {
        let mut section = old.clone();
        let mut lost = Vec::new();
        let mut next = None;
        if let Some(before) = &before {
            link(&mut section.header, &before.header);
            link(&mut section.footer, &before.footer);
        }
        if let Some(page) = before.as_ref().filter(|_| flows(old)) {
            // A page style begins on a new page, so only the columns change here.
            let same = section.page == page.page
                && section.header == page.header
                && section.footer == page.footer
                && section.number_format == page.number_format
                && section.number_start.is_none();
            if !same || old.start == SectionBreak::NextColumn {
                lost.push("section-within-page");
            }
            section.page = page.page;
            if !fit_columns(&mut section) {
                lost.push("columns");
            }
            if inside_list(model, *index)? {
                lost.push("section-within-page");
            } else {
                end(&mut columns, *index);
                begin(&mut columns, *index, &section);
            }
        } else {
            section.start = match section.start {
                SectionBreak::Continuous | SectionBreak::NextColumn => SectionBreak::NextPage,
                start => start,
            };
            before = Some(section.clone());
            lost = hold(&mut section, version);
            end(&mut columns, *index);
            // Columns of a page would also hold the sections that follow on it.
            if starts
                .get(place + 1)
                .is_some_and(|(_, _, next)| flows(next))
            {
                begin(&mut columns, *index, &section);
                section.columns = Vec::new();
                section.separator = false;
            }
            next = Some(Box::new(section));
        }
        lost.dedup();
        differences.extend(lost.into_iter().map(|setting| ConversionDifference {
            subject: ConversionSubject::Layout {
                object: Some(*id),
                setting,
            },
            effect: ConversionEffect::Flatten,
        }));
        let properties = model.paragraph_properties(*id)?;
        if next != properties.section {
            let mut properties = properties.clone();
            properties.section = next;
            changed.push((*id, properties));
        }
    }
    end(&mut columns, model.order().len());
    if changed.is_empty() {
        return Ok((materialized, columns));
    }
    let output = base.preview_edit(|tx| {
        for (id, properties) in changed {
            tx.set_paragraph_properties(id, properties)?;
        }
        Ok(())
    })?;
    Ok((Some(output), columns))
}

/// The styles of the headers and footers in `model`. It holds only their text, so they come from the
/// source, where a header with the same text has them.
pub(super) fn styles(
    parts: &Parts,
    model: &Model,
    version: OdfVersion,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Vec<RunningText>> {
    let mut texts = running_texts(parts)?;
    for text in &mut texts {
        let mut part = HeaderFooter {
            odd: Some(std::mem::take(&mut text.runs)),
            ..HeaderFooter::default()
        };
        lines(&mut part);
        fields(&mut part, version);
        text.runs = part.odd.unwrap_or_default();
    }
    matched(texts, model, differences)
}

/// Those of the texts that the model still has, and a name for each that loses its formats.
pub(super) fn matched(
    mut texts: Vec<RunningText>,
    model: &Model,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Vec<RunningText>> {
    if texts.is_empty() {
        return Ok(texts);
    }
    let mut unclear = Vec::new();
    for &id in model.order() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        let Some(section) = model.paragraph_properties(id)?.section.as_deref() else {
            continue;
        };
        let mut lost = false;
        for (footer, part) in [(false, &section.header), (true, &section.footer)] {
            for runs in [&part.odd, &part.even, &part.first].into_iter().flatten() {
                let mut same = texts
                    .iter()
                    .filter(|text| text.footer == footer && text.runs == *runs);
                let first = same.next();
                if first.is_none_or(|first| same.any(|other| other.lines != first.lines)) {
                    lost = true;
                    unclear.push((footer, runs.clone()));
                }
                lost |= first.is_some_and(|first| first.lost);
            }
        }
        if lost {
            differences.push(ConversionDifference {
                subject: ConversionSubject::Layout {
                    object: Some(id),
                    setting: "header-format",
                },
                effect: ConversionEffect::Flatten,
            });
        }
    }
    texts.retain(|text| {
        !unclear
            .iter()
            .any(|(footer, runs)| *footer == text.footer && *runs == text.runs)
    });
    Ok(texts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FileFormat, Package};

    #[test]
    fn paragraphs_of_a_header_stay_apart() -> Result<()> {
        let text = |value: &str| HeaderRun::Text(value.to_owned());
        let mut section = Section::default();
        section.header.odd = Some(vec![
            text("a\nb"),
            HeaderRun::Field(Field::Page),
            text("\n"),
        ]);
        assert!(hold(&mut section, OdfVersion::V1_4).is_empty());
        let expected = [
            text("a"),
            text("\n"),
            text("b"),
            HeaderRun::Field(Field::Page),
            text("\n"),
        ];
        assert_eq!(section.header.odd.as_deref(), Some(&expected[..]));
        let format = FileFormat::Odt(OdfVersion::V1_4);
        let (package, document) = Package::create(format)?;
        let blank = document.snapshot()?;
        let first = blank.model().order()[0];
        let changed = document.edit(blank.version(), |tx| {
            let mut properties = tx.model().paragraph_properties(first)?.clone();
            properties.section = Some(Box::new(section.clone()));
            tx.set_paragraph_properties(first, properties)
        })?;
        let saved = Package::open(&package.encode(&changed)?)?.1.snapshot()?;
        let first = saved.model().order()[0];
        let found = saved.model().paragraph_properties(first)?;
        assert_eq!(found.section.as_deref(), Some(&section));
        Ok(())
    }
}
