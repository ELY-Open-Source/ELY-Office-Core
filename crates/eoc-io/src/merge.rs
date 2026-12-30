#[cfg(test)]
mod csv;
mod visibility;
pub(crate) use visibility::{Axis, Projection, odf_visible};
pub(crate) mod xls;

use std::collections::BTreeSet;

use eoc_model::Table;

use crate::conversion::{Sheet, Visibility, sheets};
use crate::{
    Error, FileFormat, Input, MAX_EXPANDED_BYTES, Parts, Result, encryption, odf, probe, sheet,
};

#[derive(Debug)]
pub struct MergeData {
    headers: Vec<String>,
    table: Table,
    count: u32,
}

fn visible(sheets: Vec<Sheet>, name: &str) -> Result<usize> {
    let mut names = BTreeSet::new();
    let mut selected = None;
    for (index, tab) in sheets.into_iter().enumerate() {
        if tab.name.trim().is_empty() || !names.insert(tab.name.to_uppercase()) {
            return Err(Error::InvalidPackage);
        }
        if tab.name == name && tab.visibility == Visibility::Visible {
            selected = Some(index);
        }
    }
    selected.ok_or(Error::InvalidRange)
}

pub(crate) fn boolean(text: &str) -> Result<String> {
    match text {
        "1" | "true" => Ok("TRUE".into()),
        "0" | "false" => Ok("FALSE".into()),
        _ => Err(Error::InvalidXml),
    }
}

impl MergeData {
    pub fn csv(bytes: &[u8]) -> Result<Self> {
        Self::delimited(
            bytes,
            crate::delimited::Dialect::CSV,
            crate::delimited::RecordEnding::LfOrCrLf,
        )
    }

    pub fn delimited(
        bytes: &[u8],
        dialect: crate::delimited::Dialect,
        ending: crate::delimited::RecordEnding,
    ) -> Result<Self> {
        let (table, rows, width) = crate::delimited::merge(bytes, dialect, ending)?;
        Self::new(table, rows, width)
    }

    pub fn worksheet(bytes: &[u8], name: &str) -> Result<Self> {
        if bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        let table = if bytes.starts_with(encryption::CFB) {
            xls::read(bytes, name)?
        } else {
            let parts = Parts::read(bytes)?;
            let (source, book) = probe::inspect(&parts, None)?;
            match (source.input, book) {
                (Input::Document(FileFormat::Xlsx(_)), Some(book)) => {
                    let index = visible(sheets::xlsx(&parts)?, name)?;
                    sheet::merge_table(&book, index)?
                }
                (Input::Document(FileFormat::Ods(version)), None) => {
                    let index = visible(sheets::ods(&parts, version.as_str())?, name)?;
                    odf::sheet::merge_table(&parts, index)?
                }
                _ => return Err(Error::Unsupported),
            }
        };
        let mut rows = 0;
        let mut width = 0;
        for ((row, column), cell) in table.cells() {
            if !cell.text.is_empty() {
                rows = rows.max(row + 1);
                width = width.max(column + 1);
            }
        }
        Self::new(table, rows, width)
    }

    fn new(mut table: Table, rows: u32, width: u32) -> Result<Self> {
        if width == 0 || rows < 2 {
            return Err(Error::InvalidRange);
        }
        let mut headers = Vec::with_capacity(width as usize);
        let mut names = BTreeSet::new();
        for column in 0..width {
            let header = table.remove(0, column).ok_or(Error::InvalidRange)?.text;
            if header.trim().is_empty() || !names.insert(header.trim().to_uppercase()) {
                return Err(Error::InvalidRange);
            }
            headers.push(header);
        }
        Ok(Self {
            headers,
            table,
            count: rows - 1,
        })
    }

    pub fn headers(&self) -> &[String] {
        &self.headers
    }

    pub fn record_count(&self) -> u32 {
        self.count
    }

    /// Record numbers are one-based. Columns use the zero-based header index.
    pub fn value(&self, record: u32, column: usize) -> Result<&str> {
        if !(1..=self.count).contains(&record) || column >= self.headers.len() {
            return Err(Error::InvalidRange);
        }
        Ok(self
            .table
            .cell(record, column as u32)
            .map_or("", |cell| cell.text.as_str()))
    }
}
