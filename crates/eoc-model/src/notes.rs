use crate::NumberFormat;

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
}
