use std::ops::Range;

use eoc_model::{
    Affinity, Format, Model, ModelError, Object, ObjectId, Revision, RevisionId, RevisionKind,
    TextFormat,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewView {
    Original,
    Final,
    Markup,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReviewSpan {
    /// Displayed UTF-8 bytes. Hidden revisions retain an empty range.
    pub bytes: Range<usize>,
    /// Final paragraph UTF-8 bytes. Deleted text maps to a single insertion stop.
    pub source: Range<usize>,
    /// The insertion, deletion or move around this text.
    pub revision: Option<RevisionId>,
    /// The change of format over this text. Both can be set.
    pub format: Option<RevisionId>,
}

/// Where a change of format lies in final or removed text, with the formats from before.
struct Cover<'a> {
    bytes: Range<usize>,
    id: RevisionId,
    previous: &'a [TextFormat],
}

struct Part<'a> {
    text: &'a str,
    formats: &'a [TextFormat],
    /// Final paragraph bytes of this text, or the stop where it was removed.
    source: Range<usize>,
    revision: Option<RevisionId>,
    covers: &'a [Cover<'a>],
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReviewText {
    pub text: String,
    pub formats: Vec<TextFormat>,
    pub spans: Vec<ReviewSpan>,
}

impl ReviewText {
    /// Resolve either side of a hidden insertion without losing its final-text extent.
    pub fn source_byte(&self, byte: usize, affinity: Affinity) -> Result<usize, ModelError> {
        if !self.text.is_char_boundary(byte) {
            return Err(ModelError::InvalidLocation);
        }
        if self.spans.is_empty() && byte == 0 {
            return Ok(0);
        }
        let index = match affinity {
            Affinity::Before => self.spans.partition_point(|s| s.bytes.end < byte),
            Affinity::After => self
                .spans
                .partition_point(|s| s.bytes.start <= byte)
                .checked_sub(1)
                .ok_or(ModelError::InvalidLocation)?,
        };
        let span = self.spans.get(index).ok_or(ModelError::InvalidLocation)?;
        if span.bytes.is_empty() {
            return Ok(match affinity {
                Affinity::Before => span.source.start,
                Affinity::After => span.source.end,
            });
        }
        if span.source.is_empty() {
            return Ok(span.source.start);
        }
        let offset = byte
            .checked_sub(span.bytes.start)
            .ok_or(ModelError::InvalidLocation)?;
        span.source
            .start
            .checked_add(offset)
            .filter(|&at| at <= span.source.end)
            .ok_or(ModelError::InvalidLocation)
    }

    fn append(
        &mut self,
        text: &str,
        source: Range<usize>,
        (revision, format): (Option<RevisionId>, Option<RevisionId>),
        formats: &[TextFormat],
        origin: usize,
    ) -> Result<(), ModelError> {
        if text.is_empty() && revision.is_none() {
            return Ok(());
        }
        let start = self.text.len();
        self.text
            .try_reserve(text.len())
            .map_err(|_| ModelError::ResourceLimit)?;
        self.text.push_str(text);
        self.spans.push(ReviewSpan {
            bytes: start..self.text.len(),
            source,
            revision,
            format,
        });
        let first = formats.partition_point(|run| run.bytes.end <= origin);
        let end = origin + text.len();
        for run in formats[first..]
            .iter()
            .take_while(|run| run.bytes.start < end)
        {
            let left = run.bytes.start.max(origin) - origin;
            let right = run.bytes.end.min(end) - origin;
            if left == right || run.format == Format::default() {
                continue;
            }
            if let Some(last) = self.formats.last_mut()
                && last.bytes.end == start + left
                && last.format == run.format
            {
                last.bytes.end = start + right;
            } else {
                self.formats.push(TextFormat {
                    bytes: start + left..start + right,
                    format: run.format.clone(),
                });
            }
        }
        Ok(())
    }

    /// Appends text divided where a change of format starts or ends.
    fn divide(&mut self, part: &Part<'_>, original: bool) -> Result<(), ModelError> {
        let removed = part.source.is_empty();
        // Visible text is counted from the start of the paragraph, removed text from its own start.
        let base = if removed { 0 } else { part.source.start };
        let end = base + part.text.len();
        let mut at = base;
        for cover in part.covers.iter().filter(|c| !c.bytes.is_empty()) {
            let (start, stop) = (cover.bytes.start.max(at), cover.bytes.end.min(end));
            if start >= stop {
                continue;
            }
            for (bytes, format) in [(at..start, None), (start..stop, Some(cover))] {
                let (formats, origin) = match format {
                    Some(cover) if original => (cover.previous, bytes.start - cover.bytes.start),
                    _ => (part.formats, bytes.start),
                };
                let source = if removed {
                    part.source.clone()
                } else {
                    bytes.clone()
                };
                if !bytes.is_empty() {
                    let value = &part.text[bytes.start - base..bytes.end - base];
                    let ids = (part.revision, format.map(|cover| cover.id));
                    self.append(value, source, ids, formats, origin)?;
                }
            }
            at = stop;
        }
        if at < end || part.text.is_empty() {
            let source = if removed {
                part.source.clone()
            } else {
                at..end
            };
            let value = &part.text[at - base..];
            self.append(value, source, (part.revision, None), part.formats, at)?;
        }
        Ok(())
    }
}

/// Changes of format over the final text, or over the text that one change removed.
fn covers(revisions: &[Revision], holder: Option<RevisionId>) -> Vec<Cover<'_>> {
    let mut found = Vec::new();
    for revision in revisions {
        let RevisionKind::Formatting {
            previous, removed, ..
        } = &revision.kind
        else {
            continue;
        };
        let id = revision.id;
        match holder {
            None => found.push(Cover {
                bytes: revision.bytes.clone(),
                id,
                previous,
            }),
            Some(holder) => {
                let parts = removed.iter().filter(|part| part.revision == holder);
                found.extend(parts.map(|part| Cover {
                    bytes: part.bytes.clone(),
                    id,
                    previous: &part.previous,
                }));
            }
        }
    }
    found.sort_by_key(|cover| cover.bytes.start);
    found
}

pub fn review_text(
    model: &Model,
    id: ObjectId,
    view: ReviewView,
) -> Result<ReviewText, ModelError> {
    let Object::Paragraph(text) = model.object(id)? else {
        return Err(ModelError::InvalidLocation);
    };
    let formats = model.text_formats(id)?;
    let revisions = model.revisions(id)?;
    let original = view == ReviewView::Original;
    let visible = covers(revisions, None);
    let part = |bytes: Range<usize>, revision| Part {
        text: &text[bytes.clone()],
        formats,
        source: bytes,
        revision,
        covers: &visible,
    };
    let mut result = ReviewText::default();
    let mut cursor = 0;
    for revision in revisions {
        let bytes = revision.bytes.clone();
        let id = Some(revision.id);
        match &revision.kind {
            RevisionKind::Formatting { .. } | RevisionKind::Paragraph { .. } => continue,
            RevisionKind::Insertion | RevisionKind::MoveTo => {
                result.divide(&part(cursor..bytes.start, None), original)?;
                if original {
                    result.append("", bytes.clone(), (id, None), &[], 0)?;
                } else {
                    result.divide(&part(bytes.clone(), id), false)?;
                }
            }
            RevisionKind::Deletion { text, formats } | RevisionKind::MoveFrom { text, formats } => {
                result.divide(&part(cursor..bytes.start, None), original)?;
                if view == ReviewView::Final {
                    result.append("", bytes.clone(), (id, None), &[], 0)?;
                } else {
                    let removed = Part {
                        text,
                        formats,
                        source: bytes.clone(),
                        revision: id,
                        covers: &covers(revisions, id),
                    };
                    result.divide(&removed, original)?;
                }
            }
        }
        cursor = bytes.end;
    }
    result.divide(&part(cursor..text.len(), None), original)?;
    Ok(result)
}
