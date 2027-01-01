use std::ops::Range;

use super::encoding;
use crate::{Error, Result};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    Open,
    Close,
    Raw(&'a [u8]),
    Hex(u8),
    Symbol(u8),
    Word(&'a str, Option<i32>),
    Binary(&'a [u8]),
}

pub(crate) struct Scanner<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Scanner<'a> {
    pub(crate) fn start(data: &'a [u8]) -> Result<Self> {
        if !data.starts_with(br"{\rtf") {
            return Err(Error::InvalidPackage);
        }
        let mut scan = Self { data, pos: 2 };
        match scan.control()? {
            Token::Word("rtf", Some(1)) => Ok(scan),
            Token::Word("rtf", Some(_)) => Err(Error::Unsupported),
            _ => Err(Error::InvalidPackage),
        }
    }

    pub(crate) fn position(&self) -> usize {
        self.pos
    }

    pub(crate) fn finished(&self) -> bool {
        self.data[self.pos..].iter().all(u8::is_ascii_whitespace)
    }

    pub(crate) fn next(&mut self, page: u16) -> Result<(Range<usize>, Token<'a>)> {
        while matches!(self.data.get(self.pos), Some(b'\r' | b'\n')) {
            self.pos += 1;
        }
        let start = self.pos;
        let token = match self.take()? {
            b'{' => Token::Open,
            b'}' => Token::Close,
            b'\\' => self.control()?,
            _ => {
                // A raw DBCS trail byte can be a brace or backslash.
                self.pos = start;
                while let Some(&b) = self.data.get(self.pos) {
                    if matches!(b, b'{' | b'}' | b'\\' | b'\r' | b'\n') {
                        break;
                    }
                    self.pos += 1;
                    if encoding::is_lead(page, b) {
                        self.take()?;
                    }
                }
                Token::Raw(&self.data[start..self.pos])
            }
        };
        Ok((start..self.pos, token))
    }

    fn take(&mut self) -> Result<u8> {
        let b = *self.data.get(self.pos).ok_or(Error::InvalidPackage)?;
        self.pos += 1;
        Ok(b)
    }

    fn control(&mut self) -> Result<Token<'a>> {
        let start = self.pos;
        let first = self.take()?;
        if first == b'\'' {
            let hi = hex(self.take()?)?;
            let lo = hex(self.take()?)?;
            return Ok(Token::Hex((hi << 4) | lo));
        }
        if !first.is_ascii_alphabetic() {
            return Ok(Token::Symbol(first));
        }
        while self.data.get(self.pos).is_some_and(u8::is_ascii_alphabetic) {
            self.pos += 1;
            if self.pos - start > 32 {
                return Err(Error::InvalidPackage);
            }
        }
        let name =
            str::from_utf8(&self.data[start..self.pos]).map_err(|_| Error::InvalidPackage)?;
        let prefix = self.pos;
        if self.data.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        let digits = self.pos;
        while self.data.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
            if self.pos - digits > 10 {
                return Err(Error::InvalidPackage);
            }
        }
        let value = if self.pos == prefix {
            None
        } else {
            let s =
                str::from_utf8(&self.data[prefix..self.pos]).map_err(|_| Error::InvalidPackage)?;
            Some(s.parse::<i32>().map_err(|_| Error::InvalidPackage)?)
        };
        if self.data.get(self.pos) == Some(&b' ') {
            self.pos += 1;
        }
        if name == "bin" {
            let len = usize::try_from(value.ok_or(Error::InvalidPackage)?)
                .map_err(|_| Error::InvalidPackage)?;
            if len > self.data.len() - self.pos {
                return Err(Error::InvalidPackage);
            }
            let start = self.pos;
            self.pos += len;
            return Ok(Token::Binary(&self.data[start..self.pos]));
        }
        Ok(Token::Word(name, value))
    }
}

fn hex(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(Error::InvalidPackage),
    }
}
