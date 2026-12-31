use eoc_model::{CalculatedValue, CellValue};

use crate::{Error, Result};

#[derive(Default)]
pub(super) struct Writer(pub Vec<u8>);

impl Writer {
    pub fn byte(&mut self, value: u8) {
        self.0.push(value);
    }

    pub fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    pub fn number(&mut self, value: f64) {
        self.0.extend_from_slice(&value.to_bits().to_le_bytes());
    }

    pub fn count(&mut self, value: usize) -> Result<()> {
        self.u32(u32::try_from(value).map_err(|_| Error::Limit)?);
        Ok(())
    }

    pub fn text(&mut self, value: &str) -> Result<()> {
        self.count(value.len())?;
        self.0.extend_from_slice(value.as_bytes());
        Ok(())
    }

    pub fn input(&mut self, value: &CellValue) -> Result<()> {
        match value {
            CellValue::Blank => self.byte(0),
            CellValue::Text(s) => {
                self.byte(1);
                self.text(s)?;
            }
            CellValue::Number(n) => {
                self.byte(2);
                self.number(*n);
            }
            CellValue::Boolean(b) => self.0.extend([3, u8::from(*b)]),
            CellValue::Error(s) => {
                self.byte(4);
                self.text(s)?;
            }
            CellValue::Formula(s) => {
                self.byte(5);
                self.text(s)?;
            }
        }
        Ok(())
    }

    pub fn result(&mut self, value: Option<&CalculatedValue>) -> Result<()> {
        match value {
            None => self.byte(0),
            Some(CalculatedValue::Text(s)) => {
                self.byte(1);
                self.text(s)?;
            }
            Some(CalculatedValue::Number(n)) => {
                self.byte(2);
                self.number(*n);
            }
            Some(CalculatedValue::Boolean(b)) => self.0.extend([3, u8::from(*b)]),
            Some(CalculatedValue::Error(s)) => {
                self.byte(4);
                self.text(s)?;
            }
            Some(CalculatedValue::Blank) => self.byte(5),
        }
        Ok(())
    }
}

pub(super) struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(count).ok_or(Error::Integrity)?;
        self.0 = rest;
        Ok(head)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        self.take(N)?.try_into().map_err(|_| Error::Integrity)
    }

    pub fn byte(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    pub fn flag(&mut self) -> Result<bool> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::Integrity),
        }
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub fn number(&mut self) -> Result<f64> {
        Ok(f64::from_bits(u64::from_le_bytes(self.array()?)))
    }

    pub fn text(&mut self) -> Result<String> {
        let count = self.u32()? as usize;
        str::from_utf8(self.take(count)?)
            .map(str::to_owned)
            .map_err(|_| Error::Integrity)
    }

    pub fn input(&mut self) -> Result<CellValue> {
        Ok(match self.byte()? {
            0 => CellValue::Blank,
            1 => CellValue::Text(self.text()?),
            2 => CellValue::Number(self.number()?),
            3 => CellValue::Boolean(self.flag()?),
            4 => CellValue::Error(self.text()?),
            5 => CellValue::Formula(self.text()?),
            _ => return Err(Error::Integrity),
        })
    }

    pub fn result(&mut self) -> Result<Option<CalculatedValue>> {
        Ok(Some(match self.byte()? {
            0 => return Ok(None),
            1 => CalculatedValue::Text(self.text()?),
            2 => CalculatedValue::Number(self.number()?),
            3 => CalculatedValue::Boolean(self.flag()?),
            4 => CalculatedValue::Error(self.text()?),
            5 => CalculatedValue::Blank,
            _ => return Err(Error::Integrity),
        }))
    }

    pub fn finish(self) -> Result<()> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Error::Integrity)
        }
    }
}
