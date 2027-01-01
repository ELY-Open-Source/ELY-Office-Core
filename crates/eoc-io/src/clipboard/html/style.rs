//! What the declarations of one element change in the text, its paragraph and its cell.

use std::num::NonZeroU32;

use eoc_model::{
    Alignment, BorderStyle, CellBorder, Format, LineSpacing, ParagraphFlow, PreferredWidth, Script,
    VerticalAlign,
};

use super::css::{Color, color, length, number_format, unquote};

/// Word and browsers show this size when nothing else is set.
const BASE: f64 = 240.;

/// A paragraph of a Word list, from `mso-list: l0 level1 lfo1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct WordList {
    pub list: String,
    /// Counted from zero.
    pub level: u8,
}

/// Inherited by every element inside.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Inherited {
    pub format: Format,
    pub alignment: Option<Alignment>,
    /// The alignment names a side of the page, which a paragraph from right to left turns around.
    pub sided: bool,
    pub line: Option<LineSpacing>,
    pub bidi: Option<bool>,
    pub preformatted: bool,
    pub hidden: bool,
}

/// Belongs to the element itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Own {
    /// Spacing and indents of a paragraph.
    pub flow: ParagraphFlow,
    pub word_list: Option<WordList>,
    /// The text that Word writes in place of a list number.
    pub marker: bool,
    pub number_format: Option<String>,
    pub fill: Option<[u8; 3]>,
    /// Top, right, bottom and left.
    pub borders: [Option<CellBorder>; 4],
    pub vertical: Option<VerticalAlign>,
    pub heading: Option<u32>,
    /// The element states a size of its own.
    pub sized: bool,
    /// The value of a worksheet cell decides its side.
    pub general: bool,
    /// Degrees counterclockwise.
    pub rotation: Option<i16>,
    /// Hidden by its own style, as Excel does with text that its column cuts off.
    pub undisplayed: bool,
    pub width: Option<PreferredWidth>,
    pub height: Option<u32>,
    pub list_type: Option<String>,
    /// Whether the lines of a worksheet cell may break.
    pub wrap: bool,
    /// Every space counts, and no-break spaces stand for plain ones.
    pub spaces: bool,
    /// The spans only make room for text that runs over its neighbors.
    pub unmerged: bool,
    /// Properties with a visible effect that the model cannot hold.
    pub lost: Vec<&'static str>,
}

impl Inherited {
    pub(super) fn side(&self) -> Option<Alignment> {
        match self.alignment {
            Some(Alignment::Start) if self.sided && self.bidi == Some(true) => Some(Alignment::End),
            Some(Alignment::End) if self.sided && self.bidi == Some(true) => Some(Alignment::Start),
            alignment => alignment,
        }
    }
}

fn size(format: &Format) -> f64 {
    format
        .font_size_hundredths_pt
        .map_or(BASE, |size| f64::from(size.get()) / 5.)
}

fn twips(value: f64) -> i32 {
    value.round() as i32
}

pub(super) fn apply<'a>(
    declarations: impl Iterator<Item = (&'a str, &'a str)> + Clone,
    inherited: &mut Inherited,
    own: &mut Own,
) {
    // Other lengths are relative to the font size of the element, wherever it stands in the list.
    for (name, value) in declarations.clone() {
        let value = match name {
            "font-size" => value,
            "font" => match font_size(value) {
                Some(size) => size,
                None => continue,
            },
            _ => continue,
        };
        if let Some(size) = text_size(value, size(&inherited.format)) {
            inherited.format.font_size_hundredths_pt = Some(size);
            own.sized = true;
        }
    }
    let em = size(&inherited.format);
    for (name, value) in declarations {
        text(name, value, inherited, own);
        paragraph(name, value, em, inherited, own);
        cell(name, value, em, own);
    }
}

fn text_size(value: &str, parent: f64) -> Option<NonZeroU32> {
    let value = value.trim().to_ascii_lowercase();
    let twips = match value.as_str() {
        "xx-small" => 138.,
        "x-small" => 150.,
        "small" => 195.,
        "medium" => 240.,
        "large" => 270.,
        "x-large" => 360.,
        "xx-large" => 480.,
        "smaller" => parent / 1.2,
        "larger" => parent * 1.2,
        other => length(other, Some(parent))?,
    };
    // Half a point is the smallest step of Word, 1638 points its largest size.
    let halves = (twips / 10.).round();
    (1. ..=3276.)
        .contains(&halves)
        .then(|| NonZeroU32::new(halves as u32 * 50))
        .flatten()
}

/// The size in the short form `font: bold 12pt/1.2 Arial`.
fn font_size(value: &str) -> Option<&str> {
    value
        .split_ascii_whitespace()
        .map(|part| part.split('/').next().unwrap_or_default())
        .find(|part| {
            part.starts_with(|c: char| c.is_ascii_digit() || c == '.')
                && length(part, Some(1.)).is_some()
        })
}

/// The first family that is a name. The generic ones at the end of a list name no font.
fn family(value: &str) -> Option<String> {
    const GENERIC: [&str; 6] = [
        "serif",
        "sans-serif",
        "monospace",
        "cursive",
        "fantasy",
        "system-ui",
    ];
    let mut quote = None;
    value
        .split(|c: char| {
            match quote {
                Some(open) if c == open => quote = None,
                None if matches!(c, '"' | '\'') => quote = Some(c),
                _ => {}
            }
            c == ',' && quote.is_none()
        })
        .map(unquote)
        .find(|name| {
            let name = name.trim();
            !name.is_empty()
                && name.len() <= 256
                && !name.chars().any(char::is_control)
                && !GENERIC.iter().any(|known| name.eq_ignore_ascii_case(known))
                && !matches!(name, "inherit" | "initial")
        })
}

fn text(name: &str, value: &str, inherited: &mut Inherited, own: &mut Own) {
    let format = &mut inherited.format;
    let lower = value.to_ascii_lowercase();
    match name {
        "font-family" => {
            if let Some(name) = family(value) {
                format.font_family = Some(name);
            }
        }
        "font-weight" => {
            format.bold = match lower.as_str() {
                "bold" | "bolder" => Some(true),
                "normal" | "lighter" => Some(false),
                other => other.parse::<u32>().ok().map(|n| n >= 600).or(format.bold),
            }
        }
        "font-style" => match lower.as_str() {
            "normal" => format.italic = Some(false),
            other if other.starts_with("italic") || other.starts_with("oblique") => {
                format.italic = Some(true);
            }
            _ => {}
        },
        "font" => {
            let words = || lower.split_ascii_whitespace();
            format.bold =
                Some(words().any(|w| w == "bold" || matches!(w.parse(), Ok(600..=900u32))));
            format.italic = Some(words().any(|w| matches!(w, "italic" | "oblique")));
            // The family follows the size.
            let after = font_size(value)
                .and_then(|size| value.split_once(size))
                .and_then(|(_, rest)| rest.split_once(char::is_whitespace));
            if let Some(name) = after.and_then(|(_, names)| family(names)) {
                format.font_family = Some(name);
            }
        }
        "color" => match color(value) {
            Some(Color::Rgb(rgb)) => format.color_rgb = Some(rgb),
            Some(Color::Automatic) if lower == "windowtext" => format.color_rgb = None,
            _ => {}
        },
        "vertical-align" | "mso-text-raise" => match lower.as_str() {
            "super" => format.script = Some(Script::Superscript),
            "sub" => format.script = Some(Script::Subscript),
            "baseline" => format.script = Some(Script::Baseline),
            _ => {}
        },
        "text-decoration" | "text-decoration-line" => {
            for (word, name) in [
                ("underline", "underline"),
                ("line-through", "strikethrough"),
                ("overline", "overline"),
            ] {
                if lower.split_ascii_whitespace().any(|part| part == word) {
                    own.lost.push(name);
                }
            }
        }
        "mso-ansi-language" | "mso-fareast-language" if !lower.contains(['"', '\'']) => {
            // The names of Word are those of the web with upper-case regions.
            if name == "mso-ansi-language" && lower.len() <= 35 && lower.is_ascii() {
                format.language = Some(value.to_owned());
            }
        }
        "display" => {
            own.undisplayed = lower == "none";
            inherited.hidden |= own.undisplayed;
        }
        "mso-hide" => inherited.hidden |= lower == "all",
        "white-space" => {
            inherited.preformatted = matches!(lower.as_str(), "pre" | "pre-wrap" | "break-spaces");
            own.wrap = matches!(lower.as_str(), "normal" | "pre-wrap");
        }
        _ => {}
    }
}

fn paragraph(name: &str, value: &str, em: f64, inherited: &mut Inherited, own: &mut Own) {
    let lower = value.to_ascii_lowercase();
    let indent = |text: &str| length(text, Some(em)).map(twips);
    let space = |text: &str| indent(text).and_then(|n| u32::try_from(n).ok());
    match name {
        "text-align" => {
            let (alignment, sided) = match lower.as_str() {
                "left" => (Some(Alignment::Start), true),
                "start" => (Some(Alignment::Start), false),
                "center" | "-webkit-center" => (Some(Alignment::Center), false),
                "right" => (Some(Alignment::End), true),
                "end" => (Some(Alignment::End), false),
                "justify" => (Some(Alignment::Justify), false),
                "general" => (None, false),
                _ => (inherited.alignment, inherited.sided),
            };
            (inherited.alignment, inherited.sided) = (alignment, sided);
            own.general = lower == "general";
        }
        "mso-outline-level" => own.heading = lower.parse().ok().filter(|n| (1..=9).contains(n)),
        "direction" => inherited.bidi = Some(lower == "rtl"),
        "line-height" => {
            let lines = match lower.strip_suffix('%') {
                Some(percent) => percent.trim().parse::<f64>().ok().map(|n| n / 100.),
                None => lower.parse().ok(),
            };
            let exact = length(&lower, Some(em));
            inherited.line = match (lines, exact) {
                _ if lower == "normal" => None,
                (Some(lines), _) if (0.05..=100.).contains(&lines) => {
                    Some(LineSpacing::Auto((lines * 240.).round() as u32))
                }
                (None, Some(twips)) if (1. ..=31_680.).contains(&twips) => {
                    Some(LineSpacing::AtLeast(twips.round() as u32))
                }
                _ => inherited.line,
            };
        }
        // Word adds this after the height when the height is fixed.
        "mso-line-height-rule" if lower == "exactly" => {
            if let Some(LineSpacing::AtLeast(twips)) = inherited.line {
                inherited.line = Some(LineSpacing::Exact(twips));
            }
        }
        "margin" => {
            let [top, right, bottom, left] = sides(value);
            own.flow.before = top.and_then(space).or(own.flow.before);
            own.flow.end = right.and_then(indent).or(own.flow.end);
            own.flow.after = bottom.and_then(space).or(own.flow.after);
            own.flow.start = left.and_then(indent).or(own.flow.start);
        }
        "margin-top" | "mso-margin-top-alt" => own.flow.before = space(value).or(own.flow.before),
        "margin-bottom" | "mso-margin-bottom-alt" => {
            own.flow.after = space(value).or(own.flow.after);
        }
        "margin-left" => own.flow.start = indent(value).or(own.flow.start),
        "margin-right" => own.flow.end = indent(value).or(own.flow.end),
        "text-indent" => own.flow.first_line = indent(value).or(own.flow.first_line),
        "page-break-before" | "break-before" if matches!(lower.as_str(), "always" | "page") => {
            own.flow.page_break_before = Some(true);
        }
        "page-break-after" if lower == "avoid" => own.flow.keep_next = Some(true),
        "page-break-inside" if lower == "avoid" => own.flow.keep_lines = Some(true),
        "mso-pagination" => {
            if lower.split_ascii_whitespace().any(|word| word == "none") {
                own.flow.widow_control = Some(false);
            }
        }
        "list-style-type" | "list-style" => own.list_type = Some(lower),
        "mso-list" => {
            own.marker = lower == "ignore";
            let mut words = lower.split_ascii_whitespace();
            if let (Some(list), Some(level)) = (words.next(), words.next())
                && let Some(level @ 1..=9) =
                    level.strip_prefix("level").and_then(|n| n.parse().ok())
            {
                // The override after the level tells apart lists that share one definition.
                let list = words
                    .next()
                    .map_or(list.to_owned(), |over| format!("{list}.{over}"));
                own.word_list = Some(WordList {
                    list,
                    level: level - 1,
                });
            }
        }
        _ => {}
    }
}

/// Top, right, bottom and left of a value with one to four parts.
fn sides(value: &str) -> [Option<&str>; 4] {
    let parts: Vec<_> = value.split_ascii_whitespace().take(5).collect();
    match parts[..] {
        [all] => [Some(all); 4],
        [y, x] => [Some(y), Some(x), Some(y), Some(x)],
        [top, x, bottom] => [Some(top), Some(x), Some(bottom), Some(x)],
        [top, right, bottom, left] => [Some(top), Some(right), Some(bottom), Some(left)],
        _ => [None; 4],
    }
}

fn cell(name: &str, value: &str, em: f64, own: &mut Own) {
    match name {
        "mso-spacerun" => own.spaces = value.eq_ignore_ascii_case("yes"),
        "mso-ignore" => own.unmerged = value.contains("colspan") || value.contains("rowspan"),
        "mso-number-format" => own.number_format = Some(number_format(value)),
        "background-color" | "background" => {
            // The short form also holds pictures, which are never loaded.
            let found = color(value).or_else(|| value.split_ascii_whitespace().find_map(color));
            match found {
                Some(Color::Rgb(rgb)) => own.fill = Some(rgb),
                Some(Color::Transparent | Color::Automatic) => own.fill = None,
                None => {}
            }
        }
        "vertical-align" => {
            own.vertical = match value.to_ascii_lowercase().as_str() {
                "top" => Some(VerticalAlign::Top),
                "middle" => Some(VerticalAlign::Center),
                "bottom" => Some(VerticalAlign::Bottom),
                _ => own.vertical,
            }
        }
        "width" => own.width = width(value, em).or(own.width),
        "height" => {
            let height = length(value, Some(em)).filter(|_| !value.contains('%'));
            own.height = height
                .filter(|twips| *twips >= 1.)
                .map(|t| t.round() as u32);
        }
        "border" => own.borders = [border(value, em); 4],
        "border-top" => own.borders[0] = border(value, em),
        "border-right" => own.borders[1] = border(value, em),
        "border-bottom" => own.borders[2] = border(value, em),
        "border-left" => own.borders[3] = border(value, em),
        // Word states the real width here, because browsers draw at least one pixel.
        "mso-border-alt" => {
            for side in own.borders.iter_mut().filter(|side| side.is_some()) {
                *side = border(value, em);
            }
        }
        "mso-border-top-alt" => own.borders[0] = border(value, em),
        "mso-border-right-alt" => own.borders[1] = border(value, em),
        "mso-border-bottom-alt" => own.borders[2] = border(value, em),
        "mso-border-left-alt" => own.borders[3] = border(value, em),
        "mso-rotate" => own.rotation = value.trim().parse().ok(),
        "mso-diagonal-down" | "mso-diagonal-up" if border(value, em).is_some() => {
            own.lost.push("cell.diagonal");
        }
        _ => {}
    }
}

pub(super) fn width(value: &str, em: f64) -> Option<PreferredWidth> {
    if let Some(percent) = value.trim().strip_suffix('%') {
        let percent: f64 = percent.trim().parse().ok()?;
        return (0. ..=1000.)
            .contains(&percent)
            .then(|| PreferredWidth::Percent((percent * 50.).round() as u32));
    }
    let twips = length(value, Some(em))?;
    (0. ..=31_680.)
        .contains(&twips)
        .then(|| PreferredWidth::Twips(twips.round() as u32))
}

fn border(value: &str, em: f64) -> Option<CellBorder> {
    let mut line = CellBorder {
        width_eighth_pt: 0,
        style: BorderStyle::Single,
        color: [0; 3],
    };
    let mut styled = false;
    // A color such as rgb(0, 0, 0) holds spaces.
    let value = value.replace(", ", ",").to_ascii_lowercase();
    for part in value.split_ascii_whitespace() {
        let style = match part {
            "none" | "hidden" => return None,
            "solid" | "inset" | "outset" | "ridge" | "groove" => Some(BorderStyle::Single),
            "double" => Some(BorderStyle::Double),
            "dotted" | "hairline" => Some(BorderStyle::Dotted),
            "dashed" | "dot-dash" | "dot-dot-dash" => Some(BorderStyle::Dashed),
            _ => None,
        };
        if let Some(style) = style {
            line.style = style;
            styled = true;
        } else if let Some(twips) = length(part, Some(em)) {
            // Word draws lines from a quarter of a point to six points.
            line.width_eighth_pt = (twips * 0.4).round().clamp(0., 48.) as u16;
            if twips > 0. {
                line.width_eighth_pt = line.width_eighth_pt.max(2);
            }
        } else if let Some(width) = ["thin", "medium", "thick"].iter().position(|w| *w == part) {
            line.width_eighth_pt = [6, 18, 30][width];
        } else if let Some(Color::Rgb(rgb)) = color(part) {
            line.color = rgb;
        }
    }
    (styled && line.width_eighth_pt > 0).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::super::css::declarations;
    use super::*;

    fn read(style: &str) -> (Inherited, Own) {
        let list: Vec<_> = declarations(style).collect();
        let (mut inherited, mut own) = (Inherited::default(), Own::default());
        let items = list.iter().map(|(name, value)| (name.as_str(), *value));
        apply(items, &mut inherited, &mut own);
        (inherited, own)
    }

    #[test]
    fn character_formats_of_word_and_browsers_reach_the_text() {
        let (text, own) = read(
            "font-family:serif,\"Segoe UI\",Arial;margin-left:2em;font-size:10.0pt;font-weight:700;\
             font-style:italic;color:rgb(1, 2, 3);vertical-align:super;text-decoration:underline line-through",
        );
        let format = text.format;
        assert_eq!(format.font_family.as_deref(), Some("Segoe UI"));
        assert_eq!(format.font_size_hundredths_pt, NonZeroU32::new(1000));
        assert_eq!((format.bold, format.italic), (Some(true), Some(true)));
        assert_eq!(format.color_rgb, Some([1, 2, 3]));
        assert_eq!(format.script, Some(Script::Superscript));
        assert_eq!(own.lost, ["underline", "strikethrough"]);
        // The em belongs to the size that follows it.
        assert_eq!(own.flow.start, Some(400));
        let (text, _) = read("font:italic bold 12pt/1.5 'Times New Roman', serif");
        assert_eq!(text.format.font_family.as_deref(), Some("Times New Roman"));
        assert_eq!(text.format.font_size_hundredths_pt, NonZeroU32::new(1200));
        for bad in [
            "font-size:0",
            "font-size:-3pt",
            "font-size:9999pt",
            "color:x",
            "font-family:\"\"",
        ] {
            assert_eq!(read(bad).0, Inherited::default(), "{bad}");
        }
    }

    #[test]
    fn paragraphs_keep_spacing_indents_and_their_word_list() {
        let (text, own) = read(
            "margin-top:0cm;margin-right:0cm;margin-bottom:8.0pt;margin-left:36.0pt;text-indent:-18.0pt;\
             line-height:107%;text-align:justify;mso-list:l0 level2 lfo3;page-break-after:avoid",
        );
        assert_eq!(text.alignment, Some(Alignment::Justify));
        assert_eq!(text.line, Some(LineSpacing::Auto(257)));
        assert_eq!((own.flow.before, own.flow.after), (Some(0), Some(160)));
        assert_eq!(
            (own.flow.start, own.flow.first_line),
            (Some(720), Some(-360))
        );
        assert_eq!(own.flow.keep_next, Some(true));
        let list = own.word_list.unwrap();
        assert_eq!((list.list.as_str(), list.level), ("l0.lfo3", 1));
        assert!(read("mso-list:Ignore").1.marker);
        assert!(read("mso-list:l0 level0 lfo1").1.word_list.is_none());
        let exact = read("line-height:14.0pt;mso-line-height-rule:exactly").0;
        assert_eq!(exact.line, Some(LineSpacing::Exact(280)));
        assert_eq!(read("margin:1pt 2pt").1.flow.end, Some(40));
        assert_eq!(read("margin-top:-5pt").1.flow.before, None);
    }

    #[test]
    fn cells_keep_fill_borders_width_and_number_format() {
        let (_, own) = read(
            "mso-number-format:\"0\\.00%\";background:#FFFF00;mso-pattern:black none;border:.5pt solid windowtext;\
             border-left:none;border-top:2.25pt double rgb(255, 0, 0);width:48pt;height:15.0pt;vertical-align:middle",
        );
        assert_eq!(own.number_format.as_deref(), Some("0.00%"));
        assert_eq!(own.fill, Some([255, 255, 0]));
        assert_eq!(own.borders[3], None);
        let line = |width_eighth_pt, style, color| CellBorder {
            width_eighth_pt,
            style,
            color,
        };
        assert_eq!(
            own.borders[0],
            Some(line(18, BorderStyle::Double, [255, 0, 0]))
        );
        assert_eq!(own.borders[2], Some(line(4, BorderStyle::Single, [0; 3])));
        assert_eq!(own.width, Some(PreferredWidth::Twips(960)));
        assert_eq!(
            (own.height, own.vertical),
            (Some(300), Some(VerticalAlign::Center))
        );
        assert_eq!(
            read("width:50%").1.width,
            Some(PreferredWidth::Percent(2500))
        );
    }
}
