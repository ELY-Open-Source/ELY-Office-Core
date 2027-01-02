//! Borders and shading of a paragraph. Markup that the model cannot hold is left out here and named by `undrawn`.

use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    BorderPages, PageBorders, ParagraphBorder, ParagraphBorders, RuleStyle, ShadePattern, Shading,
    Theme, VerticalOrigin,
};
use roxmltree::Node;

use crate::word::sections::on;
use crate::word::table::{theme_rgb, themed};
use crate::{Error, Result, xml};

/// Word keeps eight bits of a thickness and five of a distance. A larger value loses the bits above.
const WIDTHS: i64 = 256;
const SPACES: i64 = 32;

const STYLES: &[(&str, RuleStyle)] = &[
    ("none", RuleStyle::None),
    ("nil", RuleStyle::None),
    ("single", RuleStyle::Single),
    ("thick", RuleStyle::Thick),
    ("double", RuleStyle::Double),
    ("triple", RuleStyle::Triple),
    ("dotted", RuleStyle::Dotted),
    ("dashed", RuleStyle::Dashed),
    ("dashSmallGap", RuleStyle::DashSmallGap),
    ("dotDash", RuleStyle::DotDash),
    ("dotDotDash", RuleStyle::DotDotDash),
    ("dashDotStroked", RuleStyle::DashDotStroked),
    ("thinThickSmallGap", RuleStyle::ThinThickSmallGap),
    ("thickThinSmallGap", RuleStyle::ThickThinSmallGap),
    ("thinThickThinSmallGap", RuleStyle::ThinThickThinSmallGap),
    ("thinThickMediumGap", RuleStyle::ThinThickMediumGap),
    ("thickThinMediumGap", RuleStyle::ThickThinMediumGap),
    ("thinThickThinMediumGap", RuleStyle::ThinThickThinMediumGap),
    ("thinThickLargeGap", RuleStyle::ThinThickLargeGap),
    ("thickThinLargeGap", RuleStyle::ThickThinLargeGap),
    ("thinThickThinLargeGap", RuleStyle::ThinThickThinLargeGap),
    ("wave", RuleStyle::Wave),
    ("doubleWave", RuleStyle::DoubleWave),
    ("threeDEmboss", RuleStyle::Emboss),
    ("threeDEngrave", RuleStyle::Engrave),
    ("outset", RuleStyle::Outset),
    ("inset", RuleStyle::Inset),
];

const PATTERNS: &[(&str, ShadePattern)] = &[
    ("clear", ShadePattern::Clear),
    ("nil", ShadePattern::Clear),
    ("solid", ShadePattern::Solid),
    ("horzStripe", ShadePattern::HorizontalStripe),
    ("vertStripe", ShadePattern::VerticalStripe),
    ("reverseDiagStripe", ShadePattern::ReverseDiagonalStripe),
    ("diagStripe", ShadePattern::DiagonalStripe),
    ("horzCross", ShadePattern::HorizontalCross),
    ("diagCross", ShadePattern::DiagonalCross),
    ("thinHorzStripe", ShadePattern::ThinHorizontalStripe),
    ("thinVertStripe", ShadePattern::ThinVerticalStripe),
    (
        "thinReverseDiagStripe",
        ShadePattern::ThinReverseDiagonalStripe,
    ),
    ("thinDiagStripe", ShadePattern::ThinDiagonalStripe),
    ("thinHorzCross", ShadePattern::ThinHorizontalCross),
    ("thinDiagCross", ShadePattern::ThinDiagonalCross),
    ("pct5", ShadePattern::Percent(50)),
    ("pct10", ShadePattern::Percent(100)),
    ("pct12", ShadePattern::Percent(125)),
    ("pct15", ShadePattern::Percent(150)),
    ("pct20", ShadePattern::Percent(200)),
    ("pct25", ShadePattern::Percent(250)),
    ("pct30", ShadePattern::Percent(300)),
    ("pct35", ShadePattern::Percent(350)),
    ("pct37", ShadePattern::Percent(375)),
    ("pct40", ShadePattern::Percent(400)),
    ("pct45", ShadePattern::Percent(450)),
    ("pct50", ShadePattern::Percent(500)),
    ("pct55", ShadePattern::Percent(550)),
    ("pct60", ShadePattern::Percent(600)),
    ("pct62", ShadePattern::Percent(625)),
    ("pct65", ShadePattern::Percent(650)),
    ("pct70", ShadePattern::Percent(700)),
    ("pct75", ShadePattern::Percent(750)),
    ("pct80", ShadePattern::Percent(800)),
    ("pct85", ShadePattern::Percent(850)),
    ("pct87", ShadePattern::Percent(875)),
    ("pct90", ShadePattern::Percent(900)),
    ("pct95", ShadePattern::Percent(950)),
];

pub(super) const BORDER_KEYS: &[&str] = &[
    "val",
    "sz",
    "space",
    "color",
    "themeColor",
    "themeTint",
    "themeShade",
    "shadow",
    "frame",
];
pub(super) const SHADING_KEYS: &[&str] = &[
    "fill",
    "val",
    "color",
    "themeColor",
    "themeTint",
    "themeShade",
    "themeFill",
    "themeFillTint",
    "themeFillShade",
];

fn look<T: Copy>(table: &[(&str, T)], name: &str) -> Option<T> {
    table.iter().find(|(key, _)| *key == name).map(|(_, v)| *v)
}

/// `None` is a color that cannot be read, `Some(None)` the automatic one.
fn color(
    node: Node<'_, '_>,
    w: &str,
    (key, slot): (&str, &str),
    theme: Option<&Theme>,
) -> Option<Option<[u8; 3]>> {
    // Table cells read the automatic color as black. Here it means the ink of the text or no ground.
    let automatic = matches!(node.attribute((w, key)), None | Some("auto"));
    if automatic && themed(node, w, slot, theme).is_none() {
        return Some(None);
    }
    theme_rgb(node, w, key, theme).ok().map(Some)
}

fn edge(node: Node<'_, '_>, w: &str, theme: Option<&Theme>) -> Option<ParagraphBorder> {
    let style = look(STYLES, node.attribute((w, "val"))?)?;
    if style == RuleStyle::None {
        return Some(ParagraphBorder::default());
    }
    let number = |key| match node.attribute((w, key)) {
        Some(value) => value.trim_ascii().parse::<i64>().ok(),
        None => Some(0),
    };
    Some(ParagraphBorder {
        style,
        width_eighth_pt: number("sz")?.rem_euclid(WIDTHS).try_into().ok()?,
        space_pt: number("space")?.rem_euclid(SPACES).try_into().ok()?,
        color: color(node, w, ("color", "themeColor"), theme)?,
        shadow: on(node.attribute((w, "shadow")), false).ok()?,
    })
}

fn side<'b>(
    borders: &'b mut ParagraphBorders,
    name: &str,
) -> Option<&'b mut Option<ParagraphBorder>> {
    Some(match name {
        "top" => &mut borders.top,
        "left" => &mut borders.left,
        "bottom" => &mut borders.bottom,
        "right" => &mut borders.right,
        "between" => &mut borders.between,
        "bar" => &mut borders.bar,
        _ => return None,
    })
}

/// The borders, and whether the model holds all of them.
pub(super) fn borders(
    node: Node<'_, '_>,
    w: &str,
    theme: Option<&Theme>,
) -> (Option<Arc<ParagraphBorders>>, bool) {
    let mut found = ParagraphBorders::default();
    let mut complete = true;
    for child in xml::children(node).filter(Node::is_element) {
        let slot = side(&mut found, child.tag_name().name())
            .filter(|_| child.tag_name().namespace() == Some(w));
        let value = edge(child, w, theme);
        complete &= value.is_some() && slot.as_ref().is_some_and(|slot| slot.is_none());
        if let Some(slot) = slot {
            *slot = slot.or(value);
        }
    }
    ((!found.is_empty()).then(|| found.into()), complete)
}

pub(in crate::word) fn page_borders(
    node: Node<'_, '_>,
    w: &str,
    theme: Option<&Theme>,
) -> Option<PageBorders> {
    let attr = |key| node.attribute((w, key));
    let framed = |edge: Node<'_, '_>| on(edge.attribute((w, "frame")), false).unwrap_or(false);
    let mut lines = *borders(node, w, theme).0?;
    (lines.between, lines.bar) = (None, None);
    Some(PageBorders {
        lines,
        from_text: attr("offsetFrom") != Some("page"),
        pages: match attr("display") {
            Some("firstPage") => BorderPages::First,
            Some("notFirstPage") => BorderPages::NotFirst,
            _ => BorderPages::All,
        },
        behind_text: attr("zOrder") == Some("back"),
        mirrored: xml::children(node).any(framed),
    })
}

pub(super) fn shading(node: Node<'_, '_>, w: &str, theme: Option<&Theme>) -> Option<Shading> {
    Some(Shading {
        pattern: look(PATTERNS, node.attribute((w, "val"))?)?,
        color: color(node, w, ("color", "themeColor"), theme)?,
        fill: color(node, w, ("fill", "themeFill"), theme)?,
    })
}

/// Whether the pages show these borders, line numbers, this `shd` or `framePr` as Word does. Hatched lines are drawn full and
/// stripes as their mixture. Word itself draws no `bar`. A missing theme only changes the colors.
pub(in crate::word) fn drawn(node: Node<'_, '_>, w: &str) -> bool {
    match node.tag_name().name() {
        // Word then puts the numbers into the text.
        "lnNumType" => !node
            .attribute((w, "distance"))
            .is_some_and(|value| value.trim_ascii().starts_with('-')),
        "pBdr" | "pgBorders" => {
            let (lines, complete) = borders(node, w, None);
            let hatched = |lines: Arc<ParagraphBorders>| {
                let all = [
                    lines.top,
                    lines.left,
                    lines.bottom,
                    lines.right,
                    lines.between,
                ];
                let mut all = all.iter().flatten();
                all.any(|line| line.style == RuleStyle::DashDotStroked)
            };
            complete && !lines.is_some_and(hatched)
        }
        "shd" => shading(node, w, None).is_some_and(|shade| {
            matches!(
                shade.pattern,
                ShadePattern::Clear | ShadePattern::Solid | ShadePattern::Percent(_)
            )
        }),
        // Text that stands before the frame on its page does not run around it yet.
        "framePr" => super::frame::read(node, w)
            .is_ok_and(|frame| frame.vertical == VerticalOrigin::Paragraph),
        _ => false,
    }
}

fn name<T: Copy + PartialEq>(table: &[(&'static str, T)], value: T) -> &'static str {
    table
        .iter()
        .find(|(_, v)| *v == value)
        .map_or("none", |(key, _)| *key)
}

fn ink(color: Option<[u8; 3]>) -> String {
    color.map_or_else(
        || "auto".into(),
        |[r, g, b]| format!("{r:02X}{g:02X}{b:02X}"),
    )
}

/// Sides that did not change keep their markup with its theme colors.
pub(super) fn border_block(
    old: Option<&ParagraphBorders>,
    new: Option<&ParagraphBorders>,
    source: Option<Node<'_, '_>>,
    w: &str,
    declaration: &str,
) -> Result<Option<String>> {
    let Some(new) = new.filter(|lines| !lines.is_empty()) else {
        return Ok(None);
    };
    let sides = sides(old, new, source, w, "")?;
    Ok(Some(format!("<w:pBdr{declaration}>{sides}</w:pBdr>")))
}

pub(in crate::word) fn page_border_block(
    old: Option<&PageBorders>,
    new: &PageBorders,
    source: Option<Node<'_, '_>>,
    w: &str,
) -> Result<String> {
    if new.lines.between.is_some() || new.lines.bar.is_some() {
        return Err(Error::Unrepresentable);
    }
    let same = old.filter(|old| old.mirrored == new.mirrored);
    let frame = if new.mirrored { r#" w:frame="1""# } else { "" };
    let sides = sides(same.map(|old| &old.lines), &new.lines, source, w, frame)?;
    let display = match new.pages {
        BorderPages::All => "allPages",
        BorderPages::First => "firstPage",
        BorderPages::NotFirst => "notFirstPage",
    };
    Ok(format!(
        r#"<w:pgBorders xmlns:w="{w}" w:zOrder="{}" w:display="{display}" w:offsetFrom="{}">{sides}</w:pgBorders>"#,
        if new.behind_text { "back" } else { "front" },
        if new.from_text { "text" } else { "page" },
    ))
}

fn sides(
    old: Option<&ParagraphBorders>,
    new: &ParagraphBorders,
    source: Option<Node<'_, '_>>,
    w: &str,
    frame: &str,
) -> Result<String> {
    let mut old = old.copied().unwrap_or_default();
    let mut new = *new;
    let mut block = String::new();
    for key in ["top", "left", "bottom", "right", "between", "bar"] {
        let before = side(&mut old, key).and_then(|slot| *slot);
        let Some(line) = side(&mut new, key).and_then(|slot| *slot) else {
            continue;
        };
        let kept = source
            .filter(|_| before == Some(line))
            .and_then(|node| xml::children(node).find(|n| n.has_tag_name((w, key))));
        if let Some(node) = kept {
            let bytes: Range<usize> = node.range();
            block.push_str(&node.document().input_text()[bytes]);
            continue;
        }
        let style = name(STYLES, line.style);
        if line.style == RuleStyle::None {
            block.push_str(&format!(r#"<w:{key} w:val="{style}"/>"#));
            continue;
        }
        if i64::from(line.width_eighth_pt) >= WIDTHS || i64::from(line.space_pt) >= SPACES {
            return Err(Error::Unrepresentable);
        }
        let shadow = if line.shadow { r#" w:shadow="1""# } else { "" };
        block.push_str(&format!(
            r#"<w:{key} w:val="{style}" w:sz="{}" w:space="{}" w:color="{}"{shadow}{frame}/>"#,
            line.width_eighth_pt,
            line.space_pt,
            ink(line.color),
        ));
    }
    Ok(block)
}

/// The values of `fill`, `val` and `color`.
pub(super) fn shading_values(value: Shading) -> [String; 3] {
    [
        ink(value.fill),
        name(PATTERNS, value.pattern).to_owned(),
        ink(value.color),
    ]
}
