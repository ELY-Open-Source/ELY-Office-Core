//! Writes a clip as HTML that Office, browsers and mail programs read.

mod cells;
mod lists;

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use eoc_model::{
    Alignment, BorderStyle, CellLayout, Clip, ClipContent, ClipPart, Drawing, Format, LineSpacing,
    Location, Marker, Model, Numbering, ObjectId, ParagraphFlow, ParagraphFormat, Script, Shape,
    Table, TableLayout, VerticalAlign,
};
use eoc_render::ImageFormat;

use self::lists::WordLists;
use super::super::blocks::{Block, Piece, Text, blocks, cell_format, story};
use super::super::{Html, lists::counter_style, slides};
use crate::{
    ConversionDifference, ConversionEffect, ConversionSubject, Error, MAX_EXPANDED_BYTES, Result,
};

struct Writer<'a> {
    model: &'a Model,
    html: String,
    losses: Vec<ConversionDifference>,
    /// The open lists, from the outermost. Each has the instance and the kind of its tag.
    lists: Vec<(String, &'static str)>,
    /// How far each list has counted, also while it is closed.
    counts: HashMap<String, [Option<u32>; 9]>,
    /// Levels whose marks were already reported.
    reported: HashSet<(String, u8)>,
    word: WordLists,
}

/// Everything before the fragment, after the start tag of the document.
fn head(sheet: &str) -> String {
    format!("<head><meta charset=\"utf-8\">{sheet}</head><body>\r\n<!--StartFragment-->")
}

pub(in super::super) fn write(clip: &Clip) -> Result<Html> {
    if let ClipContent::Cells(range) = clip.content() {
        return cells::write(clip.source(), *range);
    }
    let ((text, start), differences) = slides::write_body(clip, body)?;
    Ok(close(text, start, differences))
}

/// The text up to the end of the fragment, and the start of the fragment.
fn body(model: &Model, parts: &[ClipPart]) -> Result<((String, usize), Vec<ConversionDifference>)> {
    let mut writer = Writer {
        model,
        html: String::new(),
        losses: Vec::new(),
        lists: Vec::new(),
        counts: HashMap::new(),
        reported: HashSet::new(),
        word: WordLists::default(),
    };
    writer.blocks(parts)?;
    let sheet = writer.word.sheet();
    let space = match sheet.as_str() {
        "" => "",
        _ => " xmlns:w=\"urn:schemas-microsoft-com:office:word\"",
    };
    let mut text = format!("<html{space}>{}", head(&sheet));
    let start = text.len();
    text.push_str(&writer.html);
    Ok(((text, start), writer.losses))
}

/// End the fragment that began at `start`.
fn close(mut text: String, start: usize, differences: Vec<ConversionDifference>) -> Html {
    let end = text.len();
    text.push_str("<!--EndFragment-->\r\n</body></html>");
    Html {
        text,
        fragment: start..end,
        differences,
    }
}

/// The content of an empty paragraph, which would have no height without it.
const EMPTY: &str = "<o:p>&nbsp;</o:p>";

const BREAK: &str = "<br>";

/// What stands beside a space.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// The start or the end of a block or a line, where browsers drop spaces.
    Block,
    Space,
    Letter,
}

impl Edge {
    fn of(c: Option<char>) -> Self {
        match c {
            None | Some('\n') => Self::Block,
            Some(' ') => Self::Space,
            Some(_) => Self::Letter,
        }
    }
}

/// The name of a bullet that HTML knows.
fn bullet(pattern: &str) -> Option<&'static str> {
    Some(match pattern {
        "\u{2022}" | "\u{b7}" | "\u{f0b7}" => "disc",
        "\u{25e6}" | "o" => "circle",
        "\u{25aa}" | "\u{a7}" | "\u{f0a7}" => "square",
        _ => return None,
    })
}

/// Text for an element or an attribute in double quotes.
fn escape(text: &str, out: &mut String) {
    for c in eoc_model::halves::visible(text).chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() && !matches!(c, '\n' | '\t') => {}
            c => out.push(c),
        }
    }
}

/// Spaces that HTML would drop are written as Word does, which tells them from no-break spaces.
fn plain(text: &str, [mut before, after]: [Edge; 2], line: &str, out: &mut String) {
    let text = eoc_model::halves::visible(text);
    let mut rest = &*text;
    while let Some(c) = rest.chars().next() {
        if c != ' ' {
            match c {
                '\n' => out.push_str(line),
                '\t' => out.push_str("<span style=\"white-space:pre;mso-tab-count:1;\">\t</span>"),
                c => escape(c.encode_utf8(&mut [0; 4]), out),
            }
            before = Edge::of(Some(c));
            rest = &rest[c.len_utf8()..];
            continue;
        }
        let next = rest.trim_start_matches(' ');
        let count = rest.len() - next.len();
        let end = match next.chars().next() {
            None => after,
            next => Edge::of(next),
        };
        let (first, last) = (before == Edge::Letter, end == Edge::Letter);
        if count == 1 && first && last {
            out.push(' ');
        } else {
            out.push_str("<span style=\"mso-spacerun:yes;\">");
            out.push_str(&"&nbsp;".repeat(count - 1));
            out.push_str(if count > 1 && last { " " } else { "&nbsp;" });
            out.push_str("</span>");
        }
        before = Edge::Space;
        rest = next;
    }
}

fn points(twips: i64) -> String {
    let sign = if twips < 0 { "-" } else { "" };
    let hundredths = twips.unsigned_abs() * 5;
    let (whole, part) = (hundredths / 100, hundredths % 100);
    match part {
        0 => format!("{sign}{whole}pt"),
        part => format!(
            "{sign}{whole}.{}pt",
            format!("{part:02}").trim_end_matches('0')
        ),
    }
}

fn hex([red, green, blue]: [u8; 3]) -> String {
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// A family name as a CSS string. Quotes become references, because the style stands in an attribute.
fn family(name: &str, out: &mut String) {
    out.push_str("font-family:'");
    for c in name.chars().filter(|c| !c.is_control()) {
        if matches!(c, '\'' | '\\') {
            out.push('\\');
        }
        escape(c.encode_utf8(&mut [0; 4]), out);
    }
    out.push_str("';");
}

fn characters(format: &Format, out: &mut String) {
    if let Some(name) = &format.font_family {
        family(name, out);
    }
    let mut add = |name: &str, value: &str| {
        let _ = write!(out, "{name}:{value};");
    };
    if let Some(size) = format.font_size_hundredths_pt {
        add("font-size", &points(i64::from(size.get()) / 5));
    }
    match format.bold {
        Some(true) => add("font-weight", "bold"),
        Some(false) => add("font-weight", "normal"),
        None => {}
    }
    match format.italic {
        Some(true) => add("font-style", "italic"),
        Some(false) => add("font-style", "normal"),
        None => {}
    }
    if let Some(rgb) = format.color_rgb {
        add("color", &hex(rgb));
    }
    if let Some(rgb) = format.highlight_rgb {
        add("background-color", &hex(rgb));
    }
    match format.script {
        Some(Script::Superscript) => add("vertical-align", "super"),
        Some(Script::Subscript) => add("vertical-align", "sub"),
        _ => {}
    }
    if format.hidden == Some(true) {
        add("display", "none");
        add("mso-hide", "all");
    }
}

/// Word knows only the sides of the page.
fn alignment(value: Alignment, bidi: bool) -> &'static str {
    match value {
        Alignment::Start if bidi => "right",
        Alignment::End if bidi => "left",
        Alignment::Start => "left",
        Alignment::Center => "center",
        Alignment::End => "right",
        Alignment::Justify | Alignment::Distribute => "justify",
    }
}

fn line_height(line: LineSpacing, out: &mut String) {
    let _ = match line {
        LineSpacing::Auto(units) => write!(out, "line-height:{}%;", u64::from(units) * 100 / 240),
        LineSpacing::AtLeast(twips) => write!(out, "line-height:{};", points(twips.into())),
        LineSpacing::Exact(twips) => write!(
            out,
            "line-height:{};mso-line-height-rule:exactly;",
            points(twips.into())
        ),
    };
}

/// `listed` leaves the indent to the list around the paragraph.
fn paragraph_style(format: &ParagraphFormat, flow: &ParagraphFlow, listed: bool) -> String {
    let mut out = String::new();
    let mut add = |name: &str, twips: Option<i64>| {
        let _ = write!(out, "{name}:{};", points(twips.unwrap_or(0)));
    };
    // Browsers put space around paragraphs unless a style says otherwise.
    add("margin-top", flow.before.map(i64::from));
    add("margin-bottom", flow.after.map(i64::from));
    if !listed {
        for (name, value) in [
            ("margin-left", flow.start),
            ("margin-right", flow.end),
            ("text-indent", flow.first_line),
        ] {
            if value.is_some_and(|value| value != 0) {
                add(name, value.map(i64::from));
            }
        }
    }
    if let Some(value) = format.alignment {
        let _ = write!(
            out,
            "text-align:{};",
            alignment(value, flow.bidi == Some(true))
        );
    }
    if let Some(line) = flow.line {
        line_height(line, &mut out);
    }
    if flow.bidi == Some(true) {
        out.push_str("direction:rtl;");
    }
    if flow.page_break_before == Some(true) {
        out.push_str("page-break-before:always;");
    }
    out
}

impl Writer<'_> {
    fn blocks(&mut self, parts: &[ClipPart]) -> Result<()> {
        let (blocks, inline) = blocks(self.model, parts)?;
        for block in &blocks {
            if !matches!(block, Block::Paragraph(_)) {
                self.close_lists(0);
            }
            match block {
                Block::Paragraph(text) => self.paragraph(text, inline)?,
                Block::Table(id, table) => self.table(Some(*id), table)?,
                Block::Picture(id, drawing) => {
                    self.html.push_str("<p>");
                    self.picture(*id, drawing)?;
                    self.html.push_str("</p>");
                }
                Block::Other(id) => self.lose(*id, ConversionEffect::Discard),
            }
            if self.html.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
        self.close_lists(0);
        Ok(())
    }

    fn lose(&mut self, id: ObjectId, effect: ConversionEffect) {
        self.losses.push(ConversionDifference {
            subject: ConversionSubject::Diagnostic(Location::Object(id)),
            effect,
        });
    }

    fn close_lists(&mut self, keep: usize) {
        while self.lists.len() > keep {
            if let Some((_, tag)) = self.lists.pop() {
                let _ = write!(self.html, "</li></{tag}>");
            }
        }
    }

    /// Open and close lists until the item of this paragraph can begin.
    fn list_item(&mut self, id: ObjectId, numbering: &Numbering) -> Result<()> {
        let level = usize::from(numbering.level);
        let counts = self.counts.entry(numbering.instance.clone()).or_default();
        numbering.next_label(counts, &mut 4096)?;
        let number = counts[level];
        let rule = &numbering.levels[level];
        let plain = match rule.marker {
            Marker::Bullet => bullet(&rule.pattern).is_some(),
            Marker::Number(format) => {
                counter_style(format).1 && rule.pattern == format!("%{}.", level + 1)
            }
        };
        let place = (numbering.instance.clone(), numbering.level);
        if !plain && self.reported.insert(place) {
            self.lose(id, ConversionEffect::Rewrite);
        }
        let depth = level + 1;
        let same = self
            .lists
            .first()
            .is_some_and(|(instance, _)| *instance == numbering.instance);
        self.close_lists(if same { depth } else { 0 });
        let continued = self.lists.len() == depth;
        if continued {
            self.html.push_str("</li>");
        }
        while self.lists.len() < depth {
            let rule = &numbering.levels[self.lists.len()];
            let (tag, kind) = match rule.marker {
                Marker::Bullet => ("ul", bullet(&rule.pattern).unwrap_or("disc")),
                Marker::Number(format) => ("ol", counter_style(format).0),
            };
            let _ = write!(
                self.html,
                "<{tag} style=\"margin-top:0;margin-bottom:0;list-style-type:{kind};\""
            );
            self.lists.push((numbering.instance.clone(), tag));
            let own = self.lists.len() == depth;
            // A list that was interrupted goes on where it stopped.
            let start = number.filter(|_| own).unwrap_or(rule.start);
            if tag == "ol" && start != 1 {
                let _ = write!(self.html, " start=\"{start}\"");
            }
            self.html.push('>');
            // A deeper level without an item of its own still needs one around it.
            if !own {
                self.html.push_str("<li style=\"list-style-type:none;\">");
            }
        }
        let style = self.word.item(numbering);
        match numbering.restart {
            Some(value) if continued => {
                let _ = write!(self.html, "<li value=\"{value}\" style=\"{style}\">");
            }
            _ => drop(write!(self.html, "<li style=\"{style}\">")),
        }
        Ok(())
    }

    fn paragraph(&mut self, text: &Text<'_>, inline: bool) -> Result<()> {
        let pieces = text.pieces(self.model)?;
        if inline {
            return self.pieces(pieces);
        }
        let id = text.id;
        let (format, mut flow) = self.model.resolved_paragraph(id)?;
        self.model.measure_indents(id, None, &mut flow)?;
        let level = format.heading_level.map(|level| level.get());
        let tag = match level {
            Some(level @ 1..=6) => ["h1", "h2", "h3", "h4", "h5", "h6"][level as usize - 1],
            _ => "p",
        };
        match &flow.numbering {
            Some(numbering) => self.list_item(id, numbering)?,
            None => self.close_lists(0),
        }
        let mut style = paragraph_style(&format, &flow, flow.numbering.is_some());
        if let Some(level @ 7..=9) = level {
            let _ = write!(style, "mso-outline-level:{level};");
        }
        let bold = |piece: &Piece<'_>| match piece {
            Piece::Text { format, .. } => format.bold == Some(true),
            Piece::Picture(..) => true,
        };
        // Headings are bold in HTML.
        if tag != "p" && !pieces.iter().all(bold) {
            style.push_str("font-weight:normal;");
        }
        let sized = |piece: &Piece<'_>| match piece {
            Piece::Text { format, .. } => format.font_size_hundredths_pt.is_some(),
            Piece::Picture(..) => true,
        };
        // So is a size of their own, which the text does not have.
        if tag != "p" && !pieces.iter().all(sized) {
            style.push_str("font-size:12pt;");
        }
        if text.bytes.is_empty()
            && let Some(style_id) = self.model.object_style(id)?
        {
            characters(&self.model.resolve_style(style_id)?, &mut style);
        }
        let _ = write!(self.html, "<{tag} style=\"{style}\">");
        let start = self.html.len();
        self.pieces(pieces)?;
        if self.html.len() == start {
            self.html.push_str(EMPTY);
        }
        let _ = write!(self.html, "</{tag}>");
        Ok(())
    }

    fn pieces(&mut self, pieces: Vec<Piece<'_>>) -> Result<()> {
        let mut open: Option<&str> = None;
        let mut before = Edge::Block;
        for (index, piece) in pieces.iter().enumerate() {
            let (Piece::Text { link, .. } | Piece::Picture(_, _, link)) = piece;
            if open != *link {
                if open.is_some() {
                    self.html.push_str("</a>");
                }
                if let Some(target) = link {
                    self.html.push_str("<a href=\"");
                    escape(target, &mut self.html);
                    self.html.push_str("\">");
                }
                open = *link;
            }
            let after = match pieces.get(index + 1) {
                None => Edge::Block,
                Some(Piece::Picture(..)) => Edge::Letter,
                Some(Piece::Text { text, .. }) => Edge::of(text.chars().next()),
            };
            match piece {
                Piece::Picture(id, drawing, _) => {
                    self.picture(*id, drawing)?;
                    before = Edge::Letter;
                }
                Piece::Text { text, format, .. } => {
                    self.run(text, format, [before, after]);
                    before = Edge::of(text.chars().next_back());
                }
            }
        }
        if open.is_some() {
            self.html.push_str("</a>");
        }
        Ok(())
    }

    fn run(&mut self, text: &str, format: &Format, around: [Edge; 2]) {
        let mut style = String::new();
        characters(format, &mut style);
        if style.is_empty() && format.language.is_none() {
            return plain(text, around, BREAK, &mut self.html);
        }
        self.html.push_str("<span");
        if let Some(language) = &format.language {
            self.html.push_str(" lang=\"");
            escape(language, &mut self.html);
            self.html.push('"');
        }
        if !style.is_empty() {
            let _ = write!(self.html, " style=\"{style}\"");
        }
        self.html.push('>');
        plain(text, around, BREAK, &mut self.html);
        self.html.push_str("</span>");
    }

    fn picture(&mut self, id: ObjectId, drawing: &Drawing) -> Result<()> {
        let Shape::Picture(picture) = &drawing.shape else {
            return Ok(());
        };
        let size = [drawing.width_emu, drawing.height_emu];
        let bytes = picture.data.bytes();
        let kind = match ImageFormat::detect(bytes)? {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpeg",
            ImageFormat::Gif => "gif",
            ImageFormat::WebP => "webp",
            ImageFormat::Bmp => "bmp",
            // Browsers do not show these, and a vector file could hold scripts.
            ImageFormat::Tiff | ImageFormat::Svg | ImageFormat::Emf | ImageFormat::Wmf => {
                self.lose(id, ConversionEffect::Discard);
                return Ok(());
            }
        };
        if picture.crop != eoc_model::Crop::default() {
            self.lose(id, ConversionEffect::Rewrite);
        }
        if self.html.len() + bytes.len() / 3 * 4 > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        let pixels = size.map(|emu| (emu / eoc_model::EMU_PER_LOGICAL_PX as u64).max(1));
        let _ = write!(
            self.html,
            "<img width=\"{}\" height=\"{}\" alt=\"",
            pixels[0], pixels[1]
        );
        escape(&picture.alt_text, &mut self.html);
        let _ = write!(self.html, "\" src=\"data:image/{kind};base64,");
        base64(bytes, &mut self.html);
        self.html.push_str("\">");
        Ok(())
    }

    fn table(&mut self, id: Option<ObjectId>, table: &Table) -> Result<()> {
        let none = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&none);
        // Browsers cut a cell that reaches out of the heading.
        let heading = (0..layout.header_rows)
            .flat_map(|row| (0..table.columns()).map(move |column| (row, column)))
            .all(|(row, column)| {
                let cell = table.cell(row, column);
                cell.is_none_or(|cell| row + cell.row_span <= layout.header_rows)
            });
        let heading = if heading { layout.header_rows } else { 0 };
        self.html.push_str(
            "<table style=\"border-collapse:collapse;\" cellspacing=\"0\" cellpadding=\"0\">",
        );
        let bare = CellLayout::default();
        for row in 0..table.rows() {
            if row == 0 && heading > 0 {
                self.html.push_str("<thead>");
            }
            match layout.rows.get(&row).and_then(|row| row.height) {
                Some(height) => {
                    let height = points(height.into());
                    let _ = write!(self.html, "<tr style=\"height:{height};\">");
                }
                None => self.html.push_str("<tr>"),
            }
            for column in 0..table.columns() {
                if !table.is_anchor(row, column) {
                    continue;
                }
                let cell = table.cell(row, column);
                let look = layout.cells.get(&(row, column)).unwrap_or(&bare);
                self.html.push_str("<td");
                let spans = cell.map_or((1, 1), |cell| (cell.row_span, cell.column_span));
                for (name, span) in [("rowspan", spans.0), ("colspan", spans.1)] {
                    if span > 1 {
                        let _ = write!(self.html, " {name}=\"{span}\"");
                    }
                }
                let mut style = cell_style(look);
                let widths = layout
                    .widths
                    .get(column as usize..(column + spans.1) as usize);
                let width: u32 = widths.map_or(0, |widths| widths.iter().sum());
                if width > 0 {
                    let _ = write!(style, "width:{};", points(width.into()));
                }
                characters(
                    &cell_format(self.model, id, table, (row, column))?,
                    &mut style,
                );
                let _ = write!(self.html, " style=\"{style}\">");
                let story = story(table, row, column);
                if !story.is_empty() {
                    self.blocks(&story)?;
                    self.html.push_str("</td>");
                    continue;
                }
                let text = cell.map_or("", |cell| cell.text.as_str());
                let mut nested = look.nested.iter().peekable();
                let lines: Vec<&str> = text.split('\n').collect();
                for (index, line) in lines.iter().enumerate() {
                    while let Some((_, inner)) = nested.next_if(|(at, _)| *at as usize <= index) {
                        self.table(None, inner)?;
                    }
                    if lines.len() == 1 && look.nested.is_empty() {
                        plain(line, [Edge::Block; 2], BREAK, &mut self.html);
                    } else {
                        self.html.push_str("<p style=\"margin:0;\">");
                        if line.is_empty() {
                            self.html.push_str(EMPTY);
                        }
                        plain(line, [Edge::Block; 2], BREAK, &mut self.html);
                        self.html.push_str("</p>");
                    }
                }
                for (_, inner) in nested {
                    self.table(None, inner)?;
                }
                self.html.push_str("</td>");
                if self.html.len() > MAX_EXPANDED_BYTES {
                    return Err(Error::Limit);
                }
            }
            self.html.push_str("</tr>");
            if row + 1 == heading {
                self.html.push_str("</thead>");
            }
        }
        self.html.push_str("</table>");
        Ok(())
    }
}

fn cell_style(look: &CellLayout) -> String {
    let mut out = String::new();
    if let Some(rgb) = look.fill {
        let _ = write!(out, "background:{};", hex(rgb));
    }
    for (name, line) in ["top", "right", "bottom", "left"].iter().zip(look.borders) {
        let Some(line) = line else { continue };
        let style = match line.style {
            BorderStyle::Single => "solid",
            BorderStyle::Dotted => "dotted",
            BorderStyle::Dashed => "dashed",
            BorderStyle::Double => "double",
        };
        // An eighth of a point is two and a half twips.
        let width = f64::from(line.width_eighth_pt) / 8.;
        let _ = write!(out, "border-{name}:{width}pt {style} {};", hex(line.color));
    }
    out.push_str(match look.vertical {
        VerticalAlign::Top => "vertical-align:top;",
        VerticalAlign::Center => "vertical-align:middle;",
        VerticalAlign::Bottom => "vertical-align:bottom;",
    });
    if let Some(value) = look.horizontal {
        let _ = write!(out, "text-align:{};", alignment(value, false));
    }
    if let Some(line) = look.line {
        line_height(line, &mut out);
    }
    out
}

fn base64(bytes: &[u8], out: &mut String) {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    out.reserve(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut word = [0; 4];
        word[1..=chunk.len()].copy_from_slice(chunk);
        let bits = u32::from_be_bytes(word);
        for index in 0..4 {
            out.push(if index <= chunk.len() {
                char::from(DIGITS[(bits >> (18 - 6 * index) & 63) as usize])
            } else {
                '='
            });
        }
    }
}
