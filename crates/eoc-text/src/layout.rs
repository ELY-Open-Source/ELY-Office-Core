mod adjust;
mod caps;
mod compose;
mod leaders;
mod resolve;
mod storage;
pub use storage::Glyphs;

use crate::itemize::Analysis;
use crate::{Axis, FontId, FontStyle, Fonts, Synthesis};
use std::num::NonZeroU16;
use std::ops::Range;

use eoc_model::Shared;
use eoc_model::memory::MemoryError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    InvalidRange,
    InvalidMetric,
    InvalidStyle,
    InvalidFont,
    MissingFont,
    FontChanged,
    Io(std::io::ErrorKind),
    ResourceLimit,
    Memory(MemoryError),
}

impl From<MemoryError> for LayoutError {
    fn from(error: MemoryError) -> Self {
        Self::Memory(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Feature {
    pub tag: [u8; 4],
    pub value: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Baseline {
    #[default]
    Normal,
    /// Placed by `TextStyle::scripts`, or by the metrics of the font without it.
    Super,
    Sub,
    Shifted(Shift),
}

/// Size and rise of raised or lowered text, in 1/100000 of the type size around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shift {
    pub size: u32,
    pub rise: i32,
}

/// How letters appear. The text and its positions stay as they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Caps {
    #[default]
    Plain,
    All,
    /// Small letters become capitals of 4/5 of the size, as in Word and PowerPoint.
    Small,
}

/// Signs of emphasis at the letters, which need room beside their line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Marks {
    /// Below the letters in every language.
    pub under: bool,
    /// On the side that the language of the text has for them.
    pub beside: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub families: Vec<String>,
    pub style: FontStyle,
    pub size_emu: i64,
    pub baseline: Baseline,
    /// What superscript and subscript mean to the application, in this order.
    pub scripts: Option<[Shift; 2]>,
    pub caps: Caps,
    /// Additional advance after a character. This does not stretch its outline.
    pub spacing_emu: i64,
    /// Geometric horizontal scaling after selecting the font and its width axis.
    pub width_percent: u16,
    /// Positive values raise horizontal text above the baseline.
    pub rise_emu: i64,
    /// Absolute character pitch for sections that snap characters to the grid.
    pub grid_emu: Option<i64>,
    pub language: String,
    pub script: Option<[u8; 4]>,
    /// Text of a shape or a chart. Excel replaces missing fonts there as PowerPoint does.
    pub drawing: bool,
    pub marks: Marks,
    /// The direction that Word orders this run in. None leaves the order to UAX #9 alone.
    pub rtl: Option<bool>,
    /// Pair kerning is on as Word understands it, whatever the font features say.
    pub pair_kerning: bool,
    /// Word shapes the text by the OpenType tables of the font alone. An old kern table then does not count.
    pub opentype: bool,
    pub axes: Vec<Axis>,
    pub features: Vec<Feature>,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            families: Vec::new(),
            style: FontStyle::default(),
            size_emu: 152_400,
            baseline: Baseline::Normal,
            scripts: None,
            caps: Caps::Plain,
            spacing_emu: 0,
            width_percent: 100,
            rise_emu: 0,
            grid_emu: None,
            language: "und".into(),
            script: None,
            drawing: false,
            marks: Marks::default(),
            rtl: None,
            pair_kerning: false,
            opentype: false,
            axes: Vec::new(),
            features: Vec::new(),
        }
    }
}

impl TextStyle {
    fn validate(&self) -> Result<(), LayoutError> {
        if !(1..=i64::from(i32::MAX)).contains(&self.size_emu)
            || !(1..=600).contains(&self.width_percent)
            || self.grid_emu.is_some_and(|value| value <= 0)
        {
            return Err(LayoutError::InvalidMetric);
        }
        if !(1..=1000).contains(&self.style.weight)
            || !(1..=1000).contains(&self.style.width)
            || self
                .families
                .iter()
                .any(|s| s.trim().is_empty() || s.contains(char::is_control))
            || self
                .language
                .split('-')
                .any(|s| s.is_empty() || !s.bytes().all(|c| c.is_ascii_alphanumeric()))
            || self
                .script
                .is_some_and(|tag| !tag.iter().all(u8::is_ascii_alphabetic))
            || self.axes.iter().any(|axis| !axis.value.is_finite())
        {
            return Err(LayoutError::InvalidStyle);
        }
        let mut tags = std::collections::HashSet::new();
        let valid = |tag: [u8; 4]| tag.iter().all(|c| (32..=126).contains(c));
        if self
            .features
            .iter()
            .any(|f| !valid(f.tag) || !tags.insert(f.tag))
        {
            return Err(LayoutError::InvalidStyle);
        }
        tags.clear();
        if self
            .axes
            .iter()
            .any(|a| !valid(a.tag) || !tags.insert(a.tag))
        {
            return Err(LayoutError::InvalidStyle);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StyledRange {
    pub bytes: Range<usize>,
    pub style: TextStyle,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Ruby {
    pub bytes: Range<usize>,
    pub text: String,
    pub style: TextStyle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabAlignment {
    #[default]
    Start,
    Center,
    End,
    Decimal(char),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabLeader {
    #[default]
    None,
    Dots,
    Dashes,
    Line,
    Heavy,
    MiddleDot,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TabStop {
    /// Offset in EMU from the leading edge of the column.
    pub position: i64,
    pub alignment: TabAlignment,
    pub leader: TabLeader,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Justification {
    #[default]
    None,
    Justify,
    Distribute,
}

/// What gives way when a line is too long by little.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Squeeze {
    /// Marks with an empty half and kana, as far as the line needs it.
    #[default]
    Marks,
    /// Nothing, as in Word from mode 15 on in lines that are not justified.
    Never,
    /// As in Word before mode 15: marks, spaces and gaps, if that is less than the line would leave empty.
    Half,
    /// As in Word from mode 15 on: weighed against how far the line would be spread without it.
    Balanced,
}

/// Metrics in EMU for one object replacement character (U+FFFC).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InlineBox {
    /// UTF-8 start in the text passed to Fonts::layout.
    pub byte: usize,
    pub advance: i64,
    /// The end of the advance that is left out where a line ends behind the object.
    pub gap: i64,
    pub ascent: i64,
    pub descent: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Paragraph {
    pub limit: i64,
    pub line_height: i64,
    pub rtl: Option<bool>,
    pub vertical: bool,
    /// Use upright vertical glyphs even for scripts normally set sideways.
    pub upright: bool,
    /// Follow PowerPoint where it differs from Word. Glyph advances are rounded to eighths of a
    /// point before kerning and spacing, stacked characters take a step of their font's height, a
    /// mark stays in the fallback font of the text before it, and without `kinsoku` marks may leave
    /// ideographs but never a word.
    pub slide: bool,
    /// Lay text out for a page that Excel prints at this percentage: type size and letters take
    /// whole units of a printer with 600 dpi. All results stay those of a page at full size.
    pub print_percent: Option<NonZeroU16>,
    /// Take ascent and descent of a font as Word does, not as the font states them.
    pub word_metrics: bool,
    /// Plain starting tabs relative to the line origin.
    pub tabs: Vec<i64>,
    pub tab_stops: Vec<TabStop>,
    /// Offset of the current line origin from the leading edge of the column.
    pub tab_origin: i64,
    pub tab_interval: i64,
    pub hyphens: Vec<usize>,
    /// Minimum unused line space before consulting automatic hyphenation points.
    pub hyphenation_zone: Option<i64>,
    /// Suppress both automatic and soft hyphens on the first line of this layout.
    pub no_hyphen_on_first_line: bool,
    pub compress: bool,
    pub compress_kana: bool,
    /// Close up two East Asian marks in a row where both have pair kerning, as Word does.
    pub close_pairs: bool,
    /// So many bytes at the start are a list label. In Word it makes its line higher, but never deeper.
    pub label_bytes: usize,
    pub top_line_punct: bool,
    pub printer: Option<std::sync::Arc<crate::PrinterMetrics>>,
    pub justify: Justification,
    pub squeeze: Squeeze,
    /// East Asian letters take their share when Word fills a justified line.
    pub letters_fill: bool,
    /// A line may end between East Asian letters. Otherwise they are broken like a word that is too long.
    pub letters_break: bool,
    /// Justify lines that end in a manual break, except the last line.
    pub justify_hard_breaks: bool,
    pub kinsoku: bool,
    pub hanging: bool,
    pub auto_space_latin: bool,
    pub auto_space_digits: bool,
    /// Permit emergency breaks inside an otherwise unbreakable long word.
    pub word_wrap: bool,
    pub ruby: Vec<Ruby>,
    /// Strictly ordered by byte. Unregistered U+FFFC characters are ordinary text.
    pub inline_boxes: Vec<InlineBox>,
}

impl Paragraph {
    pub fn new(limit: i64, line_height: i64) -> Self {
        Self {
            limit,
            line_height,
            rtl: None,
            vertical: false,
            upright: false,
            slide: false,
            print_percent: None,
            word_metrics: false,
            tabs: Vec::new(),
            tab_stops: Vec::new(),
            tab_origin: 0,
            tab_interval: 457_200,
            hyphens: Vec::new(),
            hyphenation_zone: None,
            no_hyphen_on_first_line: false,
            compress: true,
            compress_kana: false,
            close_pairs: false,
            label_bytes: 0,
            top_line_punct: false,
            printer: None,
            justify: Justification::None,
            squeeze: Squeeze::Marks,
            letters_fill: true,
            letters_break: true,
            justify_hard_breaks: false,
            kinsoku: true,
            hanging: false,
            auto_space_latin: false,
            auto_space_digits: false,
            word_wrap: true,
            ruby: Vec::new(),
            inline_boxes: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Glyph {
    pub id: u16,
    pub x_advance: i64,
    pub y_advance: i64,
    pub x_offset: i64,
    pub y_offset: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontIssueKind {
    MissingFont,
    MissingGlyph,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontIssue {
    pub bytes: Range<usize>,
    pub kind: FontIssueKind,
    pub requested: Option<String>,
    pub used: FontId,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    pub bytes: Range<usize>,
    pub graphemes: Range<usize>,
    pub start: i64,
    pub advance: i64,
    pub rtl: bool,
    pub sideways: bool,
    /// An inline object records the surrounding style's primary face and has no glyphs.
    pub font: FontId,
    pub printer_fallback: bool,
    /// Height of its baseline above that of the line, by superscript, subscript or a stated rise.
    pub rise_emu: i64,
    /// Type size before superscript, subscript or small capitals made it smaller.
    pub plain_size_emu: i64,
    /// Drawn as a small capital.
    pub small: bool,
    /// Effective vertical em after script adjustments, or an inline object's height.
    pub size_emu: i64,
    /// Effective horizontal em before sideways rotation, or an inline object's advance.
    pub x_size_emu: i64,
    pub axes: std::sync::Arc<[Axis]>,
    /// The style that the face lacks and that is drawn instead.
    pub synthesis: Synthesis,
    pub glyphs: Glyphs,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RubyBox {
    pub base: Range<usize>,
    pub offset: i64,
    pub thickness: i64,
    pub clusters: Vec<Cluster>,
    pub issues: Vec<FontIssue>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineMetrics {
    /// Distance above the baseline, including any positive run shift.
    pub ascent: i64,
    /// Distance below the baseline, expressed as a nonnegative length.
    pub descent: i64,
    pub line_gap: i64,
}

impl LineMetrics {
    pub fn include(&mut self, other: Self) {
        self.ascent = self.ascent.max(other.ascent);
        self.descent = self.descent.max(other.descent);
        self.line_gap = self.line_gap.max(other.line_gap);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Soft,
    Hard,
    Paragraph,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LineBox {
    pub bytes: Range<usize>,
    pub graphemes: Range<usize>,
    pub offset: i64,
    pub advance: i64,
    /// Allowed terminal punctuation overhang, excluding trailing spaces.
    pub hanging: i64,
    pub metrics: LineMetrics,
    /// The text alone, without inline objects and as if nothing were raised. Zero where there is no text.
    pub text_metrics: LineMetrics,
    /// Baseline position relative to the top of this line after spacing.
    pub ascent: i64,
    pub thickness: i64,
    pub clusters: Shared<Cluster>,
    pub ruby: Vec<RubyBox>,
    pub hyphenated: bool,
    /// The signs of emphasis in this line, whose room is not part of its metrics yet.
    pub marks: Marks,
}

impl LineBox {
    pub fn ending(&self, text: &str) -> LineEnding {
        if text
            .get(self.bytes.clone())
            .is_some_and(|s| s.ends_with(crate::is_hard_break))
        {
            LineEnding::Hard
        } else if self.bytes.end == text.len() {
            LineEnding::Paragraph
        } else {
            LineEnding::Soft
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextLayout {
    pub vertical: bool,
    pub lines: Vec<LineBox>,
    pub issues: Vec<FontIssue>,
}

fn special(c: char) -> bool {
    matches!(c,'\t'..='\r'|'\u{1c}'..='\u{1f}'|'\u{85}'|'\u{ad}'|'\u{200b}'|'\u{2028}'|'\u{2029}'|'\u{2060}'|'\u{feff}')
}

impl Fonts {
    pub fn style_metrics(&mut self, style: &TextStyle) -> Result<LineMetrics, LayoutError> {
        Ok(self.style_metrics_for_printer(style, None, false)?.0)
    }

    /// `word` is the setting of the same name in `Paragraph`.
    pub fn style_metrics_for_printer(
        &mut self,
        style: &TextStyle,
        printer: Option<&crate::PrinterMetrics>,
        word: bool,
    ) -> Result<(LineMetrics, Option<FontId>), LayoutError> {
        style.validate()?;
        let candidates = self.ranked(&style.families, style.style, style.drawing);
        let &(font, _) = candidates.first().ok_or(LayoutError::MissingFont)?;
        let axes = self.info(font)?.resolve_axes(style.style, &style.axes)?;
        let plain;
        let style = if word && style.baseline != Baseline::Normal {
            plain = TextStyle {
                baseline: Baseline::Normal,
                ..style.clone()
            };
            &plain
        } else {
            style
        };
        let mut metrics = self.run_metrics(font, style, false, &axes)?;
        if word {
            let size = metrics.y_size;
            self.info(font)?.word_metrics(&mut metrics.line, size)?;
        }
        let Some(printer) = printer else {
            return Ok((metrics.line, None));
        };
        let Some(face) = printer.face(font, metrics.y_size, metrics.x_size, &axes) else {
            return Ok((metrics.line, Some(font)));
        };
        Ok((face.adjust_line(metrics.line)?, None))
    }

    /// The line through text of this style: its top edge above the baseline and its thickness, as the font states them.
    pub fn strike_line(&mut self, style: &TextStyle) -> Result<[i64; 2], LayoutError> {
        style.validate()?;
        let candidates = self.ranked(&style.families, style.style, style.drawing);
        let &(font, _) = candidates.first().ok_or(LayoutError::MissingFont)?;
        let axes = self.info(font)?.resolve_axes(style.style, &style.axes)?;
        let metrics = self.run_metrics(font, style, false, &axes)?;
        let bytes = self.bytes(font)?;
        let mut face =
            ttf_parser::Face::parse(bytes, font.index).map_err(|_| LayoutError::InvalidFont)?;
        for axis in &axes {
            face.set_variation(ttf_parser::Tag::from_bytes(&axis.tag), axis.value)
                .ok_or(LayoutError::InvalidStyle)?;
        }
        let units = i32::from(face.units_per_em());
        let (top, thickness) = face
            .strikeout_metrics()
            .filter(|line| line.thickness > 0)
            .map_or((units * 13 / 50, units / 20), |line| {
                (i32::from(line.position), i32::from(line.thickness))
            });
        let scale = |value| crate::shape::scale_metric(value, metrics.y_size, units);
        Ok([scale(top)? + metrics.rise, scale(thickness)?.max(1)])
    }

    pub fn layout(
        &mut self,
        text: &str,
        style: &TextStyle,
        ranges: &[StyledRange],
        paragraph: &Paragraph,
    ) -> Result<TextLayout, LayoutError> {
        if text.len() > u32::MAX as usize {
            return Err(LayoutError::ResourceLimit);
        }
        if paragraph.line_height <= 0
            || paragraph.limit < 0
            || paragraph.hyphenation_zone.is_some_and(|zone| zone < 0)
        {
            return Err(LayoutError::InvalidMetric);
        }
        style.validate()?;
        let mut stated = Vec::new();
        if style.rtl.is_some() || ranges.iter().any(|range| range.style.rtl.is_some()) {
            let plain = style.rtl == Some(true);
            let mut at = 0;
            for range in ranges {
                stated.push((at..range.bytes.start, plain));
                stated.push((range.bytes.clone(), range.style.rtl == Some(true)));
                at = range.bytes.end;
            }
            stated.push((at..text.len(), plain));
        }
        let mut analysis = Analysis::new(text, paragraph.rtl, paragraph.vertical, &stated);
        let runs = resolve::resolve(self, text, &mut analysis, style, ranges, paragraph)?;
        let original = compose::compose(self, text, &analysis, &runs, paragraph, style, &[])?;
        if paragraph.hyphens.is_empty()
            || !original
                .lines
                .iter()
                .any(|line| line.ending(text) == LineEnding::Soft || line.advance > paragraph.limit)
        {
            return Ok(original);
        }
        // Retry only runs with a discretionary point inside a shaped ligature.
        let mut hidden = Vec::new();
        let points = &paragraph.hyphens;
        for cluster in original.lines.iter().flat_map(|line| &line.clusters) {
            if cluster.graphemes.len() > 1 {
                let start = points.partition_point(|&at| at <= cluster.bytes.start);
                hidden.extend(
                    points[start..]
                        .iter()
                        .copied()
                        .take_while(|&at| at < cluster.bytes.end),
                );
            }
        }
        if hidden.is_empty() {
            return Ok(original);
        }
        hidden.sort_unstable();
        let retry = compose::compose(self, text, &analysis, &runs, paragraph, style, &hidden)?;
        if retry
            .lines
            .iter()
            .any(|line| line.hyphenated && hidden.binary_search(&line.bytes.end).is_ok())
        {
            Ok(retry)
        } else {
            Ok(original)
        }
    }
}
