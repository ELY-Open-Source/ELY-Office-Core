use super::image::Stored;
use super::{PdfError, Result};
use eoc_model::{EMU_PER_PT, ModelError, tasks};
use std::fmt::Write;

pub(super) type Id = usize;
const MAX_STRING_BYTES: usize = 32_767;

pub(super) fn real(value: f64) -> String {
    let mut text = format!("{value:.7}");
    let len = text.trim_end_matches('0').trim_end_matches('.').len();
    text.truncate(len);
    if text == "-0" {
        text.remove(0);
    }
    text
}

pub(super) fn pt(emu: i64) -> String {
    real(emu as f64 / EMU_PER_PT as f64)
}

pub(super) fn unicode(text: &str, bom: bool) -> Result<String> {
    let mut value = if bom {
        String::from("FEFF")
    } else {
        String::new()
    };
    for unit in text.encode_utf16() {
        write!(value, "{unit:04X}")?;
        if value.len() > 2 * MAX_STRING_BYTES {
            return Err(PdfError::ResourceLimit);
        }
    }
    Ok(value)
}

// ISO 32000-1 §§7.3.8 and 7.5. Deferred objects let pages refer to unfinished font subsets.
pub(super) struct Writer<'a> {
    cancelled: &'a mut dyn FnMut() -> bool,
    bytes: Vec<u8>,
    offsets: Vec<usize>,
    /// Pictures written so far. A logo on every page is stored once.
    pub(super) pictures: Vec<Stored>,
}

impl<'a> Writer<'a> {
    pub(super) fn new(cancelled: &'a mut dyn FnMut() -> bool) -> Result<Self> {
        let mut out = Self {
            cancelled,
            bytes: b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec(),
            offsets: vec![0],
            pictures: Vec::new(),
        };
        out.check()?;
        Ok(out)
    }

    pub(super) fn cancelled(&mut self) -> &mut dyn FnMut() -> bool {
        self.cancelled
    }

    pub(super) fn check(&mut self) -> Result<()> {
        if (self.cancelled)() {
            return Err(PdfError::Cancelled);
        }
        tasks::checkpoint().map_err(|error| match error {
            ModelError::Cancelled => PdfError::Cancelled,
            other => PdfError::Model(other),
        })
    }

    pub(super) fn reserve(&mut self) -> Result<Id> {
        let id = self.offsets.len();
        if id >= i32::MAX as usize {
            return Err(PdfError::ResourceLimit);
        }
        self.offsets
            .try_reserve(1)
            .map_err(|_| PdfError::ResourceLimit)?;
        self.offsets.push(0);
        Ok(id)
    }

    fn push(&mut self, bytes: &[u8]) -> Result<()> {
        let end = self
            .bytes
            .len()
            .checked_add(bytes.len())
            .ok_or(PdfError::ResourceLimit)?;
        if end as u64 > 9_999_999_999 {
            return Err(PdfError::ResourceLimit);
        }
        self.bytes
            .try_reserve(bytes.len())
            .map_err(|_| PdfError::ResourceLimit)?;
        self.bytes.extend_from_slice(bytes);
        Ok(())
    }

    fn begin(&mut self, id: Id) -> Result<()> {
        let offset = self.offsets.get_mut(id).ok_or(PdfError::InvalidStructure)?;
        if id == 0 || *offset != 0 {
            return Err(PdfError::InvalidStructure);
        }
        *offset = self.bytes.len();
        self.push(format!("{id} 0 obj\n").as_bytes())
    }

    pub(super) fn object(&mut self, id: Id, value: &str) -> Result<()> {
        self.begin(id)?;
        self.push(value.as_bytes())?;
        self.push(b"\nendobj\n")
    }

    pub(super) fn stream(&mut self, attrs: &str, data: &[u8]) -> Result<Id> {
        let len = i32::try_from(data.len()).map_err(|_| PdfError::ResourceLimit)?;
        let id = self.reserve()?;
        self.begin(id)?;
        self.push(format!("<< /Length {len}{attrs} >>\nstream\n").as_bytes())?;
        for chunk in data.chunks(64 * 1024) {
            self.check()?;
            self.push(chunk)?;
        }
        self.push(b"\nendstream\nendobj\n")?;
        Ok(id)
    }

    pub(super) fn finish(mut self, root: Id, info: Option<Id>) -> Result<Vec<u8>> {
        self.check()?;
        let first = self.bytes.len();
        let size = self.offsets.len();
        self.push(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes())?;
        for id in 1..size {
            if id.is_multiple_of(1024) {
                self.check()?;
            }
            let offset = self.offsets[id];
            if offset == 0 {
                return Err(PdfError::InvalidStructure);
            }
            self.push(format!("{offset:010} 00000 n \n").as_bytes())?;
        }
        let info = info.map_or(String::new(), |id| format!(" /Info {id} 0 R"));
        self.push(
            format!(
                "trailer\n<< /Size {size} /Root {root} 0 R{info} >>\nstartxref\n{first}\n%%EOF\n"
            )
            .as_bytes(),
        )?;
        self.check()?;
        Ok(self.bytes)
    }
}
