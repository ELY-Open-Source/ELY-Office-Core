mod outline;

use super::{Id, PdfError, Result, Writer, unicode};
use eoc_text::{Axis, Cluster, FontId, Fonts, LayoutError};
use outline::Bounds;
use std::collections::{BTreeMap, btree_map::Entry};
use std::fmt::Write;
use ttf_parser::{Face, Permissions, Tag};

#[derive(Clone, Copy)]
pub(super) struct Code {
    pub(super) font: Id,
    pub(super) byte: u8,
}

// One PDF character maps a shaped cluster to its original Unicode sequence, including ligatures.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Symbol {
    text: String,
    size: [i64; 2],
    advance: i64,
    glyphs: Vec<(u16, i64, i64, i64, i64)>,
}

struct Character {
    unicode: String,
    width: String,
    stream: Id,
}

struct Subset {
    id: Id,
    bounds: Bounds,
    characters: Vec<Character>,
}

impl Subset {
    fn cmap(&self) -> Result<String> {
        let mut cmap = format!(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
             /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
             /CMapName /EOC{} def\n/CMapType 2 def\n\
             1 begincodespacerange\n<00> <FF>\nendcodespacerange\n",
            self.id
        );
        let mut code = 1;
        for chunk in self.characters.chunks(100) {
            writeln!(cmap, "{} beginbfchar", chunk.len())?;
            for item in chunk {
                writeln!(cmap, "<{code:02X}> <{}>", item.unicode)?;
                code += 1;
            }
            cmap.push_str("endbfchar\n");
        }
        cmap.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
        Ok(cmap)
    }

    // ISO 32000-1 §§9.6.5 and 9.10.3. The d1 widths and font widths share one value.
    fn write(self, out: &mut Writer<'_>) -> Result<()> {
        let map = out.stream("", self.cmap()?.as_bytes())?;
        let mut procs = String::new();
        let mut names = String::new();
        let mut widths = String::new();
        for (index, item) in self.characters.iter().enumerate() {
            let code = index + 1;
            write!(procs, " /g{code} {} 0 R", item.stream)?;
            write!(names, " /g{code}")?;
            write!(widths, " {}", item.width)?;
        }
        out.object(self.id, &format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [{}] /FontMatrix [0.001 0 0 0.001 0 0] \
             /CharProcs <<{procs} >> /Encoding << /Type /Encoding /Differences [1{names}] >> \
             /FirstChar 1 /LastChar {} /Widths [{widths} ] /Resources << >> /ToUnicode {map} 0 R >>",
            self.bounds.array(), self.characters.len()
        ))
    }
}

struct Instance<'a> {
    face: Face<'a>,
    codes: BTreeMap<Symbol, Code>,
    subsets: Vec<Subset>,
}

impl<'a> Instance<'a> {
    fn new(fonts: &'a Fonts, id: FontId, axes: &[Axis]) -> Result<Self> {
        let invalid = |source| PdfError::Font { font: id, source };
        let mut face = Face::parse(fonts.bytes(id).map_err(invalid)?, id.index)
            .map_err(|_| invalid(LayoutError::InvalidFont))?;
        // OpenType OS/2.fsType. This PDF does not enforce read-only use.
        if !matches!(
            face.permissions(),
            Some(Permissions::Installable | Permissions::Editable)
        ) || !face.is_outline_embedding_allowed()
            || !face.is_subsetting_allowed()
        {
            return Err(PdfError::EmbeddingDenied(id));
        }
        let info = fonts.info(id).map_err(invalid)?;
        if axes.len() != info.axes.len() {
            return Err(invalid(LayoutError::InvalidStyle));
        }
        for (axis, range) in axes.iter().zip(&info.axes) {
            if axis.tag != range.tag || !(range.min..=range.max).contains(&axis.value) {
                return Err(invalid(LayoutError::InvalidStyle));
            }
            face.set_variation(Tag::from_bytes(&axis.tag), axis.value)
                .ok_or_else(|| invalid(LayoutError::InvalidStyle))?;
        }
        Ok(Self {
            face,
            codes: BTreeMap::new(),
            subsets: Vec::new(),
        })
    }

    fn code(&mut self, out: &mut Writer<'_>, cluster: &Cluster, text: &str) -> Result<Code> {
        let key = Symbol {
            text: text.to_owned(),
            size: [cluster.x_size_emu, cluster.size_emu],
            advance: cluster.advance,
            glyphs: cluster
                .glyphs
                .iter()
                .map(|g| (g.id, g.x_advance, g.y_advance, g.x_offset, g.y_offset))
                .collect(),
        };
        if let Some(code) = self.codes.get(&key) {
            return Ok(*code);
        }
        let unicode = unicode(text, false)?;
        if unicode.len() > 1024 {
            return Err(PdfError::ResourceLimit);
        }
        let (bounds, width, program) = outline::character(out, &self.face, cluster, text)?;
        let stream = out.stream("", program.as_bytes())?;
        if self
            .subsets
            .last()
            .is_none_or(|subset| subset.characters.len() == 255)
        {
            self.subsets.push(Subset {
                id: out.reserve()?,
                bounds: Bounds::default(),
                characters: Vec::new(),
            });
        }
        let subset = self.subsets.last_mut().ok_or(PdfError::InvalidStructure)?;
        subset.bounds.include(bounds);
        subset.characters.push(Character {
            unicode,
            width,
            stream,
        });
        let code = Code {
            font: subset.id,
            byte: subset.characters.len() as u8,
        };
        self.codes.insert(key, code);
        Ok(code)
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct FontKey {
    id: FontId,
    axes: Vec<([u8; 4], u32)>,
}

pub(super) struct Subsets<'a> {
    fonts: &'a Fonts,
    instances: BTreeMap<FontKey, Box<Instance<'a>>>,
}

impl<'a> Subsets<'a> {
    pub(super) fn new(fonts: &'a Fonts) -> Self {
        Self {
            fonts,
            instances: BTreeMap::new(),
        }
    }

    pub(super) fn code(
        &mut self,
        out: &mut Writer<'_>,
        cluster: &Cluster,
        text: &str,
    ) -> Result<Code> {
        let key = FontKey {
            id: cluster.font,
            axes: cluster
                .axes
                .iter()
                .map(|a| (a.tag, a.value.to_bits()))
                .collect(),
        };
        let instance = match self.instances.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let value = Instance::new(self.fonts, cluster.font, &cluster.axes)?;
                entry.insert(Box::new(value))
            }
        };
        instance.code(out, cluster, text)
    }

    pub(super) fn write(self, out: &mut Writer<'_>) -> Result<()> {
        for instance in self.instances.into_values() {
            for subset in instance.subsets {
                subset.write(out)?;
            }
        }
        Ok(())
    }
}
