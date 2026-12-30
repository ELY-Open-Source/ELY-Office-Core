use std::ops::Range;

use crate::ModelError;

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
    Field(BodyField),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Note {
    pub citation: Option<String>,
    pub body: String,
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
        let mut action_set = false;
        let mut levels_set = false;
        while !source.trim().is_empty() {
            let switch = token(&mut source)?;
            match (&mut code, switch) {
                (field, "\\*") => {
                    let format = token(&mut source)?;
                    if !(format.eq_ignore_ascii_case("MERGEFORMAT")
                        || (matches!(field, FieldCode::Sequence { .. })
                            && format.eq_ignore_ascii_case("ARABIC")))
                    {
                        return None;
                    }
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
        Some(code)
    }
}

pub(super) fn validate(references: &[TextReference], text: &str) -> Result<(), ModelError> {
    let mut position = 0;
    let mut field_end = 0;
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
            }
            ReferenceKind::IndexEntry(key) => bytes.is_empty() && name(key),
            ReferenceKind::Field(field) => {
                let valid = position >= field_end && field.code().is_some();
                field_end = bytes.end;
                valid
            }
        };
        if !valid {
            return Err(ModelError::InvalidLocation);
        }
    }
    Ok(())
}

pub(super) fn rebase(
    references: &mut Vec<TextReference>,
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
    let mut edge = crate::runs::map_edges(edits, before);
    for (at, i, end) in endpoints {
        let byte = edge(at);
        let entry = &mut references[i];
        if end {
            entry.bytes.end = byte;
        } else {
            entry.bytes.start = byte;
        }
    }
    references.retain(|r| !r.bytes.is_empty() || !matches!(r.kind, ReferenceKind::Hyperlink(_)));
}
