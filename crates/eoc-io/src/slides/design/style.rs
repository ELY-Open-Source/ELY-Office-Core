//! Fill, line and text color that a shape takes from the theme through its style.
//! ECMA-376 Part 1 §20.1.4.1 and §20.1.4.2. What the shape states itself comes first.
use eoc_model::{
    CenterForm, ChartColor, ColorChange, ColorSource, ColorStop, Effects, LineJoin, PictureFill,
    Shadow, Stroke,
};

use super::cast::{self, Cast};
use super::pictured::{self, Media};
use super::{decode::Decoder, *};
use crate::slides::art::{
    form,
    patterns::{DOT_EMU, PATTERNS},
    presets,
};
use crate::word::theme::explicit;

mod table;
pub(super) use table::{TableStyles, apply as apply_tables};

const FILLS: [&str; 6] = [
    "noFill",
    "solidFill",
    "gradFill",
    "blipFill",
    "pattFill",
    "grpFill",
];
/// Width of a line that states none, in EMU.
const THIN: u64 = 9_525;

/// A theme color or the one that the shape supplies, with its changes.
#[derive(Clone)]
pub(super) enum Recipe {
    None,
    Supplied(Vec<ColorChange>),
    Own(ChartColor),
    /// Stops in thousandths of a percent, each with a color.
    Linear {
        angle: i32,
        scaled: bool,
        stops: Vec<(u32, Recipe)>,
    },
    Center {
        form: CenterForm,
        /// The lines follow the outline of the shape.
        follows: bool,
        focus: [u32; 4],
        area: [i32; 4],
        stops: Vec<(u32, Recipe)>,
    },
    Pattern {
        rows: [u8; 8],
        /// The dots, then what lies between them.
        colors: Box<[Recipe; 2]>,
    },
    Picture(Arc<PictureFill>),
}

/// What the lines of a gradient can follow. Rounded corners hardly show in them.
#[derive(Clone, Copy, PartialEq)]
enum Outline {
    Rectangle,
    Ellipse,
    Other,
}

/// The direction of a gradient whose angle counts on a square that is stretched to the shape.
fn stretched(angle: i32, [width, height]: [u64; 2]) -> i32 {
    let (sin, cos) = (f64::from(angle) / 60_000.).to_radians().sin_cos();
    let turned = (width as f64 * sin).atan2(height as f64 * cos);
    (turned.to_degrees().rem_euclid(360.) * 60_000.).round() as i32
}

impl Recipe {
    pub fn color(&self, theme: Option<&Theme>, supplied: Option<&ChartColor>) -> Option<[u8; 4]> {
        match self {
            Self::Own(color) => color.resolve(theme),
            Self::Supplied(changes) => supplied?.clone().with(changes).resolve(theme),
            Self::None
            | Self::Linear { .. }
            | Self::Center { .. }
            | Self::Pattern { .. }
            | Self::Picture(_) => None,
        }
    }

    /// The fill of an area of this size. The outer None stands for a color that is not known.
    fn fill(
        &self,
        theme: Option<&Theme>,
        supplied: Option<&ChartColor>,
        size: [u64; 2],
        outline: Outline,
    ) -> Option<Option<Fill>> {
        let mixed = |stops: &[(u32, Recipe)]| -> Option<Vec<ColorStop>> {
            let stops = stops.iter().map(|(offset, color)| {
                let rgba = color.color(theme, supplied)?;
                Some(ColorStop {
                    offset: *offset,
                    rgba,
                })
            });
            stops.collect()
        };
        Some(match self {
            Self::None => None,
            Self::Own(_) | Self::Supplied(_) => Some(Fill::Solid(self.color(theme, supplied)?)),
            Self::Linear {
                angle,
                scaled,
                stops,
            } => {
                let stops = mixed(stops)?;
                Some(Fill::Linear {
                    angle: if *scaled {
                        stretched(*angle, size)
                    } else {
                        *angle
                    },
                    stops,
                })
            }
            Self::Center {
                form,
                follows,
                focus,
                area,
                stops,
            } => {
                let form = match outline {
                    _ if !follows => *form,
                    Outline::Rectangle => CenterForm::Rectangle,
                    Outline::Ellipse if *focus == [50_000; 4] && *area == [0; 4] => {
                        CenterForm::Ellipse
                    }
                    _ => return None,
                };
                Some(Fill::Center {
                    form,
                    focus: *focus,
                    area: *area,
                    stops: mixed(stops)?,
                })
            }
            Self::Pattern { rows, colors } => Some(Fill::Pattern {
                rows: *rows,
                foreground: colors[0].color(theme, supplied)?,
                background: colors[1].color(theme, supplied)?,
                unit_emu: DOT_EMU,
            }),
            Self::Picture(picture) => Some(Fill::Picture(picture.clone())),
        })
    }
}

#[derive(Default)]
pub(super) struct Styles {
    fills: BTreeMap<u32, Recipe>,
    lines: BTreeMap<u32, (u64, Recipe, Option<LineJoin>)>,
    /// None for a style with a body in space.
    effects: BTreeMap<u32, Option<Cast>>,
}

#[derive(Default)]
pub(super) struct Look {
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    pub join: LineJoin,
    pub shadow: Option<Shadow>,
    pub effects: Effects,
    pub text: Option<[u8; 3]>,
    /// The first setting that is not drawn as the file states it.
    pub unread: Option<std::ops::Range<usize>>,
}

/// The corners that a line names.
fn join(line: Node<'_, '_>, a: &str) -> Result<Option<LineJoin>> {
    if child(line, a, "round")?.is_some() {
        return Ok(Some(LineJoin::Round));
    }
    if child(line, a, "bevel")?.is_some() {
        return Ok(Some(LineJoin::Bevel));
    }
    let Some(miter) = child(line, a, "miter")? else {
        return Ok(None);
    };
    let limit = plain(miter, "lim").and_then(|text| percentage(text).ok());
    Ok(Some(LineJoin::Miter(limit.unwrap_or(800_000))))
}

fn change(node: Node<'_, '_>) -> Result<Option<ColorChange>> {
    use ColorChange::*;
    let make = match node.tag_name().name() {
        "alpha" => Alpha,
        "alphaMod" => AlphaModulate,
        "lumMod" => LuminanceModulate,
        "lumOff" => LuminanceOffset,
        "satMod" => SaturationModulate,
        "satOff" => SaturationOffset,
        "shade" => Shade,
        "tint" => Tint,
        _ => return Ok(None),
    };
    // Offsets may be negative. A number that is not understood leaves the color unread.
    let raw = value(node)?.trim();
    let (raw, sign) = raw.strip_prefix('-').map_or((raw, 1), |rest| (rest, -1));
    let amount = percentage(raw).ok().and_then(|n| i32::try_from(n).ok());
    Ok(amount.map(|n| make(sign * n)))
}

/// None for a color that is not understood in full.
pub(super) fn recipe(parent: Node<'_, '_>, class: Conformance) -> Result<Option<Recipe>> {
    let Some(node) = xml::children(parent).find(Node::is_element) else {
        return Ok(None);
    };
    let mut changes = Vec::new();
    for item in xml::children(node).filter(Node::is_element) {
        let Some(step) = change(item)? else {
            return Ok(None);
        };
        changes.push(step);
    }
    let source = if node.has_tag_name((class.drawing(), "schemeClr")) {
        let name = value(node)?;
        if name == "phClr" {
            return Ok(Some(Recipe::Supplied(changes)));
        }
        color_slot(name).map(ColorSource::Theme)
    } else {
        explicit(node, class)?.map(ColorSource::Rgb)
    };
    Ok(source.map(|source| Recipe::Own(ChartColor { source, changes })))
}

fn fill_node<'a, 'i>(parent: Node<'a, 'i>, a: &str) -> Option<Node<'a, 'i>> {
    xml::children(parent)
        .find(|n| n.tag_name().namespace() == Some(a) && FILLS.contains(&n.tag_name().name()))
}

/// Insets of left, top, right and bottom in parts of 100000. None for one that is not understood.
pub(super) fn insets(node: Node<'_, '_>) -> Option<[i32; 4]> {
    let mut found = [0; 4];
    for (inset, side) in found.iter_mut().zip(["l", "t", "r", "b"]) {
        if let Some(text) = node.attribute(side) {
            let text = text.trim();
            let (text, sign) = text.strip_prefix('-').map_or((text, 1), |rest| (rest, -1));
            *inset = sign * i32::try_from(percentage(text).ok()?).ok()?;
        }
    }
    Some(found)
}

/// None for a gradient that repeats, does not turn with its shape or runs in a way that is not
/// measured.
fn gradient(fill: Node<'_, '_>, class: Conformance) -> Result<Option<Recipe>> {
    let a = class.drawing();
    let Some(list) = child(fill, a, "gsLst")? else {
        return Ok(None);
    };
    let Some(area) = child(fill, a, "tileRect")?.map_or(Some([0; 4]), insets) else {
        return Ok(None);
    };
    if area.iter().any(|&inset| inset > 0) || boolean(fill, "rotWithShape")? == Some(false) {
        return Ok(None);
    }
    let mut stops = Vec::new();
    for stop in xml::children(list).filter(Node::is_element) {
        let place = percentage(stop.attribute("pos").ok_or(Error::InvalidXml)?);
        let (Ok(place @ 0..=100_000), Some(color)) = (place, recipe(stop, class)?) else {
            return Ok(None);
        };
        stops.push((place, color));
    }
    stops.sort_by_key(|stop| stop.0);
    if stops.len() < 2 {
        return Ok(None);
    }
    if let Some(line) = child(fill, a, "lin")? {
        return Ok((area == [0; 4]).then_some(Recipe::Linear {
            angle: numeric(line, "ang")?.unwrap_or(0),
            scaled: boolean(line, "scaled")?.unwrap_or(false),
            stops,
        }));
    }
    let Some(path) = child(fill, a, "path")? else {
        return Ok(None);
    };
    let Some(focus) = child(path, a, "fillToRect")?
        .and_then(insets)
        .and_then(|sides| {
            <[u32; 4]>::try_from(
                sides
                    .map(u32::try_from)
                    .into_iter()
                    .collect::<std::result::Result<Vec<_>, _>>()
                    .ok()?,
            )
            .ok()
        })
    else {
        return Ok(None);
    };
    let across = [focus[0] + focus[2], focus[1] + focus[3]];
    if across.iter().any(|&sum| sum > 100_000) {
        return Ok(None);
    }
    let (form, follows) = match path.attribute("path") {
        // Around a wide first color the circles of PowerPoint are not measured.
        Some("circle") if across == [100_000; 2] => (CenterForm::Circle, false),
        Some("rect") => (CenterForm::Rectangle, false),
        Some("shape") => (CenterForm::Rectangle, true),
        _ => return Ok(None),
    };
    Ok(Some(Recipe::Center {
        form,
        follows,
        focus,
        area,
        stops,
    }))
}

fn pattern(fill: Node<'_, '_>, class: Conformance) -> Result<Option<Recipe>> {
    let a = class.drawing();
    let color = |tag| -> Result<Option<Recipe>> {
        let node = child(fill, a, tag)?;
        Ok(node.map(|node| recipe(node, class)).transpose()?.flatten())
    };
    let known = PATTERNS
        .iter()
        .find(|(name, _)| fill.attribute("prst") == Some(*name));
    Ok(match (known, color("fgClr")?, color("bgClr")?) {
        (Some(&(_, rows)), Some(ink), Some(paper)) => Some(Recipe::Pattern {
            rows,
            colors: Box::new([ink, paper]),
        }),
        _ => None,
    })
}

/// None for a fill that is not drawn yet.
fn area(fill: Node<'_, '_>, class: Conformance, media: &Media) -> Result<Option<Recipe>> {
    match fill.tag_name().name() {
        "blipFill" => {
            Ok(pictured::read(fill, class, media)?.map(|fill| Recipe::Picture(fill.into())))
        }
        "gradFill" => gradient(fill, class),
        "pattFill" => pattern(fill, class),
        _ => solid(fill, class),
    }
}

/// None for a line color that is not drawn yet.
fn solid(fill: Node<'_, '_>, class: Conformance) -> Result<Option<Recipe>> {
    match fill.tag_name().name() {
        "noFill" => Ok(Some(Recipe::None)),
        "solidFill" => recipe(fill, class),
        _ => Ok(None),
    }
}

impl Styles {
    pub fn read(theme: Node<'_, '_>, class: Conformance, media: &Media) -> Result<Self> {
        let a = class.drawing();
        let elements = required(theme, a, "themeElements")?;
        let formats = required(elements, a, "fmtScheme")?;
        let mut styles = Self::default();
        let listed = |tag| -> Result<Vec<_>> {
            Ok(child(formats, a, tag)?
                .into_iter()
                .flat_map(|list| xml::children(list).filter(Node::is_element))
                .zip(1..)
                .collect())
        };
        for (tag, before) in [("fillStyleLst", 0), ("bgFillStyleLst", 1000)] {
            for (node, index) in listed(tag)? {
                if let Some(fill) = area(node, class, media)? {
                    styles.fills.insert(before + index, fill);
                }
            }
        }
        for (node, index) in listed("lnStyleLst")? {
            if let Some(fill) = fill_node(node, a)
                && let Some(fill) = solid(fill, class)?
            {
                let width = numeric(node, "w")?.unwrap_or(THIN);
                styles.lines.insert(index, (width, fill, join(node, a)?));
            }
        }
        for (node, index) in listed("effectStyleLst")? {
            let mut parts = xml::children(node).filter(Node::is_element);
            let solid = parts.any(|n| !n.has_tag_name((a, "effectLst")));
            let list = child(node, a, "effectLst")?.filter(|_| !solid);
            let found = list.map(|list| cast::read(list, class)).transpose()?;
            styles.effects.insert(index, found);
        }
        Ok(styles)
    }
}

impl Decoder {
    /// The color in a fill or reference, after its changes. None when it is not understood in full.
    pub(super) fn changed(&self, parent: Node<'_, '_>) -> Result<Option<[u8; 4]>> {
        Ok(match recipe(parent, self.class)? {
            Some(Recipe::Own(color)) => color.resolve(self.mapped_theme().as_ref()),
            _ => None,
        })
    }

    /// What the background or a placeholder of this size states, as read by `paint` or mixed.
    pub(super) fn cover(
        &mut self,
        props: Node<'_, '_>,
        size: [u64; 2],
    ) -> Result<Option<SlidePaint>> {
        let mixed = fill_node(props, self.class.drawing())
            .filter(|n| matches!(n.tag_name().name(), "gradFill" | "pattFill" | "blipFill"));
        let Some(fill) = mixed else {
            return self.paint(props);
        };
        let theme = self.mapped_theme();
        let paint = area(fill, self.class, &self.media)?
            .and_then(|r| r.fill(theme.as_ref(), None, size, Outline::Rectangle));
        self.complete &= paint.is_some();
        Ok(paint.flatten().map(SlidePaint::Fill))
    }

    /// The fill of the theme's list with the color that the reference supplies.
    pub(super) fn listed(&self, index: u32, reference: Node<'_, '_>) -> Result<Option<SlidePaint>> {
        let theme = self.mapped_theme();
        let supplied = match recipe(reference, self.class)? {
            Some(Recipe::Own(color)) => Some(color),
            _ => None,
        };
        let paint = self.styles.fills.get(&index);
        let paint = paint.and_then(|r| {
            r.fill(
                theme.as_ref(),
                supplied.as_ref(),
                self.page,
                Outline::Rectangle,
            )
        });
        Ok(paint.map(|fill| fill.map_or(SlidePaint::None, SlidePaint::Fill)))
    }

    /// The effects of a list, and whether all of them are drawn.
    fn cast(
        &self,
        list: Node<'_, '_>,
        theme: Option<&Theme>,
    ) -> Result<(Option<Shadow>, Effects, bool)> {
        if !list.has_tag_name((self.class.drawing(), "effectLst")) {
            return Ok((None, Effects::default(), false));
        }
        let cast = cast::read(list, self.class)?;
        Ok(match cast.resolve(theme, None) {
            Some((shadow, effects)) => (shadow, effects, cast.complete),
            None => (None, Effects::default(), false),
        })
    }

    /// What a shape shows of the fill of its group. None when that is not drawn yet.
    fn shared(&self, shape: Node<'_, '_>) -> Result<Option<Recipe>> {
        let (p, a) = (self.class.presentation(), self.class.drawing());
        for group in shape.ancestors().skip(1) {
            if !group.has_tag_name((p, "grpSp")) {
                break;
            }
            let Some(props) = child(group, p, "grpSpPr")? else {
                break;
            };
            let Some(fill) = fill_node(props, a) else {
                break;
            };
            if fill.has_tag_name((a, "grpFill")) {
                continue;
            }
            return Ok(match area(fill, self.class, &self.media)? {
                Some(Recipe::Picture(picture)) => {
                    let direct = shape.parent() == Some(group);
                    let part = pictured::part(&picture, shape, props, self.class)?;
                    part.filter(|_| direct)
                        .map(|part| Recipe::Picture(part.into()))
                }
                // How a gradient runs across several shapes is not measured.
                Some(Recipe::Linear { .. } | Recipe::Center { .. }) => None,
                known => known,
            });
        }
        Ok(Some(Recipe::None))
    }

    pub(super) fn look(&self, shape: Node<'_, '_>, size: [u64; 2]) -> Result<Look> {
        let (p, a) = (self.class.presentation(), self.class.drawing());
        let mut look = Look::default();
        let Some(props) = child(shape, p, "spPr")? else {
            return Ok(look);
        };
        let style = child(shape, p, "style")?;
        let theme = self.mapped_theme();
        let preset = child(props, a, "prstGeom")?.and_then(|n| n.attribute("prst"));
        let outline = match preset {
            Some("rect" | "roundRect") => Outline::Rectangle,
            Some("ellipse") => Outline::Ellipse,
            _ => Outline::Other,
        };
        let resolve = |color: &ChartColor| color.resolve(theme.as_ref());
        // The color that a reference supplies to the recipe it names.
        let supplied = |reference: Node<'_, '_>| -> Result<Option<ChartColor>> {
            Ok(match recipe(reference, self.class)? {
                Some(Recipe::Own(color)) => Some(color),
                _ => None,
            })
        };
        let paint = |recipe: &Recipe, color: Option<&ChartColor>| match recipe {
            Recipe::None => Some(None),
            _ => recipe.color(theme.as_ref(), color).map(Some),
        };
        let cover = |recipe: &Recipe, color: Option<&ChartColor>| {
            recipe.fill(theme.as_ref(), color, size, outline)
        };
        let mut missed = |node: Node<'_, '_>| {
            look.unread.get_or_insert(node.range());
        };
        let reference = |tag| -> Result<Option<(Node<'_, '_>, u32)>> {
            let Some(style) = style else { return Ok(None) };
            let Some(node) = child(style, a, tag)? else {
                return Ok(None);
            };
            let index = numeric(node, "idx")?.ok_or(Error::InvalidXml)?;
            Ok(Some((node, index)))
        };

        // A connector encloses nothing.
        let encloses = !shape.has_tag_name((p, "cxnSp"));
        let mut fill = None;
        if let Some(node) = fill_node(props, a).filter(|_| encloses) {
            let recipe = if node.has_tag_name((a, "grpFill")) {
                self.shared(shape)?
            } else {
                area(node, self.class, &self.media)?
            };
            match recipe.and_then(|recipe| cover(&recipe, None)) {
                Some(color) => fill = color,
                None => missed(node),
            }
        } else if let Some((node, index)) = reference("fillRef")?
            && encloses
            && !matches!(index, 0 | 1000)
        {
            let color = supplied(node)?;
            let recipe = self.styles.fills.get(&index);
            match recipe.and_then(|recipe| cover(recipe, color.as_ref())) {
                Some(color) => fill = color,
                None => missed(node),
            }
        }

        let own = child(props, a, "ln")?;
        let mut width = own.map(|n| numeric::<u64>(n, "w")).transpose()?.flatten();
        let mut stroke = None;
        let stated = own.and_then(|n| fill_node(n, a));
        let from_style = reference("lnRef")?.filter(|(_, index)| *index != 0);
        let themed = from_style.and_then(|(_, index)| self.styles.lines.get(&index));
        width = width.or(themed.map(|(width, ..)| *width));
        if let Some(node) = stated {
            match solid(node, self.class)?.and_then(|recipe| paint(&recipe, None)) {
                Some(color) => stroke = color,
                None => missed(node),
            }
        } else if let Some((node, _)) = from_style {
            let color = supplied(node)?;
            match themed.and_then(|(_, recipe, _)| paint(recipe, color.as_ref())) {
                Some(color) => stroke = color,
                None => missed(node),
            }
        }

        let own = xml::children(props)
            .find(|n| n.has_tag_name((a, "effectLst")) || n.has_tag_name((a, "effectDag")));
        let referred = reference("effectRef")?.filter(|(_, index)| own.is_none() && *index != 0);
        if let Some(list) = own {
            let (shadow, effects, complete) = self.cast(list, theme.as_ref())?;
            (look.shadow, look.effects) = (shadow, effects);
            if !complete {
                missed(list);
            }
        } else if let Some((node, index)) = referred
            && let Some(found) = self.styles.effects.get(&index)
        {
            let color = supplied(node)?;
            let known = found.as_ref();
            let drawn = known.and_then(|cast| cast.resolve(theme.as_ref(), color.as_ref()));
            if drawn.is_none() || known.is_none_or(|cast| !cast.complete) {
                missed(node);
            }
            (look.shadow, look.effects) = drawn.unwrap_or_default();
        }

        if let Some(style) = style
            && let Some(node) = child(style, a, "fontRef")?
            && let Some(color) = supplied(node)?
        {
            look.text = resolve(&color).map(|[r, g, b, _]| [r, g, b]);
        }
        look.fill = fill;
        look.stroke = stroke
            .map(|rgba| Stroke {
                width_emu: width.unwrap_or(THIN),
                rgba,
            })
            .filter(|stroke| stroke.width_emu > 0);
        if look.stroke.is_some() {
            let line = child(props, a, "ln")?;
            let own = line.map(|line| join(line, a)).transpose()?.flatten();
            // A line that names no join has round corners in PowerPoint.
            look.join = own
                .or(themed.and_then(|(.., join)| *join))
                .unwrap_or(LineJoin::Round);
            if look.join == LineJoin::Round && preset.is_some_and(presets::pointed) {
                look.join = LineJoin::Miter(800_000);
            }
        }
        Ok(look)
    }
}

/// Gives the drawings of one slide what they state or take from the theme.
pub(super) fn apply(
    model: &mut Model,
    decoder: &Decoder,
    path: &str,
    slide: Node<'_, '_>,
    members: &BTreeMap<usize, ObjectId>,
) -> Result<()> {
    let p = decoder.class.presentation();
    for shape in super::super::art::order(slide, p)? {
        let Some(&id) = members.get(&shape.range().start) else {
            continue;
        };
        if shape.has_tag_name((p, "grpSp")) {
            let props = child(shape, p, "grpSpPr")?;
            let list = props.map(|props| child(props, decoder.class.drawing(), "effectLst"));
            let Some(list) = list.transpose()?.flatten() else {
                continue;
            };
            let theme = decoder.mapped_theme();
            let (shadow, mut effects, complete) = decoder.cast(list, theme.as_ref())?;
            // PowerPoint shows none on a group.
            effects.inner_shadow = None;
            let mut style = model.drawing_style(id)?.cloned().unwrap_or_default();
            (style.shadow, style.effects) = (shadow, effects);
            model.record_drawing_style(id, style)?;
            if !complete {
                model.report_paint(Location::Source {
                    part: Arc::from(path),
                    bytes: list.range(),
                    object: Some(id),
                })?;
            }
            continue;
        }
        if !["sp", "cxnSp", "pic"]
            .iter()
            .any(|tag| shape.has_tag_name((p, *tag)))
        {
            continue;
        }
        let Object::Drawing(drawing) = model.object(id)? else {
            continue;
        };
        let look = decoder.look(shape, [drawing.width_emu, drawing.height_emu])?;
        let mut style = model.drawing_style(id)?.cloned().unwrap_or_default();
        let design = model.box_design(id)?;
        let placeholder = design.is_some_and(|d| d.placeholder.is_some());
        // A plain theme color of a text box follows the theme through its text design.
        if design.is_none_or(|d| d.properties.fill.is_none()) {
            style.fill = look.fill;
        }
        style.stroke = look.stroke;
        // A straight line has no corners.
        style.join = match drawing.shape {
            Shape::Connector { .. } => LineJoin::default(),
            _ => look.join,
        };
        style.shadow = look.shadow;
        style.effects = look.effects;
        let text = super::super::art::is_text(model, id)?;
        let a = decoder.class.drawing();
        let props = child(shape, p, "spPr")?.filter(|_| text);
        let mut unread = None;
        if let Some(props) = props {
            if let Some(outline) = child(props, a, "custGeom")? {
                let size = [drawing.width_emu, drawing.height_emu];
                style.form = form::read(outline, None, a)?
                    .filter(|form| form.layout(size).is_some())
                    .map(Arc::new);
                if style.form.is_none() {
                    unread = Some((DiagnosticKind::UnsupportedObject, outline.range()));
                }
            } else if let Some(preset) = child(props, a, "prstGeom")?
                && let Some(name) = preset.attribute("prst").filter(|name| *name != "rect")
            {
                let list = child(preset, a, "avLst")?;
                let guides: Vec<_> = list
                    .into_iter()
                    .flat_map(|list| xml::children(list).filter(Node::is_element))
                    .collect();
                let own: Option<Vec<presets::Adjustment<'_>>> = guides
                    .iter()
                    .map(|guide| {
                        let value = guide.attribute("fmla")?.trim().strip_prefix("val ")?;
                        Some((guide.attribute("name")?, value.trim().parse().ok()?))
                    })
                    .collect();
                let read = own.is_some();
                let found = presets::preset(name, &own.unwrap_or_default());
                let exact = found.as_ref().is_some_and(|(_, exact)| *exact);
                style.form = found.map(|(form, _)| form);
                // Without a measured outline the box stays a rectangle, and a preset whose
                // adjustments are not measured has its default outline.
                if !read || !exact {
                    unread = Some((DiagnosticKind::UnknownLayoutOption, preset.range()));
                }
            }
        }
        model.record_drawing_style(id, style)?;
        if !placeholder
            && let Some(color) = look.text
            && text
        {
            model.record_style_color(id, color)?;
        }
        let source = |bytes| Location::Source {
            part: Arc::from(path),
            bytes,
            object: Some(id),
        };
        if let Some(bytes) = look.unread {
            model.report_paint(source(bytes))?;
        }
        match unread {
            Some((DiagnosticKind::UnknownLayoutOption, bytes)) => {
                model.report_paint(source(bytes))?;
            }
            Some((kind, bytes)) => model.report(kind, source(bytes))?,
            None => {}
        }
    }
    Ok(())
}
