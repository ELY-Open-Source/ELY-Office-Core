use super::{decode::Decoder, *};
use eoc_model::{PaperPlaceholder, SlideId, SlidePaper, SlideRect};

#[cfg(test)]
mod tests;

pub(crate) struct Master {
    path: Option<String>,
    reader: Decoder,
    colors: PaperColors,
}

#[derive(Clone, Default)]
struct PaperColors {
    background: Option<ThemeColor>,
    fields: BTreeMap<PlaceholderKind, ThemeColor>,
}

impl PaperColors {
    fn overlay(
        &mut self,
        kind: PlaceholderKind,
        properties: &BoxParagraph,
        into: &mut Format,
        reader: &Decoder,
    ) {
        if let (Some(theme), Some(font)) = (&reader.theme, properties.theme_font) {
            into.font_family = Some(theme.font(font).to_owned());
        }
        if properties.format.color_rgb.is_some() {
            self.fields.remove(&kind);
        } else if let Some(slot) = properties.theme_color {
            self.fields.insert(kind, slot);
        }
        into.overlay(&properties.format);
    }

    fn resolve(&self, reader: &Decoder, layout: &mut SlidePaper) {
        let Some(theme) = reader.mapped_theme() else {
            return;
        };
        let rgb = |slot| theme.colors.get(&slot).copied();
        if let Some(slot) = self.background {
            layout.background = rgb(slot);
        }
        for (&kind, &slot) in &self.fields {
            if let Some(field) = layout.fields.get_mut(&kind) {
                field.format.color_rgb = rgb(slot);
            }
        }
    }
}

fn field(
    reader: &mut Decoder,
    colors: &mut PaperColors,
    shape: Node<'_, '_>,
    kind: PlaceholderKind,
    item: &mut PaperPlaceholder,
) -> Result<()> {
    let a = reader.class.drawing();
    let p = reader.class.presentation();
    if child(shape, p, "spPr")?.is_some()
        && let Some((left_emu, top_emu, width_emu, height_emu)) =
            super::super::bounds(shape, reader.class)?
    {
        if width_emu == 0 || height_emu == 0 {
            item.visibility = Some(false);
        } else {
            item.frame = Some(SlideRect {
                left_emu,
                top_emu,
                width_emu,
                height_emu,
            });
        }
    }
    if let Some(node) = child(required(shape, p, "nvSpPr")?, p, "cNvPr")?
        && boolean(node, "hidden")? == Some(true)
    {
        item.visibility = Some(false);
    }
    let Some(body) = child(shape, p, "txBody")? else {
        return Ok(());
    };
    let mut props = BoxProperties::default();
    reader.properties(body, &mut props)?;
    colors.overlay(kind, &props.paragraph, &mut item.format, reader);
    if let Some(level) = props.levels.get(&0) {
        colors.overlay(kind, level, &mut item.format, reader);
    }
    let Some(first) = xml::children(body).find(|n| n.has_tag_name((a, "p"))) else {
        return Ok(());
    };
    if let Some(style) = child(first, a, "pPr")?
        && let Some(run) = child(style, a, "defRPr")?
    {
        colors.overlay(kind, &reader.format(run)?, &mut item.format, reader);
    }
    let run = xml::children(first).find(|n| n.has_tag_name((a, "r")) || n.has_tag_name((a, "fld")));
    if let Some(run) = run
        && let Some(style) = child(run, a, "rPr")?
    {
        colors.overlay(kind, &reader.format(style)?, &mut item.format, reader);
    }
    if !matches!(kind, PlaceholderKind::Body | PlaceholderKind::SlideImage)
        && body.descendants().any(|n| n.has_tag_name((a, "t")))
    {
        item.text = Some(text(body, a)?);
    }
    Ok(())
}

fn read(
    reader: &mut Decoder,
    shapes: Node<'_, '_>,
    layout: &mut SlidePaper,
    colors: &mut PaperColors,
    handout: bool,
) -> Result<()> {
    use PlaceholderKind::*;
    let p = reader.class.presentation();
    let root = shapes.document().root_element();
    reader.mapping(root)?;
    if let Some(bg) = reader.background(root)? {
        colors.background = None;
        layout.background = match bg {
            SlidePaint::Fill(Fill::Solid([r, g, b, 255])) => Some([r, g, b]),
            SlidePaint::None => None,
            SlidePaint::Theme(slot) => {
                colors.background = Some(slot);
                None
            }
            _ => {
                reader.complete = false;
                None
            }
        };
    }
    if let Some(style) = child(root, p, "notesStyle")? {
        let mut props = BoxProperties::default();
        reader.levels(style, &mut props)?;
        let format = &mut layout.fields.entry(Body).or_default().format;
        colors.overlay(Body, &props.paragraph, format, reader);
        if let Some(level) = props.levels.get(&0) {
            colors.overlay(Body, level, format, reader);
        }
    }
    let mut seen = BTreeSet::new();
    for shape in xml::children(shapes).filter(|n| n.has_tag_name((p, "sp"))) {
        let Some(ph) = placeholder(shape, p, None)? else {
            continue;
        };
        let kind = ph.kind;
        if !matches!(
            kind,
            Header | Footer | SlideNumber | Date | SlideImage | Body
        ) {
            continue;
        }
        if handout && kind == SlideImage {
            let mut item = PaperPlaceholder::default();
            field(reader, colors, shape, kind, &mut item)?;
            if let Some(frame) = item.frame
                && item.visibility != Some(false)
            {
                layout.thumbnails.push(frame);
            }
            continue;
        }
        if !seen.insert(kind) {
            return Err(Error::Unsupported);
        }
        field(
            reader,
            colors,
            shape,
            kind,
            layout.fields.entry(kind).or_default(),
        )?;
    }
    if let Some(hf) = child(root, p, "hf")? {
        for (kind, name) in [
            (Header, "hdr"),
            (Footer, "ftr"),
            (SlideNumber, "sldNum"),
            (Date, "dt"),
        ] {
            if let Some(flag) = boolean(hf, name)? {
                let item = layout.fields.entry(kind).or_default();
                if !flag || item.visibility.is_none() {
                    item.visibility = Some(flag);
                }
            }
        }
    }
    colors.resolve(reader, layout);
    Ok(())
}

impl Master {
    fn parse(book: &Opc<'_>, main: Node<'_, '_>, name: &str) -> Result<(Self, SlidePaper)> {
        let listed = catalog::links(book, book.main, main, &format!("{name}Id"), name)
            .inspect_err(|code| eprintln!("stage=paper_links type={name} code={code:?}"))?;
        let path = book.single_related(book.main, name)?;
        if !listed.iter().eq(path.iter()) {
            return Err(Error::InvalidPackage);
        }
        let mut reader = Decoder::new(book.class);
        let mut paper = SlidePaper::default();
        let mut colors = PaperColors::default();
        if let Some(key) = &path {
            if let Some(related) = book.single_related(key, "theme")? {
                let doc = parse(book.xml(&related)?)
                    .inspect_err(|code| eprintln!("stage=paper_scheme_xml code={code:?}"))?;
                reader.theme =
                    Some(Scheme::parse(doc.root_element(), book.class)?.theme(&identity())?);
                reader
                    .read_fills(doc.root_element())
                    .inspect_err(|code| eprintln!("stage=paper_fills code={code:?}"))?;
            }
            let doc = parse(book.xml(key)?).inspect_err(|code| {
                eprintln!("stage=paper_master_xml type={name} code={code:?}")
            })?;
            let shapes = tree(&doc, book.class.presentation(), name).inspect_err(|code| {
                eprintln!("stage=paper_master_tree type={name} code={code:?}")
            })?;
            read(
                &mut reader,
                shapes,
                &mut paper,
                &mut colors,
                name == "handoutMaster",
            )
            .inspect_err(|code| eprintln!("stage=show_paper_fields type={name} code={code:?}"))?;
            if !reader.complete {
                eprintln!("stage=show_paper_read type={name} complete=false");
            }
        }
        Ok((
            Self {
                path,
                reader,
                colors,
            },
            paper,
        ))
    }

    pub(crate) fn load(book: &Opc<'_>, model: &mut Model) -> Result<Self> {
        let doc = parse(book.xml(book.main)?)?;
        let (master, notes) = Self::parse(book, doc.root_element(), "notesMaster")
            .inspect_err(|code| eprintln!("stage=show_notes_master_read code={code:?}"))?;
        let (_, handout) = Self::parse(book, doc.root_element(), "handoutMaster")
            .inspect_err(|code| eprintln!("stage=show_handout_master_read code={code:?}"))?;
        model.record_paper_masters(notes, handout)?;
        Ok(master)
    }

    pub(crate) fn apply(
        &self,
        book: &Opc<'_>,
        path: &str,
        shapes: Node<'_, '_>,
        model: &mut Model,
        page: SlideId,
    ) -> Result<()> {
        if let Some(link) = book.single_related(path, "notesMaster")?
            && Some(&link) != self.path.as_ref()
        {
            return Err(Error::InvalidPackage);
        }
        let mut reader = self.reader.clone();
        let mut layout = model.notes_master().clone();
        let mut colors = self.colors.clone();
        read(&mut reader, shapes, &mut layout, &mut colors, false)?;
        if !reader.complete {
            eprintln!("stage=show_notes_read slide={page:?} complete=false");
        }
        model.record_notes_layout(page, Arc::new(layout))?;
        Ok(())
    }
}
