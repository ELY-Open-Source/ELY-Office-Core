//! Document-level entries. Everything here comes from the caller, never from the source file.
use super::{Id, PdfError, Result, Writer, unicode};
use crate::structure;
use eoc_model::{Model, ObjectId};
use std::fmt::Write;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PdfTime {
    /// Milliseconds since 1970-01-01T00:00:00Z.
    pub unix_ms: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PdfProperties {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    /// The application that made the source document.
    pub creator: Option<String>,
    pub created: Option<PdfTime>,
    pub modified: Option<PdfTime>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PdfPictures {
    /// Every sample of the document, and its own JPEG data.
    #[default]
    Lossless,
    /// Smaller files with less detail, as Word writes them at its standard quality: 200 samples
    /// per inch for anything from 275 on, and JPEG except for pictures with a palette. Unlike Word
    /// it keeps the document's own JPEG data, or a lossless form, where that is smaller.
    Reduced,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PdfOptions {
    pub properties: PdfProperties,
    pub pictures: PdfPictures,
    /// A BCP 47 tag that replaces the language declared by the document.
    pub language: Option<String>,
}

/// What a reader using assistive technology will miss in this file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PdfReport {
    pub missing_title: bool,
    pub missing_language: bool,
    /// Printed pictures and charts without alternative text, in paint order.
    pub missing_alternatives: Vec<ObjectId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PdfFile {
    pub bytes: Vec<u8>,
    pub report: PdfReport,
}

impl PdfOptions {
    pub(super) fn language(&self, model: &Model) -> Result<Option<Arc<str>>> {
        match &self.language {
            Some(tag) => structure::language(tag)
                .map(Some)
                .ok_or(PdfError::InvalidLanguage),
            None => Ok(model.document_language().and_then(structure::language)),
        }
    }
}

// Civil date from days, for the proleptic Gregorian calendar.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, doy - (153 * mp + 2) / 5 + 1)
}

impl PdfTime {
    fn parts(self) -> Result<[i64; 6]> {
        let seconds = self.unix_ms.div_euclid(1000);
        let (year, month, day) = civil(seconds.div_euclid(86_400));
        if !(1..=9999).contains(&year) {
            return Err(PdfError::InvalidProperty);
        }
        let time = seconds.rem_euclid(86_400);
        Ok([year, month, day, time / 3600, time / 60 % 60, time % 60])
    }

    fn info(self) -> Result<String> {
        let [year, month, day, hour, minute, second] = self.parts()?;
        Ok(format!(
            "(D:{year:04}{month:02}{day:02}{hour:02}{minute:02}{second:02}Z)"
        ))
    }

    fn xmp(self) -> Result<String> {
        let [year, month, day, hour, minute, second] = self.parts()?;
        Ok(format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
        ))
    }
}

fn escape(value: &str) -> Result<String> {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' | '\n' | '\r' => out.push(' '),
            // XML 1.0 has no representation for these characters.
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {
                return Err(PdfError::InvalidProperty);
            }
            c => out.push(c),
        }
    }
    Ok(out)
}

pub(super) struct Entries {
    pub(super) catalog: String,
    pub(super) info: Option<Id>,
}

/// ISO 32000-1 §§14.3.2 and 14.3.3. Both forms carry the same values.
pub(super) fn write(
    out: &mut Writer<'_>,
    properties: &PdfProperties,
    language: Option<&str>,
) -> Result<Entries> {
    let mut catalog = String::new();
    if let Some(tag) = language {
        write!(catalog, " /Lang ({tag})")?;
    }
    let text = |value: &Option<String>| value.clone().filter(|v| !v.trim().is_empty());
    let title = text(&properties.title);
    let author = text(&properties.author);
    let subject = text(&properties.subject);
    let mut info = String::new();
    let mut xmp = String::new();
    if let Some(value) = &title {
        catalog.push_str(" /ViewerPreferences << /DisplayDocTitle true >>");
        write!(info, " /Title <{}>", unicode(value, true)?)?;
        let value = escape(value)?;
        write!(
            xmp,
            "<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{value}</rdf:li></rdf:Alt></dc:title>"
        )?;
    }
    if let Some(value) = &author {
        write!(info, " /Author <{}>", unicode(value, true)?)?;
        let value = escape(value)?;
        write!(
            xmp,
            "<dc:creator><rdf:Seq><rdf:li>{value}</rdf:li></rdf:Seq></dc:creator>"
        )?;
    }
    if let Some(value) = &subject {
        write!(info, " /Subject <{}>", unicode(value, true)?)?;
        let value = escape(value)?;
        write!(
            xmp,
            "<dc:description><rdf:Alt><rdf:li xml:lang=\"x-default\">{value}</rdf:li></rdf:Alt></dc:description>"
        )?;
    }
    for (value, key, tag) in [
        (text(&properties.keywords), "Keywords", "pdf:Keywords"),
        (text(&properties.creator), "Creator", "xmp:CreatorTool"),
    ] {
        if let Some(value) = value {
            write!(info, " /{key} <{}>", unicode(&value, true)?)?;
            write!(xmp, "<{tag}>{}</{tag}>", escape(&value)?)?;
        }
    }
    for (value, key, tag) in [
        (properties.created, "CreationDate", "xmp:CreateDate"),
        (properties.modified, "ModDate", "xmp:ModifyDate"),
    ] {
        if let Some(value) = value {
            write!(info, " /{key} {}", value.info()?)?;
            write!(xmp, "<{tag}>{}</{tag}>", value.xmp()?)?;
        }
    }
    if info.is_empty() {
        return Ok(Entries {
            catalog,
            info: None,
        });
    }
    if let Some(tag) = language {
        write!(
            xmp,
            "<dc:language><rdf:Bag><rdf:li>{tag}</rdf:li></rdf:Bag></dc:language>"
        )?;
    }
    let packet = format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" \
         xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\">{xmp}\
         </rdf:Description></rdf:RDF></x:xmpmeta>\n<?xpacket end=\"r\"?>"
    );
    let metadata = out.stream(" /Type /Metadata /Subtype /XML", packet.as_bytes())?;
    write!(catalog, " /Metadata {metadata} 0 R")?;
    let id = out.reserve()?;
    out.object(id, &format!("<<{info} >>"))?;
    Ok(Entries {
        catalog,
        info: Some(id),
    })
}
