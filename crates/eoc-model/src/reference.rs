use std::ops::Range;

use crate::{ModelError, NoteFormat, NumberFormat};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextReference {
    pub bytes: Range<usize>,
    pub kind: ReferenceKind,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReferenceKind {
    Bookmark(String),
    Hyperlink(String),
    Footnote(Note),
    Endnote(Note),
    IndexEntry(String),
    /// A field whose instruction can be one that EOC does not know. Such a field is never updated.
    Field(BodyField),
    Kept(KeptMarkup),
}

/// Inline markup that is written back as it stands. Text beside it can be edited.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeptMarkup {
    /// The start of a field, with its instruction, that ends in a later paragraph.
    FieldStart,
    /// The end of a field that starts in an earlier paragraph.
    FieldEnd,
    /// A whole field. Its text cannot be changed here.
    Field,
    /// A whole control. Its text cannot be changed here.
    Control,
}

impl TextReference {
    /// Whether only the file says what this is.
    pub fn is_opaque(&self) -> bool {
        match &self.kind {
            ReferenceKind::Kept(_) => true,
            ReferenceKind::Field(field) => field.code().is_none(),
            _ => false,
        }
    }

    /// Text typed at the end of a control goes into it, and so into the link or bookmark around it.
    fn held(&self, controls: &[crate::ContentControl]) -> bool {
        let around = |control: &crate::ContentControl| {
            control.bytes.end == self.bytes.end && self.bytes.start <= control.bytes.start
        };
        matches!(
            self.kind,
            ReferenceKind::Bookmark(_) | ReferenceKind::Hyperlink(_)
        ) && controls.iter().any(around)
    }

    /// An open contents list goes on in the text typed at its end. Everything else ends before it.
    fn goes_on(&self) -> bool {
        matches!(&self.kind, ReferenceKind::Field(field)
            if matches!(field.code(), Some(FieldCode::TableOfContents { .. })))
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Note {
    pub citation: Option<String>,
    pub body: String,
    pub format: NoteFormat,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BodyField {
    pub instruction: String,
    pub locked: bool,
    pub dirty: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SequenceAction {
    Next,
    Current,
    Reset(u32),
    RestartAt(u8),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FieldCode<'a> {
    Page,
    NumPages,
    SectionPages,
    Merge(&'a str),
    Reference(&'a str),
    PageReference(&'a str),
    Sequence {
        name: &'a str,
        action: SequenceAction,
    },
    TableOfContents {
        first: u8,
        last: u8,
        pages: bool,
    },
    Index,
}

fn name(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

fn sequence_name(value: &str) -> bool {
    let mut chars = value.chars();
    chars.next().is_some_and(char::is_alphabetic)
        && value.chars().count() <= 40
        && chars.all(|c| c == '_' || c.is_alphanumeric())
}

fn level(value: &str) -> Option<u8> {
    value.parse::<u8>().ok().filter(|v| (1..=9).contains(v))
}

fn token<'a>(source: &mut &'a str) -> Option<&'a str> {
    *source = source.trim_start();
    if source.is_empty() {
        return None;
    }
    if let Some(rest) = source.strip_prefix('"') {
        let (value, tail) = rest.split_once('"')?;
        if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
            return None;
        }
        *source = tail;
        return Some(value);
    }
    let end = source.find(char::is_whitespace).unwrap_or(source.len());
    let (value, tail) = source.split_at(end);
    if value.contains('"') {
        return None;
    }
    *source = tail;
    Some(value)
}

impl BodyField {
    pub fn code(&self) -> Option<FieldCode<'_>> {
        self.parse().map(|(code, _)| code)
    }

    pub fn number_format(&self) -> Option<NumberFormat> {
        self.parse()?.1
    }

    fn parse(&self) -> Option<(FieldCode<'_>, Option<NumberFormat>)> {
        let mut source = self.instruction.trim();
        let command = token(&mut source)?;
        let mut code = match command.to_ascii_uppercase().as_str() {
            "PAGE" => FieldCode::Page,
            "NUMPAGES" => FieldCode::NumPages,
            "SECTIONPAGES" => FieldCode::SectionPages,
            "MERGEFIELD" => FieldCode::Merge(token(&mut source).filter(|v| name(v))?),
            "REF" => FieldCode::Reference(token(&mut source).filter(|v| name(v))?),
            "PAGEREF" => FieldCode::PageReference(token(&mut source).filter(|v| name(v))?),
            "SEQ" => FieldCode::Sequence {
                name: token(&mut source).filter(|v| sequence_name(v))?,
                action: SequenceAction::Next,
            },
            "TOC" => FieldCode::TableOfContents {
                first: 1,
                last: 3,
                pages: true,
            },
            "INDEX" => FieldCode::Index,
            _ => return None,
        };
        let mut number = None;
        let mut action_set = false;
        let mut levels_set = false;
        while !source.trim().is_empty() {
            let switch = token(&mut source)?;
            match (&mut code, switch) {
                (field, switch) if switch.starts_with("\\*") => {
                    let format = if switch == "\\*" {
                        token(&mut source)?
                    } else {
                        &switch[2..]
                    };
                    if format.eq_ignore_ascii_case("MERGEFORMAT")
                        || format.eq_ignore_ascii_case("CHARFORMAT")
                    {
                        continue;
                    }
                    if number.is_some()
                        || !matches!(
                            field,
                            FieldCode::Page
                                | FieldCode::PageReference(_)
                                | FieldCode::NumPages
                                | FieldCode::SectionPages
                                | FieldCode::Sequence { .. }
                        )
                    {
                        return None;
                    }
                    number = Some(match format {
                        v if v.eq_ignore_ascii_case("Arabic") => NumberFormat::Decimal,
                        "ROMAN" => NumberFormat::UpperRoman,
                        "roman" => NumberFormat::LowerRoman,
                        "ALPHABETIC" => NumberFormat::UpperLetter,
                        "alphabetic" => NumberFormat::LowerLetter,
                        _ => return None,
                    });
                }
                (FieldCode::Reference(_) | FieldCode::PageReference(_), "\\h") => {}
                (FieldCode::TableOfContents { .. }, "\\h" | "\\z" | "\\u") => {}
                (FieldCode::TableOfContents { pages, .. }, "\\n") => *pages = false,
                (FieldCode::TableOfContents { first, last, .. }, "\\o") if !levels_set => {
                    let (a, b) = token(&mut source)?.split_once('-')?;
                    *first = level(a)?;
                    *last = level(b)?;
                    if *first > *last {
                        return None;
                    }
                    levels_set = true;
                }
                (FieldCode::Sequence { action, .. }, flag) if !action_set => {
                    *action = match flag {
                        "\\n" => SequenceAction::Next,
                        "\\c" => SequenceAction::Current,
                        "\\r" => SequenceAction::Reset(token(&mut source)?.parse().ok()?),
                        "\\s" => SequenceAction::RestartAt(level(token(&mut source)?)?),
                        _ => return None,
                    };
                    action_set = true;
                }
                _ => return None,
            }
        }
        Some((code, number))
    }
}

impl crate::Model {
    /// Whether this is a body paragraph of a contents list, the first one included.
    fn in_contents(&self, id: crate::ObjectId) -> Result<bool, ModelError> {
        let crate::Object::Paragraph(text) = self.object(id)? else {
            return Ok(false);
        };
        let properties = self.paragraph_properties(id)?;
        let heads = |r: &TextReference| r.goes_on() && r.bytes.end == text.len();
        Ok(properties.continues_contents || properties.references.iter().any(heads))
    }

    /// Whether a contents list starts here and goes on in the next paragraphs.
    pub(crate) fn heads_contents(&self, id: crate::ObjectId) -> Result<bool, ModelError> {
        Ok(self.in_contents(id)? && !self.paragraph_properties(id)?.continues_contents)
    }

    /// Whether this paragraph only closes the field of the contents list in front of it.
    fn ends_contents(&self, id: crate::ObjectId) -> Result<bool, ModelError> {
        let ends = |r: &TextReference| matches!(r.kind, ReferenceKind::Kept(KeptMarkup::FieldEnd));
        let first = match self.object(id)? {
            crate::Object::Paragraph(_) => self.paragraph_properties(id)?.references.first(),
            _ => None,
        };
        Ok(first.is_some_and(|r| r.bytes.start == 0 && ends(r)))
    }

    /// Whether a new paragraph between these two belongs to a contents list.
    pub(crate) fn inside_contents(
        &self,
        previous: Option<crate::ObjectId>,
        next: crate::ObjectId,
    ) -> Result<bool, ModelError> {
        if self.paragraph_properties(next)?.continues_contents {
            return Ok(true);
        }
        let Some(previous) =
            previous.filter(|&id| matches!(self.object(id), Ok(crate::Object::Paragraph(_))))
        else {
            return Ok(false);
        };
        Ok(self.ends_contents(next)? && self.in_contents(previous)?)
    }

    /// Fields that open in this paragraph without an end, less those that only end in it.
    pub(crate) fn open_fields(&self, id: crate::ObjectId) -> Result<isize, ModelError> {
        if !matches!(self.object(id)?, crate::Object::Paragraph(_)) {
            return Ok(0);
        }
        let mut open = open_fields(&self.paragraph_properties(id)?.references);
        // A contents list counts when a paragraph of its own closes it.
        if self.heads_contents(id)? {
            let last = *self.contents_paragraphs(id)?.last().unwrap_or(&id);
            let mut rest = self
                .siblings(last)?
                .iter()
                .skip_while(|&&other| other != last);
            if let Some(&next) = rest.nth(1)
                && self.ends_contents(next)?
            {
                open += 1;
            }
        }
        Ok(open)
    }

    /// The paragraphs of a contents list whose field starts in this one, itself included.
    pub fn contents_paragraphs(
        &self,
        first: crate::ObjectId,
    ) -> Result<Vec<crate::ObjectId>, ModelError> {
        let start = match self.place(first)? {
            crate::Place::Body(index) | crate::Place::Story { index, .. } => index,
            crate::Place::ChartData(_) => return Err(ModelError::InvalidLocation),
        };
        let mut result = vec![first];
        for &id in self.siblings(first)?.iter().skip(start + 1) {
            match self.object(id)? {
                crate::Object::Paragraph(_)
                    if self.paragraph_properties(id)?.continues_contents =>
                {
                    result.push(id);
                }
                // A table may stand between two entries.
                crate::Object::Table(_) => {}
                _ => break,
            }
        }
        Ok(result)
    }
}

pub(super) fn validate(references: &[TextReference], text: &str) -> Result<(), ModelError> {
    let mut position = 0;
    let mut ends = Vec::new();
    let mut link_end = 0;
    for reference in references {
        let bytes = &reference.bytes;
        if bytes.start < position || text.get(bytes.clone()).is_none() {
            return Err(ModelError::InvalidLocation);
        }
        position = bytes.start;
        let valid = match &reference.kind {
            ReferenceKind::Bookmark(key) => name(key),
            ReferenceKind::Hyperlink(target) => {
                let valid = position >= link_end && !bytes.is_empty() && name(target);
                link_end = bytes.end;
                valid
            }
            ReferenceKind::Footnote(note) | ReferenceKind::Endnote(note) => {
                bytes.is_empty()
                    && note.citation.as_deref().is_none_or(name)
                    && !note
                        .body
                        .chars()
                        .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
                    && note.format.validate(&note.body).is_ok()
            }
            ReferenceKind::IndexEntry(key) => bytes.is_empty() && name(key),
            ReferenceKind::Field(field) => {
                while ends.last().is_some_and(|end| position >= *end) {
                    ends.pop();
                }
                if ends.len() == 64 {
                    return Err(ModelError::ResourceLimit);
                }
                if ends.last().is_some_and(|end| bytes.end > *end) {
                    return Err(ModelError::InvalidLocation);
                }
                ends.push(bytes.end);
                name(&field.instruction)
            }
            ReferenceKind::Kept(kind) => {
                bytes.is_empty() || matches!(kind, KeptMarkup::Field | KeptMarkup::Control)
            }
        };
        if !valid {
            return Err(ModelError::InvalidLocation);
        }
    }
    Ok(())
}

/// Refuses a change of text inside kept markup or across it.
pub(super) fn check_kept(
    references: &[TextReference],
    id: crate::ObjectId,
    range: &Range<usize>,
) -> Result<(), ModelError> {
    let hit = references.iter().any(|r| {
        matches!(r.kind, ReferenceKind::Kept(_))
            && range.start < r.bytes.end
            && r.bytes.start < range.end
    });
    if hit { Err(kept(id)) } else { Ok(()) }
}

pub(super) fn kept(id: crate::ObjectId) -> ModelError {
    ModelError::Restricted {
        object: Some(id),
        level: crate::Capability::Preserve,
        reason: crate::DiagnosticKind::UnsupportedObject,
    }
}

/// Starts of fields that go on behind the paragraph, less the ends of fields from before it.
fn open_fields(references: &[TextReference]) -> isize {
    references
        .iter()
        .map(|r| match r.kind {
            ReferenceKind::Kept(KeptMarkup::FieldStart) => 1,
            ReferenceKind::Kept(KeptMarkup::FieldEnd) => -1,
            _ => 0,
        })
        .sum()
}

/// Text typed right behind a link or a kept control, or in front of a link that starts the
/// paragraph, has no format.
/// The ranges refer to the new text.
pub(super) fn plain(
    properties: &crate::ParagraphProperties,
    edits: &[(Range<usize>, &str)],
) -> Vec<Range<usize>> {
    let (references, controls) = (&properties.references, &properties.controls);
    let (mut old, mut new) = (0, 0);
    let mut plain = Vec::new();
    for (range, value) in edits {
        let at = new + (range.start - old);
        (old, new) = (range.end, at + value.len());
        let beside = |link: &TextReference| match link.kind {
            ReferenceKind::Hyperlink(_) => {
                link.bytes.end == range.start && !link.held(controls)
                    || link.bytes.start == 0 && range.start == 0
            }
            ReferenceKind::Kept(KeptMarkup::Control) => link.bytes.end == range.start,
            _ => false,
        };
        if range.is_empty() && !value.is_empty() && references.iter().any(beside) {
            plain.push(at..new);
        }
    }
    plain
}

pub(super) fn rebase(
    references: &mut Vec<TextReference>,
    controls: &[crate::ContentControl],
    before: &str,
    edits: &[(Range<usize>, &str)],
) {
    if references.is_empty() {
        return;
    }
    let mut endpoints = Vec::with_capacity(references.len() * 2);
    for (i, reference) in references.iter().enumerate() {
        endpoints.push((reference.bytes.start, i, false));
        endpoints.push((reference.bytes.end, i, true));
    }
    endpoints.sort_unstable();
    let empty: Vec<_> = references.iter().map(|r| r.bytes.is_empty()).collect();
    let held: Vec<_> = references.iter().map(|r| r.held(controls)).collect();
    let typed = |at| {
        let found = edits.iter().find(|(r, _)| r.is_empty() && r.start == at);
        found.map_or(0, |(_, value)| value.len())
    };
    let mut edge = crate::runs::map_edges(edits, before);
    let mut last = 0;
    for (at, i, end) in endpoints {
        let mut byte = edge(at);
        let entry = &mut references[i];
        if !entry.goes_on() {
            // Text typed at the start of a bookmark goes into it, and never in front of an empty one.
            let bookmark = matches!(entry.kind, ReferenceKind::Bookmark(_));
            // Any other mark without text is behind the letters before it, so only the end of the text is clear.
            let stays = if end && !empty[i] {
                !held[i]
            } else {
                let inside = |c: &crate::ContentControl| !c.bytes.is_empty() && c.bytes.end == at;
                bookmark && !controls.iter().any(inside) || empty[i] && at == before.len()
            };
            if stays && (at > 0 || before.is_empty()) {
                byte -= typed(at);
            } else if !end && !bookmark && !empty[i] && at == 0 {
                byte += typed(0);
            }
        }
        if end {
            entry.bytes.end = byte.max(entry.bytes.start);
        } else {
            // A mark inside of one that the text was typed in front of moves with it.
            last = last.max(byte);
            entry.bytes.start = last;
        }
    }
    references.retain(|r| !r.bytes.is_empty() || !matches!(r.kind, ReferenceKind::Hyperlink(_)));
}
