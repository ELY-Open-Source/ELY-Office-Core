use super::*;
use crate::show::{
    Line, Output, Page as Sheet, Placement,
    scene::{Ink, Item, format_at},
};
use eoc_model::{SlideId, SlideSize, TextFormat};
use std::collections::BTreeMap;

mod gradient;
mod shape;
mod structured;

struct Painter<'a, 'f> {
    out: Writer<'a>,
    tags: Tags,
    subsets: Subsets<'f>,
    alpha: BTreeSet<u8>,
    shadings: String,
    destinations: BTreeMap<SlideId, String>,
}

fn points(emu: f64) -> String {
    real(emu / EMU_PER_PT as f64)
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

impl Painter<'_, '_> {
    fn opacity(&mut self, page: &mut Page, value: u8) -> Result<()> {
        if value != 255 {
            self.alpha.insert(value);
            writeln!(page.content, "/A{value} gs")?;
        }
        Ok(())
    }

    fn background(
        &mut self,
        page: &mut Page,
        dimensions: SlideSize,
        [r, g, b, a]: [u8; 4],
    ) -> Result<()> {
        let [w, h] = size(dimensions).map(pt);
        page.content.push_str("/Artifact BMC\nq\n");
        self.opacity(page, a)?;
        writeln!(page.content, "{}0 0 {w} {h} re f\nQ\nEMC", color([r, g, b]))?;
        Ok(())
    }

    fn line(&mut self, page: &mut Page, data: &Line, formats: &[TextFormat]) -> Result<()> {
        let line = &data.line;
        let value = data
            .text
            .get(line.bytes.clone())
            .ok_or(PdfError::InvalidStructure)?;
        if value.is_empty() {
            return Ok(());
        }
        if line.clusters.is_empty()
            || !line.ruby.is_empty()
            || line.clusters.iter().any(|c| c.sideways)
        {
            return Err(PdfError::InvalidStructure);
        }
        self.out.check()?;
        if !formats.is_empty() {
            highlights(page, data, formats)?;
        }
        page.begin(&mut self.out, &mut self.tags, "P", "")?;
        writeln!(
            page.content,
            "/Span << /ActualText <{}> >> BDC\nBT",
            unicode(value, true)?
        )?;
        let mut previous = None;
        let mut rgb = None;
        let y = pt(data.baseline);
        for (i, c) in line.clusters.iter().enumerate() {
            if i.is_multiple_of(128) {
                self.out.check()?;
            }
            let text = data
                .text
                .get(c.bytes.clone())
                .ok_or(PdfError::InvalidStructure)?;
            let code = self.subsets.code(&mut self.out, c, text, &[])?;
            let ink = format_at(formats, c.bytes.start)
                .and_then(|f| f.color_rgb)
                .unwrap_or(data.color);
            if rgb != Some(ink) {
                rgb = Some(ink);
                page.content.push_str(&color(ink));
            }
            if previous != Some(code.font) {
                previous = Some(code.font);
                page.fonts.insert(code.font);
                writeln!(page.content, "/F{} 1 Tf", code.font)?;
            }
            writeln!(
                page.content,
                "{} 0 0 {} {} {y} Tm <{:02X}> Tj",
                pt(c.x_size_emu),
                pt(-c.size_emu),
                pt(data.x + c.start),
                code.byte
            )?;
        }
        page.content.push_str("ET\nEMC\nEMC\n");
        Ok(())
    }

    fn image(
        &mut self,
        page: &mut Page,
        source: &Output<'_>,
        physical: u32,
        item: &Item,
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
        let Some(placed) = image::place_in(
            &mut self.out,
            model,
            source.fonts,
            physical,
            size(source.size),
            &image,
            &style,
        )?
        else {
            return Ok(());
        };
        write!(page.images, " /Im{} {} 0 R", placed.id, placed.id)?;
        let alt = if model.slide_media(item.id)?.is_some() {
            ""
        } else {
            placed.alt
        };
        page.begin(&mut self.out, &mut self.tags, "Figure", alt)?;
        writeln!(
            page.content,
            "q 1 0 0 -1 0 {} cm",
            pt(source.size.height_emu as i64)
        )?;
        self.opacity(page, item.style.opacity)?;
        page.content.push_str(&placed.commands);
        page.content.push_str("Q\nEMC\n");
        Ok(())
    }

    fn link(
        &mut self,
        page: &mut Page,
        source: &Output<'_>,
        position: Placement,
        item: &Item,
    ) -> Result<()> {
        let Some(destination) = item.link.and_then(|id| self.destinations.get(&id)) else {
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
        let parent = self.tags.link(&mut self.out, page.id, annotation)?;
        self.out.object(annotation,&format!(
            "<< /Type /Annot /Subtype /Link /Rect [{x1} {y1} {x2} {y2}] /Border [0 0 0] /Dest {destination} /StructParent {parent} >>"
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
    ) -> Result<()> {
        if let eoc_model::Fill::Solid(rgba) = fill {
            return self.background(page, size, *rgba);
        }
        let invalid = PdfError::InvalidPage(physical);
        let paint = crate::show::gradient::Gradient::new(fill, [size.width_emu, size.height_emu])
            .ok_or(invalid)?;
        page.content.push_str("/Artifact BMC\nq\n");
        self.gradient(page, paint, 255, invalid)?;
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
            self.line(page, line, &[])?;
        }
        for &position in &sheet.slides {
            self.out.check()?;
            let scene = &source.scenes[&position.slide];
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
            if let Some(bg) = &scene.background {
                self.surface(page, source.size, bg, physical)?;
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
                    self.surface(page, size, fill, physical)?;
                }
                self.rows(page, &field.lines, [b.width_emu, b.height_emu], 255)?;
                page.content.push_str("Q\n");
            }
            for item in &scene.items {
                self.out.check()?;
                match &item.ink {
                    Ink::Picture => self.image(page, source, physical, item)?,
                    Ink::Structured(data) => self.structured(page, item, data)?,
                    Ink::Group => {}
                    _ => self.shape(page, item)?,
                }
                self.link(page, source, position, item)?;
            }
            page.content.push_str("Q\n");
            if let Some(lines) = sheet.annotations.get(&position.slide) {
                for line in lines {
                    self.line(page, line, &[])?;
                }
            }
        }
        // A hidden slide image leaves only the notes or comments on this sheet.
        for (id, lines) in &sheet.annotations {
            if sheet.slides.iter().any(|p| p.slide == *id) {
                continue;
            }
            for line in lines {
                self.line(page, line, &[])?;
            }
        }
        for line in &sheet.footer {
            self.line(page, line, &[])?;
        }
        page.content.push_str("Q\n");
        if !self.shadings.is_empty() {
            write!(page.graphics, " /Shading <<{} >>", self.shadings)?;
            self.shadings.clear();
        }
        if !self.alpha.is_empty() {
            page.graphics.push_str(" /ExtGState <<");
            for opacity in &self.alpha {
                let v = real(f64::from(*opacity) / 255.);
                write!(
                    page.graphics,
                    " /A{opacity} << /Type /ExtGState /ca {v} /CA {v} >>"
                )?;
            }
            page.graphics.push_str(" >>");
            self.alpha.clear();
        }
        Ok(())
    }
}

fn outlines(out: &mut Writer<'_>, pages: &[Page]) -> Result<Id> {
    let root = out.reserve()?;
    let ids = pages
        .iter()
        .map(|_| out.reserve())
        .collect::<Result<Vec<_>>>()?;
    for (i, page) in pages.iter().enumerate() {
        out.check()?;
        let mut links = String::new();
        if i > 0 {
            write!(links, " /Prev {} 0 R", ids[i - 1])?;
        }
        if let Some(next) = ids.get(i + 1) {
            write!(links, " /Next {next} 0 R")?;
        }
        out.object(
            ids[i],
            &format!(
                "<< /Title ({}) /Parent {root} 0 R{links} /Dest [{} 0 R /Fit] >>",
                i + 1,
                page.id
            ),
        )?;
    }
    let first = ids.first().ok_or(PdfError::InvalidStructure)?;
    let last = ids.last().ok_or(PdfError::InvalidStructure)?;
    out.object(
        root,
        &format!(
            "<< /Type /Outlines /First {first} 0 R /Last {last} 0 R /Count {} >>",
            ids.len()
        ),
    )?;
    Ok(root)
}

pub(crate) fn encode(source: &Output<'_>, cancelled: &mut dyn FnMut() -> bool) -> Result<Vec<u8>> {
    let mut out = Writer::new(cancelled)?;
    let catalog = out.reserve()?;
    let tree = out.reserve()?;
    let tags = Tags::new(&mut out)?;
    let mut destinations = BTreeMap::new();
    let mut pages = Vec::new();
    let mut kids = String::new();
    for (i, sheet) in source.pages.iter().enumerate() {
        out.check()?;
        let [w, h] = size(sheet.size);
        let physical = u32::try_from(i + 1).map_err(|_| PdfError::ResourceLimit)?;
        let page = Page::dimensions(&mut out, physical, w, h)?;
        write!(kids, " {} 0 R", page.id)?;
        for position in &sheet.slides {
            let x = pt(position.bounds.left_emu);
            let y = pt(h - position.bounds.top_emu);
            destinations.insert(
                position.slide,
                format!("[{} 0 R /XYZ {x} {y} null]", page.id),
            );
        }
        pages.push(page);
    }
    let outline = outlines(&mut out, &pages)?;
    let mut painter = Painter {
        out,
        tags,
        subsets: Subsets::new(source.fonts),
        alpha: BTreeSet::new(),
        shadings: String::new(),
        destinations,
    };
    for (i, (sheet, mut page)) in source.pages.iter().zip(pages).enumerate() {
        painter.paint(&mut page, source, sheet, (i + 1) as u32)?;
        page.write(
            &mut painter.out,
            &mut painter.tags,
            tree,
            sheet.size.width_emu as i64,
        )?;
    }
    let mut out = painter.out;
    painter.subsets.write(&mut out)?;
    let structure = painter.tags.finish(&mut out)?;
    out.object(
        tree,
        &format!(
            "<< /Type /Pages /Kids [{kids} ] /Count {} >>",
            source.pages.len()
        ),
    )?;
    out.object(catalog,&format!(
        "<< /Type /Catalog /Pages {tree} 0 R /Outlines {outline} 0 R /MarkInfo << /Marked true >> /StructTreeRoot {structure} 0 R >>"
    ))?;
    out.finish(catalog)
}
