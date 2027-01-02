use super::image::Stored;
use super::{PdfError, PdfPictures, Result};
use eoc_model::{EMU_PER_PT, ModelError, tasks};
use flate2::{Compression, write::ZlibEncoder};
use std::fmt::Write;
use std::io::Write as _;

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

/// Objects in one compressed stream. A reader unpacks all of them to get at one.
const PACK: usize = 200;

#[derive(Clone, Copy)]
enum Place {
    Reserved,
    Offset(usize),
    Packed { pack: usize, index: usize },
}

// ISO 32000-1 §§7.3.8 and 7.5. Deferred objects let pages refer to unfinished font subsets.
pub(super) struct Writer<'a> {
    cancelled: &'a mut dyn FnMut() -> bool,
    bytes: Vec<u8>,
    places: Vec<Place>,
    /// Plain objects that wait for the next pack, and the finished packs.
    waiting: Vec<(Id, String)>,
    packs: Vec<(String, Vec<u8>)>,
    /// Pictures written so far. A logo on every page is stored once.
    pub(super) pictures: Vec<Stored>,
    pub(super) pictures_as: PdfPictures,
}

impl<'a> Writer<'a> {
    pub(super) fn new(cancelled: &'a mut dyn FnMut() -> bool) -> Result<Self> {
        let mut out = Self {
            cancelled,
            bytes: b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n".to_vec(),
            places: vec![Place::Reserved],
            waiting: Vec::new(),
            packs: Vec::new(),
            pictures: Vec::new(),
            pictures_as: PdfPictures::default(),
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
        let id = self.places.len();
        if id >= i32::MAX as usize {
            return Err(PdfError::ResourceLimit);
        }
        self.places
            .try_reserve(1)
            .map_err(|_| PdfError::ResourceLimit)?;
        self.places.push(Place::Reserved);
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

    fn settle(&mut self, id: Id, place: Place) -> Result<()> {
        match self.places.get_mut(id) {
            Some(free @ Place::Reserved) if id != 0 => *free = place,
            _ => return Err(PdfError::InvalidStructure),
        }
        Ok(())
    }

    fn begin(&mut self, id: Id) -> Result<()> {
        self.settle(id, Place::Offset(self.bytes.len()))?;
        self.push(format!("{id} 0 obj\n").as_bytes())
    }

    pub(super) fn object(&mut self, id: Id, value: &str) -> Result<()> {
        let (pack, index) = (self.packs.len(), self.waiting.len());
        self.settle(id, Place::Packed { pack, index })?;
        self.waiting
            .try_reserve(1)
            .map_err(|_| PdfError::ResourceLimit)?;
        self.waiting.push((id, value.to_owned()));
        if self.waiting.len() == PACK {
            self.pack()?;
        }
        Ok(())
    }

    // ISO 32000-1 §7.5.7. The numbers and positions of the objects come first.
    fn pack(&mut self) -> Result<()> {
        if self.waiting.is_empty() {
            return Ok(());
        }
        self.check()?;
        let mut head = String::new();
        let mut body = String::new();
        for (id, value) in &self.waiting {
            write!(head, "{id} {} ", body.len())?;
            body.push_str(value);
            body.push('\n');
        }
        let attrs = format!(
            " /Type /ObjStm /N {} /First {} /Filter /FlateDecode",
            self.waiting.len(),
            head.len()
        );
        self.waiting.clear();
        head.push_str(&body);
        let data = self.deflate(head.as_bytes())?;
        self.packs.push((attrs, data));
        Ok(())
    }

    fn deflate(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        let failed = |_| PdfError::ResourceLimit;
        let mut zip = ZlibEncoder::new(Vec::new(), Compression::default());
        for chunk in data.chunks(64 * 1024) {
            self.check()?;
            zip.write_all(chunk).map_err(failed)?;
        }
        zip.finish().map_err(failed)
    }

    /// Page content, glyphs and maps, deflated where that is smaller. ISO 32000-1 §7.4.4.
    pub(super) fn text(&mut self, attrs: &str, data: &[u8]) -> Result<Id> {
        const FILTER: &str = " /Filter /FlateDecode";
        let packed = self.deflate(data)?;
        if packed.len() + FILTER.len() < data.len() {
            self.stream(&format!("{attrs}{FILTER}"), &packed)
        } else {
            self.stream(attrs, data)
        }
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

    // ISO 32000-1 §7.5.8. The index is a stream itself and replaces the trailer.
    pub(super) fn finish(mut self, root: Id, info: Option<Id>) -> Result<Vec<u8>> {
        /// One byte for the kind, five for the position, two for the place in a pack.
        const ROW: usize = 8;
        self.pack()?;
        let first = self.places.len();
        for (attrs, data) in std::mem::take(&mut self.packs) {
            self.stream(&attrs, &data)?;
        }
        let id = self.reserve()?;
        let start = self.bytes.len();
        self.begin(id)?;
        let size = self.places.len();
        let mut rows = Vec::new();
        rows.try_reserve_exact(size * (ROW + 1))
            .map_err(|_| PdfError::ResourceLimit)?;
        let mut before = [0; ROW];
        for (id, &place) in self.places.iter().enumerate() {
            let (kind, position, index) = match place {
                Place::Reserved if id == 0 => (0, 0, 65_535),
                Place::Reserved => return Err(PdfError::InvalidStructure),
                Place::Offset(at) => (1, at, 0),
                Place::Packed { pack, index } => (2, first + pack, index as u16),
            };
            let mut row = (position as u64).to_be_bytes();
            row.copy_within(3.., 1);
            row[0] = kind;
            row[6..].copy_from_slice(&index.to_be_bytes());
            // The PNG predictor "Up" leaves mostly zeros.
            rows.push(2);
            rows.extend(row.iter().zip(before).map(|(a, b)| a.wrapping_sub(b)));
            before = row;
        }
        let data = self.deflate(&rows)?;
        let info = info.map_or(String::new(), |id| format!(" /Info {id} 0 R"));
        self.push(
            format!(
                "<< /Length {} /Type /XRef /Size {size} /W [1 5 2] /Root {root} 0 R{info} /Filter /FlateDecode /DecodeParms << /Predictor 12 /Columns {ROW} >> >>\nstream\n",
                data.len()
            )
            .as_bytes(),
        )?;
        self.push(&data)?;
        self.push(format!("\nendstream\nendobj\nstartxref\n{start}\n%%EOF\n").as_bytes())?;
        self.check()?;
        Ok(self.bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::plain::plain;
    use super::*;

    #[test]
    fn deflated_text_unpacks_to_the_file_written_without_compression() {
        let long = "BT /F1 1 Tf 1 0 0 1 72 720 Tm <01> Tj ET\n".repeat(50);
        let file = |packed: bool| {
            let mut never = || false;
            let mut out = Writer::new(&mut never).unwrap();
            for text in [long.as_str(), "q Q"] {
                let write = if packed { Writer::text } else { Writer::stream };
                write(&mut out, " /Type /XObject", text.as_bytes()).unwrap();
            }
            let root = out.reserve().unwrap();
            out.object(root, "<< /Type /Catalog >>").unwrap();
            out.finish(root, None).unwrap()
        };
        let (packed, raw) = (file(true), file(false));
        assert!(plain(&packed) == plain(&raw));
        assert!(raw.len() > 2 * packed.len());
        // Compression that saves nothing is left out.
        assert!(packed.windows(3).any(|part| part == b"q Q"));
    }

    #[test]
    fn packed_objects_are_found_through_the_index_in_any_order() {
        let mut never = || false;
        let mut out = Writer::new(&mut never).unwrap();
        let ids: Vec<_> = (0..2 * PACK + 3).map(|_| out.reserve().unwrap()).collect();
        let stream = out.stream("", b"between").unwrap();
        for &id in ids.iter().rev() {
            out.object(id, &format!("<< /Own {id} /Type /Catalog >>"))
                .unwrap();
        }
        assert_eq!(out.object(ids[0], "null"), Err(PdfError::InvalidStructure));
        let pdf = out.finish(ids[0], None).unwrap();
        // The reader checks every position in the index.
        let text = String::from_utf8(plain(&pdf).split_off(15)).unwrap();
        for id in ids {
            assert!(text.contains(&format!("\n{id} 0 obj\n<< /Own {id} ")));
        }
        // Packed objects follow the streams, so this stream is the first object.
        assert!(text.starts_with(&format!("{stream} 0 obj\n<< /Length 7 >>\nstream\nbetween")));
        let mut out = Writer::new(&mut never).unwrap();
        let missing = out.reserve().unwrap();
        assert_eq!(out.finish(missing, None), Err(PdfError::InvalidStructure));
    }
}
