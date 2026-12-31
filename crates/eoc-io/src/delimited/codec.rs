use std::borrow::Cow;

use crate::{Error, MAX_EXPANDED_BYTES, Result, legacy::code_page};
use encoding_rs::{DecoderResult, EncoderResult};
use eoc_render::simd::Kernels;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf16Le,
    Utf16Be,
    Gb18030,
    Big5,
    ShiftJis,
    Windows949,
    Windows1252,
    Windows1251,
    Windows1258,
    Latin1,
}

impl Encoding {
    pub(super) fn sniff(bytes: &[u8]) -> Self {
        match bytes {
            [0xff, 0xfe, ..] => Self::Utf16Le,
            [0xfe, 0xff, ..] => Self::Utf16Be,
            _ => Self::Utf8,
        }
    }

    fn codec(self) -> Result<&'static encoding_rs::Encoding> {
        let page = match self {
            Self::Gb18030 => 54936,
            Self::Big5 => 950,
            Self::ShiftJis => 932,
            Self::Windows949 => 949,
            Self::Windows1252 => 1252,
            Self::Windows1251 => 1251,
            Self::Windows1258 => 1258,
            Self::Utf8 => 65001,
            Self::Utf16Le => return Ok(encoding_rs::UTF_16LE),
            Self::Utf16Be => return Ok(encoding_rs::UTF_16BE),
            Self::Latin1 => return Err(Error::Unsupported),
        };
        code_page(page)
    }

    fn bom(self) -> &'static [u8] {
        match self {
            Self::Utf8 => b"\xef\xbb\xbf",
            Self::Utf16Le => b"\xff\xfe",
            Self::Utf16Be => b"\xfe\xff",
            _ => b"",
        }
    }

    pub(super) fn decode(self, bytes: &[u8]) -> Result<Cow<'_, str>> {
        if bytes.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        if [Self::Utf8, Self::Utf16Le, Self::Utf16Be]
            .into_iter()
            .any(|encoding| self != encoding && bytes.starts_with(encoding.bom()))
        {
            return Err(Error::InvalidPackage);
        }
        self.decode_fragment(bytes.strip_prefix(self.bom()).unwrap_or(bytes))
    }

    fn decode_fragment(self, mut bytes: &[u8]) -> Result<Cow<'_, str>> {
        if self == Self::Utf8 || (self == Self::Latin1 && bytes.is_ascii()) {
            return Kernels::active()
                .utf8(bytes)
                .map(Cow::Borrowed)
                .map_err(|_| Error::InvalidPackage);
        }
        let mut text = String::new();
        if self == Self::Latin1 {
            let len = bytes.len() + bytes.iter().filter(|b| !b.is_ascii()).count();
            if len > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
            text.try_reserve_exact(len).map_err(|_| Error::Limit)?;
            text.extend(bytes.iter().copied().map(char::from));
            return Ok(Cow::Owned(text));
        }
        let mut decoder = self.codec()?.new_decoder_without_bom_handling();
        let mut buffer = [0u8; 8192];
        loop {
            let (result, read, written) =
                decoder.decode_to_utf8_without_replacement(bytes, &mut buffer, true);
            if written > MAX_EXPANDED_BYTES - text.len() {
                return Err(Error::Limit);
            }
            text.try_reserve(written).map_err(|_| Error::Limit)?;
            text.push_str(
                std::str::from_utf8(&buffer[..written]).map_err(|_| Error::InvalidPackage)?,
            );
            bytes = &bytes[read..];
            match result {
                DecoderResult::Malformed(..) => return Err(Error::InvalidPackage),
                DecoderResult::InputEmpty => return Ok(Cow::Owned(text)),
                DecoderResult::OutputFull => {}
            }
        }
    }

    pub fn encode_fragment(self, text: &str) -> Result<Vec<u8>> {
        self.encode_bytes(text, false, false)
    }

    pub fn encode(self, text: &str, bom: bool) -> Result<Vec<u8>> {
        self.encode_bytes(text, bom, true)
    }

    fn encode_bytes(self, text: &str, bom: bool, first: bool) -> Result<Vec<u8>> {
        if text.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        let prefix = if bom {
            if self.bom().is_empty() {
                return Err(Error::Unsupported);
            }
            self.bom()
        } else {
            &[]
        };
        let mut output = prefix.to_vec();
        match self {
            Self::Utf16Le | Self::Utf16Be => {
                let size = text.encode_utf16().count() * 2;
                if size > MAX_EXPANDED_BYTES - output.len() {
                    return Err(Error::Limit);
                }
                output.try_reserve_exact(size).map_err(|_| Error::Limit)?;
                for unit in text.encode_utf16() {
                    let pair = if self == Self::Utf16Le {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    };
                    output.extend_from_slice(&pair);
                }
            }
            Self::Latin1 => {
                output
                    .try_reserve_exact(text.len())
                    .map_err(|_| Error::Limit)?;
                for ch in text.chars() {
                    output.push(u8::try_from(ch).map_err(|_| Error::Unrepresentable)?);
                }
            }
            Self::Utf8 => {
                if text.len() > MAX_EXPANDED_BYTES - output.len() {
                    return Err(Error::Limit);
                }
                output
                    .try_reserve_exact(text.len())
                    .map_err(|_| Error::Limit)?;
                output.extend_from_slice(text.as_bytes());
            }
            _ => {
                let mut encoder = self.codec()?.new_encoder();
                let mut buffer = [0u8; 8192];
                let mut input = text;
                loop {
                    let (result, read, written) =
                        encoder.encode_from_utf8_without_replacement(input, &mut buffer, true);
                    if written > MAX_EXPANDED_BYTES - output.len() {
                        return Err(Error::Limit);
                    }
                    output.try_reserve(written).map_err(|_| Error::Limit)?;
                    output.extend_from_slice(&buffer[..written]);
                    input = &input[read..];
                    match result {
                        EncoderResult::Unmappable(_) => return Err(Error::Unrepresentable),
                        EncoderResult::InputEmpty => break,
                        EncoderResult::OutputFull => {}
                    }
                }
            }
        }
        let decoded = if first {
            self.decode(&output)?
        } else {
            self.decode_fragment(&output)?
        };
        if decoded != text {
            return Err(Error::Unrepresentable);
        }
        Ok(output)
    }
}
