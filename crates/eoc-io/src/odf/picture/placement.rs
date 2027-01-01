//! ODF 1.2 Part 1 and 1.3/1.4 Part 3 §§10.4.11, 19 and 20.
mod contour;
mod read;

use eoc_model::{
    AnchorAlign, Drawing, HorizontalOrigin, PictureLayout, VerticalOrigin, WrapMode, WrapSide,
};
use roxmltree::Node;

use super::{GraphicStyles, clip};
use crate::odf::{DRAW, OFFICE, STYLE, SVG, TEXT, slides::cm, text::FO};
use crate::xml::{Edits, escape};
use crate::{Error, Result};

pub(super) use contour::xml as contour_xml;
pub(super) use read::{in_text, layout};

const MARGINS: [&str; 4] = ["margin-top", "margin-right", "margin-bottom", "margin-left"];

fn modern(root: Node<'_, '_>) -> bool {
    root.attribute((OFFICE, "version")) == Some("1.4")
}

pub(super) fn anchor(frame: Option<Node<'_, '_>>, layout: &PictureLayout) -> &'static str {
    if layout.wrap == WrapMode::Inline {
        "as-char"
    } else if layout.horizontal == HorizontalOrigin::Character {
        "char"
    } else if matches!(
        layout.horizontal,
        HorizontalOrigin::Page | HorizontalOrigin::Margin
    ) && matches!(
        layout.vertical,
        VerticalOrigin::Page | VerticalOrigin::Margin
    ) {
        "page"
    } else if frame.is_some_and(|n| {
        n.prev_siblings()
            .skip(1)
            .any(|p| p.is_element() || p.is_text())
            || !n
                .parent_element()
                .is_some_and(|p| p.has_tag_name((TEXT, "p")) || p.has_tag_name((TEXT, "h")))
    }) {
        "char"
    } else {
        "paragraph"
    }
}

#[derive(Default)]
pub(super) struct Attributes(Vec<(&'static str, &'static str, Option<String>)>);

impl Attributes {
    pub(super) fn set(&mut self, ns: &'static str, key: &'static str, value: impl Into<String>) {
        self.0.push((ns, key, Some(value.into())));
    }

    fn remove(&mut self, ns: &'static str, key: &'static str) {
        self.0.push((ns, key, None));
    }

    fn prefix(ns: &str) -> &'static str {
        match ns {
            STYLE => "style",
            DRAW => "draw",
            SVG => "svg",
            TEXT => "text",
            _ => "fo",
        }
    }

    pub(super) fn xml(&self) -> Result<String> {
        let mut result = String::new();
        for (ns, key, value) in &self.0 {
            if let Some(value) = value {
                result.push_str(&format!(
                    r#" {}:{key}="{}""#,
                    Self::prefix(ns),
                    escape(value)?
                ));
            }
        }
        Ok(result)
    }

    pub(super) fn patch(&self, node: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
        let mut append = String::new();
        let mut names = std::collections::BTreeMap::<&str, String>::new();
        for (ns, key, value) in &self.0 {
            let current = node.attribute_node((*ns, *key));
            if current.map(|a| a.value()) == value.as_deref() {
                continue;
            }
            match (current, value) {
                (Some(attr), Some(raw)) => edits.replace(attr.range_value(), escape(raw)?),
                (Some(attr), None) => edits.replace(attr.range(), String::new()),
                (None, Some(raw)) => {
                    let prefix: &str = if let Some(prefix) = node.lookup_prefix(ns) {
                        prefix
                    } else {
                        match names.entry(*ns) {
                            std::collections::btree_map::Entry::Occupied(existing) => {
                                existing.into_mut()
                            }
                            std::collections::btree_map::Entry::Vacant(slot) => {
                                let base = Self::prefix(ns);
                                let fresh = (0..=u16::MAX)
                                    .map(|i| format!("{base}{i}"))
                                    .find(|p| node.lookup_namespace_uri(Some(p)).is_none())
                                    .ok_or(Error::Limit)?;
                                append.push_str(&format!(r#" xmlns:{fresh}="{ns}""#));
                                slot.insert(fresh)
                            }
                        }
                    };
                    append.push_str(&format!(r#" {prefix}:{key}="{}""#, escape(raw)?));
                }
                (None, None) => {}
            }
        }
        if !append.is_empty() {
            let range = node.range();
            let at = range.start
                + node.document().input_text()[range]
                    .find([' ', '\t', '\r', '\n', '/', '>'])
                    .ok_or(Error::InvalidXml)?;
            edits.replace(at..at, append);
        }
        Ok(())
    }
}

pub(super) fn graphic(layout: &PictureLayout, root: Node<'_, '_>) -> Result<Attributes> {
    if layout.locked || !layout.layout_in_cell || (!layout.allow_overlap && !modern(root)) {
        return Err(Error::Unrepresentable);
    }
    let mut props = Attributes::default();
    for (key, distance) in MARGINS.into_iter().zip(layout.distances) {
        props.set(FO, key, cm(distance.into()));
    }
    props.remove(FO, "margin");
    if modern(root) {
        props.set(DRAW, "allow-overlap", layout.allow_overlap.to_string());
    }
    if layout.wrap == WrapMode::Inline {
        for key in [
            "horizontal-pos",
            "vertical-pos",
            "horizontal-rel",
            "vertical-rel",
            "wrap",
            "wrap-contour",
            "wrap-contour-mode",
            "run-through",
        ] {
            props.remove(STYLE, key);
        }
        return Ok(props);
    }
    props.set(
        STYLE,
        "horizontal-rel",
        match layout.horizontal {
            HorizontalOrigin::Page => "page",
            HorizontalOrigin::Margin => "page-content",
            HorizontalOrigin::Column => "paragraph",
            HorizontalOrigin::Character => "char",
        },
    );
    props.set(
        STYLE,
        "vertical-rel",
        match layout.vertical {
            VerticalOrigin::Page => "page",
            VerticalOrigin::Margin => "page-content",
            VerticalOrigin::Paragraph => "paragraph",
            VerticalOrigin::Line => return Err(Error::Unrepresentable),
        },
    );
    props.set(
        STYLE,
        "horizontal-pos",
        match layout.align_x {
            None => "from-left",
            Some(AnchorAlign::Start) => "left",
            Some(AnchorAlign::End) => "right",
            Some(AnchorAlign::Center) => "center",
            Some(AnchorAlign::Inside) => "inside",
            Some(AnchorAlign::Outside) => "outside",
        },
    );
    props.set(
        STYLE,
        "vertical-pos",
        match layout.align_y {
            None => "from-top",
            Some(AnchorAlign::Start) => "top",
            Some(AnchorAlign::End) => "bottom",
            Some(AnchorAlign::Center) => "middle",
            Some(AnchorAlign::Inside | AnchorAlign::Outside) => return Err(Error::Unrepresentable),
        },
    );
    let wrap = match layout.wrap {
        WrapMode::Inline => return Err(Error::Unrepresentable),
        WrapMode::Behind | WrapMode::InFront => "run-through",
        WrapMode::TopBottom => "none",
        _ => match layout.side {
            WrapSide::Both => "parallel",
            WrapSide::Left => "left",
            WrapSide::Right => "right",
            WrapSide::Largest => "biggest",
        },
    };
    props.set(STYLE, "wrap", wrap);
    if wrap == "run-through" {
        props.set(
            STYLE,
            "run-through",
            if layout.wrap == WrapMode::Behind {
                "background"
            } else {
                "foreground"
            },
        );
    } else {
        props.remove(STYLE, "run-through");
    }
    let contour = matches!(layout.wrap, WrapMode::Tight | WrapMode::Through);
    props.set(STYLE, "wrap-contour", contour.to_string());
    if contour {
        props.set(
            STYLE,
            "wrap-contour-mode",
            if layout.wrap == WrapMode::Through {
                "full"
            } else {
                "outside"
            },
        );
    } else {
        props.remove(STYLE, "wrap-contour-mode");
    }
    Ok(props)
}

pub(super) fn update(
    frame: Node<'_, '_>,
    old: (&Drawing, &PictureLayout),
    new: (&Drawing, &PictureLayout),
    style: Option<&str>,
    edits: &mut Edits,
) -> Result<()> {
    let (before, prior) = old;
    let (drawing, layout) = new;
    let mut attrs = Attributes::default();
    if let Some(style) = style {
        attrs.set(DRAW, "style-name", style);
    }
    if (prior.wrap == WrapMode::Inline) != (layout.wrap == WrapMode::Inline)
        || prior.horizontal != layout.horizontal
        || prior.vertical != layout.vertical
    {
        attrs.set(TEXT, "anchor-type", anchor(Some(frame), layout));
    }
    if before.left_emu != drawing.left_emu || prior.align_x != layout.align_x {
        attrs.set(SVG, "x", cm(drawing.left_emu.into()));
    }
    if before.top_emu != drawing.top_emu || prior.align_y != layout.align_y {
        attrs.set(SVG, "y", cm(drawing.top_emu.into()));
    }
    if before.width_emu != drawing.width_emu {
        attrs.set(SVG, "width", cm(drawing.width_emu.into()));
    }
    if before.height_emu != drawing.height_emu {
        attrs.set(SVG, "height", cm(drawing.height_emu.into()));
    }
    attrs.patch(frame, edits)?;
    if prior.contour != layout.contour
        || (!layout.contour.is_empty()
            && (before.width_emu, before.height_emu) != (drawing.width_emu, drawing.height_emu))
    {
        contour::update(frame, drawing, layout, edits)?;
    }
    Ok(())
}
