//! Change the formatting of elements in place. Every property that the model does not hold stays.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Chart, Series};
use roxmltree::Node;

use super::super::look::{Kind, Look, PROPERTIES, SEPARATOR, known, properties};
use super::super::write::{Names, Numbers, check_dash, error_key, indicator, point};
use super::super::{CHART, required, single};
use super::{Source, attributes};
use crate::odf::{DRAW, FO, OFFICE, STYLE, SVG};
use crate::xml::Edits;
use crate::{Error, Result};

/// Names of the new styles by the element that takes them.
pub(super) type Fresh = BTreeMap<String, String>;

fn raw<'a>(node: Node<'a, '_>, range: std::ops::Range<usize>) -> &'a str {
    &node.document().input_text()[range]
}

fn repeated(node: Node<'_, '_>) -> Result<u32> {
    let count = node.attribute((CHART, "repeated")).unwrap_or("1");
    count.parse().map_err(|_| Error::InvalidXml)
}

fn points<'a, 'i>(series: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    series
        .children()
        .filter(|n| n.has_tag_name((CHART, "data-point")))
}

/// The attributes and children that a changed style keeps of an old one.
fn kept(
    style: Node<'_, '_>,
    changed: &BTreeSet<(Kind, &'static str)>,
) -> Result<[(String, String); 3]> {
    let mut result: [(String, String); 3] = Default::default();
    for ((kind, tag), (attrs, children)) in PROPERTIES.into_iter().zip(&mut result) {
        let Some(node) = single(style, STYLE, tag)? else {
            continue;
        };
        for attr in node.attributes() {
            let name = match known(kind, attr.namespace(), attr.name()) {
                Some("font-name") => Some("font-family"),
                Some("font-name-asian") => Some("font-family-asian"),
                name => name,
            };
            if !name.is_some_and(|name| changed.contains(&(kind, name))) {
                attrs.push(' ');
                attrs.push_str(raw(node, attr.range()));
            }
        }
        for child in node.children().filter(Node::is_element) {
            let separator = child.has_tag_name((CHART, SEPARATOR));
            if !separator || !changed.contains(&(kind, SEPARATOR)) {
                children.push_str(raw(child, child.range()));
            }
        }
    }
    Ok(result)
}

/// Elements that go as a whole and need no other style first.
fn gone(new: &Chart, horizontal: bool) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for (index, series) in new.series.iter().enumerate() {
        for across in [true, false] {
            if !series.look.errors.iter().any(|bars| bars.across == across) {
                keys.insert(error_key(index, across));
            }
        }
    }
    if new.legend.is_none() {
        keys.insert("L".to_owned());
    }
    for (slot, axes) in [&new.primary, &new.secondary].into_iter().enumerate() {
        let (x, y) = super::encode::logical(axes, horizontal);
        for (name, axis) in [("X", x), ("Y", y)] {
            for (kind, grid) in [("G", &axis.look.major_grid), ("M", &axis.look.minor_grid)] {
                if grid.is_none() {
                    keys.insert(format!("{kind}{name}{}", ["", "2"][slot]));
                }
            }
        }
    }
    keys
}

impl<'a, 'i> Source<'a, 'i> {
    /// Every element that a style of the chart belongs to.
    fn targets(&self) -> Result<BTreeMap<String, Node<'a, 'i>>> {
        let mut found = BTreeMap::from([("A".to_owned(), self.chart), ("P".to_owned(), self.plot)]);
        for (key, parent, tag) in [
            ("T", self.chart, "title"),
            ("L", self.chart, "legend"),
            ("W", self.plot, "wall"),
        ] {
            if let Some(node) = single(parent, CHART, tag)? {
                found.insert(key.into(), node);
            }
        }
        let mut counts = [0; 2];
        let mut index = 0;
        for node in self.plot.children() {
            if node.has_tag_name((CHART, "axis")) {
                let dimension = node.attribute((CHART, "dimension"));
                let x = dimension == Some("x");
                let key = if dimension == Some("z") {
                    "Z".to_owned()
                } else {
                    let count = &mut counts[usize::from(!x)];
                    *count += 1;
                    let suffix = ["", "2"][(*count - 1) % 2];
                    format!("{}{suffix}", if x { "X" } else { "Y" })
                };
                if let Some(title) = single(node, CHART, "title")? {
                    found.insert(format!("T{key}"), title);
                }
                for grid in node.children().filter(|n| n.has_tag_name((CHART, "grid"))) {
                    let minor = grid.attribute((CHART, "class")) == Some("minor");
                    found.insert(format!("{}{key}", if minor { "M" } else { "G" }), grid);
                }
                found.insert(key, node);
            } else if node.has_tag_name((CHART, "series")) {
                for (key, tag) in [("R", "regression-curve"), ("DS", "data-label")] {
                    if let Some(child) = single(node, CHART, tag)? {
                        found.insert(format!("{key}{index}"), child);
                    }
                }
                for child in node
                    .children()
                    .filter(|n| n.has_tag_name((CHART, "error-indicator")))
                {
                    let across = child.attribute((CHART, "dimension")) == Some("x");
                    found.insert(error_key(index, across), child);
                }
                found.insert(format!("S{index}"), node);
                index += 1;
            }
        }
        Ok(found)
    }

    fn style(&self, root: Node<'a, 'i>, name: &str) -> Result<Option<Node<'a, 'i>>> {
        let Some(group) = single(root, OFFICE, "automatic-styles")? else {
            return Ok(None);
        };
        Ok(group.children().find(|n| {
            n.has_tag_name((STYLE, "style"))
                && n.attribute((STYLE, "family")) == Some("chart")
                && n.attribute((STYLE, "name")) == Some(name)
        }))
    }

    /// Write a style for each changed look and give the present elements its name.
    pub(super) fn restyle(
        &self,
        new: &Chart,
        horizontal: bool,
        before: &BTreeMap<String, Look>,
        after: &BTreeMap<String, Look>,
        edits: &mut Edits,
    ) -> Result<Fresh> {
        let gone = gone(new, horizontal);
        let root = self.chart.document().root_element();
        let mut targets = self.targets()?;
        let series: Vec<_> = (0..)
            .map_while(|i| targets.get(&format!("S{i}")).copied())
            .collect();
        for (index, node) in series.into_iter().enumerate() {
            let mut next = 0;
            for own in points(node) {
                let span = sheet_span(own, &mut next)?;
                let prefix = format!("S{index}P");
                let keys = before.keys().chain(after.keys());
                let places = keys.filter_map(|key| key.strip_prefix(&prefix)?.parse::<u32>().ok());
                let places: BTreeSet<_> = places.filter(|at| span.contains(at)).collect();
                let label = single(own, CHART, "data-label")?;
                for at in places {
                    targets.insert(format!("{prefix}{at}"), own);
                    if let Some(label) = label {
                        targets.insert(format!("D{prefix}{at}"), label);
                    }
                }
            }
        }
        let used: BTreeSet<_> = root
            .descendants()
            .filter_map(|n| n.attribute((STYLE, "name")))
            .collect();
        let tag = (1..)
            .map(|i| format!("EOC{i}N"))
            .find(|tag| !used.iter().any(|name| name.starts_with(tag.as_str())))
            .ok_or(Error::Limit)?;
        let mut numbers = Numbers::new(tag.clone(), self.version);
        let mut fresh = Fresh::new();
        let mut xml = String::new();
        let none = Look::new();
        let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
        for key in keys {
            let old = before.get(key).unwrap_or(&none);
            let new = after.get(key).unwrap_or(&none);
            if old == new || gone.contains(key) {
                continue;
            }
            let changed: BTreeSet<_> = old
                .keys()
                .chain(new.keys())
                .copied()
                .filter(|property| old.get(property) != new.get(property))
                .collect();
            let own: Look = new
                .iter()
                .filter(|(property, _)| changed.contains(property))
                .map(|(property, value)| (*property, value.clone()))
                .collect();
            check_dash(&own)?;
            let target = targets.get(key).copied();
            let name = target.and_then(|n| n.attribute((CHART, "style-name")));
            let style = name
                .map(|name| self.style(root, name))
                .transpose()?
                .flatten();
            let (parent, raw_parts, raw_formats) = match (style, name) {
                (Some(style), _) => (
                    style.attribute((STYLE, "parent-style-name")),
                    kept(style, &changed)?,
                    formats(style, &changed),
                ),
                (None, parent) => (parent, Default::default(), String::new()),
            };
            let parent = parent.map_or(Ok(String::new()), |name| {
                let name = crate::xml::escape(name)?;
                Ok::<_, Error>(format!(r#" style:parent-style-name="{name}""#))
            })?;
            let formats = numbers.attributes(&own)?;
            let inner = properties(&own, &raw_parts)?;
            let name = format!("{tag}S{}", fresh.len());
            xml.push_str(&format!(
                r#"<style:style xmlns:style="{STYLE}" xmlns:chart="{CHART}" xmlns:draw="{DRAW}" xmlns:svg="{SVG}" xmlns:fo="{FO}" style:name="{name}" style:family="chart"{parent}{raw_formats}{formats}>{inner}</style:style>"#
            ));
            // Data points are written anew with the names of their styles.
            let place = key.contains('P') && key != "P";
            if let Some(node) = target.filter(|_| !place) {
                attributes(node, CHART, &[("style-name", Some(&name))], edits)?;
            }
            fresh.insert(key.clone(), name);
        }
        if !xml.is_empty() {
            let xml = numbers.xml + &xml;
            match single(root, OFFICE, "automatic-styles")? {
                Some(group) => edits.append(group, xml)?,
                None => {
                    let at = required(root, OFFICE, "body")?.range().start;
                    let group = format!(
                        r#"<office:automatic-styles xmlns:office="{OFFICE}">{xml}</office:automatic-styles>"#
                    );
                    edits.replace(at..at, group);
                }
            }
        }
        Ok(fresh)
    }

    /// Grids, the wall, label boxes and data points that appear or go.
    pub(super) fn patch_parts(
        &self,
        old: &Chart,
        new: &Chart,
        horizontal: bool,
        fresh: &Fresh,
        edits: &mut Edits,
    ) -> Result<()> {
        let targets = self.targets()?;
        let names = Names(fresh);
        let ns = format!(r#" xmlns:chart="{CHART}""#);
        for (slot, axes) in [
            [&old.primary, &new.primary],
            [&old.secondary, &new.secondary],
        ]
        .into_iter()
        .enumerate()
        {
            let [(x1, y1), (x2, y2)] = axes.map(|axes| super::encode::logical(axes, horizontal));
            for (axis, a, b) in [("X", x1, x2), ("Y", y1, y2)] {
                let key = format!("{axis}{}", ["", "2"][slot]);
                for (kind, class, a, b) in [
                    ("G", "major", &a.look.major_grid, &b.look.major_grid),
                    ("M", "minor", &a.look.minor_grid, &b.look.minor_grid),
                ] {
                    let grid = format!("{kind}{key}");
                    if a.is_some() && b.is_none() {
                        let node = targets.get(&grid).ok_or(Error::Unrepresentable)?;
                        edits.replace(node.range(), String::new());
                    } else if a.is_none() && b.is_some() {
                        let node = targets.get(&key).ok_or(Error::Unrepresentable)?;
                        let style = names.style(&grid);
                        let xml = format!(r#"<chart:grid{ns} chart:class="{class}"{style}/>"#);
                        edits.append(*node, xml)?;
                    }
                }
            }
        }
        if !targets.contains_key("W") && fresh.contains_key("W") {
            let xml = format!("<chart:wall{ns}{}/>", names.style("W"));
            match single(self.plot, CHART, "floor")? {
                Some(floor) => {
                    let at = floor.range().start;
                    edits.replace(at..at, xml);
                }
                None => edits.append(self.plot, xml)?,
            }
        }
        for (index, (a, b)) in old.series.iter().zip(&new.series).enumerate() {
            let node = *targets
                .get(&format!("S{index}"))
                .ok_or(Error::Unrepresentable)?;
            for across in [true, false] {
                let has = |item: &Series| item.look.errors.iter().any(|b| b.across == across);
                match (has(a), has(b), targets.get(&error_key(index, across))) {
                    (true, false, Some(own)) => edits.replace(own.range(), String::new()),
                    (false, true, None) => {
                        let xml = indicator(index, across, &names);
                        let before = |n: &Node<'_, '_>| {
                            ["domain", "mean-value", "regression-curve"]
                                .iter()
                                .any(|tag| n.has_tag_name((CHART, *tag)))
                        };
                        match (node.children().rfind(before), node.first_element_child()) {
                            (Some(last), _) => {
                                let at = last.range().end;
                                edits.replace(at..at, xml);
                            }
                            (None, Some(first)) => {
                                let at = first.range().start;
                                edits.replace(at..at, xml);
                            }
                            (None, None) => edits.append(node, xml)?,
                        }
                    }
                    (false, false, _) | (true, true, Some(_)) => {}
                    // An indicator that was not understood stands where the new one would.
                    _ => return Err(Error::Unrepresentable),
                }
            }
            let mut tail = String::new();
            if a.look.points != b.look.points {
                let text = |at: &u32, points: &BTreeMap<u32, eoc_model::PointLook>| {
                    points.get(at).and_then(|p| p.label.as_ref()?.text.clone())
                };
                let keys = a.look.points.keys().chain(b.look.points.keys());
                let changed: BTreeSet<_> = keys
                    .copied()
                    .filter(|at| {
                        fresh.contains_key(&format!("S{index}P{at}"))
                            || fresh.contains_key(&format!("DS{index}P{at}"))
                            || text(at, &a.look.points) != text(at, &b.look.points)
                    })
                    .collect();
                let mut next = 0;
                for own in points(node) {
                    let span = sheet_span(own, &mut next)?;
                    let inside: Vec<_> = changed.range(span.clone()).copied().collect();
                    if !inside.is_empty() {
                        edits.replace(own.range(), split(own, span, &inside, index, b, &names)?);
                    }
                }
                for &at in changed.range(next..) {
                    if at > next {
                        let gap = at - next;
                        tail.push_str(&format!(
                            r#"<chart:data-point{ns} chart:repeated="{gap}"/>"#
                        ));
                    }
                    tail.push_str(&point(index, at, b, &names)?);
                    next = at + 1;
                }
            }
            let key = format!("DS{index}");
            let label = if !targets.contains_key(&key) && fresh.contains_key(&key) {
                format!("<chart:data-label{ns}{}/>", names.style(&key))
            } else {
                String::new()
            };
            match single(node, CHART, "data-label")? {
                Some(own) if !tail.is_empty() => {
                    let at = own.range().start;
                    edits.replace(at..at, tail);
                }
                None if !(tail.is_empty() && label.is_empty()) => {
                    edits.append(node, tail + &label)?;
                }
                _ => {}
            }
        }
        Ok(())
    }
}

fn formats(style: Node<'_, '_>, changed: &BTreeSet<(Kind, &'static str)>) -> String {
    let mut attrs = String::new();
    for attr in style.attributes() {
        if let Some(name) = known(Kind::Style, attr.namespace(), attr.name())
            && !changed.contains(&(Kind::Style, name))
        {
            attrs.push(' ');
            attrs.push_str(raw(style, attr.range()));
        }
    }
    attrs
}

fn sheet_span(node: Node<'_, '_>, next: &mut u32) -> Result<std::ops::Range<u32>> {
    let start = *next;
    *next = start.checked_add(repeated(node)?).ok_or(Error::Limit)?;
    Ok(start..*next)
}

/// The same run of data points with some of them written anew.
fn split(
    node: Node<'_, '_>,
    span: std::ops::Range<u32>,
    changed: &[u32],
    index: usize,
    item: &Series,
    fresh: &Names<'_>,
) -> Result<String> {
    let plain = node
        .attributes()
        .all(|a| a.namespace() == Some(CHART) && matches!(a.name(), "style-name" | "repeated"));
    if !plain {
        return Err(Error::Unrepresentable);
    }
    let run = |count: u32| -> Result<String> {
        if count == 0 {
            return Ok(String::new());
        }
        let mut edits = Edits::default();
        attributes(
            node,
            CHART,
            &[("repeated", Some(&count.to_string()))],
            &mut edits,
        )?;
        edits.apply_node(node)
    };
    let mut out = String::new();
    let mut next = span.start;
    for &at in changed {
        out.push_str(&run(at - next)?);
        // A style that did not change keeps its name.
        let mut names = fresh.0.clone();
        let label = single(node, CHART, "data-label")?;
        for (key, own) in [("S", Some(node)), ("DS", label)] {
            if let Some(name) = own.and_then(|n| n.attribute((CHART, "style-name"))) {
                let key = format!("{key}{index}P{at}");
                names.entry(key).or_insert_with(|| name.to_owned());
            }
        }
        out.push_str(&point(index, at, item, &Names(&names))?);
        next = at + 1;
    }
    out.push_str(&run(span.end - next)?);
    Ok(out)
}
