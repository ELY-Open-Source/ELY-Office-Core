//! Writes a clip as RTF that Word, WordPad and mail programs read.

mod listing;
mod table;

use std::collections::HashMap;
use std::fmt::Write;

use eoc_model::{
    Alignment, Clip, ClipContent, ClipPart, Crop, Drawing, EMU_PER_TWIP, Format, LineSpacing,
    Location, Model, ObjectId, ParagraphFlow, ParagraphFormat, Script, Shape,
};
use eoc_render::ImageFormat;

use self::listing::Listing;
use super::super::blocks::{Block, Piece, Text, blocks};
use super::super::{Rtf, cells, slides};
use crate::{
    ConversionDifference, ConversionEffect, ConversionSubject, Error, MAX_EXPANDED_BYTES, Result,
};

const PARAGRAPH_END: &str = "\\par\n";

/// Entries of the font table and of the color table.
const MAX_TABLE: usize = 32_767;

struct Writer<'a> {
    model: &'a Model,
    out: String,
    fonts: Vec<String>,
    font_numbers: HashMap<String, usize>,
    colors: Vec<[u8; 3]>,
    color_numbers: HashMap<[u8; 3], usize>,
    listing: Listing,
    losses: Vec<ConversionDifference>,
}

pub(in super::super) fn write(clip: &Clip) -> Result<Rtf> {
    let (bytes, differences) = if let ClipContent::Cells(range) = clip.content() {
        let (table, mut losses) = cells::as_table(clip.source(), *range)?;
        let (bytes, inner) = slides::write_body(&table, body)?;
        losses.extend(inner);
        (bytes, losses)
    } else {
        slides::write_body(clip, body)?
    };
    Ok(Rtf { bytes, differences })
}

fn body(model: &Model, parts: &[ClipPart]) -> Result<(Vec<u8>, Vec<ConversionDifference>)> {
    let mut writer = Writer {
        model,
        out: String::new(),
        fonts: Vec::new(),
        font_numbers: HashMap::new(),
        colors: Vec::new(),
        color_numbers: HashMap::new(),
        listing: Listing::default(),
        losses: Vec::new(),
    };
    writer.blocks(parts, 0, PARAGRAPH_END)?;
    // The tables of fonts, colors and lists are known only now, and stand before the text.
    let mut head = String::from("{\\rtf1\\ansi\\ansicpg1252\\uc1\n");
    if !writer.fonts.is_empty() {
        head.push_str("{\\fonttbl");
        for (index, name) in writer.fonts.iter().enumerate() {
            let _ = write!(head, "{{\\f{index}\\fnil ");
            escape(&name.replace(';', ""), &mut head);
            head.push_str(";}");
        }
        head.push_str("}\n");
    }
    head.push_str("{\\colortbl;");
    for [red, green, blue] in &writer.colors {
        let _ = write!(head, "\\red{red}\\green{green}\\blue{blue};");
    }
    head.push_str("}\n");
    writer.listing.write(&mut head);
    head.push_str(&writer.out);
    head.push('}');
    Ok((head.into_bytes(), writer.losses))
}

/// Text as plain ASCII. Other characters are numbers, with a question mark for older readers.
fn escape(text: &str, out: &mut String) {
    for c in eoc_model::halves::visible(text).chars() {
        match c {
            '\\' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\line "),
            '\t' => out.push_str("\\tab "),
            ' '..='~' => out.push(c),
            c if c.is_control() => {}
            c => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    // Without the space Word gives up on a list mark with letters on both sides of its number.
                    let _ = write!(out, "\\u{} ?", *unit as i16);
                }
            }
        }
    }
}

/// The words name a side of the page.
fn alignment(value: Alignment, bidi: bool) -> &'static str {
    match value {
        Alignment::Start if bidi => "\\qr",
        Alignment::End if bidi => "\\ql",
        Alignment::Start => "\\ql",
        Alignment::Center => "\\qc",
        Alignment::End => "\\qr",
        Alignment::Justify => "\\qj",
        Alignment::Distribute => "\\qd",
    }
}

fn line_spacing(line: LineSpacing, out: &mut String) {
    let _ = match line {
        LineSpacing::Auto(units) => write!(out, "\\sl{units}\\slmult1"),
        LineSpacing::AtLeast(twips) => write!(out, "\\sl{twips}\\slmult0"),
        LineSpacing::Exact(twips) => write!(out, "\\sl-{twips}\\slmult0"),
    };
}

fn paragraph_words(format: &ParagraphFormat, flow: &ParagraphFlow, out: &mut String) {
    if let Some(value) = format.alignment {
        out.push_str(alignment(value, flow.bidi == Some(true)));
    }
    if let Some(level @ 1..=9) = format.heading_level.map(|level| level.get()) {
        let _ = write!(out, "\\outlinelevel{}", level - 1);
    }
    // A list has an indent of its own unless the paragraph sets another.
    let rule = flow
        .numbering
        .as_ref()
        .and_then(|numbering| numbering.levels.get(usize::from(numbering.level)));
    let start = flow.start.or(rule.and_then(|rule| rule.indent));
    let first = flow.first_line.or(rule.and_then(|rule| rule.first_line));
    for (words, value) in [("li", start), ("ri", flow.end), ("fi", first)] {
        if let Some(value) = value.filter(|value| *value != 0) {
            let _ = write!(out, "\\{words}{value}");
            if words != "fi" {
                let _ = write!(out, "\\{}in{value}", &words[..1]);
            }
        }
    }
    for (word, value) in [("sb", flow.before), ("sa", flow.after)] {
        if let Some(value) = value {
            let _ = write!(out, "\\{word}{value}");
        }
    }
    if let Some(line) = flow.line {
        line_spacing(line, out);
    }
    for (word, set) in [
        ("rtlpar", flow.bidi),
        ("pagebb", flow.page_break_before),
        ("keep", flow.keep_lines),
        ("keepn", flow.keep_next),
        ("contextualspace", flow.contextual_spacing),
        ("noline", flow.suppress_line_numbers),
    ] {
        if set == Some(true) {
            let _ = write!(out, "\\{word}");
        }
    }
    if flow.widow_control == Some(false) {
        out.push_str("\\nowidctlpar");
    }
}

/// The instruction of a link. Quotes would end the address.
fn link(target: &str) -> String {
    let clean = target.replace('"', "%22").replace('\\', "\\\\");
    match clean.strip_prefix('#') {
        Some(place) => format!("HYPERLINK \\l \"{place}\""),
        None => format!("HYPERLINK \"{clean}\""),
    }
}

impl Writer<'_> {
    /// Blocks inside so many tables. The last paragraph has the end of its cell.
    fn blocks(&mut self, parts: &[ClipPart], depth: usize, end: &str) -> Result<()> {
        let (blocks, inline) = blocks(self.model, parts)?;
        let place = match depth {
            0 => String::new(),
            depth => format!("\\intbl\\itap{depth}"),
        };
        let mut open = depth > 0;
        for (index, block) in blocks.iter().enumerate() {
            let last = index + 1 == blocks.len();
            let end = if last { end } else { PARAGRAPH_END };
            match block {
                Block::Paragraph(text) if inline => {
                    self.out.push_str("\\plain ");
                    self.pieces(text.pieces(self.model)?)?;
                }
                Block::Paragraph(text) => {
                    self.paragraph(text, &place)?;
                    self.out.push_str(end);
                    open &= !last;
                }
                Block::Table(id, table) => self.table(Some(*id), table, depth + 1)?,
                Block::Picture(id, drawing) => {
                    let _ = write!(self.out, "\\pard\\plain{place} ");
                    self.picture(*id, drawing)?;
                    self.out.push_str(end);
                    open &= !last;
                }
                Block::Other(id) => self.lose(*id, ConversionEffect::Discard),
            }
            self.check()?;
        }
        if open {
            // A cell ends with a paragraph, also behind a table.
            let _ = write!(self.out, "\\pard\\plain{place} {end}");
        }
        Ok(())
    }

    fn lose(&mut self, id: ObjectId, effect: ConversionEffect) {
        self.losses.push(ConversionDifference {
            subject: ConversionSubject::Diagnostic(Location::Object(id)),
            effect,
        });
    }

    fn check(&self) -> Result<()> {
        if self.out.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        Ok(())
    }

    fn font(&mut self, name: &str) -> Result<usize> {
        if let Some(number) = self.font_numbers.get(name) {
            return Ok(*number);
        }
        if self.fonts.len() >= MAX_TABLE {
            return Err(Error::Limit);
        }
        let number = self.fonts.len();
        self.fonts.push(name.to_owned());
        self.font_numbers.insert(name.to_owned(), number);
        Ok(number)
    }

    /// The first entry of the table is the color of the reader.
    fn color(&mut self, rgb: [u8; 3]) -> Result<usize> {
        if let Some(number) = self.color_numbers.get(&rgb) {
            return Ok(*number);
        }
        if self.colors.len() >= MAX_TABLE {
            return Err(Error::Limit);
        }
        self.colors.push(rgb);
        self.color_numbers.insert(rgb, self.colors.len());
        Ok(self.colors.len())
    }

    fn characters(&mut self, format: &Format) -> Result<String> {
        let mut out = String::new();
        let mut add = |word: &str, value: i64| {
            let _ = write!(out, "\\{word}{value}");
        };
        if let Some(name) = &format.font_family {
            add("f", self.font(name)? as i64);
        }
        if let Some(size) = format.font_size_hundredths_pt {
            add("fs", i64::from(size.get().div_ceil(50)));
        }
        if let Some(rgb) = format.color_rgb {
            add("cf", self.color(rgb)? as i64);
        }
        if let Some(rgb) = format.highlight_rgb {
            add("highlight", self.color(rgb)? as i64);
        }
        if let Some(spacing) = format.spacing {
            add("expndtw", spacing.into());
        }
        if let Some(percent) = format.width_percent {
            add("charscalex", percent.into());
        }
        match format.position {
            Some(up @ 1..) => add("up", up.into()),
            Some(down @ ..=-1) => add("dn", i64::from(down).abs()),
            _ => {}
        }
        for (word, set) in [
            ("b", format.bold),
            ("i", format.italic),
            ("v", format.hidden),
        ] {
            match set {
                Some(true) => drop(write!(out, "\\{word}")),
                Some(false) => drop(write!(out, "\\{word}0")),
                None => {}
            }
        }
        match format.script {
            Some(Script::Superscript) => out.push_str("\\super"),
            Some(Script::Subscript) => out.push_str("\\sub"),
            _ => {}
        }
        Ok(out)
    }

    fn paragraph(&mut self, text: &Text<'_>, place: &str) -> Result<()> {
        let id = text.id;
        let pieces = text.pieces(self.model)?;
        let (format, mut flow) = self.model.resolved_paragraph(id)?;
        self.model.measure_indents(id, None, &mut flow)?;
        let _ = write!(self.out, "\\pard\\plain{place}");
        let mut listed = None;
        if let Some(numbering) = &flow.numbering {
            let (number, mark) = self.listing.item(numbering)?;
            let _ = write!(self.out, "\\ls{number}\\ilvl{}", numbering.level);
            listed = Some(mark);
        }
        paragraph_words(&format, &flow, &mut self.out);
        if text.bytes.is_empty()
            && let Some(style) = self.model.object_style(id)?
        {
            let words = self.characters(&self.model.resolve_style(style)?)?;
            self.out.push_str(&words);
        }
        self.out.push(' ');
        if let Some(mark) = listed {
            // Programs without lists show this text instead.
            self.out.push_str("{\\listtext\\pard\\plain ");
            escape(&mark, &mut self.out);
            self.out.push_str("\\tab}");
        }
        self.pieces(pieces)
    }

    fn pieces(&mut self, pieces: Vec<Piece<'_>>) -> Result<()> {
        let mut open: Option<&str> = None;
        for piece in pieces {
            let (Piece::Text { link: target, .. } | Piece::Picture(_, _, target)) = piece;
            if open != target {
                if open.is_some() {
                    self.out.push_str("}}");
                }
                if let Some(target) = target {
                    self.out.push_str("{\\field{\\*\\fldinst ");
                    escape(&link(target), &mut self.out);
                    self.out.push_str("}{\\fldrslt ");
                }
                open = target;
            }
            match piece {
                Piece::Picture(id, drawing, _) => self.picture(id, drawing)?,
                Piece::Text { text, format, .. } => self.run(text, &format)?,
            }
        }
        if open.is_some() {
            self.out.push_str("}}");
        }
        Ok(())
    }

    fn run(&mut self, text: &str, format: &Format) -> Result<()> {
        let words = self.characters(format)?;
        if words.is_empty() {
            escape(text, &mut self.out);
        } else if !text.is_empty() {
            self.out.push('{');
            self.out.push_str(&words);
            self.out.push(' ');
            escape(text, &mut self.out);
            self.out.push('}');
        }
        self.check()
    }

    fn picture(&mut self, id: ObjectId, drawing: &Drawing) -> Result<()> {
        let Shape::Picture(picture) = &drawing.shape else {
            return Ok(());
        };
        let bytes = picture.data.bytes();
        let (word, bytes) = match ImageFormat::detect(bytes)? {
            ImageFormat::Png => ("pngblip", bytes),
            ImageFormat::Jpeg => ("jpegblip", bytes),
            ImageFormat::Emf => ("emfblip", bytes),
            // Without the header of the file, which RTF leaves out.
            ImageFormat::Bmp => ("dibitmap0", bytes.get(14..).unwrap_or_default()),
            _ => {
                self.lose(id, ConversionEffect::Discard);
                return Ok(());
            }
        };
        if self.out.len() + 2 * bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        self.out.push_str("{\\*\\shppict{\\pict");
        if !picture.alt_text.is_empty() {
            self.out
                .push_str("{\\*\\picprop{\\sp{\\sn wzDescription}{\\sv ");
            escape(&picture.alt_text, &mut self.out);
            self.out.push_str("}}}");
        }
        let crop = picture.crop;
        let sides = [
            (
                "w",
                drawing.width_emu,
                picture.data.width_px(),
                crop.left(),
                crop.right(),
                ["l", "r"],
            ),
            (
                "h",
                drawing.height_emu,
                picture.data.height_px(),
                crop.top(),
                crop.bottom(),
                ["t", "b"],
            ),
        ];
        for (name, emu, pixels, before, after, cuts) in sides {
            // The goal is the size before the cuts, and the drawing has the size after them.
            let shown = emu as f64 / EMU_PER_TWIP as f64;
            let goal = shown / (1. - f64::from(before + after) / f64::from(Crop::SCALE));
            let _ = write!(
                self.out,
                "\\pic{name}{pixels}\\pic{name}goal{}",
                goal.round().max(1.)
            );
            for (side, cut) in cuts.iter().zip([before, after]) {
                let twips = (goal * f64::from(cut) / f64::from(Crop::SCALE)).round();
                if twips > 0. {
                    let _ = write!(self.out, "\\piccrop{side}{twips}");
                }
            }
        }
        let _ = writeln!(self.out, "\\{word}");
        for line in bytes.chunks(64) {
            for byte in line {
                let _ = write!(self.out, "{byte:02x}");
            }
            self.out.push('\n');
        }
        self.out.push_str("}}");
        Ok(())
    }
}
