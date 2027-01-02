//! A table resolves only its referenced chain, preserving the style definitions in styles.xml.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    Alignment, CellBorder, CellLayout, ComplexValues, Format, ParagraphFlow, RowLayout, Theme,
    ThemeFont, VerticalAlign,
};
use roxmltree::Node;

use super::geometry::{self, Margins};
use super::look::{self, Extent, Look};
use super::properties;
use super::{Conformance, Error, Reader, Result, Shape, Table, xml};
use crate::word::flow;
use crate::word::properties::{complex_values, read_style_format};
use crate::word::sections::{on, one};

pub(in crate::word) struct Styles<'a, 'i> {
    nodes: BTreeMap<&'a str, Node<'a, 'i>>,
    default: Option<&'a str>,
    class: Conformance,
    theme: Option<Theme>,
}

impl<'a, 'i> Styles<'a, 'i> {
    pub fn new(root: Option<Node<'a, 'i>>, class: Conformance) -> Result<Self> {
        let w = class.word();
        let mut result = Self {
            nodes: BTreeMap::new(),
            default: None,
            class,
            theme: None,
        };
        let Some(root) = root else { return Ok(result) };
        for node in xml::children(root)
            .filter(|n| n.has_tag_name((w, "style")) && n.attribute((w, "type")) == Some("table"))
        {
            let Some(key) = node
                .attribute((w, "styleId"))
                .filter(|s| !s.trim().is_empty())
            else {
                continue;
            };
            if result.nodes.insert(key, node).is_some() {
                return Err(Error::InvalidPackage);
            }
            if on(node.attribute((w, "default")), false)? {
                result.default = Some(key);
            }
        }
        Ok(result)
    }

    pub fn with_theme(mut self, theme: Option<&Theme>) -> Self {
        self.theme = theme.cloned();
        self
    }

    pub fn read(
        &self,
        node: Node<'_, '_>,
        shape: &Shape<'_, '_>,
        remaining: &mut usize,
    ) -> Result<Table> {
        let mut reader = Reader {
            styles: self,
            class: self.class,
            remaining: *remaining,
        };
        let table = reader.table(node, shape)?;
        *remaining = reader.remaining;
        Ok(table)
    }

    pub(super) fn theme(&self) -> Option<&Theme> {
        self.theme.as_ref()
    }

    /// Cell margins and indent of a table without a style.
    pub fn defaults(&self, remaining: &mut usize) -> Result<(Margins, Option<i32>)> {
        match self.resolve(None, 1, 1, remaining) {
            Ok(rules) => Ok((rules.margins, rules.indent)),
            // A faulty style stops the tables that use it, not a document without any.
            Err(Error::InvalidPackage) => Ok(([None; 4], None)),
            Err(error) => Err(error),
        }
    }

    pub(super) fn resolve(
        &self,
        pr: Option<Node<'_, '_>>,
        rows: u32,
        columns: u32,
        remaining: &mut usize,
    ) -> Result<Rules> {
        let w = self.class.word();
        let key = pr
            .map(|pr| one(pr, w, "tblStyle"))
            .transpose()?
            .flatten()
            .map(|n| n.attribute((w, "val")).ok_or(Error::InvalidPackage))
            .transpose()?;
        let mut cursor = key.or(self.default);
        let mut seen = BTreeSet::new();
        let mut chain = Vec::new();
        while let Some(key) = cursor {
            if !seen.insert(key) {
                return Err(Error::InvalidPackage);
            }
            let Some(&node) = self.nodes.get(key) else {
                break;
            };
            *remaining = remaining
                .checked_sub(node.range().len())
                .ok_or(Error::Limit)?;
            chain.push(node);
            cursor = one(node, w, "basedOn")?
                .map(|n| n.attribute((w, "val")).ok_or(Error::InvalidPackage))
                .transpose()?;
        }
        let mut result = Rules {
            look: Look::read(pr, w, rows, columns)?,
            layers: BTreeMap::new(),
            margins: [None; 4],
            alignment: None,
            indent: None,
        };
        if !chain.is_empty() {
            // Without margins in its styles a table has none. Only a table without any style gets some.
            result.margins = [None, Some(0), None, Some(0)];
        }
        for node in chain.into_iter().rev() {
            if let Some(pr) = one(node, w, "tblPr")? {
                result.bands(pr, w)?;
                result.place(pr, self.class)?;
                geometry::margins(pr, self.class, "tblCellMar", &mut result.margins)?;
            }
            if built_in(node, w)? {
                // Word has margins of its own for this style, whatever the file states there.
                result.margins = [None, Some(108), None, Some(108)];
            }
            result.layers.entry(0).or_default().read(node, self)?;
            let mut seen = 0;
            for sub in xml::children(node).filter(|n| n.has_tag_name((w, "tblStylePr"))) {
                let kind = sub.attribute((w, "type")).ok_or(Error::InvalidPackage)?;
                // MS-OI29500 §17.18.89: Word uses the root properties for the entire table.
                if kind == "wholeTable" {
                    continue;
                }
                let Some(&(bit, _)) = look::REGIONS.iter().find(|(_, name)| *name == kind) else {
                    continue;
                };
                if seen & bit != 0 {
                    return Err(Error::InvalidPackage);
                }
                seen |= bit;
                if result.look.enabled(bit) {
                    result.layers.entry(bit).or_default().read(sub, self)?;
                }
            }
        }
        if let Some(pr) = pr {
            result.bands(pr, w)?;
            result.place(pr, self.class)?;
            geometry::margins(pr, self.class, "tblCellMar", &mut result.margins)?;
        }
        Ok(result)
    }
}

/// Whether this is the table style that every document of Word begins with.
fn built_in(style: Node<'_, '_>, w: &str) -> Result<bool> {
    let name = one(style, w, "name")?.and_then(|n| n.attribute((w, "val")));
    let default = on(style.attribute((w, "default")), false)?;
    Ok(default && name.is_some_and(|name| name.eq_ignore_ascii_case("Normal Table")))
}

#[derive(Default)]
pub(super) struct Decoration {
    pub fill: Option<Option<[u8; 3]>>,
    pub borders: [Option<Option<CellBorder>>; 6],
}

impl Decoration {
    pub fn read(
        &mut self,
        pr: Node<'_, '_>,
        class: Conformance,
        key: &str,
        theme: Option<&Theme>,
    ) -> Result<()> {
        let w = class.word();
        if one(pr, w, "shd")?.is_some() {
            self.fill = Some(properties::shade(pr, w, None, theme)?);
        }
        properties::borders(pr, class, key, &mut self.borders, theme)
    }

    pub fn apply(&self, style: &mut CellLayout, edges: [usize; 4]) {
        if let Some(fill) = self.fill {
            style.fill = fill;
        }
        for (target, source) in style.borders.iter_mut().zip(edges) {
            if let Some(border) = self.borders[source] {
                *target = border;
            }
        }
    }
}

#[derive(Default, Clone, Eq, PartialEq)]
pub(super) struct Text {
    pub align: Option<Alignment>,
    pub flow: ParagraphFlow,
    pub format: Format,
    pub complex: ComplexValues,
}

impl Text {
    pub fn paragraph(&mut self, pr: Node<'_, '_>, class: Conformance) -> Result<()> {
        let w = class.word();
        self.align = properties::alignment(pr, class)?.or(self.align);
        let mut flow = flow::read_style(pr, w, None)?;
        flow.inherit(&self.flow);
        self.flow = flow;
        Ok(())
    }

    fn apply(&mut self, source: &Self) {
        self.align = source.align.or(self.align);
        let mut flow = source.flow.clone();
        flow.inherit(&self.flow);
        self.flow = flow;
        self.format.overlay(&source.format);
        self.complex = source.complex.or(self.complex);
    }
}

#[derive(Default)]
struct Layer {
    margins: Margins,
    decoration: Decoration,
    vertical: Option<VerticalAlign>,
    text: Text,
    header: Option<bool>,
    keep: Option<bool>,
}

impl Layer {
    fn read(&mut self, node: Node<'_, '_>, styles: &Styles<'_, '_>) -> Result<()> {
        let w = styles.class.word();
        if let Some(pr) = one(node, w, "tblPr")? {
            self.decoration
                .read(pr, styles.class, "tblBorders", styles.theme())?;
        }
        if let Some(pr) = one(node, w, "tcPr")? {
            geometry::margins(pr, styles.class, "tcMar", &mut self.margins)?;
            self.decoration
                .read(pr, styles.class, "tcBorders", styles.theme())?;
            self.vertical = properties::vertical(pr, w)?.or(self.vertical);
        }
        if let Some(pr) = one(node, w, "pPr")? {
            self.text.paragraph(pr, styles.class)?;
        }
        if let Some(pr) = one(node, w, "rPr")? {
            self.text.format.overlay(&run(pr, w, styles.theme())?);
            self.text.complex = complex_values(pr, w).or(self.text.complex);
        }
        if let Some(pr) = one(node, w, "trPr")? {
            if let Some(n) = one(pr, w, "tblHeader")? {
                self.header = Some(on(n.attribute((w, "val")), true)?);
            }
            if let Some(n) = one(pr, w, "cantSplit")? {
                self.keep = Some(on(n.attribute((w, "val")), true)?);
            }
        }
        Ok(())
    }
}

pub(super) fn run(pr: Node<'_, '_>, w: &str, theme: Option<&Theme>) -> Result<Format> {
    let mut format = read_style_format(pr, w)?;
    if let Some(color) = one(pr, w, "color")?
        && color.has_attribute((w, "themeColor"))
    {
        format.color_rgb = Some(properties::theme_rgb(color, w, "val", theme)?);
    }
    if let Some(font) = one(pr, w, "rFonts")?
        && let Some(family) = font.attribute((w, "asciiTheme"))
        && let Some(theme) = theme
    {
        let slot = match family {
            "majorAscii" | "majorHAnsi" => Some(ThemeFont::Major),
            "minorAscii" | "minorHAnsi" => Some(ThemeFont::Minor),
            _ => None,
        };
        format.font_family = slot
            .map(|slot| theme.font(slot).to_owned())
            .or(format.font_family);
    }
    Ok(format)
}

pub(super) struct Rules {
    pub look: Look,
    pub margins: Margins,
    pub alignment: Option<Alignment>,
    pub indent: Option<i32>,
    layers: BTreeMap<u16, Layer>,
}

impl Rules {
    fn place(&mut self, pr: Node<'_, '_>, class: Conformance) -> Result<()> {
        self.alignment = properties::table_alignment(pr, class)?.or(self.alignment);
        self.indent = geometry::indent(pr, class.word())?.or(self.indent);
        Ok(())
    }

    fn bands(&mut self, pr: Node<'_, '_>, w: &str) -> Result<()> {
        for (name, size) in [
            ("tblStyleRowBandSize", &mut self.look.row_band),
            ("tblStyleColBandSize", &mut self.look.column_band),
        ] {
            if let Some(n) = one(pr, w, name)? {
                *size = n
                    .attribute((w, "val"))
                    .ok_or(Error::InvalidPackage)?
                    .trim_ascii()
                    .parse::<u32>()
                    .map_err(|_| Error::InvalidPackage)?;
                if *size == 0 {
                    return Err(Error::InvalidPackage);
                }
            }
        }
        Ok(())
    }

    fn layers(&self, mask: u16) -> impl Iterator<Item = (u16, &Layer)> {
        std::iter::once(0)
            .chain(
                look::REGIONS
                    .into_iter()
                    .map(|(b, _)| b)
                    .filter(move |bit| mask & bit != 0),
            )
            .filter_map(|bit| self.layers.get(&bit).map(|layer| (bit, layer)))
    }

    pub fn row(
        &self,
        node: Node<'_, '_>,
        w: &'static str,
        (mask, lead): (u16, u32),
    ) -> Result<((RowLayout, bool), VerticalAlign, Margins)> {
        // MS-OI29500 §2.1.254: a conditional cell vAlign applies to the entire row.
        let mut active = mask;
        if self.layers.iter().any(|(&bit, layer)| {
            bit != 0
                && (layer.vertical.is_some()
                    || layer.header.is_some()
                    || layer.keep.is_some()
                    || layer.margins.iter().any(Option::is_some))
        }) {
            for (cell, place) in super::grid::extents(node, w, lead)? {
                active |= self
                    .look
                    .cell(mask, place, look::mask(one(cell, w, "tcPr")?, w)?);
            }
        }
        let mut row = RowLayout::default();
        let mut header = false;
        let mut vertical = VerticalAlign::Top;
        let mut margins = [None; 4];
        for (_, layer) in self.layers(active) {
            header = layer.header.unwrap_or(header);
            row.keep_together = layer.keep.unwrap_or(row.keep_together);
            vertical = layer.vertical.unwrap_or(vertical);
            geometry::inherit_margins(&mut margins, layer.margins);
        }
        Ok(((row, header), vertical, margins))
    }

    pub fn lines(&self) -> [Option<Option<CellBorder>>; 6] {
        let whole = self.layers.get(&0);
        whole.map_or([None; 6], |layer| layer.decoration.borders)
    }

    pub fn cell(&self, mask: u16, row: u32, place: Extent) -> CellLayout {
        let mut result = CellLayout::default();
        for (bit, layer) in self.layers(mask) {
            layer
                .decoration
                .apply(&mut result, self.look.edges(bit, row, place));
        }
        result
    }

    pub fn text(&self, mask: u16, remaining: &mut usize) -> Result<Text> {
        let mut result = Text::default();
        for (_, layer) in self.layers(mask) {
            *remaining = remaining
                .checked_sub(crate::word::properties::format_bytes(&layer.text.format))
                .ok_or(Error::Limit)?;
            result.apply(&layer.text);
        }
        Ok(result)
    }
}
