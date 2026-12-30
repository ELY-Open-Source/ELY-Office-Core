#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DocumentApp {
    Doc,
    Table,
    Show,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Conformance {
    Transitional,
    Strict,
}

impl Conformance {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Transitional => "transitional",
            Self::Strict => "strict",
        }
    }

    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Transitional => "http://schemas.openxmlformats.org/wordprocessingml/2006/main",
            Self::Strict => "http://purl.oclc.org/ooxml/wordprocessingml/main",
        }
    }

    pub(crate) fn sheet(self) -> &'static str {
        match self {
            Self::Transitional => "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
            Self::Strict => "http://purl.oclc.org/ooxml/spreadsheetml/main",
        }
    }

    pub(crate) fn presentation(self) -> &'static str {
        match self {
            Self::Transitional => "http://schemas.openxmlformats.org/presentationml/2006/main",
            Self::Strict => "http://purl.oclc.org/ooxml/presentationml/main",
        }
    }

    pub(crate) fn drawing(self) -> &'static str {
        match self {
            Self::Transitional => "http://schemas.openxmlformats.org/drawingml/2006/main",
            Self::Strict => "http://purl.oclc.org/ooxml/drawingml/main",
        }
    }

    pub(crate) fn picture(self) -> &'static str {
        match self {
            Self::Transitional => "http://schemas.openxmlformats.org/drawingml/2006/picture",
            Self::Strict => "http://purl.oclc.org/ooxml/drawingml/picture",
        }
    }

    pub(crate) fn word_drawing(self) -> &'static str {
        match self {
            Self::Transitional => {
                "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
            }
            Self::Strict => "http://purl.oclc.org/ooxml/drawingml/wordprocessingDrawing",
        }
    }

    pub(crate) fn rel(self) -> &'static str {
        match self {
            Self::Transitional => {
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships"
            }
            Self::Strict => "http://purl.oclc.org/ooxml/officeDocument/relationships",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum OdfVersion {
    V1_2,
    V1_3,
    #[default]
    V1_4,
    V1_4Extended,
}

impl OdfVersion {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::V1_2 => "1.2",
            Self::V1_3 => "1.3",
            Self::V1_4 | Self::V1_4Extended => "1.4",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileFormat {
    Docx(Conformance),
    Xlsx(Conformance),
    Pptx(Conformance),
    Odt(OdfVersion),
    Ods(OdfVersion),
    Odp(OdfVersion),
}

impl DocumentApp {
    pub fn default_format(self) -> FileFormat {
        self.ooxml(Conformance::Transitional)
    }

    pub fn ooxml(self, class: Conformance) -> FileFormat {
        match self {
            Self::Doc => FileFormat::Docx(class),
            Self::Table => FileFormat::Xlsx(class),
            Self::Show => FileFormat::Pptx(class),
        }
    }

    pub fn odf(self, version: OdfVersion) -> FileFormat {
        match self {
            Self::Doc => FileFormat::Odt(version),
            Self::Table => FileFormat::Ods(version),
            Self::Show => FileFormat::Odp(version),
        }
    }
}

impl FileFormat {
    pub fn app(self) -> DocumentApp {
        match self {
            Self::Docx(_) | Self::Odt(_) => DocumentApp::Doc,
            Self::Xlsx(_) | Self::Ods(_) => DocumentApp::Table,
            Self::Pptx(_) | Self::Odp(_) => DocumentApp::Show,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImportFormat {
    Doc,
    Xls,
    Ppt,
    Rtf,
    Txt,
    Csv,
    Tsv,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Input {
    Import(ImportFormat),
    Document(FileFormat),
    Template(FileFormat),
    Slideshow(Conformance),
    MacroEnabled(DocumentApp),
}

impl Input {
    pub fn app(self) -> DocumentApp {
        match self {
            Self::Document(format) | Self::Template(format) => format.app(),
            Self::MacroEnabled(app) => app,
            Self::Slideshow(_) | Self::Import(ImportFormat::Ppt) => DocumentApp::Show,
            Self::Import(ImportFormat::Xls | ImportFormat::Csv | ImportFormat::Tsv) => {
                DocumentApp::Table
            }
            Self::Import(ImportFormat::Doc | ImportFormat::Rtf | ImportFormat::Txt) => {
                DocumentApp::Doc
            }
        }
    }
}
