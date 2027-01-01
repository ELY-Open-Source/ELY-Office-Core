use std::ops::Range;

use eoc_model::{
    Affinity, Format, Model, ModelError, Object, ObjectId, RevisionId, TextFormat, review_parts,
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
    /// The insertion, deletion or move around this text. A deletion can lie in an insertion and
    /// is named then.
    pub revision: Option<RevisionId>,
    /// The change of format over this text. Both can be set.
    pub format: Option<RevisionId>,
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
    ) -> Result<(), ModelError> {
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
        for run in formats {
            let (left, right) = (run.bytes.start, run.bytes.end);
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

    /// Keeps the place of text that this view does not show.
    fn hide(&mut self, source: Range<usize>, revision: Option<RevisionId>) {
        let at = self.text.len();
        if let Some(last) = self.spans.last_mut()
            && last.bytes == (at..at)
            && last.revision == revision
            && last.source.end == source.start
        {
            last.source.end = source.end;
            return;
        }
        self.spans.push(ReviewSpan {
            bytes: at..at,
            source,
            revision,
            format: None,
        });
    }
}

pub fn review_text(
    model: &Model,
    id: ObjectId,
    view: ReviewView,
) -> Result<ReviewText, ModelError> {
    let Object::Paragraph(text) = model.object(id)? else {
        return Err(ModelError::InvalidLocation);
    };
    let mut result = ReviewText::default();
    let mut at = 0;
    for part in review_parts(text, model.text_formats(id)?, model.revisions(id)?) {
        let inserted = part.inserted.as_ref().map(|mark| mark.id);
        let removed = part.removed.as_ref().map(|mark| mark.id);
        let revision = removed.or(inserted);
        let source = if removed.is_some() {
            at..at
        } else {
            at..at + part.text.len()
        };
        at = source.end;
        let shown = match view {
            ReviewView::Original => inserted.is_none(),
            ReviewView::Final => removed.is_none(),
            ReviewView::Markup => true,
        };
        if !shown {
            result.hide(source, revision);
            continue;
        }
        let change = part.changed.as_ref().map(|(mark, _)| mark.id);
        let formats = match &part.changed {
            Some((_, previous)) if view == ReviewView::Original => previous,
            _ => &part.formats,
        };
        result.append(&part.text, source, (revision, change), formats)?;
    }
    Ok(result)
}
