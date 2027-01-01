//! Reads HTML fragments of Word, Excel, PowerPoint and browsers. Nothing runs, and nothing is fetched.

mod css;
mod entities;
mod scan;
mod sheet;
mod style;
#[cfg(test)]
mod tests;
mod write;

use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Alignment, CellLayout, Format, Marker, ParagraphFormat, Picture, PictureData, Script,
    TableLayout, VerticalAlign,
};
use eoc_table::format::Culture;

use self::css::Sheet;
use self::scan::{Attributes, Scanner, Token, decode};
use self::style::{Inherited, Own, WordList};
pub(super) use self::write::write;
use super::Imported;
use super::build::{Builder, Paragraph, PlacedPicture};
use super::cells::{SheetCell, Spreadsheet};
use super::lists::{self, Level, Lists};
use super::safe_target;
use crate::{ConversionEffect, Error, MAX_EXPANDED_BYTES, Result};

const MAX_DEPTH: usize = 256;
const EMU_PER_TWIP: f64 = eoc_model::EMU_PER_TWIP as f64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Inline,
    Block,
    List,
    Item,
    Table,
    /// The head, the body or the foot of a table.
    Section,
    Row,
    Cell,
}

fn kind(name: &str) -> Kind {
    match name {
        "ul" | "ol" | "menu" | "dir" => Kind::List,
        "li" => Kind::Item,
        "table" => Kind::Table,
        "thead" | "tbody" | "tfoot" => Kind::Section,
        "tr" => Kind::Row,
        "td" | "th" => Kind::Cell,
        "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre" | "center"
        | "address" | "article" | "aside" | "section" | "header" | "footer" | "main" | "nav"
        | "figure" | "figcaption" | "form" | "fieldset" | "legend" | "details" | "summary"
        | "dl" | "dt" | "dd" | "caption" | "hgroup" | "body" | "html" => Kind::Block,
        _ => Kind::Inline,
    }
}

/// Elements that hold nothing and have no end tag.
fn void(name: &str) -> bool {
    matches!(
        name,
        "br" | "img"
            | "hr"
            | "col"
            | "meta"
            | "link"
            | "base"
            | "input"
            | "wbr"
            | "area"
            | "embed"
            | "source"
            | "track"
            | "param"
            | "frame"
            | "keygen"
            | "basefont"
            | "bgsound"
    )
}

struct ListState {
    index: Option<usize>,
    depth: usize,
    ordered: bool,
    start: u32,
    marker: String,
}

struct Element {
    name: String,
    kind: Kind,
    /// Whether the element stands inside the fragment and changed the structure.
    counted: bool,
    inherited: Inherited,
    own: Own,
    link: Option<Arc<str>>,
    list: Option<ListState>,
    heading: Option<u32>,
}

/// The item of a list that the next paragraph begins.
struct Mark {
    list: usize,
    depth: usize,
    restart: Option<u32>,
    marker: Marker,
    name: String,
    start: u32,
}

struct Reader<'a> {
    source: &'a str,
    fragment: Range<usize>,
    out: Builder,
    sheet: Sheet<'a>,
    /// Style elements before the fragment count, and so do those inside it.
    stack: Vec<Element>,
    /// Open elements beyond the depth limit. Their text is kept without their formats.
    deeper: usize,
    lists: Lists,
    current: Paragraph,
    started: bool,
    /// An empty paragraph that the source shows on purpose.
    kept: bool,
    /// Whitespace that only counts when text follows in the same paragraph.
    space: Option<(Format, Option<Arc<str>>)>,
    mark: Option<Mark>,
    word: Option<WordList>,
    /// The number or bullet that Word wrote for other programs.
    marker: String,
    /// Inside `<![if !supportLists]>`.
    unsupported: bool,
    /// Inside a row without content that only states the widths of the columns.
    measuring: bool,
}

/// `fragment` holds the offsets of the CF_HTML header. Without it the comment marks count, then the whole text.
pub(super) fn read(
    source: &str,
    fragment: Option<Range<usize>>,
    culture: Culture,
) -> Result<Option<Imported>> {
    if source.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let stated = fragment.filter(|range| source.get(range.clone()).is_some());
    let fragment = stated.or_else(|| marked(source)).unwrap_or(0..source.len());
    let mut reader = Reader {
        source,
        fragment,
        out: Builder::new("html"),
        sheet: Sheet::default(),
        stack: Vec::new(),
        deeper: 0,
        lists: Lists::default(),
        current: Paragraph::default(),
        started: false,
        kept: false,
        space: None,
        mark: None,
        word: None,
        marker: String::new(),
        unsupported: false,
        measuring: false,
    };
    if sheet::is_origin(source) {
        reader.out.expect_cells(Spreadsheet::new(culture));
    }
    let mut scanner = Scanner::new(source);
    while let Some((span, token)) = scanner.next() {
        if span.start >= reader.fragment.end {
            break;
        }
        reader.token(span, token)?;
    }
    reader.end_paragraph()?;
    reader.out.finish(reader.lists)
}

/// The range between the comments that every writer of the format puts around its fragment.
fn marked(source: &str) -> Option<Range<usize>> {
    let find = |name: &str| {
        source.match_indices("<!--").find_map(|(at, _)| {
            let body = source[at + 4..].trim_start();
            let rest = body.strip_prefix(name)?.trim_start();
            rest.starts_with("-->")
                .then(|| (at, source.len() - rest.len() + 3))
        })
    };
    let (_, start) = find("StartFragment")?;
    let (end, _) = find("EndFragment")?;
    (start <= end).then_some(start..end)
}

impl<'a> Reader<'a> {
    fn token(&mut self, span: Range<usize>, token: Token<'a>) -> Result<()> {
        let inside = span.start >= self.fragment.start;
        if self.measuring && !matches!(token, Token::Comment(_)) {
            return Ok(());
        }
        match token {
            Token::Open { name, attributes } => self.open(name, attributes, span, inside),
            Token::Close(name) => self.close(&name.to_ascii_lowercase(), &span),
            Token::Raw(text) => {
                match self.stack.last().map(|element| element.name.as_str()) {
                    Some("style") => {
                        self.out.spend(text.len())?;
                        let skipped = self.sheet.add(text);
                        if skipped > 0 && inside {
                            self.out.lose("style", span, ConversionEffect::Discard)?;
                        }
                    }
                    Some("textarea" | "xmp") if inside => self.text(text, true, span)?,
                    _ => {}
                }
                Ok(())
            }
            Token::Comment(text) => {
                let text = text.trim();
                if text.eq_ignore_ascii_case("[if !supportLists]") {
                    self.unsupported = true;
                } else if text.eq_ignore_ascii_case("[if supportMisalignedColumns]") {
                    self.measuring = true;
                } else if text.eq_ignore_ascii_case("[endif]") {
                    self.unsupported = false;
                    self.measuring = false;
                }
                Ok(())
            }
            Token::Text(_) => {
                // The first text can begin before the fragment when the stated offsets cut it.
                let start = self.fragment.start.max(span.start);
                let end = self.fragment.end.min(span.end);
                if start >= end {
                    return Ok(());
                }
                let text = &self.source[start..end];
                let text = decode(text, false);
                self.text(&text, false, span)
            }
        }
    }

    fn inherited(&self) -> Inherited {
        self.stack
            .last()
            .map(|element| element.inherited.clone())
            .unwrap_or_default()
    }

    fn open(
        &mut self,
        name: &'a str,
        attributes: Attributes<'a>,
        span: Range<usize>,
        inside: bool,
    ) -> Result<()> {
        let name = name.to_ascii_lowercase();
        let hidden = self.stack.last().is_some_and(|e| e.inherited.hidden);
        if void(&name) {
            return if inside && !hidden {
                self.void(&name, attributes, span)
            } else {
                Ok(())
            };
        }
        let kind = kind(&name);
        if inside && !hidden {
            self.imply_ends(&name, kind, &span)?;
        }
        if self.stack.len() >= MAX_DEPTH {
            if self.deeper == 0 {
                self.out.lose("depth", span, ConversionEffect::Flatten)?;
            }
            self.deeper += 1;
            return Ok(());
        }
        let mut element = self.element(name, kind, attributes);
        if inside && !element.inherited.hidden {
            for lost in &element.own.lost {
                self.out
                    .lose(lost, span.clone(), ConversionEffect::Discard)?;
            }
            self.structure(&mut element, attributes, &span)?;
        }
        self.out.spend(size_of::<Element>() + element.name.len())?;
        self.stack.push(element);
        Ok(())
    }

    /// The formats of an element, from what its name means up to its own style attribute.
    fn element(&mut self, name: String, kind: Kind, attributes: Attributes<'a>) -> Element {
        let mut inherited = self.inherited();
        let mut own = Own::default();
        let mut heading = None;
        let format = &mut inherited.format;
        match name.as_str() {
            "b" | "strong" | "th" => format.bold = Some(true),
            "i" | "em" | "cite" | "var" | "dfn" | "address" => format.italic = Some(true),
            "sup" => format.script = Some(Script::Superscript),
            "sub" => format.script = Some(Script::Subscript),
            "code" | "tt" | "kbd" | "samp" | "pre" => {
                format.font_family = Some("Courier New".into());
            }
            "u" | "ins" => own.lost.push("underline"),
            "s" | "strike" | "del" => own.lost.push("strikethrough"),
            "center" => inherited.alignment = Some(Alignment::Center),
            "script" | "style" | "title" | "head" | "template" | "iframe" | "object" | "applet"
            | "svg" | "math" | "select" | "noframes" | "noembed" | "audio" | "video" | "canvas" => {
                inherited.hidden = true;
            }
            _ => {}
        }
        if let [b'h', level @ b'1'..=b'6'] = name.as_bytes() {
            heading = Some(u32::from(level - b'0'));
            inherited.format.bold = Some(true);
        }
        inherited.preformatted |= name == "pre";
        let get = |name: &str| attributes.get(name);
        for (attribute, property) in [
            ("bgcolor", "background-color"),
            ("color", "color"),
            ("face", "font-family"),
            ("width", "width"),
            ("height", "height"),
            ("align", "text-align"),
            ("valign", "vertical-align"),
            ("dir", "direction"),
        ] {
            let fits = match attribute {
                "color" | "face" => name == "font",
                "align" | "bgcolor" | "valign" | "width" | "height" => kind != Kind::Inline,
                _ => true,
            };
            if fits && let Some(value) = get(attribute) {
                // Old lengths are pixels without a unit.
                let value = match value.trim().parse::<f64>() {
                    Ok(_) if matches!(attribute, "width" | "height") => {
                        format!("{}px", value.trim())
                    }
                    _ => value.into_owned(),
                };
                style::apply(
                    [(property, value.as_str())].into_iter(),
                    &mut inherited,
                    &mut own,
                );
            }
        }
        if name == "font"
            && let Some(size) = get("size").and_then(|size| size.trim().parse::<usize>().ok())
        {
            let size = ["x-small", "small", "medium", "large", "x-large", "xx-large"]
                [size.clamp(1, 6) - 1];
            style::apply([("font-size", size)].into_iter(), &mut inherited, &mut own);
        }
        if let Some(language) = get("lang").filter(|tag| {
            (2..=35).contains(&tag.len())
                && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }) {
            inherited.format.language = Some(language.into_owned());
        }
        let classes = get("class").unwrap_or_default();
        let rules = self.sheet.matching(&name, &classes);
        let rules = rules.iter().map(|(name, value)| (name.as_str(), *value));
        if kind == Kind::Table
            && let Some(spreadsheet) = self.out.spreadsheet()
            && let Some((decimal, group)) = sheet::separators(rules.clone())
        {
            spreadsheet.separate(decimal, group);
        }
        style::apply(rules, &mut inherited, &mut own);
        if let Some(text) = get("style") {
            let list: Vec<_> = css::declarations(&text).collect();
            let list = list.iter().map(|(name, value)| (name.as_str(), *value));
            style::apply(list, &mut inherited, &mut own);
        }
        if let Some(level) = heading
            && !own.sized
        {
            // The sizes of browsers, which Word takes over as well.
            let size = ["2em", "1.5em", "1.17em", "1em", "0.83em", "0.67em"][level as usize - 1];
            style::apply([("font-size", size)].into_iter(), &mut inherited, &mut own);
        }
        // Excel hides what a column cuts off, and keeps the rows that the user has hidden.
        if own.undisplayed
            && matches!(kind, Kind::Inline | Kind::Row)
            && self.out.spreadsheet().is_some()
            && self
                .stack
                .last()
                .is_none_or(|parent| !parent.inherited.hidden)
        {
            inherited.hidden = false;
            if kind == Kind::Row {
                own.lost.push("row.hidden");
            }
        }
        // Backgrounds of text are highlights. Those of cells belong to the cell.
        if kind == Kind::Inline
            && let Some(rgb) = own.fill.take()
        {
            inherited.format.highlight_rgb = Some(rgb);
        }
        Element {
            name,
            kind,
            counted: false,
            inherited,
            own,
            link: self.stack.last().and_then(|parent| parent.link.clone()),
            list: None,
            heading,
        }
    }

    fn structure(
        &mut self,
        element: &mut Element,
        attributes: Attributes<'a>,
        span: &Range<usize>,
    ) -> Result<()> {
        element.counted = true;
        if element.kind != Kind::Inline {
            self.end_paragraph()?;
        }
        match element.kind {
            Kind::Inline if element.name == "a" => {
                if let Some(target) = attributes.get("href") {
                    element.link = safe_target(&target).map(Arc::from);
                    if element.link.is_none() && !target.trim().is_empty() {
                        self.out
                            .lose("a.href", span.clone(), ConversionEffect::Discard)?;
                    }
                }
            }
            Kind::Inline | Kind::Block | Kind::Section => {}
            Kind::List => {
                let ordered = element.name == "ol";
                let depth = self.stack.iter().filter(|e| e.kind == Kind::List).count();
                let marker = match &element.own.list_type {
                    Some(style) => style.clone(),
                    // The attribute tells a from A.
                    None => attributes.get("type").unwrap_or_default().into_owned(),
                };
                let start = attributes
                    .get("start")
                    .and_then(|start| start.trim().parse().ok())
                    .unwrap_or(1);
                element.list = Some(ListState {
                    index: None,
                    depth,
                    ordered,
                    start,
                    marker,
                });
            }
            Kind::Item => self.item(element, attributes, span)?,
            Kind::Table => {
                let layout = TableLayout {
                    preferred_width: element.own.width,
                    ..TableLayout::default()
                };
                if !self.out.open_table(layout) {
                    element.counted = false;
                    self.out
                        .lose("table", span.clone(), ConversionEffect::Flatten)?;
                }
            }
            Kind::Row => {
                self.ensure_table();
                self.out.open_row()?;
                let header = self
                    .stack
                    .last()
                    .is_some_and(|parent| parent.name == "thead");
                self.out.shape_row(header, element.own.height);
            }
            Kind::Cell => {
                self.ensure_table();
                let number = |name: &str, most: u32| {
                    let value = attributes.get(name)?.trim().parse::<u32>().ok()?;
                    Some(value.min(most))
                };
                let middle = match self.out.spreadsheet() {
                    Some(_) => VerticalAlign::Bottom,
                    None => VerticalAlign::Center,
                };
                let layout = CellLayout {
                    preferred_width: element.own.width,
                    horizontal: element.inherited.side(),
                    vertical: element.own.vertical.unwrap_or(middle),
                    fill: element.own.fill,
                    borders: element.own.borders,
                    ..CellLayout::default()
                };
                let (rows, columns) = (number("rowspan", 65_534), number("colspan", 1000));
                let data = if self.out.spreadsheet().is_some() {
                    let (data, formula) = sheet::cell(attributes, &element.own);
                    if formula {
                        self.out
                            .lose("cell.formula", span.clone(), ConversionEffect::Flatten)?;
                    }
                    data
                } else {
                    SheetCell::default()
                };
                self.out.open_cell(
                    rows.unwrap_or(1),
                    columns.unwrap_or(1),
                    layout,
                    span.clone(),
                    data,
                )?;
            }
        }
        Ok(())
    }

    /// A fragment can begin with rows whose table stands outside of it.
    fn ensure_table(&mut self) {
        if !self.out.in_table() {
            self.out.open_table(TableLayout::default());
        }
    }

    fn item(
        &mut self,
        element: &Element,
        attributes: Attributes<'a>,
        span: &Range<usize>,
    ) -> Result<()> {
        // An item without its list is a bullet.
        let Some(at) = self.stack.iter().rposition(|e| e.list.is_some()) else {
            let list = self
                .lists
                .define(None, 0, lists::level(Marker::Bullet, "", 0, 1));
            self.mark = Some(Mark {
                list,
                depth: 0,
                restart: None,
                marker: Marker::Bullet,
                name: String::new(),
                start: 1,
            });
            return Ok(());
        };
        let Some(state) = &self.stack[at].list else {
            return Err(Error::Unrepresentable);
        };
        let style = element.own.list_type.as_ref().unwrap_or(&state.marker);
        // The short form can also hold a position or a picture.
        let name = style
            .split_ascii_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned();
        let (depth, start, known) = (state.depth, state.start, state.index);
        let marker = match lists::kind(&name, state.ordered) {
            None => {
                self.mark = None;
                return Ok(());
            }
            Some(Ok(marker)) => marker,
            Some(Err(marker)) => {
                self.out
                    .lose("list-style-type", span.clone(), ConversionEffect::Rewrite)?;
                marker
            }
        };
        let restart = attributes
            .get("value")
            .and_then(|value| value.trim().parse::<u32>().ok());
        // A list inside an item shares the definition of the list around it.
        let parent = known.or_else(|| {
            self.stack[..at]
                .iter()
                .rev()
                .find_map(|element| element.list.as_ref()?.index)
        });
        let list = self
            .lists
            .define(parent, depth, lists::level(marker, &name, depth, start));
        if let Some(state) = &mut self.stack[at].list {
            state.index = Some(list);
        }
        self.mark = Some(Mark {
            list,
            depth,
            restart,
            marker,
            name,
            start,
        });
        Ok(())
    }

    fn void(&mut self, name: &str, attributes: Attributes<'a>, span: Range<usize>) -> Result<()> {
        match name {
            // Browsers mark the end of a selection with this break.
            "br" if attributes.get("class").as_deref() == Some("Apple-interchange-newline") => {
                Ok(())
            }
            "br" => {
                self.begin();
                // A break at the very end of a paragraph shows nothing, so it waits for what follows.
                self.out.spend(1)?;
                self.space = None;
                self.kept = true;
                let format = self.inherited().format;
                self.current.push("\n", &format);
                Ok(())
            }
            "hr" => {
                self.end_paragraph()?;
                self.out.lose("hr", span, ConversionEffect::Discard)
            }
            "img" => self.picture(attributes, span),
            "input" | "embed" | "frame" => self.out.lose(name, span, ConversionEffect::Discard),
            _ => Ok(()),
        }
    }

    /// Only pictures inside the fragment are read. A file or an address is never opened.
    fn picture(&mut self, attributes: Attributes<'a>, span: Range<usize>) -> Result<()> {
        let source = attributes.get("src").unwrap_or_default();
        let Some(data) = embedded(&source) else {
            return self.out.lose("img", span, ConversionEffect::Discard);
        };
        self.out.spend(data.len())?;
        let bytes: Arc<[u8]> = data.into();
        let data: PictureData = match eoc_render::picture_data(bytes) {
            Ok(data) => data,
            Err(eoc_render::ImageError::ResourceLimit) => return Err(Error::Limit),
            Err(_) => return self.out.lose("img", span, ConversionEffect::Discard),
        };
        let mut own = Own::default();
        if let Some(text) = attributes.get("style") {
            let list: Vec<_> = css::declarations(&text).collect();
            let list = list.iter().map(|(name, value)| (name.as_str(), *value));
            style::apply(list, &mut Inherited::default(), &mut own);
        }
        let side = |styled: Option<u32>, name: &str, pixels: u32| -> Option<f64> {
            let twips = styled.map(f64::from).or_else(|| {
                let value = attributes.get(name)?.trim().parse::<f64>().ok()?;
                Some(value * 15.)
            });
            Some(twips.unwrap_or(f64::from(pixels) * 15.))
                .filter(|twips| (1. ..=31_680.).contains(twips))
        };
        let width = match own.width {
            Some(eoc_model::PreferredWidth::Twips(twips)) => Some(twips),
            _ => None,
        };
        let (Some(width), Some(height)) = (
            side(width, "width", data.width_px()),
            side(own.height, "height", data.height_px()),
        ) else {
            return self.out.lose("img", span, ConversionEffect::Discard);
        };
        self.begin();
        self.flush_space();
        let byte = self.current.text.len();
        self.current.pictures.push(PlacedPicture {
            byte,
            picture: Picture {
                data,
                crop: eoc_model::Crop::default(),
                alt_text: attributes.get("alt").unwrap_or_default().into_owned(),
            },
            width_emu: (width * EMU_PER_TWIP).round() as u64,
            height_emu: (height * EMU_PER_TWIP).round() as u64,
        });
        Ok(())
    }

    /// Start tags that end an open element, as `<li>` ends the item before it.
    fn imply_ends(&mut self, name: &str, kind: Kind, span: &Range<usize>) -> Result<()> {
        let stop = |element: &Element| matches!(element.kind, Kind::Cell | Kind::Table);
        let open =
            |reader: &Self, wanted: &dyn Fn(&Element) -> bool, stop: &dyn Fn(&Element) -> bool| {
                reader
                    .stack
                    .iter()
                    .rev()
                    .take_while(|element| wanted(element) || !stop(element))
                    .position(wanted)
            };
        let position = match kind {
            Kind::Inline => None,
            Kind::Item => open(self, &|e| e.kind == Kind::Item, &|e| {
                stop(e) || e.kind == Kind::List
            }),
            Kind::Cell => open(self, &|e| e.kind == Kind::Cell, &|e| e.kind == Kind::Table),
            Kind::Section => open(self, &|e| e.kind == Kind::Section, &|e| {
                e.kind == Kind::Table
            }),
            Kind::Row => open(self, &|e| e.kind == Kind::Row, &|e| e.kind == Kind::Table)
                .or_else(|| open(self, &|e| e.kind == Kind::Cell, &|e| e.kind == Kind::Table)),
            Kind::Block if matches!(name, "dt" | "dd") => {
                open(self, &|e| matches!(e.name.as_str(), "dt" | "dd"), &|e| {
                    stop(e) || e.name == "dl"
                })
            }
            Kind::Block | Kind::List | Kind::Table => open(self, &|e| e.name == "p", &|e| {
                stop(e) || e.kind != Kind::Inline
            }),
        };
        match position {
            Some(position) => self.pop(position + 1, span),
            None => Ok(()),
        }
    }

    fn close(&mut self, name: &str, span: &Range<usize>) -> Result<()> {
        if self.deeper > 0 {
            self.deeper -= 1;
            return Ok(());
        }
        if name == "br" {
            return self.void(name, Attributes::default(), span.clone());
        }
        let kind = kind(name);
        let mut crossed = false;
        for (count, element) in self.stack.iter().rev().enumerate() {
            if element.name == name {
                if kind == Kind::Inline && crossed {
                    // The format goes on to the end of the block, where browsers would stop it here.
                    return self.out.lose(name, span.clone(), ConversionEffect::Rewrite);
                }
                return self.pop(count + 1, span);
            }
            crossed |= element.kind != Kind::Inline;
            let border = match kind {
                Kind::Table => false,
                Kind::Section | Kind::Row | Kind::Cell => element.kind == Kind::Table,
                _ => matches!(element.kind, Kind::Cell | Kind::Table),
            };
            if border {
                break;
            }
        }
        // An end tag without its start has no effect.
        Ok(())
    }

    fn pop(&mut self, count: usize, _: &Range<usize>) -> Result<()> {
        for _ in 0..count {
            let Some(element) = self.stack.last() else {
                break;
            };
            if element.counted {
                let (kind, kept) = (element.kind, element.name == "p");
                if kind != Kind::Inline {
                    self.kept |= kept && self.started;
                    self.end_paragraph()?;
                }
                match kind {
                    Kind::Cell => self.out.close_cell(),
                    Kind::Table => drop(self.out.close_table()?),
                    _ => {}
                }
            }
            self.stack.pop();
        }
        Ok(())
    }

    fn begin(&mut self) {
        self.started = true;
    }

    /// A collapsed space belongs to the element in which it stands, not to the text after it.
    fn flush_space(&mut self) {
        if let Some((format, link)) = self.space.take()
            && !self.current.text.is_empty()
        {
            self.append(" ", &format, link.as_deref());
        }
    }

    fn append(&mut self, text: &str, format: &Format, link: Option<&str>) {
        let start = self.current.text.len();
        self.current.push(text, format);
        if let Some(link) = link {
            self.current.link(start..start + text.len(), link);
        }
    }

    fn text(&mut self, text: &str, raw: bool, span: Range<usize>) -> Result<()> {
        let Some(element) = self.stack.last() else {
            return self.characters(text, raw, &Format::default(), span);
        };
        let marker = self.unsupported || self.stack.iter().any(|element| element.own.marker);
        if marker {
            if self.marker.len() < 256 {
                self.marker.push_str(text);
            }
            return Ok(());
        }
        if element.inherited.hidden && !raw {
            return Ok(());
        }
        // Word marks an empty paragraph with a space that is not part of its text.
        if element.name == "o:p" && text == "\u{a0}" {
            self.kept = true;
            self.begin();
            return Ok(());
        }
        let converted = self
            .stack
            .last()
            .is_some_and(|element| element.name == "span")
            && text == "\u{a0}"
            && !self.current.text.ends_with(' ')
            && !self.current.text.is_empty();
        let format = element.inherited.format.clone();
        if element.own.spaces {
            let spaces: String = text
                .chars()
                .map(|c| {
                    if c == '\u{a0}' || c.is_ascii_whitespace() {
                        ' '
                    } else {
                        c
                    }
                })
                .collect();
            return self.characters(&spaces, true, &format, span);
        }
        let preformatted = raw || element.inherited.preformatted;
        // Browsers write every second space this way.
        let text = if converted { " " } else { text };
        self.characters(text, preformatted, &format, span)
    }

    fn characters(
        &mut self,
        text: &str,
        preformatted: bool,
        format: &Format,
        _: Range<usize>,
    ) -> Result<()> {
        self.out.spend(text.len())?;
        let link = self.stack.last().and_then(|element| element.link.clone());
        let mut piece = String::new();
        for c in text.chars() {
            match c {
                '\r' if preformatted => {}
                ' ' | '\n' | '\t' if preformatted => piece.push(c),
                ' ' | '\t' | '\n' | '\r' | '\u{c}' => {
                    if !piece.is_empty() {
                        self.begin();
                        self.append(&piece, format, link.as_deref());
                        piece.clear();
                    }
                    if self.space.is_none()
                        && !self.current.text.is_empty()
                        && !self.current.text.ends_with('\n')
                    {
                        self.space = Some((format.clone(), link.clone()));
                    }
                }
                // No document format can store these.
                c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => {}
                c => {
                    self.flush_space();
                    piece.push(c);
                }
            }
        }
        if !piece.is_empty() {
            self.begin();
            self.append(&piece, format, link.as_deref());
        }
        Ok(())
    }

    /// The level behind a paragraph of a Word list. The style sheet knows more than the mark in the text.
    fn word_level(&mut self, word: &WordList, item: Option<&Mark>, marker: &str) -> Result<Level> {
        let depth = usize::from(word.level);
        let plain = item.filter(|_| marker.trim().is_empty());
        let stated = self.sheet.list(&word.list, word.level);
        if let Some(stated) = stated.filter(|_| !self.lists.knows(&word.list, depth)) {
            let (mut level, known) = self.lists.stated(&stated, depth, marker);
            if let Some(item) = plain
                && matches!(level.marker, Marker::Number(_))
            {
                level.start = item.restart.unwrap_or(item.start);
            }
            if !known {
                let at = self.fragment.start..self.fragment.start;
                self.out
                    .lose("mso-level-number-format", at, ConversionEffect::Rewrite)?;
            }
            return Ok(level);
        }
        Ok(match plain {
            // Word writes simple lists as items, and states there which list goes on.
            Some(item) => lists::level(item.marker, &item.name, depth, item.start),
            None => lists::from_text(marker, depth),
        })
    }

    /// Put the collected text into a paragraph with the formats of the blocks around it.
    fn end_paragraph(&mut self) -> Result<()> {
        self.space = None;
        let mut paragraph = std::mem::take(&mut self.current);
        let (started, kept) = (
            std::mem::take(&mut self.started),
            std::mem::take(&mut self.kept),
        );
        // The last break only ends the line that the paragraph ends anyway.
        if paragraph.text.ends_with('\n') {
            let end = paragraph.text.len() - 1;
            paragraph.text.truncate(end);
            if let Some(run) = paragraph.runs.last_mut()
                && run.bytes.end > end
            {
                run.bytes.end = end;
                if run.bytes.is_empty() {
                    paragraph.runs.pop();
                }
            }
        }
        if !started || paragraph.is_empty() && !kept {
            return Ok(());
        }
        let marker = std::mem::take(&mut self.marker);
        let mut start = 0i32;
        let mut block = None;
        for element in self.stack.iter().rev() {
            if matches!(element.kind, Kind::Cell | Kind::Table) {
                break;
            }
            if element.kind == Kind::Block || element.kind == Kind::Item {
                start = start.saturating_add(element.own.flow.start.unwrap_or(0));
                block = block.or(Some(element));
            }
        }
        let inherited = self.inherited();
        // The item around a block names the list of its first paragraph alone.
        let item = self.stack.iter().rev();
        let item = item
            .take_while(|element| !matches!(element.kind, Kind::Cell | Kind::Table))
            .find(|element| element.kind == Kind::Item)
            .filter(|_| self.mark.is_some());
        let word = block
            .and_then(|element| element.own.word_list.clone())
            .or_else(|| item?.own.word_list.clone())
            .or(self.word.take());
        if let Some(block) = block {
            paragraph.flow = block.own.flow.clone();
            paragraph.format.heading_level = self
                .stack
                .iter()
                .rev()
                .find_map(|element| element.heading.or(element.own.heading))
                .and_then(std::num::NonZeroU32::new);
        }
        paragraph.flow.start = Some(start).filter(|start| *start != 0);
        for side in [&mut paragraph.flow.end, &mut paragraph.flow.first_line] {
            *side = side.filter(|side| *side != 0);
        }
        paragraph.flow.line = inherited.line;
        paragraph.flow.bidi = inherited.bidi;
        paragraph.format = ParagraphFormat {
            alignment: inherited.side(),
            ..paragraph.format
        };
        let text = |name: &str| matches!(name, "html" | "body");
        paragraph.loose = block.is_none_or(|block| !block.counted || text(&block.name));
        let item = self.mark.take();
        let mark = match word {
            Some(word) => {
                let depth = usize::from(word.level);
                let level = self.word_level(&word, item.as_ref(), &marker)?;
                let restart = item.and_then(|item| item.restart);
                Some((self.lists.word(&word.list, depth, level), depth, restart))
            }
            None => item.map(|item| (item.list, item.depth, item.restart)),
        };
        paragraph.listed = mark.is_some();
        if let (Some(id), Some((list, depth, restart))) = (self.out.paragraph(paragraph)?, mark) {
            self.lists.item(id, list, depth, restart);
        }
        Ok(())
    }
}

/// The bytes of a `data:` address in base 64.
fn embedded(source: &str) -> Option<Vec<u8>> {
    let source = source.trim();
    let head = source.get(..5)?;
    if !head.eq_ignore_ascii_case("data:") {
        return None;
    }
    let (kind, data) = source[5..].split_once(',')?;
    kind.to_ascii_lowercase()
        .ends_with(";base64")
        .then(|| base64(data))?
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    out.try_reserve_exact(text.len() / 4 * 3 + 3).ok()?;
    let (mut bits, mut count, mut ended) = (0u32, 0, false);
    for b in text.bytes() {
        let value = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                ended = true;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        if ended {
            return None;
        }
        bits = bits << 6 | u32::from(value);
        count += 1;
        if count == 4 {
            out.extend_from_slice(&bits.to_be_bytes()[1..]);
            (bits, count) = (0, 0);
        }
    }
    match count {
        0 => {}
        2 => out.push((bits >> 4) as u8),
        3 => out.extend_from_slice(&(bits >> 2).to_be_bytes()[2..]),
        _ => return None,
    }
    Some(out)
}
