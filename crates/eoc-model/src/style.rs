mod named;
pub use named::{NamedStyle, StyleKind, Theme, ThemeColor, ThemeFont};

use std::num::NonZeroU32;

use crate::{Model, ModelError, NEXT_ID, Object, StyleId, allocate};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub parent: Option<StyleId>,
    pub format: Format,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Script {
    Baseline,
    Subscript,
    Superscript,
}

/// The line under text, with the kinds of DrawingML, WordprocessingML and SpreadsheetML.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Underline {
    #[default]
    None,
    Single,
    Double,
    /// Single. Whether blanks are left out depends on the application.
    Words,
    Heavy,
    Dotted,
    DottedHeavy,
    Dash,
    DashHeavy,
    DashLong,
    DashLongHeavy,
    DotDash,
    DotDashHeavy,
    DotDotDash,
    DotDotDashHeavy,
    Wavy,
    WavyHeavy,
    WavyDouble,
    /// Below the letters. In a worksheet it runs under the whole cell when that holds text.
    Accounting,
    DoubleAccounting,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Strike {
    #[default]
    None,
    Single,
    Double,
}

/// Kinds of ligatures, as OpenType tells them apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ligatures {
    pub standard: bool,
    pub contextual: bool,
    pub historical: bool,
    pub discretional: bool,
}

/// Signs at the letters of East Asian text. Where they stand depends on the language of the document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Emphasis {
    #[default]
    None,
    Dot,
    Comma,
    Circle,
    /// A dot below the letters in every language.
    UnderDot,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Format {
    pub spacing: Option<i32>,
    pub width_percent: Option<u16>,
    pub position: Option<i32>,
    pub kern: Option<u32>,
    pub snap_to_grid: Option<bool>,
    pub bold: Option<bool>,
    pub italic: Option<bool>,
    pub hidden: Option<bool>,
    pub language: Option<String>,
    pub font_family: Option<String>,
    pub font_size_hundredths_pt: Option<NonZeroU32>,
    pub color_rgb: Option<[u8; 3]>,
    pub script: Option<Script>,
    pub highlight_rgb: Option<[u8; 3]>,
    pub underline: Option<Underline>,
    /// The color of the underline where it is not that of the text.
    pub underline_rgb: Option<[u8; 3]>,
    pub strike: Option<Strike>,
    /// Show small letters as capitals. The text keeps its letters.
    pub caps: Option<bool>,
    /// Show small letters as smaller capitals, unless `caps` is set.
    pub small_caps: Option<bool>,
    pub emphasis: Option<Emphasis>,
    /// The ligatures that Word forms in the text. Without a statement it forms none.
    pub ligatures: Option<Ligatures>,
    /// The direction Word orders a run in. Without it a run goes from left to right, whatever its letters are.
    pub rtl: Option<bool>,
    /// Rise of raised or lowered text in 1/100000 of the type size, as DrawingML states it.
    /// `script` names the positions of Word and Excel instead.
    pub baseline: Option<i32>,
    /// The language of characters that `language` does not cover, such as altLang of DrawingML.
    pub alt_language: Option<String>,
}

impl Model {
    pub fn insert_style(&mut self, style: Style) -> Result<StyleId, ModelError> {
        if let Some(parent) = style.parent {
            self.style(parent)?;
        }
        let id = StyleId(allocate(&NEXT_ID)?);
        self.styles.insert(id, style);
        Ok(id)
    }

    pub fn update_style(&mut self, id: StyleId, style: Style) -> Result<(), ModelError> {
        if self.style(id)? == &style {
            return Ok(());
        }
        if let Some(meta) = self.named_style(id)?
            && let Some(parent) = style.parent
            && self
                .named_style(parent)?
                .is_none_or(|value| value.kind != meta.kind)
        {
            return Err(ModelError::InvalidLocation);
        }
        let mut ancestor = style.parent;
        while let Some(parent) = ancestor {
            if parent == id {
                return Err(ModelError::StyleCycle(id));
            }
            ancestor = self.style(parent)?.parent;
        }
        self.styles.insert(id, style);
        Ok(())
    }

    pub fn remove_style(&mut self, id: StyleId) -> Result<(), ModelError> {
        let referenced = self.objects.values().any(|entry| {
            entry.style == Some(id)
                || entry
                    .properties
                    .as_ref()
                    .is_some_and(|p| p.characters.iter().any(|s| s.style == id))
                || matches!(entry.object.as_ref(), Object::Table(table)
                if table.cells().any(|(_, cell)| cell.style == Some(id)))
        });
        if referenced || self.styles.values().any(|style| style.parent == Some(id)) {
            return Err(ModelError::StyleInUse(id));
        }
        if let Some(name) = self.names.remove(&id) {
            self.style_keys.remove(&name.key);
        }
        self.styles
            .remove(&id)
            .map(|_| ())
            .ok_or(ModelError::MissingStyle(id))
    }

    pub fn has_styles(&self) -> bool {
        !self.styles.is_empty()
    }

    pub fn style(&self, id: StyleId) -> Result<&Style, ModelError> {
        self.styles.get(&id).ok_or(ModelError::MissingStyle(id))
    }

    pub fn resolve_style(&self, id: StyleId) -> Result<Format, ModelError> {
        let inherited = self.style_level(id)?;
        if self.has_word_settings()
            || self.document_language.is_some()
            || self.document_format.is_some()
        {
            let mut format = self.default_text_format();
            format.overlay(&inherited);
            Ok(format)
        } else {
            Ok(inherited)
        }
    }

    pub(super) fn style_level(&self, id: StyleId) -> Result<Format, ModelError> {
        let mut resolved = Format::default();
        let mut current = Some(id);
        while let Some(next) = current {
            let style = self.style(next)?;
            let format = &style.format;
            if let Some(meta) = self.names.get(&next)
                && let Some(theme) = self.theme()
            {
                if resolved.font_family.is_none()
                    && let Some(slot) = meta.theme_font
                {
                    resolved.font_family = Some(theme.font(slot).to_owned());
                }
                if resolved.color_rgb.is_none()
                    && let Some(slot) = meta.theme_color
                {
                    resolved.color_rgb = theme.colors.get(&slot).copied();
                }
            }
            resolved.spacing = resolved.spacing.or(format.spacing);
            resolved.width_percent = resolved.width_percent.or(format.width_percent);
            resolved.position = resolved.position.or(format.position);
            resolved.kern = resolved.kern.or(format.kern);
            resolved.snap_to_grid = resolved.snap_to_grid.or(format.snap_to_grid);
            resolved.bold = resolved.bold.or(format.bold);
            resolved.italic = resolved.italic.or(format.italic);
            resolved.hidden = resolved.hidden.or(format.hidden);
            if resolved.language.is_none() {
                resolved.language.clone_from(&format.language);
            }
            if resolved.font_family.is_none() {
                resolved.font_family.clone_from(&format.font_family);
            }
            resolved.font_size_hundredths_pt = resolved
                .font_size_hundredths_pt
                .or(format.font_size_hundredths_pt);
            resolved.color_rgb = resolved.color_rgb.or(format.color_rgb);
            resolved.script = resolved.script.or(format.script);
            resolved.highlight_rgb = resolved.highlight_rgb.or(format.highlight_rgb);
            resolved.underline = resolved.underline.or(format.underline);
            resolved.underline_rgb = resolved.underline_rgb.or(format.underline_rgb);
            resolved.strike = resolved.strike.or(format.strike);
            resolved.caps = resolved.caps.or(format.caps);
            resolved.small_caps = resolved.small_caps.or(format.small_caps);
            resolved.emphasis = resolved.emphasis.or(format.emphasis);
            resolved.ligatures = resolved.ligatures.or(format.ligatures);
            resolved.rtl = resolved.rtl.or(format.rtl);
            resolved.baseline = resolved.baseline.or(format.baseline);
            if resolved.alt_language.is_none() {
                resolved.alt_language.clone_from(&format.alt_language);
            }
            current = style.parent;
        }
        Ok(resolved)
    }
}
