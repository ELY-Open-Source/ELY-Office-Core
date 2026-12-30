use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{Field, HeaderFooter, HeaderRun, Model, ModelError, Object, ObjectId, Section};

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

fn resolve<'a>(
    sections: &[(ObjectId, &'a Section)],
    page: &PageText,
    context: &PageContext<'_>,
    part: impl Fn(&Section) -> &HeaderFooter,
) -> Result<String, FieldError> {
    let (_, current) = sections.last().ok_or(ModelError::InvalidLocation)?;
    let first = page.in_section == 1 && current.different_first;
    let even = page.physical.is_multiple_of(2) && current.different_even;
    let mut result = String::new();
    for &(owner, section) in sections.iter().rev() {
        let source: &'a HeaderFooter = part(section);
        let runs = if first {
            &source.first
        } else if even {
            &source.even
        } else {
            &source.odd
        };
        let Some(runs) = runs else { continue };
        let total = number(current.number_format, context.total)?;
        for run in runs {
            let text = match run {
                HeaderRun::Text(s) => s,
                HeaderRun::Field(Field::Date) => context.date,
                HeaderRun::Field(Field::Page) => &page.displayed,
                HeaderRun::Field(Field::NumPages) => &total,
                HeaderRun::Field(Field::Reference(name)) => context
                    .references
                    .get(name)
                    .ok_or_else(|| FieldError::MissingReference {
                        section: owner,
                        name: name.clone(),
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

pub(crate) fn displayed(
    format: eoc_model::NumberFormat,
    number_start: u32,
    origin: u32,
    physical: u32,
) -> Result<String, ModelError> {
    let offset = physical
        .checked_sub(origin)
        .ok_or(ModelError::InvalidLocation)?;
    let value = number_start
        .checked_add(offset)
        .ok_or(ModelError::ResourceLimit)?;
    number(format, value)
}

pub fn page_text(
    model: &Model,
    paragraph: ObjectId,
    context: &PageContext<'_>,
) -> Result<PageText, FieldError> {
    page_details(true, model, paragraph, context)
}

pub(super) fn page_details(
    running: bool,
    model: &Model,
    paragraph: ObjectId,
    context: &PageContext<'_>,
) -> Result<PageText, FieldError> {
    let physical = context.physical;
    if physical == 0 || physical > context.total {
        return Err(ModelError::InvalidLocation.into());
    }
    model.paragraph_properties(paragraph)?;
    let default = Section::default();
    let mut sections = Vec::new();
    let mut origin = 1;
    let mut physical_start = 1;
    let mut number_start = 1;
    for &id in model.order() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        let props = model.paragraph_properties(id)?;
        if let Some(section) = props
            .section
            .as_deref()
            .or_else(|| sections.is_empty().then_some(&default))
        {
            let at = if sections.is_empty() {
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
            sections.push((id, section));
            if let Some(start) = section.number_start {
                origin = at;
                number_start = start;
            }
            physical_start = at;
        }
        if id == paragraph {
            break;
        }
    }
    let (_, section) = sections.last().ok_or(ModelError::InvalidLocation)?;
    let mut page = PageText {
        physical,
        in_section: physical - physical_start + 1,
        displayed: displayed(section.number_format, number_start, origin, physical)?,
        header: String::new(),
        footer: String::new(),
    };
    if !running {
        return Ok(page);
    }
    page.header = resolve(&sections, &page, context, |s| &s.header)?;
    page.footer = resolve(&sections, &page, context, |s| &s.footer)?;
    Ok(page)
}
