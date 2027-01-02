use std::collections::BTreeMap;

use eoc_model::{Crop, Drawing, Picture, PictureData, PictureLayout, Shape};
use eoc_render::{ImageFormat, check_picture};
use roxmltree::Node;

use super::{
    DRAW, INDEX, MANIFEST, OFFICE, Reader, SVG, XLINK, XML, binary, clip, image, placement,
};
use crate::odf::{MIME, TEXT, manifest_entry, slides::cm};
use crate::xml::{Edits, escape, parse};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

#[derive(Default)]
pub(in crate::odf) struct Changes {
    pub(in crate::odf) media: BTreeMap<String, PictureData>,
    pub(in crate::odf) formulas: BTreeMap<String, String>,
    pub(in crate::odf) charts: BTreeMap<String, String>,
    pub(in crate::odf) copied_charts: BTreeMap<String, String>,
    pub(in crate::odf) delta: BTreeMap<String, isize>,
}

impl Changes {
    pub(in crate::odf) fn record(&mut self, xml: &str, href: Option<&str>, count: isize) {
        for value in [Some(xml), href].into_iter().flatten() {
            *self.delta.entry(value.to_owned()).or_default() += count;
        }
    }

    pub(in crate::odf) fn manifest(&self, before: &Parts, mime: &str) -> Result<String> {
        let source = before.text(INDEX)?;
        let tree = parse(source)?;
        let root = tree.root_element();
        let mut edits = Edits::default();
        if before.text(MIME)? != mime {
            let entry = manifest_entry(root, "/")?;
            let attr = entry
                .attribute_node((MANIFEST, "media-type"))
                .ok_or(Error::InvalidPackage)?;
            edits.replace(attr.range_value(), escape(mime)?);
        }
        if !self.media.is_empty()
            || !self.formulas.is_empty()
            || self.charts.keys().any(|name| !before.contains(name))
        {
            let mut entries = String::new();
            for (path, data) in &self.media {
                let kind = ImageFormat::detect(data.bytes())?.media_type();
                entries.push_str(&format!(
                    r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{path}" manifest:media-type="{kind}"/>"#
                ));
            }
            for path in self.formulas.keys() {
                let folder = path
                    .strip_suffix("content.xml")
                    .ok_or(Error::Unrepresentable)?;
                let kind = crate::odf::word::equations::MIME;
                entries.push_str(&format!(
                    r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{folder}" manifest:media-type="{kind}"/><manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{path}" manifest:media-type="text/xml"/>"#
                ));
            }
            self.chart_declarations(before, root, &mut entries)?;
            edits.append(root, entries)?;
        }
        edits.apply(source)
    }
}

pub(in crate::odf) struct Writer<'a, 'i> {
    reader: Reader<'a, 'i>,
    slide_source: Option<&'a Parts>,
    pub(in crate::odf) root: Node<'a, 'i>,
    pub(in crate::odf) out: &'a mut Parts,
    styles: clip::Styles,
    tables: Option<crate::odf::word::table::Writer>,
    pub(in crate::odf) changes: Changes,
    next_path: u32,
    pub(in crate::odf) remaining: usize,
    read_budget: usize,
    has_base: bool,
}

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

fn picture(drawing: &Drawing) -> Result<&Picture> {
    match &drawing.shape {
        Shape::Picture(value) if drawing.width_emu > 0 && drawing.height_emu > 0 => Ok(value),
        _ => Err(Error::Unrepresentable),
    }
}

fn description(text: &str) -> Result<String> {
    Ok(format!(
        r#"<svg:desc xmlns:svg="{SVG}">{}</svg:desc>"#,
        escape(text)?
    ))
}

impl<'a, 'i> Writer<'a, 'i> {
    pub(in crate::odf) fn parts(&self) -> &'a Parts {
        self.slide_source.unwrap_or(self.reader.parts)
    }

    pub(in crate::odf) fn slide_source(&mut self, parts: &'a Parts) {
        self.slide_source = Some(parts);
    }

    pub(in crate::odf) fn new(
        parts: &'a Parts,
        out: &'a mut Parts,
        root: Node<'a, 'i>,
        styles: Option<Node<'a, 'i>>,
    ) -> Result<Self> {
        let remaining = out
            .entries()
            .try_fold(MAX_EXPANDED_BYTES, |budget, entry| {
                budget.checked_sub(entry.size).ok_or(Error::Limit)
            })?;
        Ok(Self {
            reader: Reader::new(parts, root, styles)?,
            slide_source: None,
            root,
            out,
            styles: clip::Styles::new(root, styles),
            tables: None,
            changes: Changes::default(),
            next_path: 0,
            remaining,
            read_budget: MAX_EXPANDED_BYTES,
            has_base: root
                .descendants()
                .any(|node| node.has_attribute((XML, "base"))),
        })
    }

    pub(in crate::odf) fn source(&mut self, frame: Node<'_, '_>) -> Result<Option<Drawing>> {
        self.reader.read(frame, &mut self.read_budget)
    }

    pub(in crate::odf) fn slide_table(
        &mut self,
        table: &eoc_model::Table,
        old: Option<Node<'_, '_>>,
    ) -> Result<String> {
        if self.tables.is_none() {
            let mut writer = crate::odf::word::table::Writer::new(self.root)?;
            writer.slides = true;
            self.tables = Some(writer);
        }
        self.tables
            .as_mut()
            .ok_or(Error::InvalidPackage)?
            .write(table, old)
    }

    fn store(&mut self, data: &PictureData, format: ImageFormat) -> Result<String> {
        if self.out.entries().len() >= usize::from(u16::MAX) {
            return Err(Error::Limit);
        }
        self.remaining = self
            .remaining
            .checked_sub(data.bytes().len())
            .ok_or(Error::Limit)?;
        let path = loop {
            self.next_path = self.next_path.checked_add(1).ok_or(Error::Limit)?;
            let path = format!("Pictures/eoc{}.{}", self.next_path, format.extension());
            if !self.out.contains(&path) && !self.reader.manifest.contains_key(&path) {
                break path;
            }
        };
        self.out.add_bytes(&path, data.bytes().to_vec())?;
        self.changes.media.insert(path.clone(), data.clone());
        Ok(path)
    }

    pub(in crate::odf) fn insert(
        &mut self,
        drawing: &Drawing,
        anchor: bool,
        z: Option<u64>,
    ) -> Result<String> {
        self.insert_frame(drawing, anchor.then(PictureLayout::default).as_ref(), z)
    }

    pub(in crate::odf) fn insert_word(
        &mut self,
        drawing: &Drawing,
        layout: Option<&PictureLayout>,
    ) -> Result<String> {
        let default = PictureLayout::for_drawing(drawing);
        self.insert_frame(drawing, Some(layout.unwrap_or(&default)), None)
    }

    fn insert_frame(
        &mut self,
        drawing: &Drawing,
        layout: Option<&PictureLayout>,
        z: Option<u64>,
    ) -> Result<String> {
        if self.has_base {
            return Err(Error::Unrepresentable);
        }
        let pic = picture(drawing)?;
        if let Some(layout) = layout {
            layout.validate(drawing)?;
        }
        let props = layout
            .map(|item| placement::graphic(item, self.root))
            .transpose()?;
        let kind = check_picture(&pic.data)?;
        let path = self.store(&pic.data, kind)?;
        let image = format!(
            r#"<draw:image xmlns:xlink="{XLINK}" xlink:type="simple" xlink:href="{path}" xlink:show="embed" xlink:actuate="onLoad"/>"#
        );
        self.changes.record(&image, Some(&path), 1);
        let mut attrs = String::new();
        let style = self
            .styles
            .define(&self.reader.graphics, None, drawing, pic.crop, props)?;
        if !style.is_empty() {
            attrs.push_str(&format!(r#" draw:style-name="{style}""#));
        }
        if let Some(layout) = layout {
            let anchor = placement::anchor(None, layout);
            attrs.push_str(&format!(
                r#" xmlns:text="{TEXT}" text:anchor-type="{anchor}""#
            ));
        }
        if let Some(z) = z {
            attrs.push_str(&format!(r#" draw:z-index="{z}""#));
        }
        let alt = if pic.alt_text.is_empty() {
            String::new()
        } else {
            description(&pic.alt_text)?
        };
        let contour = layout
            .map(|l| placement::contour_xml(drawing, l))
            .unwrap_or_default();
        Ok(format!(
            r#"<draw:frame xmlns:draw="{DRAW}" xmlns:svg="{SVG}"{attrs} svg:x="{}" svg:y="{}" svg:width="{}" svg:height="{}">{image}{contour}{alt}</draw:frame>"#,
            cm(drawing.left_emu.into()),
            cm(drawing.top_emu.into()),
            cm(drawing.width_emu.into()),
            cm(drawing.height_emu.into()),
        ))
    }

    pub(in crate::odf) fn copy(&mut self, frame: Node<'_, '_>) -> Result<()> {
        let image = image(frame)?;
        self.changes
            .record(raw(image), image.attribute((XLINK, "href")), 1);
        Ok(())
    }

    pub(in crate::odf) fn link_delta(&mut self, href: &str, count: isize) {
        self.changes.record(href, None, count);
    }

    pub(in crate::odf) fn remove(&mut self, frame: Node<'_, '_>) -> Result<()> {
        let image = image(frame)?;
        self.changes
            .record(raw(image), image.attribute((XLINK, "href")), -1);
        Ok(())
    }

    fn replace_data(
        &mut self,
        node: Node<'_, '_>,
        data: &PictureData,
        edits: &mut Edits,
    ) -> Result<()> {
        let kind = check_picture(data)?;
        let mut local = Edits::default();
        let href = if let Some(binary) = binary(node)? {
            local.set_inner(binary, crate::external::encode_image_data(data.bytes())?)?;
            None
        } else {
            let attr = node
                .attribute_node((XLINK, "href"))
                .ok_or(Error::Unrepresentable)?;
            let path = self.store(data, kind)?;
            local.replace(attr.range_value(), path.clone());
            Some(path)
        };
        for attr in node.attributes().filter(|attr| attr.name() == "mime-type") {
            local.replace(attr.range_value(), kind.media_type().to_owned());
        }
        let next = local.apply_node(node)?;
        self.changes
            .record(raw(node), node.attribute((XLINK, "href")), -1);
        self.changes.record(&next, href.as_deref(), 1);
        edits.replace(node.range(), next);
        Ok(())
    }

    pub(in crate::odf) fn update(
        &mut self,
        frame: Node<'_, '_>,
        old: &Drawing,
        new: &Drawing,
        edits: &mut Edits,
    ) -> Result<()> {
        self.update_frame(frame, old, new, None, edits)
    }

    pub(in crate::odf) fn update_word(
        &mut self,
        frame: Node<'_, '_>,
        old: (&Drawing, Option<&PictureLayout>),
        new: (&Drawing, Option<&PictureLayout>),
        edits: &mut Edits,
    ) -> Result<()> {
        if old == new {
            return Ok(());
        }
        let prior = old.1.ok_or(Error::Unrepresentable)?;
        if self.reader.word_layout(frame) != Some(prior) {
            return Err(Error::Unrepresentable);
        }
        let default = PictureLayout::for_drawing(new.0);
        let layout = new.1.unwrap_or(&default);
        layout.validate(new.0)?;
        self.update_frame(frame, old.0, new.0, Some((prior, layout)), edits)
    }

    fn update_frame(
        &mut self,
        frame: Node<'_, '_>,
        drawing: &Drawing,
        new: &Drawing,
        word: Option<(&PictureLayout, &PictureLayout)>,
        edits: &mut Edits,
    ) -> Result<()> {
        let old = picture(drawing)?;
        let next = picture(new)?;
        let node = image(frame)?;
        if old.data != next.data {
            self.replace_data(node, &next.data, edits)?;
        }
        let layout = word
            .filter(|(a, b)| a != b)
            .map(|(_, layout)| placement::graphic(layout, self.root))
            .transpose()?;
        // The distances of a crop count in the size of the picture.
        let moved =
            next.crop != Crop::default() && clip::natural(&old.data) != clip::natural(&next.data);
        let name = if old.crop != next.crop || moved || layout.is_some() {
            Some(
                self.styles
                    .define(&self.reader.graphics, Some(frame), new, next.crop, layout)?,
            )
        } else {
            None
        };
        if let Some((prior, layout)) = word {
            placement::update(
                frame,
                (drawing, prior),
                (new, layout),
                name.as_deref(),
                edits,
            )?;
        } else if let Some(name) = name {
            clip::assign(frame, &name, edits)?;
        }
        if old.alt_text != next.alt_text {
            if let Some(desc) = frame.children().find(|n| n.has_tag_name((SVG, "desc"))) {
                edits.set_inner(desc, escape(&next.alt_text)?)?;
            } else {
                let title = frame.children().find(|n| n.has_tag_name((SVG, "title")));
                let at = title.unwrap_or(node).range().end;
                edits.replace(at..at, description(&next.alt_text)?);
            }
        }
        Ok(())
    }

    fn write_styles(&mut self, edits: &mut Edits) -> Result<()> {
        if self.styles.xml.is_empty() {
            return Ok(());
        }
        let mut groups = self
            .root
            .children()
            .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")));
        let xml = std::mem::take(&mut self.styles.xml);
        let (target, value) = if let Some(group) = groups.next() {
            if groups.next().is_some() {
                return Err(Error::Unrepresentable);
            }
            let mut local = Edits::default();
            local.append(group, xml)?;
            self.changes.record(raw(group), None, -1);
            (group.range(), local.apply_node(group)?)
        } else {
            let body = self
                .root
                .children()
                .find(|n| n.has_tag_name((OFFICE, "body")))
                .ok_or(Error::InvalidPackage)?;
            let at = body.range().start;
            (
                at..at,
                format!(
                    r#"<office:automatic-styles xmlns:office="{OFFICE}">{xml}</office:automatic-styles>"#
                ),
            )
        };
        self.changes.record(&value, None, 1);
        edits.replace(target, value);
        Ok(())
    }

    pub(in crate::odf) fn finish(mut self, edits: &mut Edits) -> Result<Changes> {
        if let Some(tables) = self.tables.take() {
            if tables.additions.len() > MAX_EXPANDED_BYTES.saturating_sub(self.styles.xml.len()) {
                return Err(Error::Limit);
            }
            self.styles.xml.push_str(&tables.additions);
        }
        self.write_styles(edits)?;
        if !self.changes.media.is_empty()
            || self
                .changes
                .charts
                .keys()
                .any(|path| !self.reader.parts.contains(path))
        {
            let next = self
                .changes
                .manifest(self.reader.parts, self.out.text(MIME)?)?;
            self.out.set(INDEX, next)?;
        }
        Ok(self.changes)
    }
}
