//! ISO 32000-1:2008. Output consumes the selected, already positioned print instructions.
mod equation;
mod font;
mod gradient;
mod grid;
mod image;
mod metadata;
mod navigation;
mod pattern;
mod picture_fill;
mod shaped;
pub(crate) mod sheet;
pub(crate) mod show;
mod tags;
mod vector;
mod writer;

#[cfg(test)]
mod tests;

use crate::structure::{
    Key, Node, TreeError,
    document::{LineTags, Tagged, build},
};
use eoc_doc::{OutputPage, PrintedImage, PrintedLine, PrintedRect, Turn};
use eoc_model::{EMU_PER_PT, ModelError, ObjectId, Snapshot};
use eoc_render::ImageError;
use eoc_text::{FontId, Fonts, LayoutError};
use font::Subsets;
pub(crate) use font::{FontUses, embeddable, tracked};
pub use metadata::{PdfFile, PdfOptions, PdfPictures, PdfProperties, PdfReport, PdfTime};
use navigation::Navigation;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::fmt::Write;
use std::ops::Range;
use tags::Tags;
use writer::{Id, Writer, pt, real, unicode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PdfError {
    Cancelled,
    ResourceLimit,
    InvalidStructure,
    /// The requested document language is not a BCP 47 tag.
    InvalidLanguage,
    /// A property has a character or date with no PDF representation.
    InvalidProperty,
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

impl From<TreeError> for PdfError {
    fn from(error: TreeError) -> Self {
        match error {
            TreeError::Cancelled => Self::Cancelled,
            TreeError::Limit => Self::ResourceLimit,
            TreeError::Model(error) => Self::Model(error),
        }
    }
}

impl From<std::fmt::Error> for PdfError {
    fn from(_: std::fmt::Error) -> Self {
        Self::ResourceLimit
    }
}

type Result<T> = std::result::Result<T, PdfError>;

/// Cosine and sine of the angle of a line, which PDF counts against the clock.
fn direction(turn: Turn) -> (i64, i64) {
    match turn {
        Turn::None => (1, 0),
        Turn::Clockwise => (0, -1),
        Turn::Counterclockwise => (0, 1),
    }
}

fn color([r, g, b]: [u8; 3]) -> String {
    let component = |value: u8| real(f64::from(value) / 255.0);
    format!("{} {} {} rg\n", component(r), component(g), component(b))
}

fn points(emu: f64) -> String {
    real(emu / EMU_PER_PT as f64)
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

    /// Names a picture among the resources of this page, once.
    fn picture(&mut self, id: Id) {
        let entry = format!(" /Im{id} {id} 0 R");
        if !self.images.contains(&entry) {
            self.images.push_str(&entry);
        }
    }

    fn begin(&mut self, out: &mut Writer<'_>, tags: &mut Tags, node: Node, key: Key) -> Result<()> {
        let index = self.parents.len();
        let (id, role) = tags.mark(out, self.id, index, node, key)?;
        self.parents.push(id);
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
        let [x, y, width, height] = grid::rectangle(rect, [source.width, self.height]).map(pt);
        writeln!(self.content, "{x} {y} {width} {height} re f\nEMC")?;
        Ok(())
    }

    fn image(
        &mut self,
        out: &mut Writer<'_>,
        tags: &mut Tags,
        snapshot: &Snapshot,
        fonts: &Fonts,
        source: &OutputPage,
        (image, (node, key)): (&PrintedImage, (Node, Key)),
    ) -> Result<bool> {
        let Some(placed) = image::place(out, snapshot.model(), fonts, source, image)? else {
            return Ok(false);
        };
        self.picture(placed.id);
        let [left, right] =
            [image.bounds.left, image.bounds.right].map(|x| x.clamp(0, source.width));
        let [top, bottom] =
            [image.bounds.top, image.bounds.bottom].map(|y| y.clamp(0, source.height));
        tags.bounds(node, self.height, [left, top, right - left, bottom - top]);
        self.begin(out, tags, node, key)?;
        self.content.push_str(&placed.commands);
        self.content.push_str("EMC\n");
        Ok(true)
    }

    fn text(
        &mut self,
        out: &mut Writer<'_>,
        tags: &mut Tags,
        subsets: &mut Subsets<'_>,
        source: &OutputPage,
        item: &PrintedLine,
        role: &LineTags,
    ) -> Result<()> {
        let line = &item.line;
        let invalid = PdfError::InvalidText(item.object);
        let value = item.text.get(line.bytes.clone()).ok_or(invalid)?;
        if !line.ruby.is_empty() || line.clusters.iter().any(|c| c.sideways) {
            return Err(PdfError::Unsupported(item.object));
        }
        // The page box cuts off what reaches beyond the sides, and the page names it as overflow.
        if line.advance < 0
            || line.thickness <= 0
            || line.thickness > self.height.max(source.width)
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
        if item.clip && item.turn == Turn::None {
            let (bottom, top) = self.line_band(item)?;
            if bottom < 0 || top > self.height {
                return Err(invalid);
            }
        }
        self.rules(source, item)?;
        let rtl = line.clusters.iter().any(|c| c.rtl);
        let segments = match role {
            LineTags::Repeated => {
                // ISO 32000-1 §14.8.2.2. Only the first occurrence belongs to the reading order.
                self.content
                    .push_str("/Artifact << /Type /Pagination /Subtype /Header >> BDC\n");
                self.run(out, subsets, source, item, 0..line.clusters.len(), None)?;
                self.content.push_str("EMC\n");
                return Ok(());
            }
            LineTags::Running { header } => {
                let kind = if *header { "Header" } else { "Footer" };
                writeln!(
                    self.content,
                    "/Artifact << /Type /Pagination /Subtype /{kind} >> BDC"
                )?;
                let actual = rtl.then_some(value);
                self.run(out, subsets, source, item, 0..line.clusters.len(), actual)?;
                self.content.push_str("EMC\n");
                return Ok(());
            }
            LineTags::Content(segments) => segments,
        };
        let mut next = 0;
        for segment in segments {
            if segment.clusters.start != next {
                return Err(PdfError::InvalidStructure);
            }
            next = segment.clusters.end;
        }
        if next != line.clusters.len() {
            return Err(PdfError::InvalidStructure);
        }
        // One replacement text covers the visual line even when a link divides it.
        let divided = rtl && segments.len() > 1;
        if divided {
            writeln!(
                self.content,
                "/Span << /ActualText <{}> >> BDC",
                unicode(value, true)?
            )?;
        }
        for segment in segments {
            self.begin(out, tags, segment.node, segment.key)?;
            if let Some(language) = &segment.language {
                writeln!(self.content, "/Span << /Lang ({language}) >> BDC")?;
            }
            let actual = (rtl && !divided).then_some(value);
            self.run(out, subsets, source, item, segment.clusters.clone(), actual)?;
            if segment.language.is_some() {
                self.content.push_str("EMC\n");
            }
            self.content.push_str("EMC\n");
        }
        if divided {
            self.content.push_str("EMC\n");
        }
        Ok(())
    }

    /// Underlines and strikes, which are no content of their own.
    fn rules(&mut self, source: &OutputPage, item: &PrintedLine) -> Result<()> {
        if item.rules.is_empty() {
            return Ok(());
        }
        self.content.push_str("/Artifact BMC\nq\n");
        if item.clip {
            self.clip_line(source, item)?;
        }
        let point = EMU_PER_PT as f64;
        let (cos, sin) = direction(item.turn);
        let (cos, sin) = (cos as f64, sin as f64);
        for rule in item.rules.iter() {
            self.content
                .push_str(&color(rule.rgb.unwrap_or(item.color)));
            for (index, [along, rise]) in rule.corners.iter().enumerate() {
                let (right, up) = (along * cos - rise * sin, along * sin + rise * cos);
                let x = real((item.x as f64 + right) / point);
                let y =
                    real(((self.height - grid::baseline(item, self.height)) as f64 + up) / point);
                let step = if index == 0 { "m" } else { "l" };
                writeln!(self.content, "{x} {y} {step}")?;
            }
            self.content.push_str("h f\n");
        }
        self.content.push_str("Q\nEMC\n");
        Ok(())
    }

    fn run(
        &mut self,
        out: &mut Writer<'_>,
        subsets: &mut Subsets<'_>,
        source: &OutputPage,
        item: &PrintedLine,
        clusters: Range<usize>,
        actual: Option<&str>,
    ) -> Result<()> {
        let line = &item.line;
        let invalid = PdfError::InvalidText(item.object);
        let whole = clusters.end == line.clusters.len();
        let mut cursor = match clusters.start.checked_sub(1) {
            Some(previous) => line.clusters[previous].bytes.end,
            None => line.bytes.start,
        };
        if item.clip {
            self.content.push_str("q\n");
            self.clip_line(source, item)?;
        }
        self.content.push_str(&color(item.color));
        if let Some(value) = actual {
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
        let (cos, sin) = direction(item.turn);
        let down = grid::baseline(item, self.height) - item.baseline;
        let widths = line.clusters.iter().map(|cluster| subsets.width(cluster));
        let widths = widths.collect::<Result<Vec<_>>>()?;
        let starts = grid::starts(item, &widths, source.width);
        let placed = line.clusters[clusters.clone()]
            .iter()
            .zip(&starts[clusters]);
        for (index, (cluster, &start)) in placed.enumerate() {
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
            let (x, y) = item.on_page(start, item.baseline);
            let (x, y) = (pt(x), pt(self.height - y - down));
            let [wide, high] =
                [cluster.x_size_emu, cluster.size_emu].map(|emu| grid::size(item, emu));
            let matrix = [wide * cos, wide * sin, -high * sin, high * cos].map(pt);
            let [a, b, c, d] = matrix;
            cursor = cluster.bytes.end;
            if item.repeated {
                if let Some(id) = subsets.artifact(out, cluster, text, &item.issues)? {
                    self.forms.insert(id);
                    writeln!(self.content, "q {a} {b} {c} {d} {x} {y} cm /G{id} Do Q")?;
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
                "{a} {b} {c} {d} {x} {y} Tm <{:02X}> Tj",
                code.byte
            )?;
        }
        if whole && cursor != line.bytes.end {
            return Err(invalid);
        }
        if !item.repeated {
            self.content.push_str("ET\n");
        }
        if actual.is_some() {
            self.content.push_str("EMC\n");
        }
        if item.clip {
            self.content.push_str("Q\n");
        }
        Ok(())
    }

    /// Clips across the entire line, including overhangs between styled runs.
    fn clip_line(&mut self, source: &OutputPage, item: &PrintedLine) -> Result<()> {
        let b = item.bounds();
        let area = if item.turn == Turn::None {
            let (bottom, _) = self.line_band(item)?;
            [0, bottom, source.width, item.line.thickness]
        } else {
            [b.left, 0, b.right - b.left, self.height]
        };
        let [x, y, width, height] = area.map(pt);
        writeln!(self.content, "{x} {y} {width} {height} re W n")?;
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
        let content = out.text("", self.content.as_bytes())?;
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

/// The page tree and the catalog that every kind of document ends with.
struct Book {
    catalog: Id,
    tree: Id,
    kids: String,
    count: usize,
    outline: String,
    /// Printed figures without alternative text, in paint order.
    missing: Vec<ObjectId>,
}

impl Book {
    fn new(out: &mut Writer<'_>) -> Result<Self> {
        Ok(Self {
            catalog: out.reserve()?,
            tree: out.reserve()?,
            kids: String::new(),
            count: 0,
            outline: String::new(),
            missing: Vec::new(),
        })
    }

    fn add(&mut self, page: &Page) -> Result<()> {
        write!(self.kids, " {} 0 R", page.id)?;
        self.count += 1;
        Ok(())
    }

    fn finish(
        self,
        mut out: Writer<'_>,
        tags: Tags,
        options: &PdfOptions,
        language: Option<&str>,
    ) -> Result<PdfFile> {
        let Self {
            catalog,
            tree,
            kids,
            count,
            outline,
            missing,
        } = self;
        let structure = tags.finish(&mut out)?;
        let entries = metadata::write(&mut out, &options.properties, language)?;
        out.object(
            tree,
            &format!("<< /Type /Pages /Kids [{kids} ] /Count {count} >>"),
        )?;
        out.object(catalog, &format!(
            "<< /Type /Catalog /Pages {tree} 0 R /MarkInfo << /Marked true >> /StructTreeRoot {structure} 0 R{outline}{} >>",
            entries.catalog
        ))?;
        let title = options.properties.title.as_deref().unwrap_or_default();
        Ok(PdfFile {
            bytes: out.finish(catalog, entries.info)?,
            report: PdfReport {
                missing_title: title.trim().is_empty(),
                missing_language: language.is_none(),
                missing_alternatives: missing,
            },
        })
    }
}

pub(super) fn encode(
    snapshot: &Snapshot,
    fonts: &Fonts,
    pages: &[&OutputPage],
    options: &PdfOptions,
    uses: &RefCell<FontUses>,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<PdfFile> {
    let mut out = Writer::new(cancelled)?;
    out.pictures_as = options.pictures;
    if pages.is_empty() {
        return Err(PdfError::InvalidStructure);
    }
    let model = snapshot.model();
    let language = options.language(model)?;
    let Tagged {
        tree: content,
        pages: roles,
        links,
        headings,
    } = build(model, pages, language.clone(), out.cancelled())?;
    let mut book = Book::new(&mut out)?;
    let mut subsets = Subsets::new(fonts, uses);
    let mut tags = Tags::new(&mut out, content)?;
    let mut navigation = Navigation::new(model, links, headings);
    let order = equation::order(&mut out, model, pages)?;
    for (&source, roles) in pages.iter().zip(&roles) {
        out.check()?;
        subsets.turn(source.physical);
        let mut page = Page::new(&mut out, source)?;
        book.add(&page)?;
        let mut images = |behind, page: &mut Page, out: &mut Writer<'_>, tags: &mut Tags| {
            for (image, &role) in source
                .images
                .iter()
                .zip(&roles.images)
                .filter(|(image, _)| image.behind == behind)
            {
                if page.image(out, tags, snapshot, fonts, source, (image, role))?
                    && tags.tree.get(role.0).alt.is_none()
                {
                    book.missing.push(image.object);
                }
            }
            Ok::<_, PdfError>(())
        };
        images(true, &mut page, &mut out, &mut tags)?;
        for rect in &source.rects {
            out.check()?;
            page.rectangle(source, rect)?;
        }
        for rect in crate::placeholders(snapshot, source, false) {
            page.rectangle(source, &rect)?;
        }
        let mut equations = source.equations.iter().zip(&roles.equations).peekable();
        for (line, role) in source.lines.iter().zip(&roles.lines) {
            out.check()?;
            while let Some((item, &role)) =
                equations.next_if(|(item, _)| order.get(&item.object) < order.get(&line.object))
            {
                page.equation(&mut out, &mut tags, &mut subsets, source, item, role)?;
            }
            page.text(&mut out, &mut tags, &mut subsets, source, line, role)?;
            if !line.repeated {
                navigation.line(&mut out, &mut tags, &mut page, line)?;
            }
        }
        for (item, &role) in equations {
            page.equation(&mut out, &mut tags, &mut subsets, source, item, role)?;
        }
        images(false, &mut page, &mut out, &mut tags)?;
        page.write(&mut out, &mut tags, book.tree, source.width)?;
    }
    subsets.write(&mut out)?;
    book.outline = navigation.write(&mut out)?;
    book.finish(out, tags, options, language.as_deref())
}
