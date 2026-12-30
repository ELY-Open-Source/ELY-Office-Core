mod compose;
mod resolve;

use crate::itemize::Analysis;
use crate::{Axis, FontId, FontStyle, Fonts};
use std::ops::Range;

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
    Super,
    Sub,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub families: Vec<String>,
    pub style: FontStyle,
    pub size_emu: i64,
    pub baseline: Baseline,
    pub language: String,
    pub script: Option<[u8; 4]>,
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
            language: "und".into(),
            script: None,
            axes: Vec::new(),
            features: Vec::new(),
        }
    }
}

impl TextStyle {
    fn validate(&self) -> Result<(), LayoutError> {
        if !(1..=i64::from(i32::MAX)).contains(&self.size_emu) {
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

#[derive(Clone, Debug, PartialEq)]
pub struct Paragraph {
    pub limit: i64,
    pub line_height: i64,
    pub rtl: Option<bool>,
    pub vertical: bool,
    pub tabs: Vec<i64>,
    pub tab_interval: i64,
    pub hyphens: Vec<usize>,
    pub compress: bool,
    pub ruby: Vec<Ruby>,
}

impl Paragraph {
    pub fn new(limit: i64, line_height: i64) -> Self {
        Self {
            limit,
            line_height,
            rtl: None,
            vertical: false,
            tabs: Vec::new(),
            tab_interval: 457_200,
            hyphens: Vec::new(),
            compress: true,
            ruby: Vec::new(),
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
    pub font: FontId,
    /// Effective vertical em after applying the selected face's script metrics.
    pub size_emu: i64,
    /// Effective horizontal em in glyph coordinates, before sideways rotation.
    pub x_size_emu: i64,
    pub axes: std::sync::Arc<[Axis]>,
    pub glyphs: Vec<Glyph>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RubyBox {
    pub base: Range<usize>,
    pub offset: i64,
    pub thickness: i64,
    pub clusters: Vec<Cluster>,
    pub issues: Vec<FontIssue>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LineBox {
    pub bytes: Range<usize>,
    pub graphemes: Range<usize>,
    pub offset: i64,
    pub advance: i64,
    pub thickness: i64,
    pub clusters: Vec<Cluster>,
    pub ruby: Vec<RubyBox>,
    pub hyphenated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextLayout {
    pub vertical: bool,
    pub lines: Vec<LineBox>,
    pub issues: Vec<FontIssue>,
}

fn special(c: char) -> bool {
    matches!(c,'\t'..='\r'|'\u{1c}'..='\u{1e}'|'\u{85}'|'\u{ad}'|'\u{200b}'|'\u{2028}'|'\u{2029}'|'\u{2060}'|'\u{feff}')
}

impl Fonts {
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
        if paragraph.line_height <= 0 || paragraph.limit < 0 {
            return Err(LayoutError::InvalidMetric);
        }
        style.validate()?;
        let analysis = Analysis::new(text, paragraph.rtl, paragraph.vertical);
        let runs = resolve::resolve(self, text, &analysis, style, ranges, paragraph)?;
        compose::compose(self, text, &analysis, &runs, paragraph)
    }
}
