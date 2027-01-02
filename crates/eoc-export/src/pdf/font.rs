mod outline;

use super::{Id, PdfError, Result, Writer, real, unicode};
use eoc_render::math::MathPath;
use eoc_text::{
    Cluster, EmojiColors, FontId, FontIssue, FontIssueKind, Fonts, LayoutError, Synthesis,
};
use outline::Bounds;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use std::fmt::Write;
use ttf_parser::{Face, GlyphId, Permissions, Tag};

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

impl Symbol {
    fn new(cluster: &Cluster, text: &str) -> Self {
        Self {
            text: text.to_owned(),
            size: [cluster.x_size_emu, cluster.size_emu],
            advance: cluster.advance,
            glyphs: cluster
                .glyphs
                .iter()
                .map(|g| (g.id, g.x_advance, g.y_advance, g.x_offset, g.y_offset))
                .collect(),
        }
    }
}

struct Character {
    unicode: String,
    width: String,
    stream: Id,
}

struct Subset {
    id: Id,
    /// Pictures that its coloured characters show.
    images: Vec<Id>,
    /// ISO 32000-1 Table 122 entries shared by every subset of one face.
    descriptor: String,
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
        let map = out.text("", self.cmap()?.as_bytes())?;
        let mut procs = String::new();
        let mut names = String::new();
        let mut widths = String::new();
        for (index, item) in self.characters.iter().enumerate() {
            let code = index + 1;
            write!(procs, " /g{code} {} 0 R", item.stream)?;
            write!(names, " /g{code}")?;
            write!(widths, " {}", item.width)?;
        }
        let name = format!("EOC{}", self.id);
        let descriptor = out.reserve()?;
        out.object(
            descriptor,
            &format!(
                "<< /Type /FontDescriptor /FontName /{name} /FontBBox [{}]{} >>",
                self.bounds.array(),
                self.descriptor
            ),
        )?;
        out.object(
            self.id,
            &format!(
                "<< /Type /Font /Subtype /Type3 /FontBBox [{}] /FontMatrix [0.001 0 0 0.001 0 0] \
             /CharProcs <<{procs} >> /Encoding << /Type /Encoding /Differences [1{names}] >> \
             /FirstChar 1 /LastChar {} /Widths [{widths} ] /Resources <<{} >> /ToUnicode {map} 0 R \
             /Name /{name} /FontDescriptor {descriptor} 0 R >>",
                self.bounds.array(),
                self.characters.len(),
                resources(&self.images)
            ),
        )
    }
}

fn resources(images: &[Id]) -> String {
    let images: String = (images.iter())
        .map(|id| format!(" /I{id} {id} 0 R"))
        .collect();
    if images.is_empty() {
        images
    } else {
        format!(" /XObject <<{images} >>")
    }
}

struct Instance<'a> {
    face: Face<'a>,
    colors: EmojiColors,
    descriptor: String,
    codes: BTreeMap<Symbol, Code>,
    artifacts: BTreeMap<Symbol, Option<Id>>,
    subsets: Vec<Subset>,
}

/// The fonts a PDF needs, with the physical pages that show them.
#[derive(Default)]
pub(crate) struct FontUses {
    page: u32,
    last: Option<FontId>,
    pub(crate) pages: BTreeMap<FontId, BTreeSet<u32>>,
    /// Fonts that may not go into the file.
    pub(crate) denied: BTreeSet<FontId>,
    /// Characters that no font has, shown as a box.
    pub(crate) boxes: usize,
}

impl FontUses {
    pub(super) fn turn(&mut self, physical: u32) {
        self.page = physical;
        self.last = None;
    }

    fn add(&mut self, id: FontId) {
        if self.last != Some(id) {
            self.pages.entry(id).or_default().insert(self.page);
            self.last = Some(id);
        }
    }

    /// Replaces the position of each page in the output by its physical number.
    pub(crate) fn renumber(&mut self, physical: &[u32]) {
        for pages in self.pages.values_mut() {
            *pages = (pages.iter())
                .filter_map(|&page| physical.get(page as usize - 1).copied())
                .collect();
        }
    }
}

/// Runs an encoder to its end and refuses the file afterwards, so every font in the way is known.
pub(crate) fn tracked(
    encode: impl FnOnce(&RefCell<FontUses>) -> Result<super::PdfFile>,
) -> (FontUses, Result<super::PdfFile>) {
    let uses = RefCell::default();
    let mut result = encode(&uses);
    let uses = uses.into_inner();
    if let Some(&font) = uses.denied.first()
        && !matches!(result, Err(PdfError::Cancelled | PdfError::ResourceLimit))
    {
        result = Err(PdfError::EmbeddingDenied(font));
    }
    (uses, result)
}

// OpenType OS/2.fsType. A PDF is opened for reading and printing, which Preview & Print permits.
// Both Type 3 and formula paths reproduce selected outlines.
fn may_embed(face: &Face<'_>) -> bool {
    use Permissions::{Editable, Installable, PreviewAndPrint};
    matches!(
        face.permissions(),
        Some(Installable | Editable | PreviewAndPrint)
    ) && face.is_outline_embedding_allowed()
        && face.is_subsetting_allowed()
}

/// False for a font that may not go into a PDF, or that cannot be read.
pub(crate) fn embeddable(fonts: &Fonts, id: FontId) -> bool {
    let Ok(bytes) = fonts.bytes(id) else {
        return false;
    };
    Face::parse(bytes, id.index).is_ok_and(|face| may_embed(&face))
}

/// Notes a font that may not be embedded and goes on. `tracked` discards the file.
fn face<'a>(fonts: &'a Fonts, id: FontId, uses: &RefCell<FontUses>) -> Result<Face<'a>> {
    let invalid = |source| PdfError::Font { font: id, source };
    let face = Face::parse(fonts.bytes(id).map_err(invalid)?, id.index)
        .map_err(|_| invalid(LayoutError::InvalidFont))?;
    if !may_embed(&face) {
        uses.borrow_mut().denied.insert(id);
    }
    Ok(face)
}

impl<'a> Instance<'a> {
    fn new(fonts: &'a Fonts, cluster: &Cluster, uses: &RefCell<FontUses>) -> Result<Self> {
        let (id, axes, drawn) = (cluster.font, &cluster.axes, cluster.synthesis);
        let invalid = |source| PdfError::Font { font: id, source };
        let mut face = face(fonts, id, uses)?;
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
        let family = info
            .names
            .first()
            .map(|name| unicode(name, true))
            .transpose()?
            .map_or(String::new(), |name| format!(" /FontFamily <{name}>"));
        let descriptor = format!(
            "{family} /Flags {} /ItalicAngle {} /FontWeight {}",
            4 | u32::from(face.is_monospaced()) | u32::from(info.style.italic || drawn.italic) << 6,
            real(f64::from(if drawn.italic {
                Synthesis::ANGLE
            } else {
                face.italic_angle()
            })),
            // PDF weights are multiples of one hundred.
            if drawn.bold {
                700
            } else {
                (info.style.weight + 50).clamp(100, 900) / 100 * 100
            }
        );
        Ok(Self {
            face,
            colors: fonts.emoji_colors(),
            descriptor,
            codes: BTreeMap::new(),
            artifacts: BTreeMap::new(),
            subsets: Vec::new(),
        })
    }

    fn code(&mut self, out: &mut Writer<'_>, cluster: &Cluster, text: &str) -> Result<Code> {
        let key = Symbol::new(cluster, text);
        if let Some(code) = self.codes.get(&key) {
            return Ok(*code);
        }
        let unicode = unicode(text, false)?;
        if unicode.len() > 1024 {
            return Err(PdfError::ResourceLimit);
        }
        let drawn = outline::character(out, &self.face, cluster, self.colors)?;
        let (bounds, width) = (drawn.bounds, drawn.width);
        // ISO 32000-1 Table 113. A character with colours of its own must not state its bounds.
        let program = if drawn.images.is_empty() {
            format!("{width} 0 {} d1\n{}", bounds.array(), drawn.ink)
        } else {
            format!("{width} 0 d0\n{}", drawn.ink)
        };
        let stream = out.text("", program.as_bytes())?;
        if self
            .subsets
            .last()
            .is_none_or(|subset| subset.characters.len() == 255)
        {
            self.subsets.push(Subset {
                id: out.reserve()?,
                images: Vec::new(),
                descriptor: self.descriptor.clone(),
                bounds: Bounds::default(),
                characters: Vec::new(),
            });
        }
        let subset = self.subsets.last_mut().ok_or(PdfError::InvalidStructure)?;
        subset.bounds.include(bounds);
        subset.images.extend(drawn.images);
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
    synthesis: Synthesis,
}

pub(super) struct Subsets<'a> {
    fonts: &'a Fonts,
    uses: &'a RefCell<FontUses>,
    instances: BTreeMap<FontKey, Box<Instance<'a>>>,
    /// Without variations.
    plain_faces: BTreeMap<FontId, Box<Face<'a>>>,
}

impl<'a> Subsets<'a> {
    pub(super) fn fonts(&self) -> &'a Fonts {
        self.fonts
    }

    /// The physical page that the next characters belong to.
    pub(super) fn turn(&mut self, physical: u32) {
        self.uses.borrow_mut().turn(physical);
    }

    pub(super) fn new(fonts: &'a Fonts, uses: &'a RefCell<FontUses>) -> Self {
        Self {
            fonts,
            uses,
            instances: BTreeMap::new(),
            plain_faces: BTreeMap::new(),
        }
    }

    fn plain_face(&mut self, id: FontId) -> Result<&Face<'a>> {
        Ok(match self.plain_faces.entry(id) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(Box::new(face(self.fonts, id, self.uses)?)),
        })
    }

    /// The width that the font gives a cluster, in whole thousandths of its type size as Word states
    /// it in a file. Word rounds up from 0.49. Kerning and added space do not count.
    pub(super) fn width(&mut self, cluster: &Cluster) -> Result<i64> {
        let (units, width) = if cluster.glyphs.is_empty() || !cluster.axes.is_empty() {
            (cluster.x_size_emu.max(1), cluster.advance)
        } else {
            let face = self.plain_face(cluster.font)?;
            let wide = |glyph: u16| face.glyph_hor_advance(GlyphId(glyph)).unwrap_or(0);
            let width = cluster.glyphs.iter().map(|glyph| i64::from(wide(glyph.id)));
            (i64::from(face.units_per_em()), width.sum())
        };
        Ok((100_000 * width + 51 * units).div_euclid(100 * units))
    }

    pub(super) fn formula_path(
        &mut self,
        ink: &MathPath<'_>,
        origin: [i64; 2],
        content: &mut String,
    ) -> Result<()> {
        if let Some((id, glyph)) = ink.glyph {
            self.uses.borrow_mut().add(id);
            let face = self.plain_face(id)?;
            if glyph == 0 {
                return Err(PdfError::UnsupportedGlyph { font: id, glyph });
            }
            outline::check_glyph(face, id, glyph)?;
        }
        outline::formula_path(ink, origin, content)
    }

    fn instance(&mut self, cluster: &Cluster, issues: &[FontIssue]) -> Result<&mut Instance<'a>> {
        self.uses.borrow_mut().add(cluster.font);
        let key = FontKey {
            id: cluster.font,
            axes: cluster
                .axes
                .iter()
                .map(|a| (a.tag, a.value.to_bits()))
                .collect(),
            synthesis: cluster.synthesis,
        };
        let instance = match self.instances.entry(key) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let value = Instance::new(self.fonts, cluster, self.uses)?;
                entry.insert(Box::new(value))
            }
        };
        if cluster.glyphs.iter().any(|g| g.id == 0) {
            // Diagnostics belong to an occurrence, even if the character program is cached.
            let first = issues.partition_point(|i| i.bytes.end <= cluster.bytes.start);
            let declared = issues[first..]
                .iter()
                .take_while(|i| i.bytes.start <= cluster.bytes.start)
                .any(|i| {
                    i.kind == FontIssueKind::MissingGlyph
                        && i.used == cluster.font
                        && i.bytes.end >= cluster.bytes.end
                });
            // The box of the font is drawn for it, which some fonts leave empty.
            if !declared {
                return Err(PdfError::UnsupportedGlyph {
                    font: cluster.font,
                    glyph: 0,
                });
            }
            self.uses.borrow_mut().boxes += 1;
        }
        Ok(instance)
    }

    pub(super) fn code(
        &mut self,
        out: &mut Writer<'_>,
        cluster: &Cluster,
        text: &str,
        issues: &[FontIssue],
    ) -> Result<Code> {
        self.instance(cluster, issues)?.code(out, cluster, text)
    }

    pub(super) fn artifact(
        &mut self,
        out: &mut Writer<'_>,
        cluster: &Cluster,
        text: &str,
        issues: &[FontIssue],
    ) -> Result<Option<Id>> {
        let instance = self.instance(cluster, issues)?;
        let key = Symbol::new(cluster, text);
        if let Some(form) = instance.artifacts.get(&key) {
            return Ok(*form);
        }
        // ISO 32000-1 §8.10. Use the same thousand-unit outlines without a text operator or CMap.
        let drawn = outline::character(out, &instance.face, cluster, instance.colors)?;
        let form = if drawn.ink.is_empty() {
            None
        } else {
            let attrs = format!(
                " /Type /XObject /Subtype /Form /BBox [{}] /Matrix [0.001 0 0 0.001 0 0] /Resources <<{} >>",
                drawn.bounds.array(),
                resources(&drawn.images)
            );
            Some(out.text(&attrs, drawn.ink.as_bytes())?)
        };
        instance.artifacts.insert(key, form);
        Ok(form)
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
