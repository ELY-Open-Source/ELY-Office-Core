use super::{Id, Page, PdfError, Result, Tags, Writer, pt, real, unicode};
use eoc_doc::PrintedLine;
use eoc_model::{EMU_PER_PT, Model, Object, ObjectId, ReferenceKind, TextReference};
use eoc_text::{Cluster, Position, boundary, is_hard_break};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::ops::Range;

#[derive(Default)]
struct References<'a> {
    bookmarks: Vec<&'a TextReference>,
    links: Vec<&'a TextReference>,
}

impl<'a> References<'a> {
    fn new(items: &'a [TextReference]) -> Self {
        let mut grouped = Self::default();
        for item in items {
            match item.kind {
                ReferenceKind::Bookmark(_) => grouped.bookmarks.push(item),
                ReferenceKind::Hyperlink(_) => grouped.links.push(item),
                _ => {}
            }
        }
        grouped
    }
}

struct Annotation<'a> {
    id: Id,
    object: ObjectId,
    target: &'a str,
    data: String,
}

struct Bookmark<'a> {
    id: Id,
    name: &'a str,
    destination: String,
}

pub(super) struct Navigation<'a> {
    model: &'a Model,
    index: BTreeMap<ObjectId, References<'a>>,
    bookmarks: Vec<Bookmark<'a>>,
    locations: BTreeMap<&'a str, usize>,
    annotations: Vec<Annotation<'a>>,
}

// The editor places grapheme stops at equal intervals along the shaped cluster.
fn stop(line: &PrintedLine, cluster: &Cluster, byte: usize) -> Result<f64> {
    let count = cluster.graphemes.len();
    let index = if byte == cluster.bytes.start {
        0
    } else if byte == cluster.bytes.end {
        count
    } else {
        let at = Position::Utf8(byte - cluster.bytes.start);
        boundary(&line.text[cluster.bytes.clone()], at)
            .ok_or(PdfError::UnsupportedLink(line.object))?
            .grapheme
    };
    if count == 0 || index > count {
        return Err(PdfError::InvalidText(line.object));
    }
    let position = if cluster.rtl { count - index } else { index };
    let offset = cluster.advance as f64 * (position as f64 / count as f64);
    Ok(((line.x + cluster.start) as f64 + offset) / EMU_PER_PT as f64)
}

fn anchor(line: &PrintedLine, byte: usize) -> Result<String> {
    let clusters = &line.line.clusters;
    let i = clusters.partition_point(|c| c.bytes.end <= byte);
    let Some(cluster) = clusters.get(i).or_else(|| clusters.last()) else {
        return Ok(pt(line.x));
    };
    Ok(real(stop(line, cluster, byte)?))
}

fn linked(line: &PrintedLine, bytes: Range<usize>) -> Result<Vec<Range<f64>>> {
    let clusters = &line.line.clusters;
    let i = clusters.partition_point(|c| c.bytes.end <= bytes.start);
    let mut parts = Vec::new();
    for cluster in clusters[i..]
        .iter()
        .take_while(|c| c.bytes.start < bytes.end)
    {
        let first = stop(line, cluster, bytes.start.max(cluster.bytes.start))?;
        let last = stop(line, cluster, bytes.end.min(cluster.bytes.end))?;
        if first != last {
            parts.push(first.min(last)..first.max(last));
        }
    }
    parts.sort_unstable_by(|a, b| a.start.total_cmp(&b.start));
    let mut merged: Vec<Range<f64>> = Vec::new();
    for part in parts {
        if let Some(last) = merged.last_mut()
            && last.end >= part.start
        {
            last.end = last.end.max(part.end);
        } else {
            merged.push(part);
        }
    }
    Ok(merged)
}

fn uri(value: &str, object: ObjectId) -> Result<String> {
    let (scheme, rest) = value
        .split_once(':')
        .ok_or(PdfError::UnsupportedLink(object))?;
    let supported = match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => rest.strip_prefix("//").is_some_and(|s| !s.is_empty()),
        "mailto" => !rest.is_empty(),
        _ => false,
    };
    if !supported || !value.bytes().all(|c| c.is_ascii_graphic()) || value.len() > 32_767 {
        return Err(PdfError::UnsupportedLink(object));
    }
    let mut hex = String::new();
    for byte in value.bytes() {
        write!(hex, "{byte:02X}")?;
    }
    Ok(format!("/A << /S /URI /URI <{hex}> >>"))
}

impl<'a> Navigation<'a> {
    pub(super) fn new(model: &'a Model) -> Self {
        Self {
            model,
            index: BTreeMap::new(),
            bookmarks: Vec::new(),
            locations: BTreeMap::new(),
            annotations: Vec::new(),
        }
    }

    pub(super) fn line(
        &mut self,
        out: &mut Writer<'_>,
        tags: &mut Tags,
        page: &mut Page,
        line: &PrintedLine,
    ) -> Result<()> {
        let Some(source) = &line.source else {
            return Ok(());
        };
        let object = line.object;
        let Object::Paragraph(text) = self.model.object(object)? else {
            return Err(PdfError::InvalidText(object));
        };
        if text.get(source.clone()) != Some(&line.text[line.line.bytes.clone()]) {
            return Err(PdfError::InvalidText(object));
        }
        let refs = &self.model.paragraph_properties(object)?.references;
        let items = self
            .index
            .entry(object)
            .or_insert_with(|| References::new(refs));
        let top = page.height - line.baseline + line.line.thickness * 4 / 5;
        let bottom = top - line.line.thickness;
        let display = |at: usize| line.line.bytes.start + (at - source.start);
        // A trailing mandatory break owns its following empty line, even on another page.
        let terminal =
            source.end == text.len() && (source.is_empty() || !text.ends_with(is_hard_break));
        let first = items
            .bookmarks
            .partition_point(|r| r.bytes.start < source.start);
        for &reference in &items.bookmarks[first..] {
            let at = reference.bytes.start;
            if at > source.end || (at == source.end && !terminal) {
                break;
            }
            let ReferenceKind::Bookmark(name) = &reference.kind else {
                continue;
            };
            let x = anchor(line, display(at))?;
            let destination = format!("[{} 0 R /XYZ {x} {} null]", page.id, pt(top));
            if self
                .locations
                .insert(name.as_str(), self.bookmarks.len())
                .is_some()
            {
                return Err(PdfError::UnsupportedLink(object));
            }
            self.bookmarks.push(Bookmark {
                id: out.reserve()?,
                name,
                destination,
            });
        }
        let first = items.links.partition_point(|r| r.bytes.end <= source.start);
        for &reference in items.links[first..]
            .iter()
            .take_while(|r| r.bytes.start < source.end)
        {
            let ReferenceKind::Hyperlink(target) = &reference.kind else {
                continue;
            };
            let bytes = display(reference.bytes.start.max(source.start))
                ..display(reference.bytes.end.min(source.end));
            for range in linked(line, bytes)? {
                let id = out.reserve()?;
                let parent = tags.link(out, page.id, id)?;
                write!(page.annotations, " {id} 0 R")?;
                let data = format!(
                    "/Type /Annot /Subtype /Link /P {} 0 R /StructParent {parent} /F 4 /Border [0 0 0] /Rect [{} {} {} {}]",
                    page.id,
                    real(range.start),
                    pt(bottom),
                    real(range.end),
                    pt(top)
                );
                self.annotations.push(Annotation {
                    id,
                    object,
                    target,
                    data,
                });
            }
        }
        Ok(())
    }

    pub(super) fn write(self, out: &mut Writer<'_>) -> Result<String> {
        for item in self.annotations {
            out.check()?;
            let action = if let Some(name) = item.target.strip_prefix('#') {
                let index = self
                    .locations
                    .get(name)
                    .ok_or(PdfError::MissingDestination(item.object))?;
                format!("/Dest {}", self.bookmarks[*index].destination)
            } else {
                uri(item.target, item.object)?
            };
            out.object(item.id, &format!("<< {} {action} >>", item.data))?;
        }
        let (Some(first), Some(last)) = (self.bookmarks.first(), self.bookmarks.last()) else {
            return Ok(String::new());
        };
        let root = out.reserve()?;
        out.object(
            root,
            &format!(
                "<< /Type /Outlines /First {} 0 R /Last {} 0 R /Count {} >>",
                first.id,
                last.id,
                self.bookmarks.len()
            ),
        )?;
        let mut previous = None;
        let mut bookmarks = self.bookmarks.into_iter().peekable();
        while let Some(item) = bookmarks.next() {
            out.check()?;
            let mut data = format!(
                "<< /Title <{}> /Dest {} /Parent {root} 0 R",
                unicode(item.name, true)?,
                item.destination
            );
            if let Some(id) = previous {
                write!(data, " /Prev {id} 0 R")?;
            }
            if let Some(next) = bookmarks.peek() {
                write!(data, " /Next {} 0 R", next.id)?;
            }
            data.push_str(" >>");
            out.object(item.id, &data)?;
            previous = Some(item.id);
        }
        Ok(format!(" /Outlines {root} 0 R"))
    }
}
