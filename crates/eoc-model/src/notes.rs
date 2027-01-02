use crate::{
    Alignment, Format, LineSpacing, Model, ModelError, NumberFormat, ParagraphFlow, StyleId,
    StyleKind, TextFormat,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NoteRestart {
    #[default]
    Continuous,
    EachSection,
    EachPage,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FootnotePosition {
    #[default]
    PageBottom,
    BeneathText,
    SectionEnd,
    DocumentEnd,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EndnotePosition {
    SectionEnd,
    #[default]
    DocumentEnd,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoteNumbering {
    pub format: Option<NumberFormat>,
    pub start: Option<u32>,
    pub restart: Option<NoteRestart>,
}

impl NoteNumbering {
    fn inherit(self, base: Self) -> Self {
        Self {
            format: self.format.or(base.format),
            start: self.start.or(base.start),
            restart: self.restart.or(base.restart),
        }
    }
}

/// Absent properties inherit independently from the document's note settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NoteSettings {
    pub footnotes: NoteNumbering,
    pub endnotes: NoteNumbering,
    pub footnote_position: Option<FootnotePosition>,
    pub endnote_position: Option<EndnotePosition>,
    /// A missing or zero column count follows the body columns.
    pub footnote_columns: Option<u16>,
    pub suppress_endnotes: bool,
}

impl NoteSettings {
    pub fn inherit(self, document: Self) -> Self {
        Self {
            footnotes: self.footnotes.inherit(document.footnotes),
            endnotes: self.endnotes.inherit(document.endnotes),
            footnote_position: self.footnote_position.or(document.footnote_position),
            endnote_position: self.endnote_position.or(document.endnote_position),
            footnote_columns: self.footnote_columns.or(document.footnote_columns),
            suppress_endnotes: self.suppress_endnotes || document.suppress_endnotes,
        }
    }

    /// What Word takes from the section and what from the document, measured in modes 11 to 15.
    /// Numbers and the place of footnotes count in the section alone, the place of endnotes in the document alone.
    pub fn in_word(self, document: Self) -> Self {
        Self {
            endnotes: NoteNumbering {
                format: self.endnotes.format.or(Some(NumberFormat::LowerRoman)),
                ..self.endnotes
            },
            endnote_position: document.endnote_position,
            ..self
        }
    }
}

/// One paragraph of a note body. Unset values inherit from the style and the document defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteParagraph {
    /// First byte in the body. The newline before the next start belongs to this paragraph.
    pub start: usize,
    /// Key of a named paragraph style. None selects the document's normal style.
    pub style: Option<String>,
    pub alignment: Option<Alignment>,
    pub flow: ParagraphFlow,
}

/// Without explicit paragraphs, each body line is a paragraph in the document's normal style.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteFormat {
    pub paragraphs: Vec<NoteParagraph>,
    /// Direct character formatting over body bytes.
    pub runs: Vec<TextFormat>,
}

/// A paragraph holding a note separator, resolved when the document was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteRule {
    pub flow: ParagraphFlow,
    /// Format of the separator itself, which sets the height and the line.
    pub format: Format,
    pub alignment: Option<Alignment>,
    /// The paragraph takes its place but draws no line.
    pub blank: bool,
}

/// Separators above new and continued notes. An empty list leaves only a hairline.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteRules {
    pub footnote: Vec<NoteRule>,
    pub footnote_continuation: Vec<NoteRule>,
    pub endnote: Vec<NoteRule>,
    pub endnote_continuation: Vec<NoteRule>,
}

impl NoteFormat {
    pub(crate) fn validate(&self, body: &str) -> Result<(), ModelError> {
        crate::formatting::validate_formats(body, &self.runs)?;
        for (index, paragraph) in self.paragraphs.iter().enumerate() {
            let start = paragraph.start;
            let valid = if index == 0 {
                start == 0
            } else {
                start > self.paragraphs[index - 1].start
                    && body.as_bytes().get(start - 1) == Some(&b'\n')
            };
            if !valid {
                return Err(ModelError::InvalidLocation);
            }
            paragraph.flow.validate()?;
        }
        Ok(())
    }
}

impl Model {
    fn paragraph_style(&self, key: Option<&str>) -> Option<StyleId> {
        let id = self.style_by_key(key?)?;
        self.names
            .get(&id)
            .is_some_and(|name| name.kind == StyleKind::Paragraph)
            .then_some(id)
    }

    /// The style of paragraphs that name none, if the source document defined one.
    pub fn normal_style(&self) -> Option<StyleId> {
        self.paragraph_style(self.word_settings().normal_style.as_deref())
    }

    pub fn note_style(&self, paragraph: &NoteParagraph) -> Option<StyleId> {
        self.paragraph_style(paragraph.style.as_deref())
            .or_else(|| self.normal_style())
    }

    /// Combine a note paragraph with its style and the document defaults.
    pub fn resolved_note(
        &self,
        paragraph: &NoteParagraph,
    ) -> Result<(Option<Alignment>, ParagraphFlow, Format), ModelError> {
        let mut alignment = paragraph.alignment;
        let mut flow = paragraph.flow.clone();
        let mut format = self.default_text_format();
        if let Some(style) = self.note_style(paragraph) {
            let (inherited, parent) = self.inherited_paragraph(style)?;
            alignment = alignment.or(inherited.alignment);
            flow.inherit_below_list(&parent);
            format = self.resolve_style(style)?;
        }
        let settings = self.word_settings();
        flow.inherit_below_list(&settings.default_flow);
        Ok((
            alignment.or(settings.default_paragraph.alignment),
            flow,
            format,
        ))
    }

    /// The separator that Word draws above notes when the document names none: a normal paragraph on a single line
    /// without spacing.
    pub fn own_separator(&self) -> Result<NoteRule, ModelError> {
        let (alignment, flow, format) = self.resolved_note(&NoteParagraph::default())?;
        Ok(NoteRule {
            flow: ParagraphFlow {
                before: Some(0),
                after: Some(0),
                before_lines: None,
                after_lines: None,
                before_auto: None,
                after_auto: None,
                line: Some(LineSpacing::Auto(240)),
                ..flow
            },
            format,
            alignment,
            ..NoteRule::default()
        })
    }

    /// Line spacing of a table cell, where the normal style overrides the table and its style.
    pub fn cell_line_spacing(
        &self,
        table: Option<LineSpacing>,
    ) -> Result<Option<LineSpacing>, ModelError> {
        let normal = self
            .normal_style()
            .map(|style| self.inherited_paragraph(style))
            .transpose()?
            .and_then(|(_, flow)| flow.line);
        Ok(normal.or(table).or(self.word_settings().default_flow.line))
    }
}
