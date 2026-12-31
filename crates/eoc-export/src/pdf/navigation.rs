use super::{Id, Page, PdfError, Result, Tags, Writer, pt, real, unicode};
use crate::structure::Node;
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
    outline: Option<usize>,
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
    /// First byte of the link in its paragraph.
    start: usize,
    target: &'a str,
    data: String,
}

pub(super) struct Bookmark {
    pub(super) title: String,
    pub(super) destination: String,
    /// Headings use 1 to 9. A named bookmark sits below the heading before it.
    pub(super) level: u8,
}

pub(super) struct Navigation<'a> {
    model: &'a Model,
    index: BTreeMap<ObjectId, References<'a>>,
    nodes: BTreeMap<(ObjectId, usize), Node>,
    headings: BTreeMap<ObjectId, u8>,
    level: u8,
    /// Generated number of the heading whose text comes next.
    number: Option<(ObjectId, String)>,
    bookmarks: Vec<Bookmark>,
    locations: BTreeMap<&'a str, String>,
    /// Printed text of each link, for its accessible description.
    labels: BTreeMap<(ObjectId, usize), String>,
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
    pub(super) fn new(
        model: &'a Model,
        nodes: BTreeMap<(ObjectId, usize), Node>,
        headings: BTreeMap<ObjectId, u8>,
    ) -> Self {
        Self {
            model,
            index: BTreeMap::new(),
            nodes,
            headings,
            level: 0,
            number: None,
            labels: BTreeMap::new(),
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
        let object = line.object;
        let Some(source) = &line.source else {
            if self.headings.contains_key(&object)
                && line.revision.is_none()
                && line.line.bytes.start == 0
                && self.model.resolved_paragraph(object)?.1.numbering.is_some()
            {
                let number = line.text[line.line.bytes.clone()].to_owned();
                self.number = Some((object, number));
            }
            return Ok(());
        };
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
        let (bottom, top) = page.line_band(line)?;
        if let Some(&level) = self.headings.get(&object) {
            let value = &line.text[line.line.bytes.clone()];
            match items.outline {
                Some(at) => self.bookmarks[at].title.push_str(value),
                None if value.trim().is_empty() => {}
                None => {
                    items.outline = Some(self.bookmarks.len());
                    self.level = level;
                    let number = self.number.take().filter(|(owner, _)| *owner == object);
                    let title = number.map_or(String::new(), |(_, number)| number) + value;
                    self.bookmarks.push(Bookmark {
                        title,
                        destination: format!(
                            "[{} 0 R /XYZ {} {} null]",
                            page.id,
                            pt(line.x),
                            pt(top)
                        ),
                        level,
                    });
                }
            }
        }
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
            // Word reserves a leading underscore for bookmarks it generates and hides.
            if !name.starts_with('_') {
                self.bookmarks.push(Bookmark {
                    title: name.clone(),
                    destination: destination.clone(),
                    level: self.level + 1,
                });
            }
            if self.locations.insert(name.as_str(), destination).is_some() {
                return Err(PdfError::UnsupportedLink(object));
            }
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
            let start = reference.bytes.start;
            let node = *self
                .nodes
                .get(&(object, start))
                .ok_or(PdfError::InvalidStructure)?;
            self.labels
                .entry((object, start))
                .or_default()
                .push_str(&line.text[bytes.clone()]);
            for range in linked(line, bytes)? {
                let id = out.reserve()?;
                let parent = tags.link(out, page.id, node, id)?;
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
                    start,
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
                let destination = self
                    .locations
                    .get(name)
                    .ok_or(PdfError::MissingDestination(item.object))?;
                format!("/Dest {destination}")
            } else {
                uri(item.target, item.object)?
            };
            let label = self
                .labels
                .get(&(item.object, item.start))
                .map(|text| plain(text))
                .filter(|text| !text.is_empty())
                .unwrap_or_else(|| item.target.to_owned());
            out.object(
                item.id,
                &format!(
                    "<< {} /Contents <{}> {action} >>",
                    item.data,
                    unicode(&label, true)?
                ),
            )?;
        }
        outline(out, self.bookmarks)
    }
}

pub(super) fn plain(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

// ISO 32000-1 §12.3.3. A skipped heading level nests directly below the nearest shallower entry.
pub(super) fn outline(out: &mut Writer<'_>, bookmarks: Vec<Bookmark>) -> Result<String> {
    if bookmarks.is_empty() {
        return Ok(String::new());
    }
    let root = out.reserve()?;
    let ids = bookmarks
        .iter()
        .map(|_| out.reserve())
        .collect::<Result<Vec<_>>>()?;
    let mut parents = vec![None; ids.len()];
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); ids.len()];
    let mut top = Vec::new();
    let mut open: Vec<usize> = Vec::new();
    for (index, item) in bookmarks.iter().enumerate() {
        while open
            .last()
            .is_some_and(|&last| bookmarks[last].level >= item.level)
        {
            open.pop();
        }
        parents[index] = open.last().copied();
        match parents[index] {
            Some(parent) => children[parent].push(index),
            None => top.push(index),
        }
        open.push(index);
    }
    let mut counts = vec![0usize; ids.len()];
    for index in (0..ids.len()).rev() {
        if let Some(parent) = parents[index] {
            counts[parent] += counts[index] + 1;
        }
    }
    let ends = |items: &[usize], count: usize| match (items.first(), items.last()) {
        (Some(&first), Some(&last)) => format!(
            " /First {} 0 R /Last {} 0 R /Count {count}",
            ids[first], ids[last]
        ),
        _ => String::new(),
    };
    out.object(
        root,
        &format!("<< /Type /Outlines{} >>", ends(&top, ids.len())),
    )?;
    for siblings in std::iter::once(&top).chain(&children) {
        for (place, &index) in siblings.iter().enumerate() {
            out.check()?;
            let item = &bookmarks[index];
            let mut data = format!(
                "<< /Title <{}> /Dest {} /Parent {} 0 R",
                unicode(&plain(&item.title), true)?,
                item.destination,
                parents[index].map_or(root, |parent| ids[parent])
            );
            if place > 0 {
                write!(data, " /Prev {} 0 R", ids[siblings[place - 1]])?;
            }
            if let Some(&next) = siblings.get(place + 1) {
                write!(data, " /Next {} 0 R", ids[next])?;
            }
            write!(data, "{} >>", ends(&children[index], counts[index]))?;
            out.object(ids[index], &data)?;
        }
    }
    Ok(format!(" /Outlines {root} 0 R"))
}
