//! ECMA-376 Part 1 §§17.3.1.22, 22.1.2.77–79.
use std::num::NonZeroU32;
use std::ops::Range;

use eoc_model::{Equation, EquationAlignment, Model, Object, ObjectId};
use roxmltree::Node;

use super::properties::font_size;
use super::{Inline, picture, prefix, whitespace, wrapper};
use crate::math::{omml_namespace, read_omml_node, write_omml};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, Result};

pub(super) fn is_math(node: Node<'_, '_>) -> bool {
    matches!(node.tag_name().name(), "oMath" | "oMathPara")
        && [Conformance::Strict, Conformance::Transitional]
            .into_iter()
            .any(|class| node.tag_name().namespace() == Some(omml_namespace(class)))
}

fn charge(value: &Equation, remaining: &mut usize) -> Result<()> {
    let extra = match value {
        Equation::Atom(text) | Equation::Styled { text, .. } => text.len(),
        Equation::Delimiter { open, close, .. } => open.len() + close.len(),
        Equation::Matrix(rows) => rows.len() * size_of::<Vec<Equation>>(),
        _ => 0,
    };
    *remaining = remaining
        .checked_sub(size_of::<Equation>() + extra)
        .ok_or(Error::Limit)?;
    for child in value.children() {
        charge(child, remaining)?;
    }
    Ok(())
}

pub(super) fn alignment(value: &str) -> Option<EquationAlignment> {
    match value {
        "left" => Some(EquationAlignment::Left),
        "right" => Some(EquationAlignment::Right),
        "center" => Some(EquationAlignment::Center),
        "centerGroup" => Some(EquationAlignment::Group),
        _ => None,
    }
}

/// What a display paragraph says for all its equations.
fn justified(node: Node<'_, '_>, ns: &str) -> Option<EquationAlignment> {
    let props = node.first_element_child()?;
    let jc = props.first_element_child()?;
    (is_para(node) && justification(props, ns))
        .then(|| alignment(jc.attribute((ns, "val"))?))
        .flatten()
}

fn justification(props: Node<'_, '_>, ns: &str) -> bool {
    if !props.has_tag_name((ns, "oMathParaPr")) || props.attributes().len() != 0 {
        return false;
    }
    let Some(jc) = props.first_element_child() else {
        return props.children().all(whitespace);
    };
    jc.has_tag_name((ns, "jc"))
        && jc.attributes().len() == 1
        && jc.attribute((ns, "val")).and_then(alignment).is_some()
        && jc.children().all(whitespace)
        && props.children().all(|n| n == jc || whitespace(n))
}

fn is_para(node: Node<'_, '_>) -> bool {
    is_math(node) && node.tag_name().name() == "oMathPara"
}

/// The equations of a display paragraph, without one whose settings need another look.
fn members<'a, 'i>(node: Node<'a, 'i>, ns: &str) -> Vec<Node<'a, 'i>> {
    if !is_para(node) || node.attributes().len() != 0 {
        return Vec::new();
    }
    let parts = || node.children().filter(|n| !whitespace(*n));
    let settings = parts().next().filter(|n| justification(*n, ns));
    let found: Vec<_> = parts().skip(usize::from(settings.is_some())).collect();
    if found.iter().all(|n| n.has_tag_name((ns, "oMath")))
        && (settings.is_some() || found.len() > 1)
    {
        found
    } else {
        Vec::new()
    }
}

/// The display paragraph around an equation of several, which is nothing without them.
pub(super) fn around<'a, 'i>(node: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    node.parent_element().filter(|n| is_para(*n))
}

/// Whether all of an equation or of its display paragraph has become objects.
pub(super) fn is_read(node: Node<'_, '_>, objects: &[Inline<'_, '_>]) -> bool {
    let span = node.range();
    let next = objects.partition_point(|item| item.node().range().start < span.start);
    objects
        .get(next)
        .is_some_and(|item| item.node().range().start < span.end)
}

pub(super) fn collect<'a, 'i>(
    paragraph: Node<'a, 'i>,
    class: Conformance,
    fields: &[Range<usize>],
    remaining: &mut usize,
    items: &mut Vec<Inline<'a, 'i>>,
) -> Result<()> {
    let w = class.word();
    for node in paragraph
        .descendants()
        .filter(|n| is_math(*n) && xml::selected(*n))
    {
        let field = fields.partition_point(|span| span.end <= node.range().start);
        if fields
            .get(field)
            .is_some_and(|span| span.start < node.range().end)
            || node.ancestors().any(wrapper)
            || node
                .ancestors()
                .skip(1)
                .take_while(|n| *n != paragraph)
                .any(|parent| {
                    parent.tag_name().namespace() != Some(w)
                        || !matches!(
                            parent.tag_name().name(),
                            "hyperlink"
                                | "sdt"
                                | "sdtContent"
                                | "smartTag"
                                | "customXml"
                                | "dir"
                                | "bdo"
                        )
                })
        {
            continue;
        }
        let members = members(node, omml_namespace(class));
        // One equation stands for its display paragraph, several stand for themselves.
        let found = match members[..] {
            [] => vec![(node, read_omml_node(node, class))],
            [root] => vec![(node, read_omml_node(root, class))],
            _ => members
                .iter()
                .map(|&root| (root, read_omml_node(root, class)))
                .collect(),
        };
        if found
            .iter()
            .any(|(_, read)| matches!(read, Err(Error::Unsupported)))
        {
            continue;
        }
        let side = justified(node, omml_namespace(class));
        for (place, read) in found {
            let (value, sizes, look) = read?;
            *remaining = remaining
                .checked_sub(size_of::<Object>() + size_of_val(sizes.as_slice()))
                .ok_or(Error::Limit)?;
            charge(&value, remaining)?;
            // The notice about font settings also covers a size that cannot be read.
            let sizes = sizes
                .into_iter()
                .map(|raw| font_size(raw?).ok())
                .collect::<Vec<Option<NonZeroU32>>>();
            items.push(Inline::Equation(place, value, (sizes, side), look));
        }
    }
    Ok(())
}

pub(super) fn bare_mixed(p: Node<'_, '_>, w: &str) -> bool {
    p.attributes().len() == 0
        && p.children().all(|n| {
            whitespace(n)
                || is_math(n)
                || (n.has_tag_name((w, "r"))
                    && n.attributes().len() == 0
                    && n.children()
                        .all(|c| whitespace(c) || c.has_tag_name((w, "drawing"))))
        })
}

fn raw<'a, 'i>(node: Node<'a, 'i>) -> &'i str {
    &node.document().input_text()[node.range()]
}

fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(Node::is_element)
}

fn is_settings(node: Node<'_, '_>) -> bool {
    node.tag_name().name().ends_with("Pr")
}

/// The parts of an equation that are not settings.
fn arguments<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    elements(node).filter(|n| !is_settings(*n))
}

/// The new text of a run under the name that the element has in the file.
fn same_element(source: Node<'_, '_>, new: Node<'_, '_>, ns: &str) -> Option<String> {
    if !new.has_tag_name((ns, "t")) || source.tag_name() != new.tag_name() {
        return None;
    }
    let name = raw(source).strip_prefix('<')?;
    let name = &name[..name.find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>'))?];
    let prefix = name.split_once(':').map(|(prefix, _)| prefix);
    if source.parent_element()?.lookup_namespace_uri(prefix) != Some(ns) {
        return None;
    }
    let rest = raw(new).strip_prefix("<m:t")?.strip_suffix("</m:t>")?;
    Some(format!("<{name}{rest}</{name}>"))
}

// Follow matching argument slots so unrelated runs retain their original prefixes and spelling.
fn update(
    source: Node<'_, '_>,
    old: Node<'_, '_>,
    new: Node<'_, '_>,
    edits: &mut Edits,
) -> Result<()> {
    if raw(old) == raw(new) {
        return Ok(());
    }
    if old.tag_name() == new.tag_name()
        && arguments(old).next().is_some()
        && old.attributes().len() == 0
        && new.attributes().len() == 0
        && arguments(old)
            .map(|n| n.tag_name())
            .eq(arguments(source).map(|n| n.tag_name()))
        && arguments(old).count() == arguments(new).count()
        && settings(old).eq(settings(new))
    {
        let before = arguments(old).zip(arguments(new));
        for (node, (before, after)) in arguments(source).zip(before) {
            update(node, before, after, edits)?;
        }
        return Ok(());
    }
    if source.descendants().any(|n| n.is_comment()) {
        return Err(Error::Unrepresentable);
    }
    let ns = new.tag_name().namespace().ok_or(Error::InvalidXml)?;
    if let Some(text) = same_element(source, new, ns) {
        edits.replace(source.range(), text);
        return Ok(());
    }
    let mut replacement = raw(new).to_owned();
    if new.parent_element().is_some()
        && source
            .parent_element()
            .and_then(|n| n.lookup_namespace_uri(Some("m")))
            != Some(ns)
    {
        replacement.insert_str(
            "<m:".len() + new.tag_name().name().len(),
            &format!(r#" xmlns:m="{ns}""#),
        );
    }
    edits.replace(source.range(), replacement);
    Ok(())
}

fn settings<'i>(node: Node<'_, 'i>) -> impl Iterator<Item = &'i str> {
    elements(node).filter(|n| is_settings(*n)).map(raw)
}

pub(super) fn patch(
    node: Node<'_, '_>,
    class: Conformance,
    before: &Model,
    source: ObjectId,
    value: &Equation,
    edits: &mut Edits,
) -> Result<()> {
    let Object::Equation(old) = before.object(source)? else {
        return Err(Error::Unrepresentable);
    };
    if old == value {
        return Ok(());
    }
    let ns = omml_namespace(class);
    let math = if node.has_tag_name((ns, "oMathPara")) {
        node.children()
            .find(|n| n.has_tag_name((ns, "oMath")))
            .ok_or(Error::InvalidPackage)?
    } else {
        node
    };
    let old_xml = write_omml(old, class)?;
    let new_xml = write_omml(value, class)?;
    let old_doc = xml::parse(&old_xml)?;
    let new_doc = xml::parse(&new_xml)?;
    update(math, old_doc.root_element(), new_doc.root_element(), edits)
}

pub(super) fn standalone(
    body: Node<'_, '_>,
    class: Conformance,
    layout: &picture::Layout<'_, '_>,
    before: &Model,
    origin: Option<(ObjectId, Node<'_, '_>)>,
    value: &Equation,
) -> Result<String> {
    if let Some((source, p)) = origin {
        let node = layout
            .equations
            .get(&source)
            .ok_or(Error::Unrepresentable)?;
        let mut edits = Edits::default();
        patch(*node, class, before, source, value, &mut edits)?;
        return edits.apply_node(p);
    }
    let w = prefix(body, class.word())?;
    let ns = omml_namespace(class);
    let math = write_omml(value, class)?;
    Ok(format!(
        r#"<{w}p><m:oMathPara xmlns:m="{ns}">{math}</m:oMathPara></{w}p>"#
    ))
}
