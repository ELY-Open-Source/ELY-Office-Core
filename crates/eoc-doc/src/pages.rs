use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::LazyLock;

use eoc_model::{
    Field, FieldCode, HeaderFooter, HeaderRun, Model, ModelError, NumberFormat, Object, ObjectId,
    Section, SectionBreak,
};

use crate::lists::number;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageLayout {
    pub body_x: Range<u32>,
    pub body_y: Range<u32>,
    pub columns: Vec<Range<u32>>,
    pub separators: Vec<u32>,
}

pub fn page_layout(section: &Section, physical: u32) -> Result<PageLayout, ModelError> {
    if physical == 0 {
        return Err(ModelError::InvalidLocation);
    }
    section.validate()?;
    let page = section.page;
    let mirror = page.mirror && physical.is_multiple_of(2);
    let left = if mirror {
        page.right
    } else {
        page.left + page.gutter
    };
    let (width, height) = page.content_size()?;
    let top = page.top.unsigned_abs();
    let mut layout = PageLayout {
        body_x: left..left + width,
        body_y: top..top + height,
        columns: Vec::new(),
        separators: Vec::new(),
    };
    if section.columns.is_empty() {
        layout.columns.push(layout.body_x.clone());
    } else {
        let mut x = left;
        for (i, column) in section.columns.iter().enumerate() {
            let end = x + column.width;
            layout.columns.push(x..end);
            if i + 1 < section.columns.len() {
                if section.separator {
                    layout.separators.push(end + column.gap_after / 2);
                }
                x = end + column.gap_after;
            }
        }
    }
    Ok(layout)
}

pub struct PageContext<'a> {
    pub physical: u32,
    pub total: u32,
    /// First physical page of each section keyed by its opening paragraph.
    pub starts: &'a BTreeMap<ObjectId, u32>,
    pub date: &'a str,
    pub references: &'a BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageText {
    pub physical: u32,
    pub in_section: u32,
    /// The number of the page before its format is applied.
    pub ordinal: u32,
    pub displayed: String,
    pub header: String,
    pub footer: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FieldError {
    Model(ModelError),
    MissingStart(ObjectId),
    MissingReference { section: ObjectId, name: String },
}

impl From<ModelError> for FieldError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

pub(super) enum Value<'a> {
    Literal(&'a str),
    Date,
    Page(Option<NumberFormat>),
    Total(Option<NumberFormat>),
    Section(Option<NumberFormat>),
    Reference(&'a str),
}

pub(super) fn value(run: &HeaderRun) -> Result<Value<'_>, ModelError> {
    Ok(match run {
        HeaderRun::Text(text) => Value::Literal(text),
        HeaderRun::Field(Field::Page) => Value::Page(None),
        HeaderRun::Field(Field::NumPages) => Value::Total(None),
        HeaderRun::Field(Field::SectionPages) => Value::Section(None),
        HeaderRun::Field(Field::Reference(name)) => Value::Reference(name),
        HeaderRun::Field(Field::Date) => Value::Date,
        HeaderRun::Field(Field::Stored { field, result, .. }) => {
            if field.locked {
                Value::Literal(result)
            } else if field.instruction.trim().eq_ignore_ascii_case("DATE") {
                Value::Date
            } else {
                match field.code() {
                    Some(FieldCode::Page) => Value::Page(field.number_format()),
                    Some(FieldCode::NumPages) => Value::Total(field.number_format()),
                    Some(FieldCode::SectionPages) => Value::Section(field.number_format()),
                    Some(FieldCode::Reference(name)) => Value::Reference(name),
                    _ => return Err(ModelError::InvalidLocation),
                }
            }
        }
    })
}

fn resolve(
    sections: &[(ObjectId, &Section)],
    page: &PageText,
    context: &PageContext<'_>,
    ordinal: u32,
    section_count: &impl Fn() -> Result<u32, FieldError>,
    part: impl Fn(&Section) -> &HeaderFooter,
) -> Result<String, FieldError> {
    let (_, current) = sections.last().ok_or(ModelError::InvalidLocation)?;
    let first = page.in_section == 1 && current.different_first;
    // Word and ODF go by the printed number, not by the sheet.
    let even = ordinal.is_multiple_of(2) && current.different_even;
    let mut result = String::new();
    for &(owner, section) in sections.iter().rev() {
        let source = part(section);
        let runs = if first {
            &source.first
        } else if even {
            &source.even
        } else {
            &source.odd
        };
        let Some(runs) = runs else { continue };
        for run in runs {
            let text =
                match value(run)? {
                    Value::Literal(text) => text,
                    Value::Date => context.date,
                    Value::Page(None) => &page.displayed,
                    Value::Page(Some(format)) => &number(format, ordinal)?,
                    Value::Total(format) => {
                        &number(format.unwrap_or(current.number_format), context.total)?
                    }
                    Value::Section(format) => {
                        &number(format.unwrap_or(current.number_format), section_count()?)?
                    }
                    Value::Reference(name) => context.references.get(name).ok_or_else(|| {
                        FieldError::MissingReference {
                            section: owner,
                            name: name.to_owned(),
                        }
                    })?,
                };
            result
                .try_reserve(text.len())
                .map_err(|_| ModelError::ResourceLimit)?;
            result.push_str(text);
        }
        break;
    }
    Ok(result)
}

fn page_number(number_start: u32, origin: u32, physical: u32) -> Result<u32, ModelError> {
    let offset = physical
        .checked_sub(origin)
        .ok_or(ModelError::InvalidLocation)?;
    number_start
        .checked_add(offset)
        .ok_or(ModelError::ResourceLimit)
}

pub(crate) fn displayed(
    format: NumberFormat,
    number_start: u32,
    origin: u32,
    physical: u32,
) -> Result<String, ModelError> {
    number(format, page_number(number_start, origin, physical)?)
}

// Callers supplying only starts have no measured page owners for continuous sections.
fn supplied_end(
    model: &Model,
    following: &[ObjectId],
    section: &Section,
    context: &PageContext<'_>,
) -> Result<u32, FieldError> {
    for &id in following {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        if let Some(next) = model.paragraph_properties(id)?.section.as_deref() {
            let start = *context
                .starts
                .get(&id)
                .ok_or(FieldError::MissingStart(id))?;
            if start == 0 || start > context.total {
                return Err(ModelError::InvalidLocation.into());
            }
            let shared = next.page == section.page
                && (next.start == SectionBreak::Continuous
                    || next.start == SectionBreak::NextColumn
                        && next.columns == section.columns
                        && section.columns.len() > 1);
            return Ok(if shared { start } else { start - 1 });
        }
    }
    Ok(context.total)
}

/// Section openings in document order. The first paragraph opens one even without attributes.
pub(super) struct Sections<'a>(Vec<(ObjectId, &'a Section)>);

impl<'a> Sections<'a> {
    pub(super) fn new(model: &'a Model) -> Result<Self, ModelError> {
        Self::collect(model, None).map(|(sections, _)| sections)
    }

    /// The openings up to one paragraph, and the objects after it.
    fn collect(
        model: &'a Model,
        last: Option<ObjectId>,
    ) -> Result<(Self, &'a [ObjectId]), ModelError> {
        static DEFAULT: LazyLock<Section> = LazyLock::new(Section::default);
        let mut openings = Vec::new();
        let mut objects = model.order().iter();
        for &id in objects.by_ref() {
            if !matches!(model.object(id)?, Object::Paragraph(_)) {
                continue;
            }
            let section = model.paragraph_properties(id)?.section.as_deref();
            if let Some(section) = section.or_else(|| openings.is_empty().then_some(&*DEFAULT)) {
                openings.push((id, section));
            }
            if last == Some(id) {
                break;
            }
        }
        Ok((Self(openings), objects.as_slice()))
    }

    pub(super) fn through(
        &self,
        opening: ObjectId,
    ) -> Result<&[(ObjectId, &'a Section)], ModelError> {
        let last = self.0.iter().position(|&(id, _)| id == opening);
        Ok(&self.0[..=last.ok_or(ModelError::InvalidLocation)?])
    }
}

pub fn page_text(
    model: &Model,
    paragraph: ObjectId,
    context: &PageContext<'_>,
) -> Result<PageText, FieldError> {
    model.paragraph_properties(paragraph)?;
    let (sections, following) = Sections::collect(model, Some(paragraph))?;
    page_details(true, &sections.0, context, |section| {
        supplied_end(model, following, section, context)
    })
}

/// `end` gives the last physical page of the section, which only some fields need.
pub(super) fn page_details(
    running: bool,
    sections: &[(ObjectId, &Section)],
    context: &PageContext<'_>,
    end: impl Fn(&Section) -> Result<u32, FieldError>,
) -> Result<PageText, FieldError> {
    let physical = context.physical;
    if physical == 0 || physical > context.total {
        return Err(ModelError::InvalidLocation.into());
    }
    let mut origin = 1;
    let mut physical_start = 1;
    let mut number_start = 1;
    for (index, &(id, section)) in sections.iter().enumerate() {
        let at = if index == 0 {
            1
        } else {
            *context
                .starts
                .get(&id)
                .ok_or(FieldError::MissingStart(id))?
        };
        if at < physical_start || at > physical {
            return Err(ModelError::InvalidLocation.into());
        }
        if let Some(start) = section.number_start {
            origin = at;
            number_start = start;
        }
        physical_start = at;
    }
    let (_, section) = sections.last().ok_or(ModelError::InvalidLocation)?;
    let ordinal = page_number(number_start, origin, physical)?;
    let mut page = PageText {
        physical,
        in_section: physical - physical_start + 1,
        ordinal,
        displayed: number(section.number_format, ordinal)?,
        header: String::new(),
        footer: String::new(),
    };
    if !running {
        return Ok(page);
    }
    let count = std::cell::OnceCell::new();
    let section_count = || {
        count
            .get_or_init(|| {
                let end = end(section)?;
                if end < physical || end > context.total {
                    return Err(FieldError::Model(ModelError::InvalidLocation));
                }
                Ok(end - physical_start + 1)
            })
            .clone()
    };
    page.header = resolve(sections, &page, context, ordinal, &section_count, |s| {
        &s.header
    })?;
    page.footer = resolve(sections, &page, context, ordinal, &section_count, |s| {
        &s.footer
    })?;
    Ok(page)
}
