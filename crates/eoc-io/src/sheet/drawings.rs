//! ISO/IEC 29500-1 §§20.5.2 and 21.2. Drawings are shown and stay as stored in the package.
use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{
    CellPoint, CellRange, ChartTheme, Drawing, DrawingAnchor, DrawingFollow, DrawingStyle, Fill,
    ObjectId, Picture, PictureData, Segment, Shape, SheetDrawing, SheetGraphic, Stroke, VectorPath,
};
use roxmltree::Node;

use super::constraints::flag;
use super::slicers::{self, Shown};
use super::{COLUMNS, ROWS, child, number, root};
use crate::opc::{Opc, picture};
use crate::slides::design::colors::read_fonts;
use crate::word::theme::{SLOTS, Scheme, Swatches};
use crate::{Conformance, Error, Result, chart, xml};

mod carry;
mod insert;
mod links;
mod write;
pub(crate) use carry::{Carried, carried, carry, verify};
pub(super) use insert::{insert, split};
pub(crate) use write::charts;
pub(super) use write::{edit_as, exchanged, write};

const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

pub(crate) fn namespace(class: Conformance) -> &'static str {
    match class {
        Conformance::Strict => "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing",
        Conformance::Transitional => {
            "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
        }
    }
}

fn elements<'a, 'i>(parent: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    xml::children(parent).filter(Node::is_element)
}

fn get<'a, 'i>(parent: Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    elements(parent).find(|n| n.has_tag_name((ns, name)))
}

fn emu(node: Node<'_, '_>, key: &str) -> Result<i64> {
    let value = node.attribute(key).ok_or(Error::InvalidXml)?;
    value.trim().parse().map_err(|_| Error::InvalidXml)
}

fn size(node: Node<'_, '_>) -> Result<[u64; 2]> {
    let [w, h] = [emu(node, "cx")?, emu(node, "cy")?];
    Ok([
        u64::try_from(w).map_err(|_| Error::InvalidXml)?,
        u64::try_from(h).map_err(|_| Error::InvalidXml)?,
    ])
}

pub(super) fn point(node: Node<'_, '_>, ns: &str) -> Result<CellPoint> {
    let text = |name| {
        get(node, ns, name)
            .and_then(|n| n.text())
            .map(str::trim)
            .ok_or(Error::InvalidXml)
    };
    let offset = |name| -> Result<u64> {
        // A negative offset occurs in damaged files and means the edge itself.
        let value: i64 = text(name)?.parse().map_err(|_| Error::InvalidXml)?;
        Ok(value.max(0) as u64)
    };
    let (row, column) = (number(text("row")?)?, number(text("col")?)?);
    if row >= ROWS || column >= COLUMNS {
        return Err(Error::InvalidXml);
    }
    Ok(CellPoint {
        row,
        column,
        offset: [offset("colOff")?, offset("rowOff")?],
    })
}

fn anchor(node: Node<'_, '_>, ns: &str) -> Result<Option<DrawingAnchor>> {
    let part = |name| get(node, ns, name).ok_or(Error::InvalidXml);
    Ok(Some(match node.tag_name().name() {
        "twoCellAnchor" => {
            let (from, to) = (point(part("from")?, ns)?, point(part("to")?, ns)?);
            if to.row < from.row || to.column < from.column {
                return Err(Error::InvalidXml);
            }
            DrawingAnchor::Cells([from, to])
        }
        "oneCellAnchor" => DrawingAnchor::Cell {
            from: point(part("from")?, ns)?,
            size: size(part("ext")?)?,
        },
        "absoluteAnchor" => {
            let pos = part("pos")?;
            DrawingAnchor::Sheet {
                at: [emu(pos, "x")?.max(0) as u64, emu(pos, "y")?.max(0) as u64],
                size: size(part("ext")?)?,
            }
        }
        _ => return Ok(None),
    }))
}

enum Paint {
    None,
    Solid([u8; 3]),
    /// Gradients, pictures, patterns and colors that are not opaque.
    Unknown,
}

struct Theme<'t, 'i> {
    swatches: Swatches,
    formats: Option<Node<'t, 'i>>,
}

/// Offset and scale from the units of a group to the area of the anchor.
#[derive(Clone, Copy)]
struct Space {
    offset: [f64; 2],
    scale: [f64; 2],
}

struct Reader<'b, 'a, 't, 'i> {
    book: &'b Opc<'a>,
    path: &'b str,
    x: &'static str,
    a: &'static str,
    theme: &'b Theme<'t, 'i>,
    cache: &'b mut BTreeMap<String, PictureData>,
    remaining: &'b mut usize,
    items: Vec<(Drawing, DrawingStyle)>,
    partial: bool,
}

struct Transform {
    at: [i64; 2],
    size: [u64; 2],
    angle: i32,
    flips: [bool; 2],
}

const LINE: u64 = 9525;

impl Reader<'_, '_, '_, '_> {
    fn color(&self, holder: Node<'_, '_>, base: Option<[u8; 3]>) -> Result<Option<[u8; 3]>> {
        let node = elements(holder).next().ok_or(Error::InvalidXml)?;
        self.theme.swatches.color(node, self.book.class, base)
    }

    fn paint(&self, props: Node<'_, '_>, base: Option<[u8; 3]>) -> Result<Option<Paint>> {
        for node in elements(props).filter(|n| n.tag_name().namespace() == Some(self.a)) {
            return Ok(Some(match node.tag_name().name() {
                "noFill" => Paint::None,
                "solidFill" => self.color(node, base)?.map_or(Paint::Unknown, Paint::Solid),
                "gradFill" | "blipFill" | "pattFill" | "grpFill" => Paint::Unknown,
                _ => continue,
            }));
        }
        Ok(None)
    }

    fn transform(&self, node: Node<'_, '_>) -> Result<Option<Transform>> {
        let (Some(off), Some(ext)) = (get(node, self.a, "off"), get(node, self.a, "ext")) else {
            return Ok(None);
        };
        let angle = node.attribute("rot").map_or(Ok(0), |value| {
            value.trim().parse::<i32>().map_err(|_| Error::InvalidXml)
        })?;
        Ok(Some(Transform {
            at: [emu(off, "x")?, emu(off, "y")?],
            size: size(ext)?,
            angle,
            flips: [
                flag(node, "flipH")? == Some(true),
                flag(node, "flipV")? == Some(true),
            ],
        }))
    }

    /// The entry that a style reference selects, counted from one, and the color it stands for.
    fn themed(
        &self,
        shape: Node<'_, '_>,
        reference: &str,
        list: &str,
        read: impl FnOnce(&Self, Node<'_, '_>, Option<[u8; 3]>) -> Result<Paint>,
    ) -> Result<Paint> {
        let Some(node) = get(shape, self.x, "style").and_then(|n| get(n, self.a, reference)) else {
            return Ok(Paint::None);
        };
        let index = number(node.attribute("idx").ok_or(Error::InvalidXml)?)? as usize;
        let Some(index) = index.checked_sub(1) else {
            return Ok(Paint::None);
        };
        let entry = self
            .theme
            .formats
            .and_then(|formats| get(formats, self.a, list))
            .and_then(|list| elements(list).nth(index));
        let Some(entry) = entry else {
            return Ok(Paint::Unknown);
        };
        let base = match elements(node).next() {
            Some(_) => self.color(node, None)?,
            None => None,
        };
        read(self, entry, base)
    }

    fn fill(&self, shape: Node<'_, '_>, props: Node<'_, '_>) -> Result<Paint> {
        if let Some(paint) = self.paint(props, None)? {
            return Ok(paint);
        }
        self.themed(shape, "fillRef", "fillStyleLst", |reader, entry, base| {
            if !entry.has_tag_name((reader.a, "solidFill")) {
                return Ok(Paint::Unknown);
            }
            let color = reader.color(entry, base)?;
            Ok(color.map_or(Paint::Unknown, Paint::Solid))
        })
    }

    fn stroke(&mut self, shape: Node<'_, '_>, props: Node<'_, '_>) -> Result<Option<Stroke>> {
        let own = get(props, self.a, "ln");
        let mut width = None;
        let mut paint = None;
        if let Some(line) = own {
            width = line
                .attribute("w")
                .map(|v| v.trim().parse::<u64>().map_err(|_| Error::InvalidXml))
                .transpose()?;
            paint = self.paint(line, None)?;
            let set = |name: &str, key: &str, plain: &str| {
                get(line, self.a, name)
                    .is_some_and(|n| n.attribute(key).is_some_and(|value| value != plain))
            };
            // Dashes and arrow heads have no drawn form.
            self.partial |= set("prstDash", "val", "solid")
                || get(line, self.a, "custDash").is_some()
                || set("headEnd", "type", "none")
                || set("tailEnd", "type", "none")
                || line.attribute("cmpd").is_some_and(|v| v != "sng");
        }
        let mut inherited = None;
        if paint.is_none() || width.is_none() {
            let found = self.themed(shape, "lnRef", "lnStyleLst", |reader, entry, base| {
                inherited = entry
                    .attribute("w")
                    .and_then(|v| v.trim().parse::<u64>().ok());
                Ok(reader.paint(entry, base)?.unwrap_or(Paint::None))
            })?;
            paint = paint.or(Some(found));
        }
        let width_emu = width.or(inherited).unwrap_or(LINE).max(1);
        Ok(match paint {
            Some(Paint::Solid([r, g, b])) => Some(Stroke {
                width_emu,
                rgba: [r, g, b, 255],
            }),
            Some(Paint::Unknown) => {
                self.partial = true;
                None
            }
            _ => None,
        })
    }

    fn effects(&mut self, shape: Node<'_, '_>, props: Node<'_, '_>) -> Result<()> {
        let own = ["effectLst", "effectDag", "scene3d", "sp3d"]
            .into_iter()
            .filter_map(|name| get(props, self.a, name))
            .collect::<Vec<_>>();
        self.partial |= own
            .iter()
            .any(|node| elements(*node).next().is_some() || node.has_tag_name((self.a, "sp3d")));
        if !own
            .iter()
            .any(|node| node.has_tag_name((self.a, "effectLst")))
        {
            let theme = self.themed(shape, "effectRef", "effectStyleLst", |reader, entry, _| {
                let empty = elements(entry).all(|n| {
                    n.has_tag_name((reader.a, "effectLst")) && elements(n).next().is_none()
                });
                Ok(if empty { Paint::None } else { Paint::Unknown })
            })?;
            self.partial |= matches!(theme, Paint::Unknown);
        }
        Ok(())
    }

    fn picture(&mut self, node: Node<'_, '_>) -> Result<Option<Shape>> {
        let Some(fill) = get(node, self.x, "blipFill") else {
            return Ok(None);
        };
        let Some(blip) = get(fill, self.a, "blip") else {
            return Ok(None);
        };
        let Some(id) = blip.attribute((self.book.class.rel(), "embed")) else {
            return Ok(None);
        };
        if get(fill, self.a, "tile").is_some() {
            return Ok(None);
        }
        self.partial |= elements(blip).any(|n| !n.has_tag_name((self.a, "extLst")));
        let crop = match picture::crop(get(fill, self.a, "srcRect")) {
            Ok(crop) => crop,
            Err(Error::Unsupported) => return Ok(None),
            Err(error) => return Err(error),
        };
        let name = self.book.related(self.path, id, "image")?;
        let data = if let Some(data) = self.cache.get(&name) {
            data.clone()
        } else {
            let data = match picture::read(self.book, self.path, id) {
                Ok(data) => data,
                Err(Error::Image(_) | Error::Unsupported) => return Ok(None),
                Err(error) => return Err(error),
            };
            *self.remaining = self
                .remaining
                .checked_sub(data.bytes().len())
                .ok_or(Error::Limit)?;
            self.cache.insert(name, data.clone());
            data
        };
        Ok(Some(Shape::Picture(Picture {
            data,
            crop,
            alt_text: String::new(),
        })))
    }

    fn geometry(&self, props: Node<'_, '_>, [w, h]: [u64; 2]) -> Result<Option<Shape>> {
        let Some(preset) = get(props, self.a, "prstGeom") else {
            return Ok(None);
        };
        let guides = get(preset, self.a, "avLst").map_or(0, |list| elements(list).count());
        let (w, h) = (w as i64, h as i64);
        let polygon = |points: &[[i64; 2]], close: bool| {
            let mut segments = vec![Segment::Move(points[0])];
            segments.extend(points[1..].iter().map(|&at| Segment::Line(at)));
            if close {
                segments.push(Segment::Close);
            }
            Shape::Path(VectorPath {
                segments,
                even_odd: false,
            })
        };
        let kind = preset.attribute("prst").ok_or(Error::InvalidXml)?;
        if kind == "roundRect" {
            let adjust = match get(preset, self.a, "avLst").and_then(|n| elements(n).next()) {
                None => 16_667,
                Some(guide) => {
                    let value = guide.attribute("fmla").and_then(|v| v.strip_prefix("val "));
                    let Some(value) = value.and_then(|v| v.trim().parse::<i64>().ok()) else {
                        return Ok(None);
                    };
                    value.clamp(0, 50_000)
                }
            };
            return Ok(Some(rounded(w, h, w.min(h) * adjust / 100_000)));
        }
        if guides != 0 {
            return Ok(None);
        }
        Ok(Some(match kind {
            "rect" | "flowChartProcess" => Shape::Rectangle,
            "ellipse" | "flowChartConnector" => Shape::Ellipse,
            "line" | "straightConnector1" => polygon(&[[0, 0], [w, h]], false),
            "triangle" => polygon(&[[w / 2, 0], [w, h], [0, h]], true),
            "rtTriangle" => polygon(&[[0, 0], [w, h], [0, h]], true),
            "diamond" | "flowChartDecision" => {
                polygon(&[[w / 2, 0], [w, h / 2], [w / 2, h], [0, h / 2]], true)
            }
            _ => return Ok(None),
        }))
    }

    /// False when the object has no drawn form at all.
    fn object(&mut self, node: Node<'_, '_>, space: Option<Space>, depth: u32) -> Result<bool> {
        if depth > 32 {
            return Err(Error::Limit);
        }
        if node.has_tag_name((self.x, "grpSp")) {
            return self.group(node, space, depth);
        }
        let pictured = node.has_tag_name((self.x, "pic"));
        if !pictured && !node.has_tag_name((self.x, "sp")) && !node.has_tag_name((self.x, "cxnSp"))
        {
            return Ok(false);
        }
        let Some(props) = get(node, self.x, "spPr") else {
            return Ok(false);
        };
        let transform = match get(props, self.a, "xfrm") {
            Some(node) => self.transform(node)?,
            None => None,
        };
        let Some(transform) = transform else {
            return Ok(false);
        };
        let shape = if pictured {
            let plain = get(props, self.a, "prstGeom")
                .is_none_or(|n| matches!(n.attribute("prst"), None | Some("rect")));
            self.partial |= !plain || get(props, self.a, "custGeom").is_some();
            self.picture(node)?
        } else {
            self.geometry(props, transform.size)?
        };
        let Some(shape) = shape else {
            return Ok(false);
        };
        let mut style = DrawingStyle {
            angle: transform.angle,
            flip_x: transform.flips[0],
            flip_y: transform.flips[1],
            ..DrawingStyle::default()
        };
        let line = matches!(&shape, Shape::Path(path) if !path.segments.contains(&Segment::Close));
        if !pictured && !line {
            match self.fill(node, props)? {
                Paint::None => {}
                Paint::Solid([r, g, b]) => style.fill = Some(Fill::Solid([r, g, b, 255])),
                Paint::Unknown => return Ok(false),
            }
        }
        style.stroke = self.stroke(node, props)?;
        self.effects(node, props)?;
        self.partial |= get(node, self.x, "txBody").is_some_and(|body| {
            body.descendants()
                .any(|n| n.has_tag_name((self.a, "t")) && n.text().is_some_and(|s| !s.is_empty()))
        });
        // The anchor gives the size of a single object, so only group members keep a position.
        let (at, size) = match space {
            None => ([0; 2], transform.size),
            Some(space) => {
                let at = std::array::from_fn(|i| {
                    ((transform.at[i] as f64 - space.offset[i]) * space.scale[i]).round() as i64
                });
                let size: [u64; 2] = std::array::from_fn(|i| {
                    (transform.size[i] as f64 * space.scale[i]).round().max(0.) as u64
                });
                (at, size)
            }
        };
        let shape = match shape {
            Shape::Path(path) => Shape::Path(resize(path, transform.size, size)),
            shape => shape,
        };
        *self.remaining = self
            .remaining
            .checked_sub(size_of::<(Drawing, DrawingStyle)>())
            .ok_or(Error::Limit)?;
        self.items.push((
            Drawing {
                left_emu: at[0],
                top_emu: at[1],
                width_emu: size[0],
                height_emu: size[1],
                shape,
            },
            style,
        ));
        Ok(true)
    }

    fn group(&mut self, node: Node<'_, '_>, outer: Option<Space>, depth: u32) -> Result<bool> {
        let Some(node_xfrm) =
            get(node, self.x, "grpSpPr").and_then(|props| get(props, self.a, "xfrm"))
        else {
            return Ok(false);
        };
        let (Some(transform), Some(origin), Some(extent)) = (
            self.transform(node_xfrm)?,
            get(node_xfrm, self.a, "chOff"),
            get(node_xfrm, self.a, "chExt"),
        ) else {
            return Ok(false);
        };
        let inner = size(extent)?;
        if transform.angle != 0 || transform.flips != [false; 2] || inner.contains(&0) {
            return Ok(false);
        }
        let origin = [emu(origin, "x")? as f64, emu(origin, "y")? as f64];
        let own: [f64; 2] = std::array::from_fn(|i| transform.size[i] as f64 / inner[i] as f64);
        let space = match outer {
            None => Space {
                offset: origin,
                scale: own,
            },
            Some(outer) => Space {
                // Position in the outer group: (at - outer.offset + (v - origin) * own) * outer.scale.
                offset: std::array::from_fn(|i| {
                    origin[i] - (transform.at[i] as f64 - outer.offset[i]) / own[i]
                }),
                scale: std::array::from_fn(|i| own[i] * outer.scale[i]),
            },
        };
        for member in elements(node) {
            if matches!(member.tag_name().name(), "nvGrpSpPr" | "grpSpPr" | "extLst") {
                continue;
            }
            if !self.object(member, Some(space), depth + 1)? {
                return Ok(false);
            }
        }
        Ok(!self.items.is_empty())
    }
}

fn resize(mut path: VectorPath, from: [u64; 2], to: [u64; 2]) -> VectorPath {
    if from == to {
        return path;
    }
    let at = |point: [i64; 2]| {
        std::array::from_fn(|i| {
            if from[i] == 0 {
                0
            } else {
                (point[i] as f64 * to[i] as f64 / from[i] as f64).round() as i64
            }
        })
    };
    for segment in &mut path.segments {
        *segment = match *segment {
            Segment::Move(a) => Segment::Move(at(a)),
            Segment::Line(a) => Segment::Line(at(a)),
            Segment::Quadratic(a, b) => Segment::Quadratic(at(a), at(b)),
            Segment::Cubic(a, b, c) => Segment::Cubic(at(a), at(b), at(c)),
            Segment::Close => Segment::Close,
        };
    }
    path
}

fn rounded(w: i64, h: i64, r: i64) -> Shape {
    // Distance of a control point from the corner of a quarter circle.
    let c = (r as f64 * (1. - 4. * (std::f64::consts::SQRT_2 - 1.) / 3.)).round() as i64;
    Shape::Path(VectorPath {
        segments: vec![
            Segment::Move([r, 0]),
            Segment::Line([w - r, 0]),
            Segment::Cubic([w - c, 0], [w, c], [w, r]),
            Segment::Line([w, h - r]),
            Segment::Cubic([w, h - c], [w - c, h], [w - r, h]),
            Segment::Line([r, h]),
            Segment::Cubic([c, h], [0, h - c], [0, h - r]),
            Segment::Line([0, r]),
            Segment::Cubic([0, c], [c, 0], [r, 0]),
            Segment::Close,
        ],
        even_odd: false,
    })
}

fn chart_part(book: &Opc<'_>, path: &str, frame: Node<'_, '_>) -> Result<Option<String>> {
    let c = chart::namespace(book.class);
    frame
        .descendants()
        .find(|n| n.has_tag_name((c, "chart")))
        .and_then(|n| n.attribute((book.class.rel(), "id")))
        .map(|link| book.related(path, link, "chart"))
        .transpose()
}

/// The drawing part of a worksheet.
pub(super) fn part(book: &Opc<'_>, path: &str, sheet: Node<'_, '_>) -> Result<Option<String>> {
    child(sheet, "drawing")?
        .map(|link| {
            let id = link
                .attribute((book.class.rel(), "id"))
                .ok_or(Error::InvalidXml)?;
            book.related(path, id, "drawing")
        })
        .transpose()
}

/// The frame of a slicer or timeline. Its fallback is a box that tells older programs about it.
fn slicer_frame<'a, 'i>(anchor: Node<'a, 'i>, x: &str) -> Option<Node<'a, 'i>> {
    let inner = |node: Node<'a, 'i>, ns: &str, name: &str| {
        node.children().find(|n| n.has_tag_name((ns, name)))
    };
    let content = inner(anchor, MC, "AlternateContent")?;
    let frame = inner(inner(content, MC, "Choice")?, x, "graphicFrame")?;
    slicers::shown(frame).map(|_| frame)
}

type Placed<'a, 'i> = (Node<'a, 'i>, DrawingAnchor, Node<'a, 'i>);

/// The corners of the boxes of notes by their numbers.
pub(super) fn note_boxes(book: &Opc<'_>, part: &str) -> Result<BTreeMap<String, [CellPoint; 2]>> {
    let doc = xml::parse(book.xml(part)?)?;
    let x = namespace(book.class);
    let mut found = BTreeMap::new();
    for entry in doc.root_element().children().filter(|n| is_note_box(*n)) {
        let named = |n: &Node<'_, '_>| n.has_tag_name((x, "cNvPr"));
        let number = entry
            .descendants()
            .find(named)
            .and_then(|n| n.attribute("id"));
        let place = entry
            .descendants()
            .find(|n| n.has_tag_name((x, "twoCellAnchor")));
        if let (Some(number), Some(place)) = (number, place)
            && let Some(DrawingAnchor::Cells(corners)) = anchor(place, x)?
        {
            found.insert(number.to_owned(), corners);
        }
    }
    Ok(found)
}

/// The box of a note, which a strict workbook of Excel repeats for readers without VML.
fn is_note_box(node: Node<'_, '_>) -> bool {
    node.has_tag_name((xml::MC, "AlternateContent"))
        && elements_of(node, "Choice").any(|choice| {
            choice.attribute("Requires") == Some("v") && choice.first_element_child().is_none()
        })
}

fn elements_of<'a, 'i>(
    parent: Node<'a, 'i>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    parent
        .children()
        .filter(move |node| node.has_tag_name((xml::MC, name)))
}

/// Every anchor with its object, in the order they are stacked.
fn placed<'a, 'i>(root: Node<'a, 'i>, x: &str) -> Result<Vec<Placed<'a, 'i>>> {
    let mut found = Vec::new();
    for node in elements(root) {
        crate::stream::checkpoint()?;
        let choice = node.parent().and_then(|branch| branch.parent());
        if choice.is_some_and(is_note_box) {
            continue;
        }
        let object = slicer_frame(node, x).or_else(|| {
            elements(node).find(|n| {
                n.tag_name().namespace() == Some(x)
                    && !matches!(
                        n.tag_name().name(),
                        "from" | "to" | "pos" | "ext" | "clientData"
                    )
            })
        });
        if let Some(anchor) = anchor(node, x)?
            && let Some(object) = object
        {
            found.push((node, anchor, object));
        }
    }
    Ok(found)
}

struct Framed {
    graphic: SheetGraphic,
    /// Some of it has no drawn form.
    partial: bool,
    references: Vec<Option<CellRange>>,
    untracked: bool,
}

/// The chart of a frame and the cells it names.
fn chart(
    book: &Opc<'_>,
    path: &str,
    frame: Node<'_, '_>,
    sheets: &[(ObjectId, &str)],
    remaining: &mut usize,
) -> Result<Framed> {
    let mut framed = Framed {
        graphic: SheetGraphic::Unsupported,
        partial: false,
        references: Vec::new(),
        untracked: false,
    };
    let Some(part) = chart_part(book, path, frame)? else {
        return Ok(framed);
    };
    let source = book.xml(&part)?;
    let notes = chart::Notes::default();
    // Only the first chart of a group is known, so the cells of the others cannot be followed.
    let c = chart::namespace(book.class);
    let several = frame
        .descendants()
        .filter(|n| n.has_tag_name((c, "chart")))
        .count()
        > 1;
    match chart::read_bound(source, sheets, None, &notes) {
        Ok(chart) => {
            *remaining = remaining.checked_sub(source.len()).ok_or(Error::Limit)?;
            framed.graphic = SheetGraphic::Chart(chart);
            framed.partial = !notes.visible().is_empty();
        }
        Err(error) if error.interrupted() => return Err(error),
        // A chart with another meaning counts as not drawn as a whole.
        Err(_) => {}
    }
    let drawn = matches!(framed.graphic, SheetGraphic::Chart(_));
    match xml::parse(source) {
        Ok(doc) => {
            let found = links::read(doc.root_element(), book.class, drawn, sheets);
            framed.references = found.0.into_iter().map(Some).collect();
            framed.untracked = found.1 || several;
        }
        Err(error) if error.interrupted() => return Err(error),
        Err(_) => framed.untracked = true,
    }
    *remaining = remaining
        .checked_sub(size_of_val(framed.references.as_slice()))
        .ok_or(Error::Limit)?;
    Ok(framed)
}

const CHARTEX_LINK: &str = "http://schemas.microsoft.com/office/2014/relationships/chartEx";

/// The frame of a newer chart, which older programs replace with a note.
fn extended_frame<'a, 'i>(anchor: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    anchor
        .children()
        .filter(|n| n.has_tag_name((xml::MC, "AlternateContent")))
        .flat_map(|n| n.children().filter(|n| n.has_tag_name((xml::MC, "Choice"))))
        .filter_map(|n| n.first_element_child())
        .find(|n| {
            n.descendants()
                .any(|n| n.has_tag_name((chart::CHARTEX, "chart")))
        })
}

fn extended_part(book: &Opc<'_>, path: &str, frame: Node<'_, '_>) -> Result<Option<String>> {
    frame
        .descendants()
        .find(|n| n.has_tag_name((chart::CHARTEX, "chart")))
        .and_then(|n| n.attribute((book.class.rel(), "id")))
        .map(|link| book.linked(path, link, CHARTEX_LINK))
        .transpose()
}

fn styles<'a>(book: &Opc<'a>, part: &str) -> Result<chart::Styles<'a>> {
    let find = |kind: &str| {
        let base = "http://schemas.microsoft.com/office/2011/relationships";
        book.extra(part, &format!("{base}/{kind}"))
    };
    Ok(chart::Styles {
        style: find("chartStyle")?,
        colors: find("chartColorStyle")?,
    })
}

/// None when the kind has no drawn form, which leaves the note for older programs.
fn extended(
    book: &Opc<'_>,
    path: &str,
    frame: Node<'_, '_>,
    names: &chart::Names<'_>,
    remaining: &mut usize,
) -> Result<Option<(SheetGraphic, bool)>> {
    let Some(part) = extended_part(book, path, frame)? else {
        return Ok(None);
    };
    let source = book.xml(&part)?;
    let notes = chart::Notes::default();
    let styles = styles(book, &part)?;
    match chart::read_extended(source, book.class, names, styles, &notes) {
        Ok(chart) => {
            *remaining = remaining.checked_sub(source.len()).ok_or(Error::Limit)?;
            let partial = notes.partial();
            Ok(Some((SheetGraphic::Extended(Box::new(chart)), partial)))
        }
        Err(error) if error.interrupted() => Err(error),
        Err(_) => Ok(None),
    }
}

/// Whether an undrawn newer chart names cells itself, or a worksheet that is not loaded yet.
/// Names of the workbook follow their cells.
fn extended_cells(
    book: &Opc<'_>,
    path: &str,
    frame: Node<'_, '_>,
    names: &chart::Names<'_>,
) -> Result<bool> {
    let Some(part) = extended_part(book, path, frame)? else {
        return Ok(false);
    };
    let doc = xml::parse(book.xml(&part)?)?;
    let mut formulas = doc
        .descendants()
        .filter(|n| n.has_tag_name((chart::CHARTEX, "f")));
    Ok(formulas.any(|n| {
        let text = n.text().unwrap_or_default().trim();
        match names.defined.get(text) {
            Some(range) => !range.contains("#REF!") && names.range(text).is_err(),
            None => !text.is_empty(),
        }
    }))
}

/// Workbook names without the ones of single sheets.
fn defined(workbook: &str) -> Result<BTreeMap<String, String>> {
    let doc = xml::parse(workbook)?;
    let Some(list) = child(doc.root_element(), "definedNames")? else {
        return Ok(BTreeMap::new());
    };
    let named = elements(list).filter(|n| !n.has_attribute("localSheetId"));
    Ok(named
        .filter_map(|n| Some((n.attribute("name")?.to_owned(), n.text()?.trim().to_owned())))
        .collect())
}

/// Every drawing of a worksheet, in the order they are stacked.
pub(super) fn read(
    book: &Opc<'_>,
    path: &str,
    sheet: Node<'_, '_>,
    sheets: &[(ObjectId, &str)],
    cache: &mut BTreeMap<String, PictureData>,
    remaining: &mut usize,
) -> Result<Vec<SheetDrawing>> {
    let Some(part) = part(book, path, sheet)? else {
        return Ok(Vec::new());
    };
    let doc = xml::parse(book.xml(&part)?)?;
    let x = namespace(book.class);
    let a = book.class.drawing();
    let themes = book
        .single_related(book.main, "theme")?
        .map(|path| xml::parse(book.xml(&path)?))
        .transpose()?;
    let theme = match &themes {
        Some(doc) => Theme {
            // A damaged theme leaves the shapes that need it without a drawn form.
            swatches: Swatches::read(doc.root_element(), book.class).unwrap_or_default(),
            formats: get(doc.root_element(), a, "themeElements")
                .and_then(|n| get(n, a, "fmtScheme")),
        },
        None => Theme {
            swatches: Swatches::default(),
            formats: None,
        },
    };
    // Charts of a workbook with a damaged theme take the plain colors.
    let chart_theme = themes.as_ref().and_then(|doc| {
        let scheme = Scheme::parse(doc.root_element(), book.class).ok()?;
        let slots = SLOTS.into_iter().map(|slot| (slot, slot)).collect();
        let theme = scheme.theme(&slots).ok()?;
        let named = [&theme.major, &theme.minor];
        let scripts = read_fonts(doc.root_element(), book.class).unwrap_or_default();
        let named = !named.iter().any(|name| name.trim().is_empty());
        named.then(|| Arc::new(ChartTheme { theme, scripts }))
    });
    let slicers = slicers::read(book, path, sheets)?;
    let timelines = slicers::timelines(book, path, sheets)?;
    let own_looks = if slicers.is_empty() && timelines.is_empty() {
        slicers::Looks::default()
    } else {
        let styles = book.styles()?;
        let root = styles.as_ref().map(roxmltree::Document::root_element);
        slicers::looks(root, &super::styles::Colors::read(book, root)?)?
    };
    let names = book
        .xml(&part)?
        .contains(chart::CHARTEX)
        .then(|| defined(book.xml(book.main)?))
        .transpose()?;
    let names = names
        .as_ref()
        .map(|defined| chart::Names { sheets, defined });
    let mut drawings = Vec::new();
    for (node, anchor, object) in placed(root(&doc, x, "wsDr")?, x)? {
        crate::stream::checkpoint()?;
        let frame = extended_frame(node);
        let mut labelled = frame.unwrap_or(object).descendants();
        let named = labelled.find(|n| n.has_tag_name((x, "cNvPr")));
        let visible = !named.is_some_and(|n| matches!(n.attribute("hidden"), Some("1" | "true")));
        let follow = match node.attribute("editAs") {
            Some("oneCell") => DrawingFollow::Move,
            Some("absolute") => DrawingFollow::Fixed,
            None | Some("twoCell") => DrawingFollow::Resize,
            _ => return Err(Error::InvalidXml),
        };
        let text = |key| {
            named
                .and_then(|n| n.attribute(key))
                .unwrap_or("")
                .to_owned()
        };
        let partial;
        let mut references = Vec::new();
        let mut untracked = false;
        let newer = match frame.zip(names.as_ref()) {
            Some((frame, names)) => {
                let drawn = extended(book, &part, frame, names, remaining)?;
                untracked = drawn.is_none() && extended_cells(book, &part, frame, names)?;
                drawn
            }
            None => None,
        };
        let graphic = if let Some((graphic, missing)) = newer {
            partial = missing;
            graphic
        } else if object.has_tag_name((x, "graphicFrame")) {
            if let Some(shown) = slicers::shown(object) {
                let found = match shown {
                    Shown::Slicer(name) => slicers.get(name).map(|slicer| {
                        let drawn = eoc_table::slicers::draws_style(&slicer.style)
                            || own_looks.slicers.contains_key(&slicer.style);
                        (SheetGraphic::Slicer(slicer.clone().into()), drawn)
                    }),
                    Shown::Timeline(name) => timelines.get(name).map(|timeline| {
                        let drawn = eoc_table::timelines::draws_style(&timeline.style)
                            || own_looks.timelines.contains_key(&timeline.style);
                        (SheetGraphic::Timeline(timeline.clone().into()), drawn)
                    }),
                };
                let (graphic, drawn) = found.unwrap_or((SheetGraphic::Unsupported, false));
                partial = !drawn;
                graphic
            } else {
                let framed = chart(book, &part, object, sheets, remaining)?;
                partial = framed.partial;
                references = framed.references;
                untracked = framed.untracked;
                framed.graphic
            }
        } else {
            let mut reader = Reader {
                book,
                path: &part,
                x,
                a,
                theme: &theme,
                cache: &mut *cache,
                remaining: &mut *remaining,
                items: Vec::new(),
                partial: false,
            };
            let drawn = match reader.object(object, None, 0) {
                Ok(drawn) => drawn,
                Err(error) if error.interrupted() => return Err(error),
                Err(_) => false,
            };
            // The note for older programs stands in for a chart that is not drawn.
            partial = reader.partial || frame.is_some();
            let group = object.has_tag_name((x, "grpSp"));
            let extent = if group {
                get(object, x, "grpSpPr")
                    .and_then(|n| get(n, a, "xfrm"))
                    .and_then(|n| get(n, a, "ext"))
                    .map(size)
                    .transpose()?
            } else {
                reader
                    .items
                    .first()
                    .map(|(drawing, _)| [drawing.width_emu.max(1), drawing.height_emu.max(1)])
            };
            match extent.filter(|extent| drawn && !extent.contains(&0)) {
                Some(extent) => SheetGraphic::Shapes {
                    extent,
                    items: reader.items,
                },
                None => SheetGraphic::Unsupported,
            }
        };
        let printed = get(node, x, "clientData")
            .map(|n| flag(n, "fPrintsWithSheet"))
            .transpose()?
            .flatten()
            != Some(false)
            && visible;
        let (name, alt_text) = (text("name"), text("descr"));
        *remaining = remaining
            .checked_sub(size_of::<SheetDrawing>() + name.len() + alt_text.len())
            .ok_or(Error::Limit)?;
        drawings.push(SheetDrawing {
            name,
            alt_text,
            anchor,
            theme: chart_theme.clone().filter(|_| {
                matches!(graphic, SheetGraphic::Chart(_) | SheetGraphic::Extended(_))
                    || graphic.cached().is_some()
            }),
            references,
            untracked,
            follow,
            graphic,
            partial,
            visible,
            printed,
        });
    }
    Ok(drawings)
}
