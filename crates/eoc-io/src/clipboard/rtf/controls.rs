use std::num::NonZeroU32;
use std::ops::Range;

use eoc_model::{Alignment, Script};

use super::{Block, Characters, Destination, Reader};
use crate::legacy::rtf::special;
use crate::{ConversionEffect, Error, Result};

/// Destinations without the star that hold nothing of the running text.
pub(super) fn hidden(word: &str) -> bool {
    crate::legacy::rtf::discard(word)
}

/// Destinations whose absence changes nothing that a reader sees or that a paste could keep.
pub(super) fn harmless(word: &str) -> bool {
    matches!(
        word,
        "aftnsep"
            | "aftnsepc"
            | "atrfend"
            | "atrfstart"
            | "author"
            | "blipuid"
            | "buptim"
            | "category"
            | "colorschememapping"
            | "comment"
            | "company"
            | "creatim"
            | "datastore"
            | "defchp"
            | "defpap"
            | "doccomm"
            | "docvar"
            | "expandedcolortbl"
            | "filetbl"
            | "fname"
            | "ftnsep"
            | "ftnsepc"
            | "generator"
            | "gridtbl"
            | "hlinkbase"
            | "htmltag"
            | "info"
            | "keywords"
            | "latentstyles"
            | "listpicture"
            | "manager"
            | "mhtmltag"
            | "mmathPr"
            | "nonesttables"
            | "nonshppict"
            | "oldcprops"
            | "oldpprops"
            | "oldsprops"
            | "oldtprops"
            | "operator"
            | "panose"
            | "pgdsctbl"
            | "pgptbl"
            | "pn"
            | "pnseclvl"
            | "printim"
            | "private"
            | "protusertbl"
            | "revtbl"
            | "revtim"
            | "rsidtbl"
            | "stylesheet"
            | "subject"
            | "template"
            | "themedata"
            | "title"
            | "userprops"
            | "wgrffmtfilter"
            | "windowcaption"
            | "xmlnstbl"
    )
}

fn flag(value: Option<i32>) -> bool {
    value != Some(0)
}

/// Lengths of the format that no page can hold are damage.
fn twips(value: Option<i32>) -> Option<i32> {
    value.filter(|value| (-31_680..=31_680).contains(value))
}

fn distance(value: Option<i32>) -> Option<u32> {
    twips(value).and_then(|value| u32::try_from(value).ok())
}

impl Reader {
    pub(super) fn word(
        &mut self,
        word: &str,
        value: Option<i32>,
        span: Range<usize>,
    ) -> Result<()> {
        match word {
            "u" => return self.unicode(value),
            "uc" => {
                self.group.uc = value
                    .and_then(|n| usize::try_from(n).ok())
                    .unwrap_or(1)
                    .min(64);
                return Ok(());
            }
            _ => self.surrogate = None,
        }
        match self.group.destination {
            Destination::Body => {}
            Destination::Fonts => {
                return match self.tables.font_control(word, value) {
                    Err(Error::InvalidPackage) => {
                        self.tables.abandon();
                        Ok(())
                    }
                    read => read.map(drop),
                };
            }
            Destination::Colors => {
                return match self.tables.component(word, value) {
                    Err(Error::InvalidPackage) => Ok(()),
                    read => read.map(drop),
                };
            }
            Destination::Lists => {
                self.definitions.word(word, value);
                return Ok(());
            }
            Destination::Mark | Destination::Instruction => {
                if let "f" | "plain" = word {
                    self.characters(word, value, span)?;
                }
                return match special(word) {
                    Some(text) => self.emit(text),
                    None => Ok(()),
                };
            }
            _ => return Ok(()),
        }
        if let Some(text) = special(word) {
            return self.emit(text);
        }
        let depth = if self.group.nested_row {
            self.group.block.depth.max(2)
        } else {
            1
        };
        if self.grids.word(depth, word, value, &self.tables) {
            return Ok(());
        }
        match word {
            "par" => {
                let tables = self.group.block.tables();
                self.end_paragraph(tables)
            }
            "sect" => {
                self.out.lose(word, span, ConversionEffect::Rewrite)?;
                let tables = self.group.block.tables();
                self.end_paragraph(tables)
            }
            "page" | "column" => self.out.lose(word, span, ConversionEffect::Discard),
            "cell" | "nestcell" => {
                let tables = match word {
                    "cell" => 1,
                    _ => self.group.block.depth.max(2),
                };
                self.end_paragraph(tables)?;
                self.grids.end_cell(tables, span.end, &mut self.out)
            }
            "row" | "nestrow" => {
                let tables = match word {
                    "row" => 1,
                    _ => self.group.block.depth.max(2),
                };
                if self.started {
                    self.end_paragraph(tables)?;
                    self.grids.end_cell(tables, span.end, &mut self.out)?;
                }
                self.grids.end_row(tables, &mut self.out)
            }
            "ansi" => self.code_page(1252),
            "mac" => self.code_page(10000),
            "pc" => self.code_page(437),
            "pca" => self.code_page(850),
            "ansicpg" => self.code_page(value.and_then(|n| u16::try_from(n).ok()).unwrap_or(0)),
            "deff" => {
                self.default_font = value.and_then(|n| u16::try_from(n).ok());
                self.group.characters.font = self.default_font;
                Ok(())
            }
            _ if block(&mut self.group.block, word, value) => Ok(()),
            _ => self.characters(word, value, span),
        }
    }

    fn code_page(&mut self, page: u16) -> Result<()> {
        if let Ok(page) = super::encoding::document_page(page) {
            self.group.page = page;
        }
        Ok(())
    }

    fn characters(&mut self, word: &str, value: Option<i32>, span: Range<usize>) -> Result<()> {
        let small = value.and_then(|n| u16::try_from(n).ok());
        let color = || {
            let index = small?;
            self.tables.color(index).ok().flatten()
        };
        let color = match word {
            "cf" | "highlight" | "chcbpat" | "cb" => color(),
            _ => None,
        };
        let characters = &mut self.group.characters;
        match word {
            "plain" => {
                *characters = Characters {
                    font: self.default_font,
                    ..Characters::default()
                };
            }
            "f" => characters.font = small.or(characters.font),
            "fs" => {
                characters.size = small
                    .filter(|halves| *halves <= 3276)
                    .and_then(|halves| NonZeroU32::new(u32::from(halves) * 50));
            }
            "b" => characters.bold = Some(flag(value)),
            "i" => characters.italic = Some(flag(value)),
            "cf" => characters.color = color,
            // Zero is no highlight, although the table can have a color there.
            "highlight" | "chcbpat" | "cb" => {
                characters.highlight = color.filter(|_| value != Some(0));
            }
            "super" => characters.script = flag(value).then_some(Script::Superscript),
            "sub" => characters.script = flag(value).then_some(Script::Subscript),
            "nosupersub" => characters.script = None,
            "expndtw" => characters.spacing = twips(value).filter(|n| *n != 0),
            "charscalex" => {
                characters.width = small.filter(|n| (1..=600).contains(n) && *n != 100);
            }
            "up" => characters.position = twips(value.or(Some(6))).filter(|n| *n != 0),
            "dn" => characters.position = twips(value.or(Some(6))).map(|n| -n).filter(|n| *n != 0),
            "v" | "deleted" => {
                characters.hidden = flag(value);
                if flag(value) {
                    self.out.lose(word, span, ConversionEffect::Discard)?;
                }
            }
            "ul" | "uld" | "uldash" | "uldashd" | "uldashdd" | "uldb" | "ulhwave" | "ulldash"
            | "ulth" | "ulthd" | "ulthdash" | "ulthdashd" | "ulthdashdd" | "ulthldash"
            | "ululdbwave" | "ulw" | "ulwave"
                if flag(value) =>
            {
                self.out
                    .lose("underline", span, ConversionEffect::Discard)?;
            }
            "strike" | "striked" if flag(value) => {
                self.out
                    .lose("strikethrough", span, ConversionEffect::Discard)?;
            }
            "caps" | "scaps" | "outl" | "shad" | "embo" | "impr" if flag(value) => {
                self.out.lose(word, span, ConversionEffect::Discard)?;
            }
            _ => {}
        }
        Ok(())
    }
}

/// Settings of the paragraph. False for every other word.
fn block(block: &mut Block, word: &str, value: Option<i32>) -> bool {
    let flow = &mut block.flow;
    match word {
        "pard" => *block = Block::default(),
        "ql" => block.format.alignment = Some(Alignment::Start),
        "qc" => block.format.alignment = Some(Alignment::Center),
        "qr" => block.format.alignment = Some(Alignment::End),
        "qj" => block.format.alignment = Some(Alignment::Justify),
        "qd" => block.format.alignment = Some(Alignment::Distribute),
        "outlinelevel" => {
            block.format.heading_level = match value {
                Some(level @ 0..=8) => NonZeroU32::new(level as u32 + 1),
                _ => None,
            }
        }
        "li" | "lin" => flow.start = twips(value).filter(|n| *n != 0),
        "ri" | "rin" => flow.end = twips(value).filter(|n| *n != 0),
        "fi" => flow.first_line = twips(value).filter(|n| *n != 0),
        "sb" => flow.before = distance(value),
        "sa" => flow.after = distance(value),
        "sl" => block.line = value.filter(|n| n.unsigned_abs() != 1000).unwrap_or(0),
        "slmult" => block.line_factor = value == Some(1),
        "rtlpar" => flow.bidi = Some(true),
        "ltrpar" => flow.bidi = None,
        "pagebb" => flow.page_break_before = flag(value).then_some(true),
        "keep" => flow.keep_lines = flag(value).then_some(true),
        "keepn" => flow.keep_next = flag(value).then_some(true),
        "contextualspace" => flow.contextual_spacing = flag(value).then_some(true),
        "noline" => flow.suppress_line_numbers = flag(value).then_some(true),
        "nowidctlpar" => flow.widow_control = Some(false),
        "intbl" => block.in_table = flag(value),
        "itap" => {
            block.depth = value
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(1)
                .min(16);
            block.in_table = block.depth > 0;
        }
        "ls" => block.list = value.filter(|n| *n > 0),
        "ilvl" => block.level = value.and_then(|n| u8::try_from(n).ok()).unwrap_or(0).min(8),
        _ => return false,
    }
    true
}
