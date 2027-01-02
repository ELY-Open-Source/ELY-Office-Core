use std::num::NonZeroU32;

use eoc_model::{
    Alignment, Field, Format, HeaderFooter, HeaderRun, ModelError, Object, ObjectId, ParagraphFlow,
    ParagraphFormat, ParagraphProperties, Section, Transaction,
};

pub enum Template<'a> {
    Report {
        title: &'a str,
        author: &'a str,
        chapters: &'a [(&'a str, &'a str)],
    },
    Letter {
        date: &'a str,
        recipient: &'a str,
        subject: &'a str,
        body: &'a str,
        signature: &'a str,
    },
}

fn paragraph(
    tx: &mut Transaction<'_>,
    first: &mut Option<ObjectId>,
    text: &str,
    alignment: Alignment,
    heading: Option<NonZeroU32>,
    size: Option<NonZeroU32>,
) -> Result<ObjectId, ModelError> {
    let value = Object::Paragraph(text.into());
    let id = if let Some(id) = first.take() {
        tx.replace(id, value)?;
        id
    } else {
        tx.insert(value)?
    };
    tx.set_paragraph_format(
        id,
        ParagraphFormat {
            heading_level: heading,
            alignment: Some(alignment),
        },
    )?;
    let section = tx.model().paragraph_properties(id)?.section.clone();
    tx.set_paragraph_properties(
        id,
        ParagraphProperties {
            section,
            flow: ParagraphFlow {
                after: Some(if size.is_some() { 240 } else { 120 }),
                keep_next: size.map(|_| true),
                widow_control: Some(true),
                ..Default::default()
            },
            ..Default::default()
        },
    )?;
    if size.is_some() && !text.is_empty() {
        tx.set_text_format(
            id,
            0..text.len(),
            Format {
                bold: Some(true),
                font_size_hundredths_pt: size,
                ..Default::default()
            },
        )?;
    }
    Ok(id)
}

fn lines(
    tx: &mut Transaction<'_>,
    first: &mut Option<ObjectId>,
    text: &str,
) -> Result<(), ModelError> {
    for line in text.split('\n') {
        paragraph(
            tx,
            first,
            line.strip_suffix('\r').unwrap_or(line),
            Alignment::Start,
            None,
            None,
        )?;
    }
    Ok(())
}

/// Whether these are the properties in a new document, which may name its page.
fn is_new(properties: &ParagraphProperties) -> bool {
    let mut properties = properties.clone();
    properties
        .section
        .take_if(|section| **section == Section::default());
    properties == ParagraphProperties::default()
}

pub fn apply_template(tx: &mut Transaction<'_>, template: Template<'_>) -> Result<(), ModelError> {
    let mut first = match tx.model().order() {
        [] => None,
        &[id]
            if matches!(tx.model().object(id)?,Object::Paragraph(s) if s.is_empty())
                && is_new(tx.model().paragraph_properties(id)?)
                && tx.model().paragraph_format(id)? == ParagraphFormat::default()
                && tx.model().object_style(id)?.is_none() =>
        {
            Some(id)
        }
        _ => return Err(ModelError::InvalidLocation),
    };
    match template {
        Template::Report {
            title,
            author,
            chapters,
        } => {
            let cover = paragraph(
                tx,
                &mut first,
                title,
                Alignment::Center,
                None,
                NonZeroU32::new(2200),
            )?;
            let mut properties = tx.model().paragraph_properties(cover)?.clone();
            properties.section = Some(Box::new(Section {
                footer: HeaderFooter {
                    odd: Some(vec![HeaderRun::Field(Field::Page)]),
                    ..Default::default()
                },
                ..Default::default()
            }));
            tx.set_paragraph_properties(cover, properties)?;
            paragraph(tx, &mut first, author, Alignment::Center, None, None)?;
            for &(heading, body) in chapters {
                paragraph(
                    tx,
                    &mut first,
                    heading,
                    Alignment::Start,
                    NonZeroU32::new(1),
                    NonZeroU32::new(1600),
                )?;
                lines(tx, &mut first, body)?;
            }
        }
        Template::Letter {
            date,
            recipient,
            subject,
            body,
            signature,
        } => {
            paragraph(tx, &mut first, date, Alignment::End, None, None)?;
            lines(tx, &mut first, recipient)?;
            paragraph(
                tx,
                &mut first,
                subject,
                Alignment::Center,
                None,
                NonZeroU32::new(1400),
            )?;
            lines(tx, &mut first, body)?;
            paragraph(tx, &mut first, signature, Alignment::End, None, None)?;
        }
    }
    Ok(())
}
