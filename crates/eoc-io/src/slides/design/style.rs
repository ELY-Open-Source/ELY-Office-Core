//! Fill, line and text color that a shape takes from the theme through its style.
//! ECMA-376 Part 1 §20.1.4.1 and §20.1.4.2. What the shape states itself comes first.
use eoc_model::{ChartColor, ColorChange, ColorSource, Stroke};

use super::{decode::Decoder, *};
use crate::word::theme::explicit;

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
enum Recipe {
    None,
    Supplied(Vec<ColorChange>),
    Own(ChartColor),
}

#[derive(Default)]
pub(super) struct Styles {
    fills: BTreeMap<u32, Recipe>,
    lines: BTreeMap<u32, (u64, Recipe)>,
}

#[derive(Default)]
pub(super) struct Look {
    pub fill: Option<Fill>,
    pub stroke: Option<Stroke>,
    pub text: Option<[u8; 3]>,
    /// The first setting that is not drawn as the file states it.
    pub unread: Option<std::ops::Range<usize>>,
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
fn recipe(parent: Node<'_, '_>, class: Conformance) -> Result<Option<Recipe>> {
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

/// None for a fill that is not drawn yet.
fn solid(fill: Node<'_, '_>, class: Conformance) -> Result<Option<Recipe>> {
    match fill.tag_name().name() {
        "noFill" => Ok(Some(Recipe::None)),
        "solidFill" => recipe(fill, class),
        _ => Ok(None),
    }
}

impl Styles {
    pub fn read(theme: Node<'_, '_>, class: Conformance) -> Result<Self> {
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
                if let Some(fill) = solid(node, class)? {
                    styles.fills.insert(before + index, fill);
                }
            }
        }
        for (node, index) in listed("lnStyleLst")? {
            if let Some(fill) = fill_node(node, a)
                && let Some(fill) = solid(fill, class)?
            {
                let width = numeric(node, "w")?.unwrap_or(THIN);
                styles.lines.insert(index, (width, fill));
            }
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

    /// The fill of the theme's list with the color that the reference supplies.
    pub(super) fn listed(&self, index: u32, reference: Node<'_, '_>) -> Result<Option<SlidePaint>> {
        let theme = self.mapped_theme();
        Ok(
            match (
                self.styles.fills.get(&index),
                recipe(reference, self.class)?,
            ) {
                (Some(Recipe::None), _) => Some(SlidePaint::None),
                (Some(Recipe::Own(color)), _) => color
                    .resolve(theme.as_ref())
                    .map(Fill::Solid)
                    .map(SlidePaint::Fill),
                (Some(Recipe::Supplied(changes)), Some(Recipe::Own(color))) => color
                    .with(changes)
                    .resolve(theme.as_ref())
                    .map(Fill::Solid)
                    .map(SlidePaint::Fill),
                _ => None,
            },
        )
    }

    pub(super) fn look(&self, shape: Node<'_, '_>) -> Result<Look> {
        let (p, a) = (self.class.presentation(), self.class.drawing());
        let mut look = Look::default();
        let Some(props) = child(shape, p, "spPr")? else {
            return Ok(look);
        };
        let style = child(shape, p, "style")?;
        let theme = self.mapped_theme();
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
            Recipe::Own(color) => resolve(color).map(Some),
            Recipe::Supplied(changes) => {
                color.and_then(|color| resolve(&color.clone().with(changes)).map(Some))
            }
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
        let area = !shape.has_tag_name((p, "cxnSp"));
        let mut fill = None;
        if let Some(node) = fill_node(props, a).filter(|_| area) {
            match solid(node, self.class)?.and_then(|recipe| paint(&recipe, None)) {
                Some(color) => fill = color,
                None => missed(node),
            }
        } else if let Some((node, index)) = reference("fillRef")?
            && area
            && !matches!(index, 0 | 1000)
        {
            let color = supplied(node)?;
            let recipe = self.styles.fills.get(&index);
            match recipe.and_then(|recipe| paint(recipe, color.as_ref())) {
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
        width = width.or(themed.map(|(width, _)| *width));
        if let Some(node) = stated {
            match solid(node, self.class)?.and_then(|recipe| paint(&recipe, None)) {
                Some(color) => stroke = color,
                None => missed(node),
            }
        } else if let Some((node, _)) = from_style {
            let color = supplied(node)?;
            match themed.and_then(|(_, recipe)| paint(recipe, color.as_ref())) {
                Some(color) => stroke = color,
                None => missed(node),
            }
        }

        if let Some(style) = style
            && let Some(node) = child(style, a, "fontRef")?
            && let Some(color) = supplied(node)?
        {
            look.text = resolve(&color).map(|[r, g, b, _]| [r, g, b]);
        }
        look.fill = fill.map(Fill::Solid);
        look.stroke = stroke
            .map(|rgba| Stroke {
                width_emu: width.unwrap_or(THIN),
                rgba,
            })
            .filter(|stroke| stroke.width_emu > 0);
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
        if !["sp", "cxnSp", "pic"]
            .iter()
            .any(|tag| shape.has_tag_name((p, *tag)))
            || !matches!(model.object(id)?, Object::Drawing(_))
        {
            continue;
        }
        let look = decoder.look(shape)?;
        let mut style = model.drawing_style(id)?.cloned().unwrap_or_default();
        let design = model.box_design(id)?;
        let placeholder = design.is_some_and(|d| d.placeholder.is_some());
        // A plain theme color of a text box follows the theme through its text design.
        if design.is_none_or(|d| d.properties.fill.is_none()) {
            style.fill = look.fill;
        }
        style.stroke = look.stroke;
        model.record_drawing_style(id, style)?;
        if !placeholder
            && let Some(color) = look.text
            && super::super::art::is_text(model, id)?
        {
            model.record_style_color(id, color)?;
        }
        if let Some(bytes) = look.unread {
            model.report(
                DiagnosticKind::UnknownLayoutOption,
                Location::Source {
                    part: Arc::from(path),
                    bytes,
                    object: Some(id),
                },
            )?;
        }
    }
    Ok(())
}
