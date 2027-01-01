//! Chart style and chart color style parts, [MS-ODRAWXML] 2.20.
use eoc_model::{ChartShape, ChartText, ColorChange, ExtendedStyle, StyledMark, StyledPart};
use roxmltree::Node;

use super::fields::{Notes, Scope};
use super::parse;
use crate::{Conformance, Error, Result};

const STYLE: &str = "http://schemas.microsoft.com/office/drawing/2012/chartStyle";

/// The style and the colors of a chart, as the text of their parts.
#[derive(Clone, Copy, Default)]
pub(crate) struct Styles<'a> {
    pub style: Option<&'a str>,
    pub colors: Option<&'a str>,
}

fn child<'a, 'i>(parent: Node<'a, 'i>, tag: &str) -> Option<Node<'a, 'i>> {
    parent.children().find(|n| n.has_tag_name((STYLE, tag)))
}

fn font(scope: Scope<'_>, entry: Node<'_, '_>) -> Result<ChartText> {
    let mut text = ChartText::default();
    if let Some(node) = child(entry, "fontRef") {
        text.latin = match node.attribute("idx") {
            Some("minor") => Some("+mn-lt".into()),
            Some("major") => Some("+mj-lt".into()),
            _ => None,
        };
        if node.first_element_child().is_some() {
            text.color = scope.solid(node)?;
        }
    }
    scope.run(child(entry, "defRPr"), &mut text)?;
    if let Some(node) = child(entry, "bodyPr") {
        scope.body(node, &mut text)?;
    }
    Ok(text)
}

fn part(scope: Scope<'_>, root: Node<'_, '_>, tag: &str) -> Result<StyledPart> {
    let Some(entry) = child(root, tag) else {
        return Ok(StyledPart::default());
    };
    for reference in ["lnRef", "fillRef", "effectRef"] {
        if let Some(node) = child(entry, reference)
            && node.attribute("idx") != Some("0")
        {
            // Formats of the theme have no place in the model.
            scope.note(node, true);
        }
    }
    Ok(StyledPart {
        shape: scope.shape(child(entry, "spPr"))?,
        font: font(scope, entry)?,
    })
}

/// The color of the series in a fill or line, with its changes.
fn placeholder<'a, 'i>(shape: Option<Node<'a, 'i>>, line: bool) -> Option<Node<'a, 'i>> {
    let named = |parent: Node<'a, 'i>, tag: &'static str| {
        parent.children().find(move |n| n.tag_name().name() == tag)
    };
    let parent = if line { named(shape?, "ln")? } else { shape? };
    let color = named(parent, "solidFill")?.first_element_child()?;
    (color.attribute("val") == Some("phClr")).then_some(color)
}

fn mark(scope: Scope<'_>, root: Node<'_, '_>, tag: &str) -> Result<StyledMark> {
    let Some(entry) = child(root, tag) else {
        return Ok(StyledMark::default());
    };
    let node = child(entry, "spPr");
    let mut mark = StyledMark::default();
    let own = [false, true].map(|line| placeholder(node, line));
    for (color, changes) in own.iter().zip(&mut mark.changes) {
        if let Some(color) = color {
            *changes = scope.changes(*color)?;
        }
    }
    let same = own[1].is_some() && own[0].is_some() && mark.changes[0] == mark.changes[1];
    if tag == "dataPoint" && same {
        // Excel darkens an outline that would not show on its fill.
        mark.changes[1].push(ColorChange::LuminanceModulate(80_000));
    }
    // A color without a theme slot reads as none, which is the series color here.
    let silent = Notes::default();
    let mut shape: ChartShape = Scope::new(scope.class, &silent).shape(node)?;
    let others = |range| own.iter().flatten().all(|color| color.range() != range);
    if silent.visible().into_iter().any(others) {
        scope.styled();
    }
    if own[0].is_some() {
        shape.fill = None;
    }
    if own[1].is_some()
        && let Some(line) = &mut shape.line
    {
        line.fill = None;
    }
    mark.shape = shape;
    Ok(mark)
}

pub(super) fn read(styles: Styles<'_>, class: Conformance, notes: &Notes) -> Result<ExtendedStyle> {
    let scope = Scope::new(class, notes);
    let mut style = ExtendedStyle::default();
    if let Some(xml) = styles.style {
        let doc = parse(xml)?;
        let root = doc.root_element();
        if !root.has_tag_name((STYLE, "chartStyle")) {
            return Err(Error::Unsupported);
        }
        for (tag, place) in [
            ("title", &mut style.title),
            ("axisTitle", &mut style.axis_title),
            ("categoryAxis", &mut style.category_axis),
            ("valueAxis", &mut style.value_axis),
            ("dataLabel", &mut style.labels),
            ("legend", &mut style.legend),
            ("chartArea", &mut style.area),
            ("plotArea", &mut style.plot),
            ("gridlineMajor", &mut style.major_grid),
            ("gridlineMinor", &mut style.minor_grid),
            ("seriesLine", &mut style.connector),
        ] {
            *place = part(scope, root, tag)?;
        }
        style.point = mark(scope, root, "dataPoint")?;
        style.point_line = mark(scope, root, "dataPointLine")?;
    }
    if let Some(xml) = styles.colors {
        let doc = parse(xml)?;
        let root = doc.root_element();
        if !root.has_tag_name((STYLE, "colorStyle")) {
            return Err(Error::Unsupported);
        }
        if root.attribute("meth") != Some("cycle") {
            // The other methods shade one color by the number of series.
            scope.note(root, true);
        }
        let mut base = Vec::new();
        for node in root.children().filter(Node::is_element) {
            if !node.has_tag_name((STYLE, "variation")) {
                base.extend(scope.one_color(node)?);
            }
        }
        let mut colors = Vec::new();
        for node in root
            .children()
            .filter(|n| n.has_tag_name((STYLE, "variation")))
        {
            let changes = scope.changes(node)?;
            colors.extend(base.iter().map(|color| color.clone().with(&changes)));
        }
        style.colors = if colors.is_empty() { base } else { colors };
        if style.colors.is_empty() {
            return Err(Error::InvalidXml);
        }
    }
    Ok(style)
}
