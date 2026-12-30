//! ISO 32000-1:2008. Output consumes the selected, already positioned print instructions.
mod equation;
mod font;
mod image;
mod navigation;
pub(crate) mod show;
mod tags;
mod writer;

#[cfg(test)]
mod tests;

use eoc_doc::{OutputPage, PrintedImage, PrintedLine, PrintedRect};
use eoc_model::{EMU_PER_PT, ModelError, ObjectId, Snapshot};
use eoc_render::ImageError;
use eoc_text::{FontId, Fonts, LayoutError};
use font::Subsets;
use navigation::Navigation;
use std::collections::BTreeSet;
use std::fmt::Write;
use tags::Tags;
use writer::{Id, Writer, pt, real, unicode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfError {
    Cancelled,
    ResourceLimit,
    InvalidStructure,
    InvalidPage(u32),
    InvalidText(ObjectId),
    Unsupported(ObjectId),
    UnsupportedLink(ObjectId),
    MissingDestination(ObjectId),
    UnsupportedGlyph {
        font: FontId,
        glyph: u16,
    },
    EmbeddingDenied(FontId),
    Font {
        font: FontId,
        source: LayoutError,
    },
    Image {
        object: ObjectId,
        source: ImageError,
    },
    Model(ModelError),
}

impl From<ModelError> for PdfError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

impl From<std::fmt::Error> for PdfError {
    fn from(_: std::fmt::Error) -> Self {
        Self::ResourceLimit
    }
}

type Result<T> = std::result::Result<T, PdfError>;

fn color([r, g, b]: [u8; 3]) -> String {
    let component = |value: u8| real(f64::from(value) / 255.0);
    format!("{} {} {} rg\n", component(r), component(g), component(b))
}

struct Page {
    id: Id,
    height: i64,
    fonts: BTreeSet<Id>,
    forms: BTreeSet<Id>,
    images: String,
    graphics: String,
    content: String,
    annotations: String,
    parents: Vec<Id>,
}

impl Page {
    fn new(out: &mut Writer<'_>, source: &OutputPage) -> Result<Self> {
        Self::dimensions(out, source.physical, source.width, source.height)
    }

    fn dimensions(out: &mut Writer<'_>, physical: u32, width: i64, height: i64) -> Result<Self> {
        let limits = 1..=14_400 * EMU_PER_PT;
        if physical == 0 || !limits.contains(&width) || !limits.contains(&height) {
            return Err(PdfError::InvalidPage(physical));
        }
        Ok(Self {
            id: out.reserve()?,
            height,
            fonts: BTreeSet::new(),
            forms: BTreeSet::new(),
            images: String::new(),
            graphics: String::new(),
            content: String::new(),
            annotations: String::new(),
            parents: Vec::new(),
        })
    }

    fn begin(
        &mut self,
        out: &mut Writer<'_>,
        tags: &mut Tags,
        role: &str,
        alt: &str,
    ) -> Result<()> {
        let index = self.parents.len();
        self.parents
            .push(tags.mark(out, self.id, index, role, alt)?);
        writeln!(self.content, "/{role} << /MCID {index} >> BDC")?;
        Ok(())
    }

    fn rectangle(&mut self, source: &OutputPage, rect: &PrintedRect) -> Result<()> {
        if rect.x < 0
            || rect.y < 0
            || rect.width <= 0
            || rect.height <= 0
            || rect.width > source.width - rect.x
            || rect.height > source.height - rect.y
        {
            return Err(PdfError::InvalidPage(source.physical));
        }
        self.content.push_str("/Artifact BMC\n");
        self.content.push_str(&color(rect.color));
        writeln!(
            self.content,
            "{} {} {} {} re f\nEMC",
            pt(rect.x),
            pt(self.height - rect.y - rect.height),
            pt(rect.width),
            pt(rect.height)
        )?;
        Ok(())
    }

    fn image(
        &mut self,
        out: &mut Writer<'_>,
        tags: &mut Tags,
        snapshot: &Snapshot,
        fonts: &Fonts,
        source: &OutputPage,
        image: &PrintedImage,
    ) -> Result<()> {
        let Some(placed) = image::place(out, snapshot.model(), fonts, source, image)? else {
            return Ok(());
        };
        write!(self.images, " /Im{} {} 0 R", placed.id, placed.id)?;
        self.begin(out, tags, "Figure", placed.alt)?;
        self.content.push_str(&placed.commands);
        self.content.push_str("EMC\n");
        Ok(())
    }

    fn text(
        &mut self,
        out: &mut Writer<'_>,
        tags: &mut Tags,
        subsets: &mut Subsets<'_>,
        source: &OutputPage,
        item: &PrintedLine,
    ) -> Result<()> {
        let line = &item.line;
        let invalid = PdfError::InvalidText(item.object);
        let value = item.text.get(line.bytes.clone()).ok_or(invalid)?;
        if !line.ruby.is_empty() || line.clusters.iter().any(|c| c.sideways) {
            return Err(PdfError::Unsupported(item.object));
        }
        if item.x < 0
            || line.advance < 0
            || line.advance > source.width - item.x
            || line.thickness <= 0
            || line.thickness > self.height
            || !(0..=self.height).contains(&item.baseline)
        {
            return Err(invalid);
        }
        if line.clusters.is_empty() {
            return if value.is_empty() {
                Ok(())
            } else {
                Err(invalid)
            };
        }
        if item.repeated {
            // ISO 32000-1 §14.8.2.2. Only the first occurrence belongs to the reading order.
            self.content
                .push_str("/Artifact << /Type /Pagination /Subtype /Header >> BDC\n");
        } else {
            self.begin(out, tags, "P", "")?;
        }
        if item.clip {
            let (bottom, top) = self.line_band(item)?;
            if bottom < 0 || top > self.height {
                return Err(invalid);
            }
            // Clip vertically across the entire line, including overhangs between styled runs.
            writeln!(
                self.content,
                "q\n0 {} {} {} re W n",
                pt(bottom),
                pt(source.width),
                pt(line.thickness)
            )?;
        }
        self.content.push_str(&color(item.color));
        let rtl = !item.repeated && line.clusters.iter().any(|c| c.rtl);
        if rtl {
            writeln!(
                self.content,
                "/Span << /ActualText <{}> >> BDC",
                unicode(value, true)?
            )?;
        }
        if !item.repeated {
            self.content.push_str("BT\n");
        }
        let mut current = None;
        let y = pt(self.height - item.baseline);
        let mut cursor = line.bytes.start;
        for (index, cluster) in line.clusters.iter().enumerate() {
            if index.is_multiple_of(128) {
                out.check()?;
            }
            if cluster.bytes.start != cursor
                || cluster.bytes.is_empty()
                || cluster.bytes.end > line.bytes.end
                || cluster.size_emu <= 0
                || cluster.x_size_emu <= 0
                || cluster.start < 0
                || cluster.advance < 0
                || cluster.advance > line.advance - cluster.start
            {
                return Err(invalid);
            }
            let text = item.text.get(cluster.bytes.clone()).ok_or(invalid)?;
            let x = pt(item.x + cluster.start);
            cursor = cluster.bytes.end;
            if item.repeated {
                if let Some(id) = subsets.artifact(out, cluster, text, &item.issues)? {
                    self.forms.insert(id);
                    writeln!(
                        self.content,
                        "q {} 0 0 {} {x} {y} cm /G{id} Do Q",
                        pt(cluster.x_size_emu),
                        pt(cluster.size_emu)
                    )?;
                }
                continue;
            }
            let code = subsets.code(out, cluster, text, &item.issues)?;
            if current != Some(code.font) {
                self.fonts.insert(code.font);
                writeln!(self.content, "/F{} 1 Tf", code.font)?;
                current = Some(code.font);
            }
            writeln!(
                self.content,
                "{} 0 0 {} {x} {y} Tm <{:02X}> Tj",
                pt(cluster.x_size_emu),
                pt(cluster.size_emu),
                code.byte
            )?;
        }
        if cursor != line.bytes.end {
            return Err(invalid);
        }
        if !item.repeated {
            self.content.push_str("ET\n");
        }
        if rtl {
            self.content.push_str("EMC\n");
        }
        if item.clip {
            self.content.push_str("Q\n");
        }
        self.content.push_str("EMC\n");
        Ok(())
    }

    fn line_band(&self, item: &PrintedLine) -> Result<(i64, i64)> {
        let invalid = PdfError::InvalidText(item.object);
        let top = self
            .height
            .checked_sub(item.baseline)
            .and_then(|y| y.checked_add(item.line.ascent))
            .ok_or(invalid)?;
        let bottom = top.checked_sub(item.line.thickness).ok_or(invalid)?;
        Ok((bottom, top))
    }

    fn write(self, out: &mut Writer<'_>, tags: &mut Tags, parent: Id, width: i64) -> Result<()> {
        let mut fonts = String::new();
        for font in self.fonts {
            write!(fonts, " /F{font} {font} 0 R")?;
        }
        let mut xobjects = self.images;
        for id in self.forms {
            write!(xobjects, " /G{id} {id} 0 R")?;
        }
        let mut parents = String::new();
        for id in self.parents {
            write!(parents, " {id} 0 R")?;
        }
        let index = tags.parent(&format!("[{parents} ]"))?;
        let content = out.stream("", self.content.as_bytes())?;
        out.object(
            self.id,
            &format!(
                "<< /Type /Page /Parent {parent} 0 R /MediaBox [0 0 {} {}] \
             /Resources << /Font <<{fonts} >> /XObject <<{} >>{} >> \
             /StructParents {index} /Tabs /S /Annots [{} ] /Contents {content} 0 R >>",
                pt(width),
                pt(self.height),
                xobjects,
                self.graphics,
                self.annotations
            ),
        )
    }
}

pub(super) fn encode(
    snapshot: &Snapshot,
    fonts: &Fonts,
    pages: &[&OutputPage],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>> {
    let mut out = Writer::new(cancelled)?;
    if pages.is_empty() {
        return Err(PdfError::InvalidStructure);
    }
    let catalog = out.reserve()?;
    let tree = out.reserve()?;
    let mut subsets = Subsets::new(fonts);
    let mut tags = Tags::new(&mut out)?;
    let mut navigation = Navigation::new(snapshot.model());
    let order = equation::order(&mut out, snapshot.model(), pages)?;
    let mut kids = String::new();
    for &source in pages {
        out.check()?;
        let mut page = Page::new(&mut out, source)?;
        write!(kids, " {} 0 R", page.id)?;
        for image in source.images.iter().filter(|p| p.behind) {
            page.image(&mut out, &mut tags, snapshot, fonts, source, image)?;
        }
        for rect in &source.rects {
            out.check()?;
            page.rectangle(source, rect)?;
        }
        let mut equations = source.equations.iter().peekable();
        for line in &source.lines {
            out.check()?;
            while let Some(item) =
                equations.next_if(|item| order.get(&item.object) < order.get(&line.object))
            {
                page.equation(
                    &mut out,
                    &mut tags,
                    &mut subsets,
                    source,
                    item,
                    snapshot.model(),
                )?;
            }
            page.text(&mut out, &mut tags, &mut subsets, source, line)?;
            if !line.repeated {
                navigation.line(&mut out, &mut tags, &mut page, line)?;
            }
        }
        for item in equations {
            page.equation(
                &mut out,
                &mut tags,
                &mut subsets,
                source,
                item,
                snapshot.model(),
            )?;
        }
        for image in source.images.iter().filter(|p| !p.behind) {
            page.image(&mut out, &mut tags, snapshot, fonts, source, image)?;
        }
        page.write(&mut out, &mut tags, tree, source.width)?;
    }
    subsets.write(&mut out)?;
    let links = navigation.write(&mut out)?;
    let structure = tags.finish(&mut out)?;
    out.object(
        tree,
        &format!("<< /Type /Pages /Kids [{kids} ] /Count {} >>", pages.len()),
    )?;
    out.object(catalog, &format!(
        "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> /StructTreeRoot {structure} 0 R{links} >>"
    ))?;
    out.finish(catalog)
}
