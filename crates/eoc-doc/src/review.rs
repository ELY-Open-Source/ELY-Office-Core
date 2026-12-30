use std::ops::Range;

use eoc_model::{
    Affinity, Format, Model, ModelError, Object, ObjectId, RevisionId, RevisionKind, TextFormat,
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
    pub revision: Option<RevisionId>,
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
        revision: Option<RevisionId>,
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
    let mut result = ReviewText::default();
    let mut cursor = 0;
    for revision in model.revisions(id)? {
        let bytes = &revision.bytes;
        let gap = cursor..bytes.start;
        result.append(&text[gap.clone()], gap, None, formats, cursor)?;
        let visible = &text[bytes.clone()];
        let (value, runs, origin) = match &revision.kind {
            RevisionKind::Insertion | RevisionKind::MoveTo if view == ReviewView::Original => {
                ("", &[][..], 0)
            }
            RevisionKind::Deletion { text, formats } | RevisionKind::MoveFrom { text, formats }
                if view != ReviewView::Final =>
            {
                (text.as_str(), formats.as_slice(), 0)
            }
            RevisionKind::Formatting { previous } if view == ReviewView::Original => {
                (visible, previous.as_slice(), 0)
            }
            _ => (visible, formats, bytes.start),
        };
        result.append(value, bytes.clone(), Some(revision.id), runs, origin)?;
        cursor = bytes.end;
    }
    result.append(&text[cursor..], cursor..text.len(), None, formats, cursor)?;
    Ok(result)
}
