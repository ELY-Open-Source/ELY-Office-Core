//! Carry the difference between two canonical charts into the original chart part.
//! Everything the model does not hold keeps its bytes. ECMA-376 Part 1, dml-chart.xsd.
use std::ops::Range;

use eoc_model::{Chart, ChartKind, ObjectId, Series, SeriesData};
use roxmltree::Node;

use super::read::{Found, Notes, read_bound};
use super::write::{AXIS_IDS, canonical};
use super::{Plane, namespace, order, planes};
use crate::opc::picture::set_attribute;
use crate::sheet::decode_name;
use crate::xml::{Edits, escape, parse};
use crate::{Conformance, Error, Result};

pub(crate) struct Target<'a> {
    /// Names that the original part uses.
    pub before: &'a [(ObjectId, &'a str)],
    pub sheets: &'a [(ObjectId, &'a str)],
    pub class: Conformance,
    /// The link to an embedded workbook.
    pub relation: Option<&'a str>,
}

/// The series that each new one continues.
fn matches(before: &[Series], after: &[Series]) -> Vec<Option<usize>> {
    let mut free = vec![true; before.len()];
    let mut result = vec![None; after.len()];
    let rules: [fn(&Series, &Series) -> bool; 3] = [
        |a, b| a == b,
        |a, b| a.values == b.values && a.name_cell == b.name_cell && a.name == b.name,
        |a, b| a.values == b.values,
    ];
    for same in rules {
        for (slot, item) in result.iter_mut().zip(after) {
            if slot.is_none()
                && let Some(old) = (0..before.len()).find(|&i| free[i] && same(&before[i], item))
            {
                free[old] = false;
                *slot = Some(old);
            }
        }
    }
    if before.len() == after.len() {
        // Rows and columns that come or go move the cells of a series onto those of its neighbor.
        let alike = |old: usize, new: usize| {
            let (a, b) = (&before[old], &after[new]);
            let moved = Series {
                name_cell: b.name_cell,
                values: b.values,
                categories: b.categories,
                pivot: b.pivot.clone(),
                ..a.clone()
            };
            moved == *b
        };
        let placed = (0..after.len()).filter(|&i| alike(i, i)).count();
        let pairs = result.iter().enumerate();
        let found = pairs
            .filter(|(new, old)| old.is_some_and(|old| alike(old, *new)))
            .count();
        if placed > found || placed > 0 && placed == found && result.contains(&None) {
            return (0..after.len()).map(Some).collect();
        }
        for (place, slot) in result.iter_mut().enumerate() {
            if slot.is_none() && free[place] {
                free[place] = false;
                *slot = Some(place);
            }
        }
    }
    result
}

/// Axis identifiers in physical order for the planes of `chart`, keeping the roles of `known`.
fn axis_ids(
    known: [Option<[u32; 2]>; 2],
    before: [Option<Plane>; 2],
    after: [Option<Plane>; 2],
) -> [[u32; 2]; 2] {
    let mut free = (1..).filter(|id| !known.iter().flatten().flatten().any(|used| used == id));
    let mut ids = AXIS_IDS;
    for slot in 0..2 {
        ids[slot] = match known[slot] {
            Some(own) => own,
            None => [free.next().unwrap_or(1), free.next().unwrap_or(2)],
        };
        let sideways = |plane| plane == Some(Plane::Horizontal);
        if known[slot].is_some() && sideways(before[slot]) != sideways(after[slot]) {
            ids[slot].reverse();
        }
    }
    ids
}

// References are compared on their own, so the old chart needs its formats and no points.
fn placeholder(series: &Series, known: Option<&SeriesData>) -> SeriesData {
    let numeric = known.map_or(series.kind == ChartKind::Scatter, |data| {
        data.category_numbers.is_some()
    });
    SeriesData {
        name: series.name.clone(),
        values: Vec::new(),
        categories: Some(Vec::new()),
        outer: vec![Vec::new(); series.level_count().saturating_sub(1)],
        category_numbers: numeric.then(Vec::new),
        value_format: known.and_then(|data| data.value_format.clone()),
        category_format: known.and_then(|data| data.category_format.clone()),
        hidden: Vec::new(),
        errors: vec![Default::default(); series.look.errors.len()],
    }
}

pub(crate) fn patch(
    original: &str,
    (before, known): (&Chart, Option<&[SeriesData]>),
    (after, data): (&Chart, &[SeriesData]),
    target: &Target<'_>,
) -> Result<String> {
    let link = target.relation.map(|relation| (target.class, relation));
    let notes = Notes::default();
    read_bound(original, target.before, link, &notes)?;
    let mut visible = notes.visible();
    let Found { ids, .. } = notes.into_inner();
    // The canonical form does not hold these, so a change would be lost.
    if before.look.pivot_buttons != after.look.pivot_buttons {
        return Err(Error::Unrepresentable);
    }
    let old_planes = planes(before, Error::Unrepresentable)?;
    let new_planes = planes(after, Error::Unrepresentable)?;
    let draw = |chart: &Chart, data: &[SeriesData], sheets, ids| {
        canonical(chart, data, sheets, target.class, target.relation, ids)
    };
    let places = before.series.iter().enumerate();
    let empty: Vec<_> = places
        .map(|(i, series)| placeholder(series, known.and_then(|data| data.get(i))))
        .collect();
    let old = draw(
        before,
        &empty,
        target.before,
        axis_ids(ids, old_planes, old_planes),
    )?;
    let new_ids = axis_ids(ids, old_planes, new_planes);
    let new = draw(after, data, target.sheets, new_ids)?;
    let (previous, wanted) = (parse(&old)?, parse(&new)?);
    let continues = matches(&before.series, &after.series);
    let mut text = original.to_owned();
    // Typed text is replaced after its properties, because both share one run.
    for typed in [false, true] {
        let tree = parse(&text)?;
        let mut merge = Merge {
            class: target.class,
            continues: &continues,
            order: series_order(tree.root_element(), namespace(target.class))?,
            secondary: new_ids[1],
            visible: &visible,
            typed,
            edits: Edits::default(),
        };
        merge.element(
            tree.root_element(),
            Some(previous.root_element()),
            wanted.root_element(),
        )?;
        let next = merge.edits.apply(&text)?;
        drop(tree);
        text = next;
        // The first pass has decided every removal.
        visible.clear();
    }
    let saved = read_bound(&text, target.sheets, link, &Notes::default())?;
    if draw(&saved, data, target.sheets, new_ids)? != new {
        return Err(Error::Unrepresentable);
    }
    Ok(text)
}

fn setting<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)?
        .attribute("val")
}

/// The order values of the original series, sorted, so that a position names a series.
fn series_order(root: Node<'_, '_>, c: &str) -> Result<Vec<u32>> {
    let mut list = Vec::new();
    for node in root.descendants().filter(|n| n.has_tag_name((c, "ser"))) {
        let order = setting(node, "order").ok_or(Error::InvalidXml)?;
        list.push(order.parse().map_err(|_| Error::InvalidXml)?);
    }
    list.sort_unstable();
    Ok(list)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Original,
    Old,
    New,
}

struct Merge<'a> {
    class: Conformance,
    continues: &'a [Option<usize>],
    order: Vec<u32>,
    secondary: [u32; 2],
    visible: &'a [Range<usize>],
    typed: bool,
    edits: Edits,
}

fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(Node::is_element)
}

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

fn own_text(node: Node<'_, '_>) -> String {
    node.children()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect()
}

fn is_axis(name: &str) -> bool {
    name.ends_with("Ax")
}

fn is_group(name: &str) -> bool {
    name.ends_with("Chart")
}

fn is_reference(name: &str) -> bool {
    matches!(name, "cat" | "val" | "xVal" | "yVal" | "plus" | "minus")
}

fn child<'a, 'i>(node: Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    node.children().find(|c| c.has_tag_name((ns, name)))
}

fn first_run<'a, 'i>(node: Node<'a, 'i>, a: &str) -> Option<Node<'a, 'i>> {
    node.descendants().find(|c| c.has_tag_name((a, "rPr")))
}

fn cache_of<'a, 'i>(source: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    elements(source).find(|c| c.tag_name().name().ends_with("Cache"))
}

fn code_of<'a, 'i>(cache: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    elements(cache).find(|c| c.tag_name().name() == "formatCode")
}

impl Merge<'_> {
    /// A name that says which elements of two trees are the same thing.
    fn key(&self, node: Node<'_, '_>, side: Side) -> Result<String> {
        let name = node.tag_name().name();
        if name == "ser" {
            let order: u32 = setting(node, "order")
                .and_then(|v| v.parse().ok())
                .ok_or(Error::InvalidXml)?;
            let place = if side == Side::Original {
                self.order
                    .binary_search(&order)
                    .map_err(|_| Error::InvalidXml)?
            } else {
                order as usize
            };
            // The first pass names a series by its old place and the second by its new one.
            let known = match (side, self.typed) {
                (Side::New, false) => self.continues.get(place).copied().flatten(),
                (Side::Old, true) => self.continues.iter().position(|&old| old == Some(place)),
                _ => Some(place),
            };
            return Ok(match known {
                Some(place) => format!("ser {place}"),
                None => format!("ser {side:?} {place}"),
            });
        }
        if is_axis(name) {
            return Ok(format!("{name} {}", setting(node, "axId").unwrap_or("")));
        }
        if is_group(name) {
            let ids = self.secondary.map(|id| id.to_string());
            let own = setting(node, "axId").unwrap_or("");
            let secondary = ids.iter().any(|id| id == own);
            let direction = setting(node, "barDir").unwrap_or("");
            return Ok(format!("{name} {direction} {secondary}"));
        }
        if matches!(name, "dPt" | "dLbl" | "legendEntry") {
            return Ok(format!("{name} {}", setting(node, "idx").unwrap_or("")));
        }
        if name == "errBars" {
            return Ok(format!("{name} {}", setting(node, "errDir").unwrap_or("y")));
        }
        let place = node
            .prev_siblings()
            .skip(1)
            .filter(|n| n.is_element() && n.tag_name() == node.tag_name())
            .count();
        Ok(format!("{name} {place}"))
    }

    fn find<'a, 'i>(
        &self,
        parent: Option<Node<'a, 'i>>,
        key: &str,
        side: Side,
    ) -> Result<Option<Node<'a, 'i>>> {
        let mut found = None;
        for node in parent.into_iter().flat_map(elements) {
            if self.key(node, side)? == key {
                if is_group(node.tag_name().name()) && found.is_some() {
                    // Two groups with one meaning leave no place for a change.
                    return Err(Error::Unrepresentable);
                }
                found.get_or_insert(node);
            }
        }
        Ok(found)
    }

    /// Canonical markup that is valid where it is inserted.
    fn fragment(&self, node: Node<'_, '_>, place: Node<'_, '_>) -> String {
        self.declared(raw(node), place)
    }

    fn declared(&self, text: &str, place: Node<'_, '_>) -> String {
        let names = [
            ("c", namespace(self.class)),
            ("a", self.class.drawing()),
            ("r", self.class.rel()),
        ];
        let mut missing = String::new();
        for (prefix, uri) in names {
            if place.lookup_namespace_uri(Some(prefix)) != Some(uri) {
                missing.push_str(&format!(r#" xmlns:{prefix}="{uri}""#));
            }
        }
        let end = text.find([' ', '/', '>']).unwrap_or(text.len());
        format!("{}{missing}{}", &text[..end], &text[end..])
    }

    fn covers_visible(&self, node: Node<'_, '_>) -> bool {
        let range = node.range();
        self.visible
            .iter()
            .any(|note| range.start <= note.start && note.end <= range.end)
    }

    /// A series that lives on in another group must not lose what the model cannot carry.
    fn check_moved(&self, node: Node<'_, '_>) -> Result<()> {
        let name = node.tag_name().name();
        if !(name == "ser" || is_group(name) || is_axis(name)) {
            return Ok(());
        }
        if is_axis(name) && self.covers_visible(node) {
            return Err(Error::Unrepresentable);
        }
        for series in node
            .descendants()
            .filter(|n| n.has_tag_name((namespace(self.class), "ser")))
        {
            let key = self.key(series, Side::Original)?;
            let alive = self
                .continues
                .iter()
                .flatten()
                .any(|old| key == format!("ser {old}"));
            if alive && self.covers_visible(series) {
                return Err(Error::Unrepresentable);
            }
        }
        Ok(())
    }

    /// Take the old settings out and leave an element that still holds something else.
    fn remove(&mut self, node: Node<'_, '_>, old: Node<'_, '_>) -> Result<()> {
        self.check_moved(node)?;
        let shell = matches!(
            node.tag_name().name(),
            "spPr" | "ln" | "txPr" | "marker" | "dPt" | "dLbls" | "defRPr" | "pPr" | "p"
        );
        if !shell || !self.covers_visible(node) {
            self.edits.replace(node.range(), String::new());
            return Ok(());
        }
        for child in elements(old) {
            let key = self.key(child, Side::Old)?;
            if key != "idx 0"
                && let Some(own) = self.find(Some(node), &key, Side::Original)?
            {
                self.remove(own, child)?;
            }
        }
        Ok(())
    }

    fn element(
        &mut self,
        node: Node<'_, '_>,
        old: Option<Node<'_, '_>>,
        new: Node<'_, '_>,
    ) -> Result<()> {
        if self.typed {
            return self.children(node, old, new);
        }
        for attr in new.attributes().filter(|a| a.namespace().is_none()) {
            let known = old.is_some_and(|n| n.attribute(attr.name()) == Some(attr.value()));
            if !known && node.attribute(attr.name()) != Some(attr.value()) {
                set_attribute(node, attr.name(), attr.value(), &mut self.edits)?;
            }
        }
        for attr in old.into_iter().flat_map(|n| n.attributes()) {
            if new.attribute(attr.name()).is_none()
                && let Some(own) = crate::xml::unqualified(node, attr.name())
            {
                self.edits.replace(own.range(), String::new());
            }
        }
        if new.first_element_child().is_none() {
            let text = own_text(new);
            if old.is_none_or(|n| own_text(n) != text) && own_text(node) != text {
                self.edits.set_inner(node, escape(&text)?)?;
                return Ok(());
            }
        }
        self.children(node, old, new)
    }

    fn children(
        &mut self,
        node: Node<'_, '_>,
        old: Option<Node<'_, '_>>,
        new: Node<'_, '_>,
    ) -> Result<()> {
        let parent = new.tag_name().name();
        // Text to insert before each original child, and at the end.
        let mut tail = String::new();
        for wanted in elements(new) {
            let name = wanted.tag_name().name();
            let key = self.key(wanted, Side::New)?;
            let before = self.find(old, &key, Side::Old)?;
            let own = self.find(Some(node), &key, Side::Original)?;
            let same = before.is_some_and(|n| raw(n) == raw(wanted));
            if self.typed {
                match own {
                    Some(own) if name == "rich" => self.rich(own, before, wanted)?,
                    Some(own) => self.element(own, before, wanted)?,
                    None => {}
                }
                continue;
            }
            match own {
                Some(own) if parent == "ser" && is_reference(name) => {
                    self.reference(own, before, wanted)?;
                }
                Some(own) if parent == "ser" && name == "tx" => self.name(own, before, wanted)?,
                Some(_) if same => {}
                Some(own) if name == "rich" => self.rich(own, before, wanted)?,
                Some(own) if order::atomic(name) => {
                    if raw(own) != raw(wanted) {
                        self.edits.replace(own.range(), self.fragment(wanted, node));
                    }
                }
                Some(own) => self.element(own, before, wanted)?,
                None if same => {}
                None => {
                    for rival in elements(node)
                        .filter(|n| order::exclusive(parent, name, n.tag_name().name()))
                    {
                        self.edits.replace(rival.range(), String::new());
                    }
                    let text = self.fragment(wanted, node);
                    match self.place(node, wanted)? {
                        Some(at) => self.edits.replace(at..at, text),
                        None => tail.push_str(&text),
                    }
                }
            }
        }
        if !tail.is_empty() {
            self.edits.append(node, tail)?;
        }
        if self.typed {
            return Ok(());
        }
        for gone in old.into_iter().flat_map(elements) {
            let key = self.key(gone, Side::Old)?;
            if self.find(Some(new), &key, Side::New)?.is_some() {
                continue;
            }
            let name = gone.tag_name().name();
            // The replacement of an exclusive choice has already removed it.
            let replaced =
                elements(new).any(|n| order::exclusive(parent, n.tag_name().name(), name));
            if let Some(own) = self.find(Some(node), &key, Side::Original)?
                && !replaced
            {
                self.remove(own, gone)?;
            }
        }
        Ok(())
    }

    /// The offset of the first original child that comes after `wanted`.
    fn place(&self, node: Node<'_, '_>, wanted: Node<'_, '_>) -> Result<Option<usize>> {
        let parent = node.tag_name().name();
        let name = wanted.tag_name().name();
        let rank = order::rank(parent, name).ok_or(Error::Unrepresentable)?;
        let index = |n: Node<'_, '_>| setting(n, "idx").and_then(|v| v.parse::<u32>().ok());
        Ok(elements(node)
            .find(|n| {
                let other = n.tag_name().name();
                order::rank(parent, other).is_some_and(|r| r > rank)
                    || other == name && name != "ser" && index(*n) > index(wanted)
            })
            .map(|n| n.range().start))
    }

    /// Keep an unchanged formula as it is written and refresh the points next to it.
    fn reference(
        &mut self,
        node: Node<'_, '_>,
        old: Option<Node<'_, '_>>,
        new: Node<'_, '_>,
    ) -> Result<()> {
        let part = |n: Node<'_, '_>, name: &str| elements(n).any(|c| c.tag_name().name() == name);
        let formula = |n: Node<'_, '_>| {
            elements(n)
                .find(|c| c.tag_name().name() == "f")
                .map(own_text)
        };
        let wanted = elements(new).next().ok_or(Error::InvalidXml)?;
        let source = elements(node).next().ok_or(Error::InvalidXml)?;
        let kept = old
            .and_then(|n| elements(n).next())
            .is_some_and(|n| formula(n) == formula(wanted))
            || formula(source) == formula(wanted);
        let listed = |n: Node<'_, '_>| n.tag_name().name() == "numLit";
        if listed(source) && listed(wanted) {
            let ((count, _, own), (most, _, next)) = (points(source)?, points(wanted)?);
            // A list keeps the format of the file, which the model does not hold.
            if count == most && own == next {
                return Ok(());
            }
        }
        let numeric = |n: Node<'_, '_>| n.tag_name().name() == "numRef";
        let layered = |n: Node<'_, '_>| n.tag_name().name() == "multiLvlStrRef";
        if kept && layered(source) != layered(wanted) {
            let stored = cache_of(source).map(points).transpose()?;
            if stored == cache_of(wanted).map(points).transpose()? {
                return Ok(());
            }
            self.edits
                .replace(source.range(), self.fragment(wanted, node));
            return Ok(());
        }
        // Numbers may stay cached as text, but text cannot be cached as numbers.
        if !kept || numeric(source) && !numeric(wanted) || !part(wanted, "f") {
            self.edits
                .replace(source.range(), self.fragment(wanted, node));
            return Ok(());
        }
        let wanted_cache = cache_of(wanted).ok_or(Error::InvalidXml)?;
        let Some(cache) = cache_of(source) else {
            if numeric(source) == numeric(wanted) {
                let text = self.fragment(wanted_cache, source);
                self.edits.append(source, text)?;
            }
            return Ok(());
        };
        // A format that the cells did not change stays as the file says it.
        let before = old.and_then(|n| elements(n).next()).and_then(cache_of);
        let kept_code =
            before.and_then(code_of).map(own_text) == code_of(wanted_cache).map(own_text);
        let known = points(cache)?;
        let mut next = points(wanted_cache)?;
        if kept_code || !numeric(source) {
            next.1.clone_from(&known.1);
        }
        if known == next {
            return Ok(());
        }
        let mut inner = String::new();
        for child in elements(wanted_cache) {
            if child.tag_name().name() != "formatCode" {
                inner.push_str(&self.fragment(child, cache));
            } else if numeric(source) {
                match code_of(cache).filter(|_| kept_code) {
                    Some(own) => inner.push_str(raw(own)),
                    None => inner.push_str(&self.fragment(child, cache)),
                }
            }
        }
        self.edits.set_inner(cache, inner)
    }

    fn name(
        &mut self,
        node: Node<'_, '_>,
        old: Option<Node<'_, '_>>,
        new: Node<'_, '_>,
    ) -> Result<()> {
        let linked = |n: Node<'_, '_>| {
            elements(n)
                .next()
                .is_some_and(|c| c.tag_name().name() == "strRef")
        };
        if linked(node) && linked(new) {
            return self.reference(node, old, new);
        }
        let place = node.parent_element().ok_or(Error::InvalidXml)?;
        if old.is_none_or(|n| raw(n) != raw(new)) {
            self.edits.replace(node.range(), self.fragment(new, place));
        }
        Ok(())
    }

    fn rich(
        &mut self,
        node: Node<'_, '_>,
        old: Option<Node<'_, '_>>,
        new: Node<'_, '_>,
    ) -> Result<()> {
        let a = self.class.drawing();
        let lines = |n: Node<'_, '_>| -> String {
            let list = n.children().filter(|p| p.has_tag_name((a, "p")));
            let list = list.map(|p| {
                p.descendants()
                    .filter(|t| t.has_tag_name((a, "t")))
                    .map(own_text)
                    .collect::<String>()
            });
            list.collect::<Vec<_>>().join("\n")
        };
        if !self.typed {
            if let (Some(own), Some(wanted)) = (child(node, a, "bodyPr"), child(new, a, "bodyPr")) {
                self.element(own, old.and_then(|n| child(n, a, "bodyPr")), wanted)?;
            }
            // The canonical text says the same properties twice, for the paragraph and its run.
            let wanted = first_run(new, a).ok_or(Error::InvalidXml)?;
            let before = old.and_then(|n| first_run(n, a));
            if before.is_some_and(|n| raw(n) == raw(wanted)) {
                return Ok(());
            }
            for props in node
                .descendants()
                .filter(|n| n.has_tag_name((a, "rPr")) || n.has_tag_name((a, "defRPr")))
            {
                self.element(props, before, wanted)?;
            }
            return Ok(());
        }
        let text = lines(new);
        if old.is_some_and(|n| lines(n) == text) || lines(node) == text {
            return Ok(());
        }
        let mut paragraphs = node.children().filter(|n| n.has_tag_name((a, "p")));
        let start = paragraphs.next().ok_or(Error::InvalidXml)?;
        let end = paragraphs.next_back().unwrap_or(start);
        let props = child(start, a, "pPr").map_or("", raw);
        let run = start.children().find(|n| n.has_tag_name((a, "r")));
        let run = run.and_then(|n| child(n, a, "rPr")).map_or("", raw);
        let mut body = String::new();
        for line in text.split('\n') {
            let line = format!(
                "<a:p>{props}<a:r>{run}<a:t>{}</a:t></a:r></a:p>",
                escape(line)?
            );
            body.push_str(&self.declared(&line, node));
        }
        self.edits
            .replace(start.range().start..end.range().end, body);
        Ok(())
    }
}

/// The count, the format and the points of a cache by level, with numbers compared by value.
type Cached = (u32, String, Vec<(usize, u32, String)>);

fn points(cache: Node<'_, '_>) -> Result<Cached> {
    let mut result = (0, String::new(), Vec::new());
    let point = |level: usize, node: Node<'_, '_>| -> Result<(usize, u32, String)> {
        let index = node.attribute("idx").and_then(|v| v.parse().ok());
        let value = elements(node).next().map(own_text).unwrap_or_default();
        let value = match value.trim().parse::<f64>() {
            Ok(number) => crate::xml::number(number),
            Err(_) => decode_name(&value)?,
        };
        Ok((level, index.ok_or(Error::InvalidXml)?, value))
    };
    let mut levels = 0;
    for node in elements(cache) {
        match node.tag_name().name() {
            "formatCode" => result.1 = own_text(node),
            "ptCount" => {
                let count = node.attribute("val").and_then(|v| v.parse().ok());
                result.0 = count.ok_or(Error::InvalidXml)?;
            }
            "pt" => result.2.push(point(0, node)?),
            "lvl" => {
                for node in elements(node) {
                    result.2.push(point(levels, node)?);
                }
                levels += 1;
            }
            _ => {}
        }
    }
    if cache.tag_name().name() == "strCache" {
        result.1.clear();
    } else {
        // Excel stores this error among numbers, and the model has no point there.
        result.2.retain(|(.., value)| value != "#N/A");
    }
    Ok(result)
}
