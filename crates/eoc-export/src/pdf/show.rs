use super::picture_fill::Area;
use super::shaped::{Shaped, spoken};
use super::vector::{Brush, Paints};
use super::*;
use crate::show::{
    Line, Output, Page as Sheet, Placement,
    scene::{Ink, Item, format_at},
};
use crate::structure::{Role, Tree};
use content::Body;
use eoc_model::{Effects, Object, Shape, SlideId, SlideSize, TextFormat};
use eoc_render::{CastShadow, EffectPicture};
use eoc_text::{Cluster, FontIssue, FontIssueKind};
use std::collections::BTreeMap;
use std::sync::Arc;

mod content;
mod shape;
mod structured;

struct Painter<'a, 'f> {
    out: Writer<'a>,
    tags: Tags,
    subsets: Subsets<'f>,
    paints: Paints,
    destinations: BTreeMap<SlideId, String>,
    names: BTreeMap<SlideId, String>,
    base: Option<Arc<str>>,
    sections: BTreeMap<SlideId, Node>,
    annotations: BTreeMap<SlideId, (Arc<str>, usize, Node)>,
    sequence: usize,
    missing: Vec<ObjectId>,
}

fn size(value: SlideSize) -> [i64; 2] {
    [value.width_emu as i64, value.height_emu as i64]
}

fn highlights(page: &mut Page, data: &Line, formats: &[TextFormat]) -> Result<()> {
    let line = &data.line;
    let top = pt(data.baseline - line.ascent + line.offset);
    let height = pt(line.thickness);
    for c in &line.clusters {
        if c.advance <= 0 || c.graphemes.is_empty() {
            continue;
        }
        let from = formats.partition_point(|f| f.bytes.end <= c.bytes.start);
        let runs = &formats[from..];
        if !runs
            .iter()
            .take_while(|f| f.bytes.start < c.bytes.end)
            .any(|f| f.format.highlight_rgb.is_some())
        {
            continue;
        }
        let text = data
            .text
            .get(c.bytes.clone())
            .ok_or(PdfError::InvalidStructure)?;
        let count = c.graphemes.len();
        let width = c.advance as f64 / count as f64;
        for edge in eoc_text::boundaries(text).take(count) {
            let Some(rgb) =
                format_at(runs, c.bytes.start + edge.utf8).and_then(|f| f.highlight_rgb)
            else {
                continue;
            };
            let index = if c.rtl {
                count - edge.grapheme - 1
            } else {
                edge.grapheme
            };
            let x = points(data.x as f64 + c.start as f64 + width * index as f64);
            writeln!(
                page.content,
                "/Artifact BMC\n{}{x} {top} {} {height} re f\nEMC",
                color(rgb),
                points(width)
            )?;
        }
    }
    Ok(())
}

/// Draws a picture between its first corner, the end of its first row and the start of its last.
fn placed([first, across, down]: [eoc_render::Point; 3], id: Id) -> String {
    let matrix = [
        across.x - first.x,
        across.y - first.y,
        first.x - down.x,
        first.y - down.y,
        down.x,
        down.y,
    ];
    let [a, b, c, d, e, f] = matrix.map(points);
    format!("{a} {b} {c} {d} {e} {f} cm\n/Im{id} Do\n")
}

impl<'a, 'f> Painter<'a, 'f> {
    fn brush(&mut self) -> Brush<'_, 'a, 'f> {
        Brush {
            out: &mut self.out,
            tags: &mut self.tags,
            subsets: &mut self.subsets,
            paints: &mut self.paints,
            base: self.base.as_ref(),
        }
    }
}

impl Painter<'_, '_> {
    fn background(
        &mut self,
        page: &mut Page,
        dimensions: SlideSize,
        [r, g, b, a]: [u8; 4],
    ) -> Result<()> {
        let [w, h] = size(dimensions).map(pt);
        page.content.push_str("/Artifact BMC\nq\n");
        self.paints.opacity(page, a)?;
        writeln!(page.content, "{}0 0 {w} {h} re f\nQ\nEMC", color([r, g, b]))?;
        Ok(())
    }

    /// Text without an element belongs to the page layout, not to the slide content.
    fn line(
        &mut self,
        page: &mut Page,
        data: &Line,
        formats: &[TextFormat],
        node: Option<Node>,
    ) -> Result<()> {
        // The output already reports these characters. The PDF writer needs them by line.
        let missing = |cluster: &&Cluster| cluster.glyphs.iter().any(|glyph| glyph.id == 0);
        let mut issues: Vec<_> = (data.line.clusters.iter().filter(missing))
            .map(|cluster| FontIssue {
                bytes: cluster.bytes.clone(),
                kind: FontIssueKind::MissingGlyph,
                requested: None,
                used: cluster.font,
            })
            .collect();
        issues.sort_by_key(|issue| issue.bytes.start);
        let shaped = Shaped {
            text: &data.text,
            line: &data.line,
            x: data.x,
            baseline: data.baseline,
            color: data.color,
            formats,
            issues: &issues,
            rules: eoc_render::LineRules::SLIDE,
        };
        let Some(value) = shaped.value()? else {
            return Ok(());
        };
        self.out.check()?;
        if !formats.is_empty() {
            highlights(page, data, formats)?;
        }
        let own = match node {
            Some(node) => {
                let key = self.next_key();
                page.begin(&mut self.out, &mut self.tags, node, key)?;
                let language = self.tags.tree.get(node).language.clone();
                language.or_else(|| self.base.clone())
            }
            None => {
                page.content
                    .push_str("/Artifact << /Type /Pagination >> BDC\n");
                self.base.clone()
            }
        };
        shaped.paint(&mut self.out, &mut self.subsets, page, value, own.as_ref())?;
        page.content.push_str("EMC\n");
        Ok(())
    }

    fn image(
        &mut self,
        page: &mut Page,
        source: &Output<'_>,
        physical: u32,
        item: &Item,
        parent: Node,
        area: [i64; 4],
    ) -> Result<()> {
        let bounds = item.bounds;
        let (x, y) = (bounds.left_emu, bounds.top_emu);
        let (width, height) = (bounds.width_emu as i64, bounds.height_emu as i64);
        let image = PrintedImage {
            object: item.id,
            x,
            y,
            width,
            height,
            behind: false,
            repeated: false,
            bounds: eoc_doc::WrapRect {
                left: x,
                top: y,
                right: x.checked_add(width).ok_or(PdfError::ResourceLimit)?,
                bottom: y.checked_add(height).ok_or(PdfError::ResourceLimit)?,
            },
        };
        let model = source.snapshot.model();
        let mut style = item.style.clone();
        style.opacity = 255;
        style.effects = Effects::default();
        // It is on the page already.
        style.shadow = None;
        let own = match &item.effects {
            Some(picture) => {
                let id = image::straight(&mut self.out, picture.size, &picture.rgba)?;
                let drawn = placed(picture.corners, id);
                Some((id, format!("q\n{drawn}Q\n")))
            }
            None => image::place_in(
                &mut self.out,
                model,
                source.fonts,
                physical,
                size(source.size),
                &image,
                &style,
            )?
            .map(|placed| {
                let height = pt(source.size.height_emu as i64);
                let drawn = format!("q 1 0 0 -1 0 {height} cm\n");
                (placed.id, drawn + &placed.commands + "Q\n")
            }),
        };
        let Some((drawn_id, drawn)) = own else {
            return Ok(());
        };
        page.picture(drawn_id);
        let key = self.next_key();
        let figure = self.tags.tree.add(parent, Role::Figure, key)?;
        // A poster frame carries the media name here, not a description of the picture.
        let alt = match model.object(item.id)? {
            Object::Drawing(drawing) if model.slide_media(item.id)?.is_none() => {
                match &drawing.shape {
                    Shape::Picture(picture) => picture.alt_text.trim(),
                    _ => "",
                }
            }
            _ => "",
        };
        if alt.is_empty() {
            self.missing.push(item.id);
        } else {
            self.tags.tree.get_mut(figure).alt = Some(alt.to_owned());
        }
        self.tags.bounds(figure, page.height, area);
        page.begin(&mut self.out, &mut self.tags, figure, (0, 0))?;
        page.content.push_str("q\n");
        if item.effects.is_none() {
            self.paints.opacity(page, item.style.opacity)?;
        }
        page.content.push_str(&drawn);
        page.content.push_str("Q\nEMC\n");
        Ok(())
    }

    /// The shadow lies directly below its object.
    fn cast(&mut self, page: &mut Page, shadow: &CastShadow) -> Result<()> {
        let [r, g, b, a] = shadow.rgba;
        let id = image::tinted(&mut self.out, shadow.size, &shadow.coverage, [r, g, b])?;
        page.picture(id);
        page.content.push_str("/Artifact BMC\nq\n");
        self.paints.opacity(page, a)?;
        page.content.push_str(&placed(shadow.corners, id));
        page.content.push_str("Q\nEMC\n");
        Ok(())
    }

    fn effects(&mut self, page: &mut Page, picture: &EffectPicture) -> Result<()> {
        let id = image::straight(&mut self.out, picture.size, &picture.rgba)?;
        page.picture(id);
        let drawn = placed(picture.corners, id);
        page.content
            .push_str(&format!("/Artifact BMC\nq\n{drawn}Q\nEMC\n"));
        Ok(())
    }

    fn link(
        &mut self,
        page: &mut Page,
        source: &Output<'_>,
        position: Placement,
        item: &Item,
        node: Node,
    ) -> Result<()> {
        let Some(target) = item.link else {
            return Ok(());
        };
        let (Some(destination), Some(name)) =
            (self.destinations.get(&target), self.names.get(&target))
        else {
            return Ok(());
        };
        let rect = if matches!(item.ink, Ink::Structured(_)) {
            item.bounds
        } else {
            source.snapshot.model().slide_geometry(item.id)?.bounds
        };
        let pos = position.bounds;
        let [w, h] = size(source.size);
        let x = |value: i64| {
            points(pos.left_emu as f64 + value.clamp(0, w) as f64 * pos.width_emu as f64 / w as f64)
        };
        let y = |value: i64| {
            points(
                (page.height - pos.top_emu) as f64
                    - value.clamp(0, h) as f64 * pos.height_emu as f64 / h as f64,
            )
        };
        let x1 = x(rect.left_emu);
        let y2 = y(rect.top_emu);
        let x2 = x(rect.left_emu.saturating_add_unsigned(rect.width_emu));
        let y1 = y(rect.top_emu.saturating_add_unsigned(rect.height_emu));
        if x1 == x2 || y1 == y2 {
            return Err(PdfError::UnsupportedLink(item.id));
        }
        let annotation = self.out.reserve()?;
        let parent = self.tags.link(&mut self.out, page.id, node, annotation)?;
        self.out.object(annotation,&format!(
            "<< /Type /Annot /Subtype /Link /Rect [{x1} {y1} {x2} {y2}] /Border [0 0 0] /Dest {destination} /StructParent {parent} /F 4 /Contents <{}> >>",
            unicode(name, true)?
        ))?;
        write!(page.annotations, " {annotation} 0 R")?;
        Ok(())
    }

    fn surface(
        &mut self,
        page: &mut Page,
        size: SlideSize,
        fill: &eoc_model::Fill,
        physical: u32,
        fonts: &Fonts,
    ) -> Result<()> {
        if let eoc_model::Fill::Solid(rgba) = fill {
            return self.background(page, size, *rgba);
        }
        let invalid = PdfError::InvalidPage(physical);
        if let eoc_model::Fill::Picture(picture) = fill {
            page.content.push_str("/Artifact BMC\nq\n");
            self.paints.opacity(page, picture.alpha)?;
            let area = Area {
                size: [size.width_emu, size.height_emu],
                angle: 0,
                flips: [false; 2],
                place: [1., 0., 0., 1., 0., 0.],
            };
            self.paints
                .pictured(&mut self.out, page, picture, &area, fonts, invalid)?;
            page.content.push_str("Q\nEMC\n");
            return Ok(());
        }
        if matches!(fill, eoc_model::Fill::Pattern { .. }) {
            page.content.push_str("/Artifact BMC\nq\n");
            self.paints
                .pattern(&mut self.out, page, fill, 255, invalid)?;
            let [w, h] = [size.width_emu, size.height_emu].map(|v| pt(v as i64));
            writeln!(page.content, "0 0 {w} {h} re f\nQ\nEMC")?;
            return Ok(());
        }
        let paint = crate::show::gradient::Gradient::new(fill, [size.width_emu, size.height_emu])
            .ok_or(invalid)?;
        page.content.push_str("/Artifact BMC\nq\n");
        self.paints
            .gradient(&mut self.out, page, paint, 255, invalid)?;
        page.content.push_str("Q\nEMC\n");
        Ok(())
    }

    fn paint(
        &mut self,
        page: &mut Page,
        source: &Output<'_>,
        sheet: &Sheet,
        physical: u32,
    ) -> Result<()> {
        writeln!(page.content, "q 1 0 0 -1 0 {} cm", pt(page.height))?;
        if let Some([r, g, b]) = sheet.background {
            self.background(page, sheet.size, [r, g, b, 255])?;
        }
        for line in &sheet.header {
            self.line(page, line, &[], None)?;
        }
        for &position in &sheet.slides {
            self.out.check()?;
            let scene = &source.scenes[&position.slide];
            let section = self.section(position.slide)?;
            let rect = position.bounds;
            let [w, h] = size(source.size);
            writeln!(
                page.content,
                "q {} 0 0 {} {} {} cm\n0 0 {} {} re W n",
                real(rect.width_emu as f64 / w as f64),
                real(rect.height_emu as f64 / h as f64),
                pt(rect.left_emu),
                pt(rect.top_emu),
                pt(w),
                pt(h)
            )?;
            let point = |emu: i64| emu as f64 / eoc_model::EMU_PER_PT as f64;
            self.paints.slide = [
                rect.width_emu as f64 / w as f64,
                rect.height_emu as f64 / h as f64,
                point(rect.left_emu),
                point(page.height - rect.top_emu),
            ];
            if let Some(bg) = &scene.background {
                self.surface(page, source.size, bg, physical, source.fonts)?;
            }
            for field in &scene.fields {
                self.out.check()?;
                let b = field.bounds;
                let size = SlideSize {
                    width_emu: b.width_emu,
                    height_emu: b.height_emu,
                };
                writeln!(
                    page.content,
                    "q 1 0 0 1 {} {} cm\n0 0 {} {} re W n",
                    pt(b.left_emu),
                    pt(b.top_emu),
                    pt(b.width_emu as i64),
                    pt(b.height_emu as i64)
                )?;
                if let Some(fill) = &field.content.style.fill {
                    self.surface(page, size, fill, physical, source.fonts)?;
                }
                self.rows(page, &field.lines, [b.width_emu, b.height_emu], 255, None)?;
                page.content.push_str("Q\n");
            }
            for item in &scene.items {
                self.out.check()?;
                let area = content::placed(position, source.size, item.bounds);
                let linked = item
                    .link
                    .is_some_and(|id| self.destinations.contains_key(&id));
                let parent = if linked {
                    let key = self.next_key();
                    self.tags.tree.add(section, Role::Link, key)?
                } else {
                    section
                };
                if let Some(shadow) = &item.shadow {
                    self.cast(page, shadow)?;
                }
                if let Some(picture) = item
                    .effects
                    .as_ref()
                    .filter(|_| !matches!(item.ink, Ink::Picture))
                {
                    self.effects(page, picture)?;
                }
                match &item.ink {
                    Ink::Picture => self.image(page, source, physical, item, parent, area)?,
                    Ink::Structured(data) => {
                        self.structured(page, source, item, data, parent, area)?;
                    }
                    Ink::Group => {}
                    _ => {
                        let level = content::heading(content::placeholder(source, item.id)?);
                        self.shape(page, item, Body::new(parent, level), source.fonts)?;
                    }
                }
                self.link(page, source, position, item, parent)?;
            }
            page.content.push_str("Q\n");
            if let Some(lines) = sheet.annotations.get(&position.slide) {
                for line in lines {
                    self.annotation(page, position.slide, line)?;
                }
            }
        }
        // A hidden slide image leaves only the notes or comments on this sheet.
        for (id, lines) in &sheet.annotations {
            if sheet.slides.iter().any(|p| p.slide == *id) {
                continue;
            }
            for line in lines {
                self.annotation(page, *id, line)?;
            }
        }
        for line in &sheet.footer {
            self.line(page, line, &[], None)?;
        }
        page.content.push_str("Q\n");
        self.paints.finish(page)
    }
}

pub(crate) fn encode(
    source: &Output<'_>,
    options: &PdfOptions,
    uses: &RefCell<FontUses>,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<PdfFile> {
    let mut out = Writer::new(cancelled)?;
    out.pictures_as = options.pictures;
    let base = options.language(source.snapshot.model())?;
    let mut book = Book::new(&mut out)?;
    let tags = Tags::new(&mut out, Tree::new())?;
    let mut destinations = BTreeMap::new();
    let mut names = BTreeMap::new();
    let mut entries = Vec::new();
    let mut pages = Vec::new();
    for (i, sheet) in source.pages.iter().enumerate() {
        out.check()?;
        let [w, h] = size(sheet.size);
        let physical = u32::try_from(i + 1).map_err(|_| PdfError::ResourceLimit)?;
        let page = Page::dimensions(&mut out, physical, w, h)?;
        book.add(&page)?;
        let mut heading = None;
        for position in &sheet.slides {
            let x = pt(position.bounds.left_emu);
            let y = pt(h - position.bounds.top_emu);
            let destination = format!("[{} 0 R /XYZ {x} {y} null]", page.id);
            let title = content::title(source, &source.scenes[&position.slide])?;
            let name = title.unwrap_or_else(|| physical.to_string());
            if heading.is_none() {
                heading = Some(name.clone());
            }
            names.insert(position.slide, name);
            destinations.insert(position.slide, destination);
        }
        entries.push(navigation::Bookmark {
            title: heading.unwrap_or_else(|| physical.to_string()),
            destination: format!("[{} 0 R /Fit]", page.id),
            level: 1,
        });
        pages.push(page);
    }
    book.outline = navigation::outline(&mut out, entries)?;
    let mut painter = Painter {
        out,
        tags,
        subsets: Subsets::new(source.fonts, uses),
        paints: Paints::default(),
        destinations,
        names,
        base: base.clone(),
        sections: BTreeMap::new(),
        annotations: BTreeMap::new(),
        sequence: 0,
        missing: Vec::new(),
    };
    for (i, (sheet, mut page)) in source.pages.iter().zip(pages).enumerate() {
        painter.subsets.turn((i + 1) as u32);
        painter.paint(&mut page, source, sheet, (i + 1) as u32)?;
        page.write(
            &mut painter.out,
            &mut painter.tags,
            book.tree,
            sheet.size.width_emu as i64,
        )?;
    }
    let mut out = painter.out;
    painter.subsets.write(&mut out)?;
    book.missing = painter.missing;
    book.finish(out, painter.tags, options, base.as_deref())
}
