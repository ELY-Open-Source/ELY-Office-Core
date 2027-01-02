//! ISO/IEC 29500-1 §§18.8.1, 18.8.3, 18.8.4, 18.8.20, 18.8.24 and 18.8.32.
use std::rc::Rc;
use std::sync::Arc;

use eoc_model::{
    BorderLine, CellAlignment, CellBorders, CellFill, CellHorizontal, CellLook, CellVertical,
    EMU_PER_LOGICAL_PX, FillPattern, GradientStop, LineStyle, RuleBorders, RuleFill, RuleLine,
    RulePattern, SheetColor, SheetPalette, SparkNumber,
};

use super::*;
use crate::sheet::constraints::flag;
use crate::word::theme;
use crate::xml::finite_number;

mod features;
mod write;
pub(super) use features::{Features, set_complement};
pub(super) use write::{Lists, attributes, color, rotation};
pub(in crate::sheet) use write::{rule_borders_xml, rule_fill_xml, stated_color};

type Rgb = [u8; 3];

const PIXEL: u32 = EMU_PER_LOGICAL_PX as u32;
/// One level is three spaces of the default font, nine logical pixels.
pub(in crate::sheet) const INDENT: u32 = 9 * PIXEL;

// §18.8.27, the default palette from index 8. Indices 0 to 7 repeat its first eight entries.
const PALETTE: [u32; 56] = [
    0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff, 0x800000,
    0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xc0c0c0, 0x808080, 0x9999ff, 0x993366,
    0xffffcc, 0xccffff, 0x660066, 0xff8080, 0x0066cc, 0xccccff, 0x000080, 0xff00ff, 0xffff00,
    0x00ffff, 0x800080, 0x800000, 0x008080, 0x0000ff, 0x00ccff, 0xccffff, 0xccffcc, 0xffff99,
    0x99ccff, 0xff99cc, 0xcc99ff, 0xffcc99, 0x3366ff, 0x33cccc, 0x99cc00, 0xffcc00, 0xff9900,
    0xff6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366,
    0x333399, 0x333333,
];

// The theme that Excel gives a workbook without a theme part.
pub(super) const OFFICE_FONTS: [&str; 2] = ["Aptos Display", "Aptos Narrow"];

fn unpack(value: u32) -> Rgb {
    let [_, r, g, b] = value.to_be_bytes();
    [r, g, b]
}

#[derive(Default)]
struct Palettes {
    /// In the order of the theme part. A damaged part matters only to cells that refer to it.
    theme: Option<Result<[Option<Rgb>; 12]>>,
    /// The major and the minor Latin font of the theme.
    fonts: [Option<String>; 2],
    indexed: Vec<Rgb>,
    /// For each format complement, whether it stands for a check box.
    boxes: Vec<bool>,
}

/// Theme and indexed colors of one workbook.
#[derive(Clone, Default)]
pub(in crate::sheet) struct Colors(Rc<Palettes>);

impl Colors {
    pub(in crate::sheet) fn read(book: &Opc<'_>, styles: Option<Node<'_, '_>>) -> Result<Self> {
        let mut palettes = Palettes::default();
        if let Some(path) = book.single_related(book.main, "theme")? {
            let doc = parse(book.xml(&path)?)?;
            palettes.theme = Some(theme::sheet_colors(doc.root_element(), book.class));
            palettes.fonts = theme::sheet_fonts(doc.root_element(), book.class)?;
        }
        palettes.boxes = Features::read(book)?.boxes;
        palettes.indexed = styles.map_or(Ok(Vec::new()), indexed)?;
        Ok(Self(Rc::new(palettes)))
    }

    /// The colors that the style sheet names by a number, without a theme.
    pub(in crate::sheet) fn numbered(styles: Option<Node<'_, '_>>) -> Result<Self> {
        let indexed = styles.map_or(Ok(Vec::new()), indexed)?;
        Ok(Self(Rc::new(Palettes {
            indexed,
            ..Palettes::default()
        })))
    }

    /// The color that an element states. One of the theme stays one.
    pub(in crate::sheet) fn stated(
        &self,
        node: Node<'_, '_>,
        automatic: Rgb,
    ) -> Result<SheetColor> {
        let Some(slot) = node.attribute("theme") else {
            return self.resolve(Some(node), automatic).map(SheetColor::Rgb);
        };
        let slot = slot.parse().map_err(|_| Error::InvalidXml)?;
        let tint = node.attribute("tint").map_or(Ok(0.), finite_number)?;
        let tint = SparkNumber::new(tint).ok_or(Error::InvalidXml)?;
        Ok(SheetColor::Theme { slot, tint })
    }

    // `automatic` stands for the system color of this use of the element.
    pub(in crate::sheet) fn resolve(
        &self,
        node: Option<Node<'_, '_>>,
        automatic: Rgb,
    ) -> Result<Rgb> {
        let Some(node) = node else {
            return Ok(automatic);
        };
        if flag(node, "auto")? == Some(true) {
            return Ok(automatic);
        }
        let base = if let Some(index) = node.attribute("theme") {
            self.slot(number(index)?)?
        } else if let Some(rgb) = node.attribute("rgb") {
            hex(rgb)?
        } else if let Some(index) = node.attribute("indexed") {
            match number(index)? as usize {
                64 => [0; 3],
                65 => [255; 3],
                n if n < self.0.indexed.len() => self.0.indexed[n],
                n if n < 64 => unpack(PALETTE[if n < 8 { n } else { n - 8 }]),
                _ => automatic,
            }
        } else {
            automatic
        };
        match node.attribute("tint") {
            Some(tint) => tinted(base, finite_number(tint)?),
            None => Ok(base),
        }
    }

    pub(in crate::sheet) fn theme(&self, index: u32, tint: f64) -> Result<Rgb> {
        tinted(self.slot(index)?, tint)
    }

    pub(super) fn font(&self, major: bool) -> Option<&str> {
        let slot = usize::from(!major);
        match self.0.theme {
            Some(_) => self.0.fonts[slot].as_deref(),
            None => Some(OFFICE_FONTS[slot]),
        }
    }

    fn slot(&self, index: u32) -> Result<Rgb> {
        let Some(theme) = &self.0.theme else {
            let SheetPalette(colors) = SheetPalette::default();
            return colors.get(index as usize).copied().ok_or(Error::InvalidXml);
        };
        // Unlike the theme part, cell colors count each light color before its dark one.
        let slot = match index as usize {
            0 => 1,
            1 => 0,
            2 => 3,
            3 => 2,
            n => n,
        };
        theme
            .as_ref()
            .map_err(|&error| error)?
            .get(slot)
            .ok_or(Error::InvalidXml)?
            .ok_or(Error::Unsupported)
    }

    /// The colors that table styles use. A damaged theme has none.
    pub(in crate::sheet) fn palette(&self) -> Option<SheetPalette> {
        let mut colors = [[0; 3]; 12];
        for (index, color) in colors.iter_mut().enumerate() {
            *color = self.slot(index as u32).ok()?;
        }
        Some(SheetPalette(colors))
    }
}

fn tinted(base: Rgb, tint: f64) -> Result<Rgb> {
    if !(-1.0..=1.0).contains(&tint) {
        return Err(Error::InvalidXml);
    }
    Ok(eoc_model::sheet_tint(base, tint))
}

fn indexed(styles: Node<'_, '_>) -> Result<Vec<Rgb>> {
    let Some(colors) = child(styles, "colors")? else {
        return Ok(Vec::new());
    };
    let Some(list) = child(colors, "indexedColors")? else {
        return Ok(Vec::new());
    };
    let entries = children(list, "rgbColor");
    entries
        .map(|entry| entry.attribute("rgb").map_or(Ok([0; 3]), hex))
        .collect()
}

// Alpha has no effect on cells. Six digits occur in files written by other programs.
fn hex(text: &str) -> Result<Rgb> {
    if !matches!(text.len(), 6 | 8) || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::InvalidXml);
    }
    u32::from_str_radix(text, 16)
        .map(unpack)
        .map_err(|_| Error::InvalidXml)
}

const PATTERNS: [(&str, FillPattern); 17] = [
    ("darkGray", FillPattern::DarkGray),
    ("mediumGray", FillPattern::MediumGray),
    ("lightGray", FillPattern::LightGray),
    ("gray125", FillPattern::Gray125),
    ("gray0625", FillPattern::Gray0625),
    ("darkHorizontal", FillPattern::DarkHorizontal),
    ("darkVertical", FillPattern::DarkVertical),
    ("darkDown", FillPattern::DarkDown),
    ("darkUp", FillPattern::DarkUp),
    ("darkGrid", FillPattern::DarkGrid),
    ("darkTrellis", FillPattern::DarkTrellis),
    ("lightHorizontal", FillPattern::LightHorizontal),
    ("lightVertical", FillPattern::LightVertical),
    ("lightDown", FillPattern::LightDown),
    ("lightUp", FillPattern::LightUp),
    ("lightGrid", FillPattern::LightGrid),
    ("lightTrellis", FillPattern::LightTrellis),
];

const SCALE: f64 = 100_000.;

fn fraction(node: Node<'_, '_>, key: &str) -> Result<u32> {
    let value = node.attribute(key).map_or(Ok(0.), finite_number)?;
    if !(0.0..=1.0).contains(&value) {
        return Err(Error::InvalidXml);
    }
    Ok((value * SCALE).round() as u32)
}

pub(super) fn fill(node: Node<'_, '_>, colors: &Colors) -> Result<Option<CellFill>> {
    if let Some(pattern) = child(node, "patternFill")? {
        let ink = || colors.resolve(child(pattern, "fgColor")?, [0; 3]);
        return Ok(match pattern.attribute("patternType") {
            None | Some("none") => None,
            Some("solid") => Some(CellFill::Solid(ink()?)),
            Some(name) => {
                let (_, kind) = PATTERNS
                    .iter()
                    .find(|(key, _)| *key == name)
                    .ok_or(Error::InvalidXml)?;
                Some(CellFill::Pattern {
                    pattern: *kind,
                    ink: ink()?,
                    paper: colors.resolve(child(pattern, "bgColor")?, [255; 3])?,
                })
            }
        });
    }
    child(node, "gradientFill")?
        .map(|node| gradient(node, |color| colors.resolve(Some(color), [0; 3])))
        .transpose()
        .map(Option::flatten)
}

fn gradient<C>(
    gradient: Node<'_, '_>,
    read: impl Fn(Node<'_, '_>) -> Result<C>,
) -> Result<Option<CellFill<C>>> {
    let mut stops = Vec::new();
    for stop in children(gradient, "stop") {
        let color = child(stop, "color")?.ok_or(Error::InvalidXml)?;
        stops.push(GradientStop {
            offset: fraction(stop, "position")?,
            rgb: read(color)?,
        });
    }
    if stops.is_empty() {
        return Ok(None);
    }
    stops.sort_by_key(|stop| stop.offset);
    match gradient.attribute("type") {
        None | Some("linear") => {
            let degrees = gradient.attribute("degree").map_or(Ok(0.), finite_number)?;
            Ok(Some(CellFill::Linear {
                angle: (degrees.rem_euclid(360.) * 60_000.).round() as i32 % 21_600_000,
                stops,
            }))
        }
        Some("path") => {
            let [left, top, right, bottom] =
                ["left", "top", "right", "bottom"].map(|key| fraction(gradient, key));
            let inner = [left?, top?, right?, bottom?];
            if inner[0] > inner[2] || inner[1] > inner[3] {
                return Err(Error::InvalidXml);
            }
            Ok(Some(CellFill::Path { inner, stops }))
        }
        _ => Err(Error::InvalidXml),
    }
}

const LINES: [(&str, LineStyle, u32); 13] = [
    ("thin", LineStyle::Solid, 1),
    ("medium", LineStyle::Solid, 2),
    ("thick", LineStyle::Solid, 3),
    ("hair", LineStyle::Hair, 1),
    ("dotted", LineStyle::Dotted, 1),
    ("dashed", LineStyle::Dashed, 1),
    ("mediumDashed", LineStyle::Dashed, 2),
    ("dashDot", LineStyle::DashDot, 1),
    ("mediumDashDot", LineStyle::DashDot, 2),
    ("dashDotDot", LineStyle::DashDotDot, 1),
    ("mediumDashDotDot", LineStyle::DashDotDot, 2),
    ("slantDashDot", LineStyle::SlantDashDot, 2),
    ("double", LineStyle::Double, 3),
];

pub(super) fn line(node: Option<Node<'_, '_>>, colors: &Colors) -> Result<Option<BorderLine>> {
    lined(node, |color| colors.resolve(color, [0; 3]))
}

fn lined<C>(
    node: Option<Node<'_, '_>>,
    read: impl Fn(Option<Node<'_, '_>>) -> Result<C>,
) -> Result<Option<BorderLine<C>>> {
    let Some(node) = node else { return Ok(None) };
    let name = match node.attribute("style") {
        None | Some("none") => return Ok(None),
        Some(name) => name,
    };
    let (_, style, width) = LINES
        .iter()
        .find(|(key, ..)| *key == name)
        .ok_or(Error::InvalidXml)?;
    Ok(Some(BorderLine {
        width_emu: width * PIXEL,
        style: *style,
        rgb: read(child(node, "color")?)?,
    }))
}

/// Strict files name the sides by the reading direction.
fn side<'a, 'i>(
    node: Node<'a, 'i>,
    name: &'static str,
    strict: &'static str,
) -> Result<Option<Node<'a, 'i>>> {
    Ok(child(node, name)?.or(child(node, strict)?))
}

pub(super) fn borders(node: Node<'_, '_>, colors: &Colors) -> Result<CellBorders> {
    let diagonal = line(child(node, "diagonal")?, colors)?;
    let shown = |key| -> Result<Option<BorderLine>> {
        let shown = flag(node, key)? == Some(true);
        Ok(diagonal.filter(|_| shown))
    };
    Ok(CellBorders {
        left: line(side(node, "left", "start")?, colors)?,
        right: line(side(node, "right", "end")?, colors)?,
        top: line(child(node, "top")?, colors)?,
        bottom: line(child(node, "bottom")?, colors)?,
        down: shown("diagonalDown")?,
        up: shown("diagonalUp")?,
    })
}

/// The part of a fill that a differential format states. There a plain color is the one behind.
pub(in crate::sheet) fn rule_fill(node: Node<'_, '_>, colors: &Colors) -> Result<Option<RuleFill>> {
    if let Some(node) = child(node, "gradientFill")? {
        let fill = gradient(node, |color| colors.stated(color, [0; 3]))?;
        return Ok(fill.map(RuleFill::Gradient));
    }
    let Some(node) = child(node, "patternFill")? else {
        return Ok(None);
    };
    let pattern = match node.attribute("patternType") {
        None => None,
        Some("solid") => Some(RulePattern::Solid),
        Some("none") => Some(RulePattern::Empty),
        Some(name) => {
            let known = PATTERNS.iter().find(|(key, _)| *key == name);
            Some(RulePattern::Lines(known.ok_or(Error::InvalidXml)?.1))
        }
    };
    let stated = |name, automatic| -> Result<Option<SheetColor>> {
        let color = child(node, name)?;
        color
            .map(|color| colors.stated(color, automatic))
            .transpose()
    };
    Ok(Some(RuleFill::Plain {
        pattern,
        ink: stated("fgColor", [0; 3])?,
        paper: stated("bgColor", [255; 3])?,
    }))
}

pub(in crate::sheet) fn rule_borders(node: Node<'_, '_>, colors: &Colors) -> Result<RuleBorders> {
    // A side without a style takes the line of the cell away.
    let line = |node: Option<Node<'_, '_>>| -> Result<RuleLine> {
        let stated = node.map(|node| {
            lined(Some(node), |color| match color {
                Some(color) => colors.stated(color, [0; 3]),
                None => Ok(SheetColor::default()),
            })
        });
        stated.transpose()
    };
    Ok(RuleBorders {
        left: line(side(node, "left", "start")?)?,
        top: line(child(node, "top")?)?,
        right: line(side(node, "right", "end")?)?,
        bottom: line(child(node, "bottom")?)?,
    })
}

const HORIZONTAL: [(&str, CellHorizontal); 8] = [
    ("general", CellHorizontal::General),
    ("left", CellHorizontal::Left),
    ("center", CellHorizontal::Center),
    ("right", CellHorizontal::Right),
    ("fill", CellHorizontal::Fill),
    ("justify", CellHorizontal::Justify),
    ("centerContinuous", CellHorizontal::CenterAcross),
    ("distributed", CellHorizontal::Distributed),
];

const VERTICAL: [(&str, CellVertical); 5] = [
    ("top", CellVertical::Top),
    ("center", CellVertical::Center),
    ("bottom", CellVertical::Bottom),
    ("justify", CellVertical::Justify),
    ("distributed", CellVertical::Distributed),
];

fn named<T: Copy + Default>(node: Node<'_, '_>, key: &str, names: &[(&str, T)]) -> Result<T> {
    let Some(value) = node.attribute(key) else {
        return Ok(T::default());
    };
    names
        .iter()
        .find(|(name, _)| *name == value)
        .map(|(_, value)| *value)
        .ok_or(Error::InvalidXml)
}

pub(in crate::sheet) fn alignment(node: Node<'_, '_>) -> Result<CellAlignment> {
    let turn = node.attribute("textRotation").map_or(Ok(0), number)?;
    Ok(CellAlignment {
        horizontal: named(node, "horizontal", &HORIZONTAL)?,
        vertical: named(node, "vertical", &VERTICAL)?,
        indent_emu: node
            .attribute("indent")
            .map_or(Ok(0), number)?
            .checked_mul(INDENT)
            .ok_or(Error::InvalidXml)?,
        // Quarter turns are cell directions. Above 90 the angle counts clockwise.
        rotation: match turn {
            0..=89 => turn as i16,
            91..=179 => 90 - turn as i16,
            _ => 0,
        },
        stacked: turn == 255,
        shrink: flag(node, "shrinkToFit")? == Some(true),
    })
}

/// Looks of the loaded formats. Formats with equal looks share one record.
#[derive(Default)]
pub(in crate::sheet) struct Looks<'a> {
    pub(super) fills: Vec<Node<'a, 'a>>,
    pub(super) borders: Vec<Node<'a, 'a>>,
    pub(super) colors: Colors,
    borders_of: Vec<u32>,
    // Each look with the first format that has it.
    known: BTreeMap<Arc<CellLook>, u32>,
    values: BTreeMap<u32, (u32, Arc<CellLook>)>,
}

impl<'a> Looks<'a> {
    pub(in crate::sheet) fn new(styles: Node<'a, '_>, count: usize) -> Result<Self> {
        let list = |key, item| -> Result<Vec<Node<'a, 'a>>> {
            Ok(child(styles, key)?
                .into_iter()
                .flat_map(|n| children(n, item))
                .collect())
        };
        Ok(Self {
            fills: list("fills", "fill")?,
            borders: list("borders", "border")?,
            borders_of: vec![0; count],
            ..Self::default()
        })
    }

    pub(in crate::sheet) fn set_colors(&mut self, colors: Colors) {
        self.colors = colors;
    }

    pub(in crate::sheet) fn colors(&self) -> Colors {
        self.colors.clone()
    }

    /// The border record that a cell format uses.
    pub(super) fn border(&self, format: u32) -> u32 {
        self.borders_of.get(format as usize).copied().unwrap_or(0)
    }

    pub(in crate::sheet) fn get(&self, format: u32) -> Option<&Arc<CellLook>> {
        self.values.get(&format).map(|(_, look)| look)
    }

    /// Equal looks share one key, so blocks can compare effects without borrowing the table.
    pub(in crate::sheet) fn key(&self, format: u32) -> Option<u32> {
        self.values.get(&format).map(|&(first, _)| first)
    }

    // A record named by the cell format applies even when its apply flag is off, as in Excel.
    pub(in crate::sheet) fn load(
        &mut self,
        key: u32,
        format: Node<'_, '_>,
        parent: Option<Node<'_, '_>>,
        aligned: Option<Node<'_, '_>>,
        font: eoc_model::Format,
    ) -> Result<()> {
        let id = |name| -> Result<u32> {
            format
                .attribute(name)
                .or_else(|| parent.and_then(|n| n.attribute(name)))
                .map_or(Ok(0), number)
        };
        let [fill_id, border_id] = [id("fillId")?, id("borderId")?];
        self.borders_of[key as usize] = border_id;
        let look = CellLook {
            font,
            fill: match self.fills.get(fill_id as usize) {
                Some(&node) => fill(node, &self.colors)?,
                None => None,
            },
            borders: match self.borders.get(border_id as usize) {
                Some(&node) => borders(node, &self.colors)?,
                None => CellBorders::default(),
            },
            alignment: aligned.map(alignment).transpose()?.unwrap_or_default(),
            check_box: features::complement(format)?
                .is_some_and(|i| self.colors.0.boxes.get(i as usize) == Some(&true)),
        };
        if look != CellLook::default() {
            let look = Arc::new(look);
            let shared = match self.known.get_key_value(&look) {
                Some((shared, &first)) => (first, shared.clone()),
                None => {
                    self.known.insert(look.clone(), key);
                    (key, look)
                }
            };
            self.values.insert(key, shared);
        }
        Ok(())
    }
}
