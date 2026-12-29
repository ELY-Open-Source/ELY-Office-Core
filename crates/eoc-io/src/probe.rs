use std::fs::File;

use crate::{DocumentApp, Error, FileFormat, Input, Parts, Result, odf, opc};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Probe {
    pub input: Input,
    pub main_part: String,
    pub content_type: String,
    pub read_only: bool,
    pub extension_conflict: bool,
}

impl Input {
    pub fn extension(self) -> &'static str {
        use DocumentApp::{Doc, Show, Table};
        use FileFormat::{Docx, Odp, Ods, Odt, Pptx, Xlsx};
        match self {
            Self::Document(Docx(_)) => "docx",
            Self::Document(Xlsx(_)) => "xlsx",
            Self::Document(Pptx(_)) => "pptx",
            Self::Document(Odt(_)) => "odt",
            Self::Document(Ods(_)) => "ods",
            Self::Document(Odp(_)) => "odp",
            Self::Template(Docx(_)) => "dotx",
            Self::Template(Xlsx(_)) => "xltx",
            Self::Template(Pptx(_)) => "potx",
            Self::Template(Odt(_)) => "ott",
            Self::Template(Ods(_)) => "ots",
            Self::Template(Odp(_)) => "otp",
            Self::MacroEnabled(Doc) => "docm",
            Self::MacroEnabled(Table) => "xlsm",
            Self::MacroEnabled(Show) => "pptm",
        }
    }
}

pub fn probe(bytes: &[u8], extension: Option<&str>) -> Result<Probe> {
    if bytes.len() > crate::MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    inspect(&crate::encryption::unprotected(bytes.into())?, extension).map(|(probe, _)| probe)
}

pub fn probe_file(file: &File, extension: Option<&str>) -> Result<Probe> {
    inspect(
        &crate::encryption::unprotected(Parts::read_file(file)?)?,
        extension,
    )
    .map(|(probe, _)| probe)
}

pub(super) fn inspect<'a>(
    parts: &'a Parts,
    extension: Option<&str>,
) -> Result<(Probe, Option<opc::Opc<'a>>)> {
    let (input, main_part, content_type, read_only, book) =
        match (parts.contains(odf::MIME), parts.contains(opc::TYPES)) {
            (true, false) => {
                let (input, read_only) = odf::inspect(parts)?;
                (
                    input,
                    odf::CONTENT.to_owned(),
                    parts.text(odf::MIME)?.to_owned(),
                    read_only || odf::style_has_script(parts)?,
                    None,
                )
            }
            (false, true) => {
                let book = opc::Opc::open(parts)?;
                (
                    book.input,
                    book.main.to_owned(),
                    book.content_type.clone(),
                    book.has_macros || book.signed || book.write_protected,
                    Some(book),
                )
            }
            _ => return Err(Error::InvalidPackage),
        };
    let extension_conflict = extension.is_some_and(|ext| {
        !ext.strip_prefix('.')
            .unwrap_or(ext)
            .eq_ignore_ascii_case(input.extension())
    });
    Ok((
        Probe {
            input,
            main_part,
            content_type,
            read_only,
            extension_conflict,
        },
        book,
    ))
}
