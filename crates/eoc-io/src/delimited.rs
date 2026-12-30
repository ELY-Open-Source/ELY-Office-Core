mod codec;
mod values;

use std::sync::Arc;

pub use codec::Encoding;
use eoc_model::{
    Cell, Document, Model, ModelError, Object, SheetProtection, SheetVisibility, Table, Worksheet,
};
pub use eoc_table::organize::RecordEnding;
use eoc_table::{format::Locale, organize::delimited_row};
pub use values::ColumnType;

use crate::sheet::{COLUMNS, ROWS};
use crate::{Error, ImportFormat, MAX_EXPANDED_BYTES, Package, Result, legacy::Import};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dialect {
    pub format: ImportFormat,
    pub encoding: Encoding,
    pub delimiter: char,
    pub quote: Option<char>,
}

impl Dialect {
    pub const CSV: Self = Self {
        format: ImportFormat::Csv,
        encoding: Encoding::Utf8,
        delimiter: ',',
        quote: Some('"'),
    };
    pub const TSV: Self = Self {
        format: ImportFormat::Tsv,
        delimiter: '\t',
        ..Self::CSV
    };

    pub fn validate(self) -> Result<()> {
        if !matches!(self.format, ImportFormat::Csv | ImportFormat::Tsv)
            || matches!(self.delimiter, '\0' | '\r' | '\n')
            || self
                .quote
                .is_some_and(|q| q == self.delimiter || matches!(q, '\0' | '\r' | '\n'))
        {
            return Err(Error::InvalidRange);
        }
        Ok(())
    }

    pub fn detect(bytes: &[u8], format: ImportFormat) -> Result<Self> {
        let encoding = Encoding::sniff(bytes);
        let text = encoding.decode(bytes)?;
        match format {
            ImportFormat::Tsv => Ok(Self {
                encoding,
                ..Self::TSV
            }),
            ImportFormat::Csv => {
                let mut quoted = false;
                let choices = [',', ';', '\t', '|'];
                let mut counts = [0u32; 4];
                for ch in text.chars() {
                    if ch == '"' {
                        quoted = !quoted;
                    } else if !quoted {
                        if matches!(ch, '\r' | '\n') {
                            break;
                        }
                        if let Some(i) = choices.iter().position(|&c| c == ch) {
                            counts[i] += 1;
                        }
                    }
                }
                let best =
                    (0..choices.len()).fold(0, |i, j| if counts[j] > counts[i] { j } else { i });
                Ok(Self {
                    encoding,
                    delimiter: choices[best],
                    ..Self::CSV
                })
            }
            _ => Err(Error::Unsupported),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub dialect: Dialect,
    pub ending: RecordEnding,
    pub locale: Locale,
    pub columns: Vec<ColumnType>,
    pub header: bool,
}

pub struct Preview {
    source: Arc<[u8]>,
    format: ImportFormat,
    table: Table,
    rows: u32,
    width: u32,
    columns: Vec<ColumnType>,
}

impl Preview {
    pub fn table(&self) -> &Table {
        &self.table
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.rows, self.width)
    }

    pub fn columns(&self) -> &[ColumnType] {
        &self.columns
    }

    fn into_model(self) -> Result<Model> {
        let mut model = Model::default();
        let id = model.insert(Object::Table(self.table))?;
        model.set_sheet(
            id,
            Worksheet {
                name: "Sheet1".into(),
                visibility: SheetVisibility::Visible,
                protection: SheetProtection::None,
            },
        )?;
        Ok(model)
    }

    pub fn open(self) -> Result<(Package, Document)> {
        let imported = Import {
            bytes: self.source.clone(),
            differences: Vec::new(),
        };
        Package::attach_import(self.format, imported, self.into_model()?, 1, 1)
    }
}

fn scan(
    text: &str,
    dialect: Dialect,
    ending: RecordEnding,
    mut record: impl FnMut(u32, Vec<String>) -> Result<()>,
) -> Result<u32> {
    dialect.validate()?;
    let mut chars = text.chars().peekable();
    let mut row = 0;
    while chars.peek().is_some() {
        if row >= ROWS {
            return Err(Error::Limit);
        }
        let fields = delimited_row(
            &mut chars,
            dialect.delimiter,
            dialect.quote,
            ending,
            COLUMNS as usize,
            MAX_EXPANDED_BYTES,
        )
        .map_err(|e| {
            eprintln!("stage=delimited_record row={row} code={e:?}");
            match e {
                ModelError::ResourceLimit => Error::Limit,
                _ => Error::InvalidPackage,
            }
        })?;
        record(row, fields)?;
        row += 1;
    }
    if row == 0 {
        return Err(Error::InvalidPackage);
    }
    Ok(row)
}

pub(super) fn inspect(bytes: &[u8], dialect: Dialect) -> Result<()> {
    let text = dialect.encoding.decode(bytes)?;
    scan(&text, dialect, RecordEnding::Any, |_, _| Ok(())).map(|_| ())
}

fn charge(remaining: &mut usize, text: &str) -> Result<()> {
    *remaining = remaining
        .checked_sub(size_of::<Cell>() + text.len())
        .ok_or(Error::Limit)?;
    Ok(())
}

pub(super) fn merge(
    bytes: &[u8],
    dialect: Dialect,
    ending: RecordEnding,
) -> Result<(Table, u32, u32)> {
    let input = dialect.encoding.decode(bytes)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut table = Table::new(ROWS, COLUMNS)?;
    let mut width = 0;
    let rows = scan(&input, dialect, ending, |r, fields| {
        if r == 0 {
            width = fields.len() as u32;
        }
        if fields.len() as u32 != width {
            return Err(Error::InvalidPackage);
        }
        for (i, text) in fields.into_iter().enumerate() {
            if !text.is_empty() {
                charge(&mut remaining, &text)?;
                table.set(
                    r,
                    i as u32,
                    Cell {
                        text,
                        ..Cell::default()
                    },
                )?;
            }
        }
        Ok(())
    })?;
    Ok((table, rows, width))
}

impl Options {
    pub fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            ending: RecordEnding::Any,
            locale: Locale::default(),
            columns: Vec::new(),
            header: false,
        }
    }

    pub fn preview_file(&self, file: &std::fs::File) -> Result<Preview> {
        self.preview_source(crate::Parts::read_file(file)?)
    }

    pub fn preview(&self, bytes: &[u8]) -> Result<Preview> {
        if bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        self.preview_source(bytes.into())
    }

    fn preview_source(&self, bytes: Arc<[u8]>) -> Result<Preview> {
        self.dialect.validate()?;
        if self.columns.len() > COLUMNS as usize {
            return Err(Error::Limit);
        }
        let text = self.dialect.encoding.decode(&bytes).inspect_err(|code| {
            eprintln!(
                "stage=delimited_decode encoding={:?} code={code:?}",
                self.dialect.encoding
            )
        })?;
        let mut columns = Vec::new();
        let rows = scan(&text, self.dialect, self.ending, |r, fields| {
            columns.resize(columns.len().max(fields.len()), ColumnType::Standard);
            if !self.header || r != 0 {
                for (col, s) in fields.iter().enumerate() {
                    if values::identifier(s, self.locale) {
                        columns[col] = ColumnType::Text;
                    }
                }
            }
            Ok(())
        })?;
        if self.columns.len() > columns.len() {
            return Err(Error::InvalidRange);
        }
        for (dest, &specified) in columns.iter_mut().zip(&self.columns) {
            if specified != ColumnType::Auto {
                *dest = specified;
            }
        }
        let width = columns.iter().filter(|&&c| c != ColumnType::Skip).count() as u32;
        if width == 0 {
            return Err(Error::InvalidRange);
        }
        let mut table = Table::new(ROWS, COLUMNS)?;
        let mut remaining = MAX_EXPANDED_BYTES;
        scan(&text, self.dialect, self.ending, |r, fields| {
            let mut column = 0;
            for (index, (s, &kind)) in fields.into_iter().zip(&columns).enumerate() {
                if kind == ColumnType::Skip {
                    continue;
                }
                if !s.is_empty() {
                    charge(&mut remaining, &s)?;
                    let kind = if self.header && r == 0 {
                        ColumnType::Text
                    } else {
                        kind
                    };
                    let (value, code) = values::parse(s, kind, self.locale).ok_or_else(|| {
                        eprintln!("stage=delimited_column row={r} column={index} kind={kind:?}");
                        Error::InvalidTextCell {
                            row: r,
                            column: index as u32,
                        }
                    })?;
                    table.set_value(r, column, value)?;
                    if let Some(code) = code {
                        table.set_number_format(r, column, Some(code.into()))?;
                    }
                }
                column += 1;
            }
            Ok(())
        })?;
        let format = self.dialect.format;
        eprintln!("stage=delimited_preview format={format:?} rows={rows} columns={width}");
        Ok(Preview {
            source: bytes,
            format,
            table,
            rows,
            width,
            columns,
        })
    }
}
