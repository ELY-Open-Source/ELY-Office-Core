mod doc;
mod plain;
mod ppt;
mod rtf;
mod xls;

use std::io::Cursor;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{DiagnosticKind, Document, Location, Model};

use crate::{
    ConversionDifference, Error, ImportFormat, Input, MAX_EXPANDED_BYTES, Package, Parts, Progress,
    Result, encryption::CFB,
};

pub(super) fn code_page(page: u16) -> Result<&'static encoding_rs::Encoding> {
    use encoding_rs as enc;
    Ok(match page {
        866 => enc::IBM866,
        874 => enc::WINDOWS_874,
        932 => enc::SHIFT_JIS,
        936 => enc::GBK,
        949 => enc::EUC_KR,
        950 => enc::BIG5,
        1250 => enc::WINDOWS_1250,
        1251 => enc::WINDOWS_1251,
        1252 => enc::WINDOWS_1252,
        1253 => enc::WINDOWS_1253,
        1254 => enc::WINDOWS_1254,
        1255 => enc::WINDOWS_1255,
        1256 => enc::WINDOWS_1256,
        1257 => enc::WINDOWS_1257,
        1258 => enc::WINDOWS_1258,
        10000 => enc::MACINTOSH,
        10007 => enc::X_MAC_CYRILLIC,
        20866 => enc::KOI8_R,
        21866 => enc::KOI8_U,
        28592 => enc::ISO_8859_2,
        28593 => enc::ISO_8859_3,
        28594 => enc::ISO_8859_4,
        28595 => enc::ISO_8859_5,
        28596 => enc::ISO_8859_6,
        28597 => enc::ISO_8859_7,
        28598 => enc::ISO_8859_8,
        28603 => enc::ISO_8859_13,
        28605 => enc::ISO_8859_15,
        54936 => enc::GB18030,
        65001 => enc::UTF_8,
        _ => return Err(Error::Unsupported),
    })
}

pub(super) struct Import {
    pub(super) bytes: Arc<[u8]>,
    pub(super) differences: Vec<ConversionDifference>,
}

pub(super) fn detect(data: &[u8]) -> Result<Option<ImportFormat>> {
    if data.starts_with(CFB) {
        let cfb = cfb::CompoundFile::open(Cursor::new(data)).map_err(|_| Error::InvalidPackage)?;
        if cfb.is_stream("/EncryptionInfo") || cfb.is_stream("/EncryptedPackage") {
            return Err(Error::CredentialRequired);
        }
        let current = cfb.is_stream("/Current User");
        let presentation = cfb.is_stream("/PowerPoint Document");
        if presentation || current {
            if !presentation
                || !current
                || cfb.is_stream("/WordDocument")
                || cfb.is_stream("/Workbook")
            {
                return Err(Error::InvalidPackage);
            }
            return Ok(Some(ImportFormat::Ppt));
        }
        if cfb.is_stream("/Workbook") {
            if cfb.is_stream("/WordDocument") {
                return Err(Error::InvalidPackage);
            }
            return Ok(Some(ImportFormat::Xls));
        }
        if !cfb.is_stream("/WordDocument") {
            return Err(Error::Unsupported);
        }
        return Ok(Some(ImportFormat::Doc));
    }
    if data.starts_with(b"PK\x03\x04")
        || data.starts_with(b"PK\x05\x06")
        || data.starts_with(b"PK\x07\x08")
    {
        return Ok(None);
    }
    if data.starts_with(br"{\rtf") {
        return Ok(Some(ImportFormat::Rtf));
    }
    if data.starts_with(b"%PDF-") || data.starts_with(b"\x7fELF") {
        return Err(Error::Unsupported);
    }
    Ok(Some(ImportFormat::Txt))
}

pub(super) fn probe(format: ImportFormat, data: &[u8]) -> Result<(&'static str, &'static str)> {
    match format {
        ImportFormat::Xls => {
            crate::merge::xls::workbook(data)?;
            Ok(("Workbook", "application/vnd.ms-excel"))
        }
        ImportFormat::Ppt => {
            ppt::probe(data)?;
            Ok(("PowerPoint Document", "application/vnd.ms-powerpoint"))
        }
        ImportFormat::Doc => {
            doc::probe(data)?;
            Ok(("WordDocument", "application/msword"))
        }
        ImportFormat::Rtf => {
            rtf::read(data, 0..0)?;
            Ok(("rtf", "application/rtf"))
        }
        ImportFormat::Csv | ImportFormat::Tsv => {
            let dialect = crate::delimited::Dialect::detect(data, format)?;
            crate::delimited::inspect(data, dialect)?;
            Ok(if format == ImportFormat::Csv {
                ("csv", "text/csv")
            } else {
                ("tsv", "text/tab-separated-values")
            })
        }
        ImportFormat::Txt => {
            plain::read(data, 0..0)?;
            Ok(("text", "text/plain"))
        }
    }
}

pub(super) fn read(
    format: ImportFormat,
    bytes: &[u8],
    range: Range<usize>,
) -> Result<(Model, Vec<ConversionDifference>, usize)> {
    let start = range.start;
    let end = range.end;
    match format {
        ImportFormat::Doc => doc::read(bytes, range),
        ImportFormat::Ppt => ppt::read(bytes, range),
        ImportFormat::Xls => xls::read(bytes, range),
        ImportFormat::Csv | ImportFormat::Tsv => Err(Error::InvalidRange),
        ImportFormat::Rtf => rtf::read(bytes, range),
        ImportFormat::Txt => {
            plain::read(bytes, range).map(|(model, total)| (model, Vec::new(), total))
        }
    }
    .inspect_err(|code| {
        eprintln!("stage=import format={format:?} start={start} end={end} code={code:?}")
    })
}

pub(super) fn shows(
    bytes: &[u8],
    previous: Option<&Model>,
    batch: &Model,
) -> Result<eoc_model::SlideNavigation> {
    let pages: Vec<_> = previous
        .into_iter()
        .flat_map(Model::slides)
        .chain(batch.slides())
        .copied()
        .collect();
    Ok(eoc_model::SlideNavigation {
        shows: ppt::custom_shows(bytes, &pages)?,
        ..Default::default()
    })
}

impl Package {
    pub(super) fn open_import(
        format: ImportFormat,
        bytes: Arc<[u8]>,
        first: Option<usize>,
    ) -> Result<(Self, Document)> {
        let end = first.unwrap_or(usize::MAX);
        let (model, differences, total) = read(format, &bytes, 0..end)?;
        Self::attach_import(format, Import { bytes, differences }, model, end, total)
    }

    pub(super) fn attach_import(
        format: ImportFormat,
        imported: Import,
        mut model: Model,
        end: usize,
        total: usize,
    ) -> Result<(Self, Document)> {
        if end >= total && format == ImportFormat::Ppt {
            model.record_slide_navigation(&shows(&imported.bytes, None, &model)?)?;
        }
        if end < total {
            model.report(DiagnosticKind::Loading, Location::Document)?;
        }
        let (document, loader) = Document::begin_load(model, false)?;
        let base = document.snapshot()?;
        eprintln!(
            "stage=import_open format={format:?} loaded={} total={total} differences={}",
            end.min(total),
            imported.differences.len()
        );
        Ok((
            Self {
                input: Input::Import(format),
                read_only: false,
                base,
                links: Vec::new(),
                parts: Parts::default(),
                protection: None,
                imported: Some(imported),
                source_cursor: std::sync::Mutex::new(()),
                show_settings: Ok(Default::default()),
                embedded_chart: None,
                body: Progress {
                    loaded: end.min(total),
                    total,
                },
                remaining: MAX_EXPANDED_BYTES,
                loader: (end < total).then_some(loader),
            },
            document,
        ))
    }
}
