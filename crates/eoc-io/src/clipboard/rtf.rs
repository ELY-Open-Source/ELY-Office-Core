//! Reads RTF fragments of Office and other word processors, after MSFT-RTF 1.9.1. Damage never costs the text around it.

mod controls;
mod grid;
mod listing;
mod picture;
#[cfg(test)]
mod tests;
mod write;

use std::num::NonZeroU32;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{Alignment, Format, LineSpacing, ParagraphFlow, ParagraphFormat, Script};

use self::grid::Grids;
use self::listing::{Definitions, Plain};
use self::picture::Blip;
pub(super) use self::write::write;
use super::Imported;
use super::build::{Builder, Paragraph};
use super::lists::{Lists, from_text};
use crate::legacy::rtf::encoding;
use crate::legacy::rtf::scan::{Scanner, Token};
use crate::legacy::rtf::tables::Tables;
use crate::{ConversionEffect, Error, MAX_EXPANDED_BYTES, Result};

const MAX_DEPTH: usize = 256;
/// Fields, marks and names are short. What goes beyond belongs to no known program.
const MAX_WORDS: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Destination {
    #[default]
    Body,
    Skip,
    Fonts,
    Colors,
    /// Definitions of lists, and the text of one level.
    Lists,
    LevelText,
    /// The number or bullet that other programs show in place of the list.
    Mark,
    Field,
    Instruction,
    Object,
    Picture,
    PictureProperty,
    PropertyName,
    PropertyValue,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Characters {
    font: Option<u16>,
    size: Option<NonZeroU32>,
    bold: Option<bool>,
    italic: Option<bool>,
    color: Option<[u8; 3]>,
    highlight: Option<[u8; 3]>,
    script: Option<Script>,
    spacing: Option<i32>,
    width: Option<u16>,
    position: Option<i32>,
    hidden: bool,
}

#[derive(Clone, Debug, Default)]
struct Block {
    format: ParagraphFormat,
    flow: ParagraphFlow,
    line: i32,
    line_factor: bool,
    /// The number of the list and the level in it.
    list: Option<i32>,
    level: u8,
    in_table: bool,
    depth: usize,
}

impl Block {
    fn flow(&self) -> ParagraphFlow {
        let twips = self.line.unsigned_abs();
        let line = match self.line {
            1..=31_680 if self.line_factor => Some(LineSpacing::Auto(twips)),
            1..=31_680 => Some(LineSpacing::AtLeast(twips)),
            -31_680..=-1 => Some(LineSpacing::Exact(twips)),
            _ => None,
        };
        ParagraphFlow {
            line,
            ..self.flow.clone()
        }
    }

    /// How many tables stand around the paragraph.
    fn tables(&self) -> usize {
        if self.in_table { self.depth.max(1) } else { 0 }
    }
}

#[derive(Clone, Debug, Default)]
struct Group {
    start: usize,
    /// Nothing but the star has been read, so a word can still name a destination.
    first: bool,
    starred: bool,
    destination: Destination,
    page: u16,
    /// Bytes that stand for a Unicode character in older readers.
    uc: usize,
    characters: Characters,
    block: Block,
    link: Option<Arc<str>>,
    /// Children read so far of a pair with a plain and a Unicode form.
    pair: Option<u8>,
    nested_row: bool,
}

struct Reader {
    stack: Vec<Group>,
    group: Group,
    pending: Vec<u8>,
    pending_start: usize,
    surrogate: Option<u16>,
    fallback: usize,
    default_font: Option<u16>,
    tables: Tables,
    out: Builder,
    lists: Lists,
    definitions: Definitions,
    plain: Plain,
    grids: Grids,
    current: Paragraph,
    /// Text or a picture belongs to the paragraph that is open.
    started: bool,
    mark: String,
    instructions: Vec<String>,
    blip: Option<Blip>,
    damaged: bool,
}

pub(super) fn read(source: &[u8]) -> Result<Option<Imported>> {
    if source.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let mut scanner = Scanner::start(source)?;
    let mut reader = Reader {
        stack: Vec::new(),
        group: Group {
            page: 1252,
            uc: 1,
            ..Group::default()
        },
        pending: Vec::new(),
        pending_start: 0,
        surrogate: None,
        fallback: 0,
        default_font: None,
        tables: Tables::default(),
        out: Builder::new("rtf"),
        lists: Lists::default(),
        definitions: Definitions::default(),
        plain: Plain::default(),
        grids: Grids::default(),
        current: Paragraph::default(),
        started: false,
        mark: String::new(),
        instructions: Vec::new(),
        blip: None,
        damaged: false,
    };
    // Groups below the depth limit are left out as a whole.
    let mut deeper = 0usize;
    loop {
        let (span, token) = match scanner.next(reader.page()) {
            Ok(found) => found,
            Err(_) if scanner.finished() => break,
            Err(_) => {
                reader.damage(scanner.position())?;
                continue;
            }
        };
        match token {
            Token::Open if deeper > 0 || reader.stack.len() + 1 >= MAX_DEPTH => {
                if deeper == 0 {
                    reader.out.lose("depth", span, ConversionEffect::Discard)?;
                }
                deeper += 1;
            }
            Token::Close if deeper > 0 => deeper -= 1,
            _ if deeper > 0 => {}
            Token::Close if reader.stack.is_empty() => break,
            token => reader.token(span, token)?,
        }
    }
    reader.finish()
}

impl Reader {
    fn page(&self) -> u16 {
        let font = if self.group.destination == Destination::Fonts {
            self.tables.name_page()
        } else {
            self.tables.page(self.group.characters.font)
        };
        font.unwrap_or(self.group.page)
    }

    /// Markup that breaks the rules of the format. One note is enough for a fragment.
    fn damage(&mut self, at: usize) -> Result<()> {
        if !self.damaged {
            self.damaged = true;
            self.out.lose("syntax", at..at, ConversionEffect::Discard)?;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Option<Imported>> {
        while !self.stack.is_empty() {
            self.close(self.pending_start)?;
        }
        self.flush()?;
        if self.started {
            // Without its end the last paragraph continues the one it is pasted into.
            self.current.loose = self.group.block.tables() == 0 && self.grids.is_empty();
            self.end_paragraph(self.group.block.tables())?;
        }
        self.grids.settle(0, &mut self.out)?;
        self.out.finish(self.lists)
    }

    fn token(&mut self, span: Range<usize>, mut token: Token<'_>) -> Result<()> {
        match token {
            Token::Open => return self.open(span.start),
            Token::Close => return self.close(span.end),
            _ => {}
        }
        if self.group.destination == Destination::Skip {
            return Ok(());
        }
        if self.group.first {
            if token == Token::Symbol(b'*') {
                self.group.starred = true;
                return Ok(());
            }
            self.group.first = false;
            if let Token::Word(word, _) = token
                && self.destination(word, span.clone())?
            {
                return Ok(());
            }
            if self.group.starred {
                self.skip(span, "*")?;
                return Ok(());
            }
        }
        // A control word, with its data, stands for one byte of the older form.
        if self.fallback > 0 {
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
        if let Some(blip) = &mut self.blip
            && self.group.destination == Destination::Picture
        {
            return match token {
                Token::Raw(digits) => {
                    self.out.spend(digits.len() / 2 + 1)?;
                    blip.digits(digits);
                    Ok(())
                }
                Token::Binary(data) => {
                    self.out.spend(data.len())?;
                    blip.binary(data);
                    Ok(())
                }
                Token::Word(word, value) => {
                    blip.word(word, value);
                    Ok(())
                }
                _ => Ok(()),
            };
        }
        match token {
            Token::Raw(bytes) => self.bytes(bytes, span.start),
            Token::Hex(byte) | Token::Symbol(byte @ (b'{' | b'}' | b'\\')) => {
                self.bytes(&[byte], span.start)
            }
            Token::Word(word, value) => {
                self.flush()?;
                self.word(word, value, span)
            }
            Token::Symbol(symbol) => {
                self.flush()?;
                match symbol {
                    b'~' => self.emit("\u{a0}"),
                    b'-' => self.emit("\u{ad}"),
                    b'_' => self.emit("\u{2011}"),
                    b'\t' => self.emit("\t"),
                    b'\r' | b'\n' => self.word("par", None, span),
                    _ => Ok(()),
                }
            }
            Token::Binary(_) => self.out.lose("bin", span, ConversionEffect::Discard),
            Token::Open | Token::Close => Ok(()),
        }
    }

    fn open(&mut self, start: usize) -> Result<()> {
        self.flush()?;
        self.fallback = 0;
        self.out.spend(size_of::<Group>())?;
        let mut child = Group {
            start,
            first: true,
            starred: false,
            pair: None,
            ..self.group.clone()
        };
        if let Some(count) = &mut self.group.pair {
            if *count == 0 {
                child.destination = Destination::Skip;
            }
            *count = count.saturating_add(1);
        }
        if self.group.destination == Destination::Picture {
            child.destination = Destination::PictureProperty;
        }
        self.group.first = false;
        self.stack.push(std::mem::replace(&mut self.group, child));
        Ok(())
    }

    fn close(&mut self, end: usize) -> Result<()> {
        self.flush()?;
        self.fallback = 0;
        let Some(parent) = self.stack.pop() else {
            return Ok(());
        };
        let group = std::mem::replace(&mut self.group, parent);
        let left = group.destination != self.group.destination;
        match group.destination {
            Destination::Picture if left => {
                if let Some(blip) = self.blip.take() {
                    self.place(blip, group.start..end)?;
                }
            }
            Destination::Field if left => {
                // Only the instruction of a link is understood. Others keep what they showed last.
                let words = self.instructions.pop().unwrap_or_default();
                if target(&words).is_none() {
                    self.out
                        .lose("field", group.start..end, ConversionEffect::Flatten)?;
                }
            }
            Destination::PropertyValue if left => {
                if let Some(blip) = &mut self.blip {
                    blip.end_property();
                }
            }
            Destination::Fonts | Destination::Colors if left => {
                // An unfinished entry must not take in what follows.
                self.tables.abandon();
            }
            _ => {}
        }
        Ok(())
    }

    fn skip(&mut self, span: Range<usize>, word: &str) -> Result<()> {
        self.group.destination = Destination::Skip;
        if !controls::harmless(word) {
            self.out
                .lose(word, self.group.start..span.end, ConversionEffect::Discard)?;
        }
        Ok(())
    }

    /// Handle the first word of a group. False when it is an ordinary control word.
    fn destination(&mut self, word: &str, span: Range<usize>) -> Result<bool> {
        use Destination::{
            Body, Colors, Field, Fonts, Instruction, LevelText, Lists, Mark, Object, Picture,
            PictureProperty, PropertyName, PropertyValue, Skip,
        };
        let current = self.group.destination;
        let next = match (current, word) {
            (_, "upr") => {
                self.group.pair = Some(0);
                return Ok(true);
            }
            (_, "ud") => current,
            (PictureProperty, "picprop" | "sp") => PictureProperty,
            (PictureProperty, "sn") => PropertyName,
            (PictureProperty, "sv") => PropertyValue,
            (Picture | PictureProperty | PropertyName | PropertyValue, _) => Skip,
            (Fonts | Colors, _) if self.group.starred => Skip,
            (Body, "fonttbl") => Fonts,
            (Body, "colortbl") => Colors,
            (Body, "listtable" | "listoverridetable") => Lists,
            (Lists, "list" | "listlevel" | "listoverride" | "lfolevel") => {
                self.out.spend(size_of::<listing::Definition>())?;
                self.definitions.open(word);
                Lists
            }
            (Lists, "leveltext") => LevelText,
            (Lists | LevelText, _) => {
                if !self.group.starred {
                    return Ok(false);
                }
                Skip
            }
            (Body, "listtext" | "pntext") => {
                self.mark.clear();
                Mark
            }
            (Body, "field") => {
                self.instructions.push(String::new());
                Field
            }
            (Field, "fldinst") => Instruction,
            (Field, "fldrslt") => {
                let words = self.instructions.last().map_or("", String::as_str);
                self.group.link = target(words).map(Arc::from).or(self.group.link.take());
                Body
            }
            (Field | Instruction, _) if self.group.starred => Skip,
            (Body, "object") => {
                self.out
                    .lose(word, self.group.start..span.end, ConversionEffect::Flatten)?;
                Object
            }
            (Object, "result") => Body,
            (Body | Object, "pict") => {
                self.blip = Some(Blip::default());
                Picture
            }
            (Object, _) => Skip,
            (Body, "shppict") => Body,
            (Body, "nesttableprops") => {
                self.group.nested_row = true;
                Body
            }
            _ if self.group.starred || controls::hidden(word) => {
                self.skip(span, word)?;
                return Ok(true);
            }
            _ => return Ok(false),
        };
        self.group.starred = false;
        self.group.destination = next;
        Ok(true)
    }

    fn bytes(&mut self, bytes: &[u8], start: usize) -> Result<()> {
        if self.pending.is_empty() {
            self.pending_start = start;
        }
        self.pending.extend_from_slice(bytes);
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let bytes = std::mem::take(&mut self.pending);
        let fonts = self.group.destination == Destination::Fonts;
        let text: String = match encoding::decode(self.page(), &bytes) {
            // The names of these fonts are plain text.
            Err(_) if fonts && bytes.is_ascii() => bytes.iter().copied().map(char::from).collect(),
            // Fonts of symbols use the private area, as the Unicode form of Word does.
            Err(_) if self.page() == 42 => bytes
                .iter()
                .filter_map(|&b| char::from_u32(if b < 32 { 0 } else { 0xf000 } + u32::from(b)))
                .collect(),
            Ok(text) => text.into_owned(),
            Err(_) => {
                self.damage(self.pending_start)?;
                bytes
                    .iter()
                    .map(|&b| {
                        if b.is_ascii() {
                            char::from(b)
                        } else {
                            '\u{fffd}'
                        }
                    })
                    .collect()
            }
        };
        self.surrogate = None;
        self.emit(&text)
    }

    fn unicode(&mut self, value: Option<i32>) -> Result<()> {
        self.fallback = self.group.uc;
        let Some(unit @ -32768..=65535) = value else {
            return Ok(());
        };
        let unit = unit as u16;
        let high = self.surrogate.take();
        if matches!(unit, 0xd800..=0xdbff) {
            self.surrogate = Some(unit);
            return Ok(());
        }
        let found = match high {
            Some(high) => char::decode_utf16([high, unit]).next(),
            None => char::decode_utf16([unit]).next(),
        };
        let c = found
            .and_then(std::result::Result::ok)
            .unwrap_or('\u{fffd}');
        self.emit(c.encode_utf8(&mut [0; 4]))
    }

    fn emit(&mut self, text: &str) -> Result<()> {
        let short = |to: &mut String| {
            if to.len() + text.len() <= MAX_WORDS {
                to.push_str(text);
            }
        };
        match self.group.destination {
            Destination::Body => self.append(text),
            Destination::Fonts => {
                let out = &mut self.out;
                let read = self.tables.font_text(text, |bytes| out.spend(bytes));
                match read {
                    Err(Error::InvalidPackage) => {
                        self.tables.abandon();
                        Ok(())
                    }
                    read => read,
                }
            }
            Destination::Colors => match self.tables.color_text(text) {
                Err(Error::InvalidPackage) => Ok(()),
                read => read,
            },
            Destination::LevelText => {
                self.definitions.text(text);
                Ok(())
            }
            Destination::Mark => {
                short(&mut self.mark);
                Ok(())
            }
            Destination::Instruction => {
                if let Some(words) = self.instructions.last_mut() {
                    short(words);
                }
                Ok(())
            }
            Destination::PropertyName | Destination::PropertyValue => {
                if let Some(blip) = &mut self.blip {
                    blip.property(text, self.group.destination == Destination::PropertyValue);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn format(&self) -> Format {
        let characters = self.group.characters;
        Format {
            font_family: self.tables.family(characters.font).map(str::to_owned),
            font_size_hundredths_pt: characters.size,
            bold: characters.bold,
            italic: characters.italic,
            color_rgb: characters.color,
            highlight_rgb: characters.highlight,
            script: characters.script,
            spacing: characters.spacing,
            width_percent: characters.width,
            position: characters.position,
            ..Format::default()
        }
    }

    fn append(&mut self, text: &str) -> Result<()> {
        if self.group.characters.hidden {
            return Ok(());
        }
        let kept = |c: char| {
            (!c.is_control() || matches!(c, '\t' | '\n')) && !matches!(c, '\u{fffe}' | '\u{ffff}')
        };
        self.out.spend(text.len())?;
        self.started = true;
        let format = self.format();
        let start = self.current.text.len();
        if text.chars().all(kept) {
            self.current.push(text, &format);
        } else {
            let text: String = text.chars().filter(|&c| kept(c)).collect();
            self.current.push(&text, &format);
        }
        if let Some(link) = &self.group.link {
            self.current.link(start..self.current.text.len(), link);
        }
        Ok(())
    }

    fn end_paragraph(&mut self, tables: usize) -> Result<()> {
        let mut paragraph = std::mem::take(&mut self.current);
        self.started = false;
        let block = &self.group.block;
        paragraph.format = block.format;
        // The words name a side of the page.
        if block.flow.bidi == Some(true) {
            paragraph.format.alignment = match block.format.alignment {
                Some(Alignment::Start) => Some(Alignment::End),
                Some(Alignment::End) => Some(Alignment::Start),
                alignment => alignment,
            };
        }
        paragraph.flow = block.flow();
        let mark = std::mem::take(&mut self.mark);
        let level = usize::from(block.level);
        // The mark stands where the first line begins.
        let indent = block.flow.start.unwrap_or(0) + block.flow.first_line.unwrap_or(0);
        let list = match block.list {
            Some(number) => self
                .definitions
                .list(number, level, &mut self.lists)
                .or_else(|| {
                    let name = format!("ls{number}");
                    let rule = from_text(&mark, level);
                    (!mark.is_empty()).then(|| self.lists.word(&name, level, rule))
                })
                .map(|list| (list, level)),
            None if !mark.trim().is_empty() => {
                Some(self.plain.item(&mark, indent, &mut self.lists))
            }
            None => None,
        };
        if let Some(number) = block.list
            && self.definitions.without_rule(number, level)
        {
            let at = self.pending_start..self.pending_start;
            self.out.lose("levelnfc", at, ConversionEffect::Rewrite)?;
        }
        if block.list.is_some() || list.is_none() {
            self.plain = Plain::default();
        }
        paragraph.listed = list.is_some();
        if tables > 0 {
            return self.grids.paragraph(tables, paragraph, &mut self.out);
        }
        self.grids.settle(0, &mut self.out)?;
        if let (Some(id), Some((list, level))) = (self.out.paragraph(paragraph)?, list) {
            self.lists.item(id, list, level, None);
        }
        Ok(())
    }

    fn place(&mut self, blip: Blip, span: Range<usize>) -> Result<()> {
        if self.group.characters.hidden {
            return Ok(());
        }
        match blip.picture(self.current.text.len())? {
            Some((picture, exact)) => {
                if !exact {
                    self.out.lose("pict", span, ConversionEffect::Rewrite)?;
                }
                self.started = true;
                self.current.pictures.push(picture);
                Ok(())
            }
            None => self.out.lose("pict", span, ConversionEffect::Discard),
        }
    }
}

/// The address in `HYPERLINK "address" \l "place"`.
fn target(instruction: &str) -> Option<String> {
    let rest = instruction.trim_start();
    let head = rest.get(..9)?;
    if !head.eq_ignore_ascii_case("HYPERLINK") {
        return None;
    }
    let (mut address, mut place) = (String::new(), String::new());
    let mut rest = rest[9..].trim_start();
    let mut switch = None;
    while !rest.is_empty() {
        let (word, next) = match rest.strip_prefix('"') {
            Some(body) => body.split_once('"').unwrap_or((body, "")),
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        if !rest.starts_with('"') && word.starts_with('\\') {
            switch = word.chars().nth(1);
            // Only some switches have a value of their own.
            if !matches!(switch, Some('l' | 'o' | 't' | 's')) {
                switch = None;
            }
        } else {
            match switch.take() {
                None if address.is_empty() => address = word.replace("\\\\", "\\"),
                Some('l') => place = word.to_owned(),
                _ => {}
            }
        }
        rest = next.trim_start();
    }
    if !place.is_empty() {
        address.push('#');
        address.push_str(&place);
    }
    super::safe_target(&address)
}
