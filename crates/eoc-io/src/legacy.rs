mod doc;
mod plain;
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
        ImportFormat::Doc => {
            doc::probe(data)?;
            Ok(("WordDocument", "application/msword"))
        }
        ImportFormat::Rtf => {
            rtf::read(data, 0..0)?;
            Ok(("rtf", "application/rtf"))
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
        ImportFormat::Xls => xls::read(bytes, range),
        ImportFormat::Rtf => rtf::read(bytes, range),
        ImportFormat::Txt => {
            plain::read(bytes, range).map(|(model, total)| (model, Vec::new(), total))
        }
    }
    .inspect_err(|code| {
        eprintln!("stage=import format={format:?} start={start} end={end} code={code:?}")
    })
}

impl Package {
    pub(super) fn open_import(
        format: ImportFormat,
        bytes: Arc<[u8]>,
        first: Option<usize>,
    ) -> Result<(Self, Document)> {
        let end = first.unwrap_or(usize::MAX);
        let (mut model, differences, total) = read(format, &bytes, 0..end)?;
        if end < total {
            model.report(DiagnosticKind::Loading, Location::Document)?;
        }
        let (document, loader) = Document::begin_load(model, false)?;
        let base = document.snapshot()?;
        eprintln!(
            "stage=import_open format={format:?} loaded={} total={total} differences={}",
            end.min(total),
            differences.len()
        );
        Ok((
            Self {
                input: Input::Import(format),
                read_only: false,
                base,
                links: Vec::new(),
                parts: Parts::default(),
                protection: None,
                imported: Some(Import { bytes, differences }),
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
