use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use crate::{Format, Model, ModelError, ParagraphFlow, ParagraphFormat};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharacterSpacingControl {
    DoNotCompress,
    CompressPunctuation,
    CompressPunctuationAndJapaneseKana,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WordSettings {
    pub notes: crate::NoteSettings,
    pub note_rules: crate::NoteRules,
    /// Key of the default paragraph style.
    pub normal_style: Option<String>,
    pub theme_language: Option<String>,
    pub theme_asian_language: Option<String>,
    pub theme_complex_language: Option<String>,
    pub compatibility_mode: Option<u32>,
    pub compatibility: BTreeMap<String, bool>,
    pub default_tab_stop: Option<u32>,
    pub auto_hyphenation: Option<bool>,
    pub hyphenation_zone: Option<u32>,
    pub character_spacing_control: Option<CharacterSpacingControl>,
    /// East Asian language of the text defaults, or else that of the theme.
    pub default_asian_language: Option<String>,
    /// East Asian font of the document defaults alone, before any style.
    pub default_asian_font: Option<String>,
    pub default_format: Format,
    pub default_flow: ParagraphFlow,
    pub default_paragraph: ParagraphFormat,
    /// Inner cell margins and indent that a table without a style gets from the default table style.
    pub table_margins: [Option<u32>; 4],
    pub table_indent: Option<i32>,
    /// A page border that counts from the text leaves the header or the footer outside.
    pub borders_leave_out: [bool; 2],
    /// Where equations without text beside them stand that do not say it themselves.
    pub equation_alignment: Option<crate::EquationAlignment>,
    /// Room in twips at the left and right of such equations.
    pub equation_margins: [u32; 2],
    /// How much further the other lines of an equation begin that needs several. Word takes an inch.
    pub equation_indent: Option<u32>,
}

impl WordSettings {
    pub fn mode(&self) -> u32 {
        self.compatibility_mode.unwrap_or(12)
    }

    pub fn enabled(&self, name: &str) -> bool {
        self.compatibility.get(name) == Some(&true)
    }
}

impl Model {
    pub fn document_language(&self) -> Option<&str> {
        self.document_language
            .as_deref()
            .or_else(|| self.word_settings().default_format.language.as_deref())
    }

    /// The text defaults that every style of the document inherits, apart from the document language.
    pub fn default_format(&self) -> &Format {
        self.document_format
            .as_deref()
            .unwrap_or(&self.word_settings().default_format)
    }

    /// Whether column widths count digits of the default font, seven logical pixels for each.
    pub fn character_widths(&self) -> bool {
        self.character_widths
    }

    pub fn set_character_widths(&mut self, value: bool) {
        self.character_widths = value;
    }

    /// Whether the plain font of a workbook is bold. The text defaults leave that out, because the
    /// grid holds the weight of every cell. Headers and footers have no other source for it.
    pub fn plain_bold(&self) -> bool {
        self.plain_bold
    }

    pub fn set_plain_bold(&mut self, value: bool) {
        self.plain_bold = value;
    }

    /// Whether a workbook states its plain font exactly as a new one of Excel does, with the font and the
    /// text color of the theme. Excel then labels rows and columns in a font of its own.
    pub fn plain_of_office(&self) -> bool {
        self.plain_of_office
    }

    pub fn set_plain_of_office(&mut self, value: bool) {
        self.plain_of_office = value;
    }

    /// Set the text defaults of a source without Word settings. Its language is the document language.
    pub fn set_document_format(&mut self, format: Option<Format>) -> Result<(), ModelError> {
        if format.as_ref().is_some_and(|f| {
            f.language.is_some()
                || f.font_family
                    .as_ref()
                    .is_some_and(|name| name.trim().is_empty())
        }) {
            return Err(ModelError::InvalidLocation);
        }
        self.document_format = format.map(Arc::new);
        Ok(())
    }

    pub(crate) fn default_text_format(&self) -> Format {
        let mut format = self.default_format().clone();
        if let Some(tag) = &self.document_language {
            format.language = Some(tag.to_string());
        }
        format
    }

    pub fn set_document_language(&mut self, language: Option<String>) -> Result<(), ModelError> {
        if language.as_deref().is_some_and(|tag| tag.trim().is_empty()) {
            return Err(ModelError::InvalidLocation);
        }
        self.document_language = language.map(Arc::from);
        Ok(())
    }

    pub fn has_word_settings(&self) -> bool {
        self.word_settings.is_some()
    }

    pub fn word_settings(&self) -> &WordSettings {
        static DEFAULT: LazyLock<WordSettings> = LazyLock::new(WordSettings::default);
        self.word_settings.as_deref().unwrap_or(&DEFAULT)
    }

    pub fn set_word_settings(&mut self, settings: WordSettings) -> Result<(), ModelError> {
        settings.default_flow.validate()?;
        if settings
            .compatibility
            .keys()
            .any(|name| name.trim().is_empty())
        {
            return Err(ModelError::InvalidLocation);
        }
        self.word_settings = Some(Arc::new(settings));
        Ok(())
    }
}
