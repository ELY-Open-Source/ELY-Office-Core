//! MSFT-RTF 1.9.1. Only the visible text stream is eligible for import.
mod controls;
mod destinations;
pub(crate) mod encoding;
mod lost;
mod output;
pub(crate) mod scan;
pub(crate) mod tables;
#[cfg(test)]
mod tests;

use std::ops::Range;

use eoc_model::{Model, ParagraphFormat};

pub(crate) use self::controls::special;
pub(crate) use self::destinations::discard;
use self::output::{Characters, Output};
use self::scan::{Scanner, Token};
use self::tables::Tables;
use crate::{ConversionDifference, ConversionEffect, Error, MAX_EXPANDED_BYTES, Result};

const MAX_DEPTH: usize = 256;
const BUFFER_BYTES: usize = 16 * 1024;

pub(super) fn read(
    bytes: &[u8],
    range: Range<usize>,
) -> Result<(Model, Vec<ConversionDifference>, usize)> {
    if range.start > range.end {
        return Err(Error::InvalidRange);
    }
    if bytes.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let mut scanner = Scanner::start(bytes)?;
    let mut reader = Reader::new(range);
    loop {
        let (span, token) = scanner.next(reader.page())?;
        if token == Token::Close && reader.stack.is_empty() {
            reader.close(span.end)?;
            if !scanner.finished() {
                return Err(Error::InvalidPackage);
            }
            if let Some((id, span)) = reader.default_font
                && reader.tables.family(Some(id)).is_none()
            {
                reader
                    .output
                    .note("deff", span, ConversionEffect::Discard)?;
            }
            let (mut model, losses, count) = reader.output.finish()?;
            lost::tell(&mut model, bytes, &losses)?;
            return Ok((model, losses, count));
        }
        reader.process(span, token)?;
    }
}

pub(crate) fn number<T: TryFrom<i32>>(value: Option<i32>) -> Result<T> {
    T::try_from(value.ok_or(Error::InvalidPackage)?).map_err(|_| Error::InvalidPackage)
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Destination {
    #[default]
    Body,
    Fonts,
    Colors,
    Field,
    Object,
    Skip,
}

#[derive(Clone, Copy, Default)]
struct Group {
    start: usize,
    first: bool,
    starred: bool,
    destination: Destination,
    loss: Option<usize>,
    alternatives: Option<u8>,
    needs_ud: bool,
    page: u16,
    uc: u16,
    chars: Characters,
    paragraph: ParagraphFormat,
    hidden: bool,
    deleted: bool,
}

struct Reader {
    stack: Vec<Group>,
    group: Group,
    pending: Vec<u8>,
    surrogate: Option<u16>,
    fallback: usize,
    default_font: Option<(u16, Range<usize>)>,
    tables: Tables,
    output: Output,
}

impl Reader {
    fn new(range: Range<usize>) -> Self {
        Self {
            stack: Vec::new(),
            group: Group {
                page: 1252,
                uc: 1,
                ..Group::default()
            },
            pending: Vec::new(),
            surrogate: None,
            fallback: 0,
            default_font: None,
            tables: Tables::default(),
            output: Output::new(range),
        }
    }

    fn page(&self) -> u16 {
        let font_page = if self.group.destination == Destination::Fonts {
            self.tables.name_page()
        } else {
            self.tables.page(self.group.chars.font)
        };
        font_page.unwrap_or(self.group.page)
    }

    fn boundary(&mut self) -> Result<()> {
        self.flush()?;
        if self.surrogate.is_some() || self.group.starred || self.group.needs_ud {
            return Err(Error::InvalidPackage);
        }
        self.fallback = 0;
        Ok(())
    }

    fn open(&mut self, start: usize) -> Result<()> {
        self.boundary()?;
        if self.stack.len() + 1 >= MAX_DEPTH {
            return Err(Error::Limit);
        }
        if self.group.first
            && matches!(
                self.group.destination,
                Destination::Field | Destination::Object
            )
        {
            self.group.destination = Destination::Skip;
        }
        let mut destination = self.group.destination;
        let mut needs_ud = false;
        if let Some(count) = &mut self.group.alternatives {
            match *count {
                0 => destination = Destination::Skip,
                1 => needs_ud = true,
                _ => return Err(Error::InvalidPackage),
            }
            *count += 1;
        }
        self.group.first = false;
        self.stack.push(self.group);
        self.group = Group {
            start,
            first: true,
            destination,
            loss: None,
            alternatives: None,
            needs_ud,
            ..self.group
        };
        Ok(())
    }

    fn close(&mut self, end: usize) -> Result<()> {
        self.boundary()?;
        if self.group.alternatives.is_some_and(|count| count != 2) {
            return Err(Error::InvalidPackage);
        }
        if let Some(index) = self.group.loss {
            self.output.end_group(index, end);
        }
        if let Some(parent) = self.stack.pop() {
            if matches!(
                self.group.destination,
                Destination::Fonts | Destination::Colors
            ) && self.group.destination != parent.destination
            {
                self.tables.check_closed()?;
            }
            self.group = parent;
        }
        Ok(())
    }

    fn process(&mut self, span: Range<usize>, mut token: Token<'_>) -> Result<()> {
        match token {
            Token::Open => return self.open(span.start),
            Token::Close => return self.close(span.end),
            _ => {}
        }
        if self.group.destination == Destination::Skip {
            return Ok(());
        }
        if self.group.alternatives.is_some() {
            return match token {
                Token::Raw(bytes) if bytes.iter().all(u8::is_ascii_whitespace) => Ok(()),
                _ => Err(Error::InvalidPackage),
            };
        }
        if self.group.first && token == Token::Symbol(b'*') && !self.group.starred {
            self.group.starred = true;
            return Ok(());
        }
        if self.group.first {
            self.group.first = false;
            if self.destination(token, span.end)? {
                return Ok(());
            }
        }
        if matches!(
            self.group.destination,
            Destination::Field | Destination::Object
        ) {
            return Ok(());
        }
        // A control word (including a complete bin payload) replaces one fallback byte.
        if self.fallback != 0 {
            let Token::Raw(bytes) = token else {
                self.fallback -= 1;
                return Ok(());
            };
            let count = self.fallback.min(bytes.len());
            self.fallback -= count;
            if count == bytes.len() {
                return Ok(());
            }
            token = Token::Raw(&bytes[count..]);
        }
        match token {
            Token::Raw(data) => self.bytes(data)?,
            Token::Hex(b) | Token::Symbol(b @ (b'{' | b'}' | b'\\')) => self.bytes(&[b])?,
            Token::Word(word, value) => {
                self.flush()?;
                self.word(word, value, span)?;
            }
            Token::Symbol(b) => {
                self.flush()?;
                self.symbol(b, span)?;
            }
            Token::Binary(_) => {
                self.flush()?;
                self.output.note("bin", span, ConversionEffect::Discard)?;
            }
            Token::Open | Token::Close => return Err(Error::InvalidPackage),
        }
        Ok(())
    }

    fn destination(&mut self, token: Token<'_>, end: usize) -> Result<bool> {
        use Destination::{Body, Colors, Field, Fonts, Object, Skip};
        let starred = std::mem::take(&mut self.group.starred);
        if self.group.needs_ud {
            if !starred || token != Token::Word("ud", None) {
                return Err(Error::InvalidPackage);
            }
            self.group.needs_ud = false;
            return Ok(true);
        }
        let current = self.group.destination;
        if matches!(current, Field | Object) {
            self.group.destination = match (current, token) {
                (Field, Token::Word("fldrslt", _)) | (Object, Token::Word("result", _)) => {
                    if let Some(index) = self.stack.last().and_then(|parent| parent.loss) {
                        self.output.mark_result(index);
                    }
                    Body
                }
                _ => Skip,
            };
            return Ok(true);
        }
        let Token::Word(word, _) = token else {
            return if starred {
                Err(Error::InvalidPackage)
            } else {
                Ok(false)
            };
        };
        let destination = match word {
            "rtf" => return Err(Error::InvalidPackage),
            "upr" => {
                self.group.alternatives = Some(0);
                return Ok(true);
            }
            "fonttbl" if current == Body => Fonts,
            "colortbl" if current == Body => Colors,
            "field" if current == Body => Field,
            "object" if current == Body => Object,
            "listtext" | "pntext" if current == Body => Body,
            _ if starred || destinations::discard(word) => Skip,
            _ => return Ok(false),
        };
        self.group.destination = destination;
        let effect = match destination {
            Fonts | Colors => return Ok(true),
            Skip | Field | Object => ConversionEffect::Discard,
            Body => ConversionEffect::Flatten,
        };
        self.group.loss = self.output.note(word, self.group.start..end, effect)?;
        Ok(true)
    }

    fn bytes(&mut self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            let count = (BUFFER_BYTES - self.pending.len()).min(data.len());
            self.pending.extend_from_slice(&data[..count]);
            data = &data[count..];
            if self.pending.len() == BUFFER_BYTES {
                let end = encoding::complete_prefix(self.page(), &self.pending)?;
                self.decode(end)?;
            }
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.decode(self.pending.len())
    }

    fn decode(&mut self, end: usize) -> Result<()> {
        let mut bytes = std::mem::take(&mut self.pending);
        let prefix = &bytes[..end];
        if self.group.destination == Destination::Fonts && prefix.is_ascii() {
            // Symbol and other non-text fonts can still have an ASCII family name.
            self.emit(str::from_utf8(prefix).map_err(|_| Error::InvalidPackage)?)?;
        } else {
            let text = encoding::decode(self.page(), prefix)?;
            self.emit(&text)?;
        }
        bytes.copy_within(end.., 0);
        bytes.truncate(bytes.len() - end);
        self.pending = bytes;
        Ok(())
    }

    fn emit(&mut self, text: &str) -> Result<()> {
        if self.surrogate.is_some()
            || text.chars().any(|c| {
                (c.is_control() && !matches!(c, '\t' | '\n'))
                    || matches!(c, '\u{fffe}' | '\u{ffff}')
            })
        {
            return Err(Error::InvalidPackage);
        }
        match self.group.destination {
            Destination::Fonts => self
                .tables
                .font_text(text, |bytes| self.output.spend(bytes)),
            Destination::Colors => self.tables.color_text(text),
            Destination::Body if !self.group.hidden && !self.group.deleted => {
                let chars = self.group.chars;
                self.output.append(
                    text,
                    chars,
                    self.tables.family(chars.font),
                    self.group.paragraph,
                )
            }
            _ => Ok(()),
        }
    }
}
