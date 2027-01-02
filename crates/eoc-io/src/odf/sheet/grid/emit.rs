use super::super::{can_split, set_attribute};
use super::*;
use styles::Writer;
mod cells;

pub(super) fn segments(
    span: Range<u32>,
    points: &BTreeSet<u32>,
) -> impl Iterator<Item = Range<u32>> + '_ {
    let end = span.end.max(span.start);
    let mut start = span.start;
    points
        .range(start..end)
        .copied()
        .chain(std::iter::once(end))
        .filter_map(move |edge| {
            let segment = start..edge;
            start = edge;
            (!segment.is_empty()).then_some(segment)
        })
}

pub(super) fn count(key: &str, span: &Range<u32>) -> String {
    if span.len() == 1 {
        String::new()
    } else {
        format!(r#" table:{key}="{}""#, span.len())
    }
}

pub(super) fn repeat(
    node: Node<'_, '_>,
    key: &str,
    segment: &Range<u32>,
    edits: &mut Edits,
) -> Result<()> {
    if !node.has_tag_name((TABLE, COLUMN)) && !can_split(node) {
        return Err(Error::Unrepresentable);
    }
    if node.has_tag_name((TABLE, COLUMN))
        && (node.children().any(|n| !n.is_text())
            || node
                .attributes()
                .any(|a| a.namespace() != Some(TABLE) || a.name() == "id"))
    {
        return Err(Error::Unrepresentable);
    }
    let attr = node.attribute_node((TABLE, key)).ok_or(Error::InvalidXml)?;
    set_attribute(node, attr, segment.len().to_string(), edits)
}

#[derive(Default)]
struct Group {
    open: Vec<bool>,
    close: usize,
}

impl Group {
    fn strip(sheet: Node<'_, '_>, spec: Axis, edits: &mut Edits) -> Result<()> {
        if sheet
            .lookup_namespace_uri(Some("eocg"))
            .is_some_and(|uri| uri != TABLE)
        {
            return Err(Error::Unrepresentable);
        }
        for node in sheet.descendants().filter(|n| {
            n.tag_name().namespace() == Some(TABLE)
                && spec.groups.contains(&n.tag_name().name())
                && n.ancestors()
                    .skip(1)
                    .take_while(|&n| n != sheet)
                    .all(|n| n.has_tag_name((TABLE, spec.group)))
        }) {
            let parent = node.parent_element().ok_or(Error::InvalidXml)?;
            if !node.has_tag_name((TABLE, spec.group))
                || node
                    .attributes()
                    .any(|a| a.namespace() != Some(TABLE) || a.name() != "display")
                || node.namespaces().any(|ns| {
                    parent.lookup_namespace_uri(ns.name()) != Some(ns.uri())
                        && !(ns.name() == Some("eocg") && ns.uri() == TABLE)
                })
                || node.children().any(|n| {
                    !(n.has_tag_name((TABLE, spec.group))
                        || n.has_tag_name((TABLE, spec.family))
                        || n.is_text() && n.text().is_some_and(|s| s.trim().is_empty()))
                })
            {
                return Err(Error::Unrepresentable);
            }
            let first = node.first_child().ok_or(Error::Unrepresentable)?;
            let last = node.last_child().ok_or(Error::Unrepresentable)?;
            edits.replace(node.range().start..first.range().start, String::new());
            edits.replace(last.range().end..node.range().end, String::new());
        }
        Ok(())
    }
}

struct Plan<'a> {
    spec: Axis,
    old: &'a GridTracks,
    new: &'a GridTracks,
    points: BTreeSet<u32>,
    groups: BTreeMap<u32, Group>,
    hidden: BTreeMap<u32, bool>,
    visibility_changed: bool,
    sizes: [BTreeMap<u32, u32>; 2],
}

impl<'a> Plan<'a> {
    fn new(spec: Axis, old: &'a GridTracks, new: &'a GridTracks) -> Self {
        let mut points = BTreeSet::new();
        let mut groups = BTreeMap::<u32, Group>::new();
        let mut hidden = BTreeMap::new();
        let sizes = [old, new].map(|axis| axis.sizes().map(|(r, _)| (r.start, r.end)).collect());
        if old.default_size() != new.default_size()
            || !old.sizes().eq(new.sizes())
            || !old.fitted().eq(new.fitted())
        {
            let sized = old.sizes().chain(new.sizes()).map(|(span, _)| span);
            for span in sized.chain(old.fitted()).chain(new.fitted()) {
                points.extend([span.start, span.end]);
            }
            if old.default_size() != new.default_size() {
                points.insert(spec.limit);
            }
        }
        let visibility_changed =
            !old.hidden().eq(new.hidden()) || !old.filtered().eq(new.filtered());
        if visibility_changed {
            for span in old
                .hidden()
                .chain(new.hidden())
                .chain(old.filtered())
                .chain(new.filtered())
            {
                points.extend([span.start, span.end]);
            }
            for span in new.hidden() {
                hidden.insert(span.start, true);
                hidden.insert(span.end, false);
            }
        }
        if !old.groups().eq(new.groups()) {
            for (span, collapsed) in new.groups() {
                points.extend([span.start, span.end]);
                groups.entry(span.start).or_default().open.push(collapsed);
                groups.entry(span.end).or_default().close += 1;
            }
        }
        Self {
            spec,
            old,
            new,
            points,
            groups,
            hidden,
            visibility_changed,
            sizes,
        }
    }

    fn group_start(&self, at: u32, out: &mut String) -> Result<()> {
        if let Some(group) = self.groups.get(&at) {
            let tag = self.spec.group;
            for &collapsed in &group.open {
                let show = !collapsed;
                append(
                    out,
                    &format!(r#"<eocg:{tag} xmlns:eocg="{TABLE}" eocg:display="{show}">"#),
                )?;
            }
        }
        Ok(())
    }

    fn group_end(&self, at: u32, out: &mut String) -> Result<()> {
        if let Some(group) = self.groups.get(&at) {
            for _ in 0..group.close {
                append(out, &format!("</eocg:{}>", self.spec.group))?;
            }
        }
        Ok(())
    }

    fn track(
        &self,
        node: Option<Node<'_, '_>>,
        at: u32,
        styles: &mut Writer<'_, '_, '_>,
        edits: &mut Edits,
    ) -> Result<String> {
        let mut attrs = String::new();
        let previous = node.and_then(|n| n.attribute((TABLE, "visibility")));
        let hidden = self
            .hidden
            .range(..=at)
            .next_back()
            .is_some_and(|(_, &v)| v);
        let visibility = match (hidden, self.new.is_filtered_out(at)) {
            (true, true) => return Err(Error::Unrepresentable),
            (true, false) => Some("collapse"),
            (false, true) => Some("filter"),
            (false, false) => None,
        };
        if self.visibility_changed && visibility != previous.filter(|v| *v != "visible") {
            if let Some(node) = node {
                styles::attr(node, TABLE, "visibility", visibility, edits)?;
            } else if let Some(value) = visibility {
                attrs.push_str(&format!(r#" table:visibility="{value}""#));
            }
        }
        let size = self.new.size(at);
        let [was_explicit, explicit] = self.sizes.each_ref().map(|spans| {
            spans
                .range(..=at)
                .next_back()
                .is_some_and(|(_, &end)| at < end)
        });
        let fitted = self.new.is_fitted(at);
        if size != self.old.size(at) || was_explicit != explicit || fitted != self.old.is_fitted(at)
        {
            let base = node.and_then(|n| n.attribute((TABLE, "style-name")));
            let name = styles.track(self.spec.family, base, size, fitted, !explicit)?;
            if let Some(node) = node {
                styles::attr(node, TABLE, "style-name", Some(&name), edits)?;
            } else {
                attrs.push_str(&format!(r#" table:style-name="{name}""#));
            }
        }
        Ok(attrs)
    }

    fn append_run(
        &self,
        node: Option<Node<'_, '_>>,
        span: Range<u32>,
        cells: &mut cells::Cells<'_>,
        styles: &mut Writer<'_, '_, '_>,
        xml: &mut String,
    ) -> Result<()> {
        let spec = self.spec;
        for (step, part) in segments(span.clone(), &self.points).enumerate() {
            checkpoint(step + 1)?;
            self.group_start(part.start, xml)?;
            let mut local = Edits::default();
            let attrs = self.track(node, part.start, styles, &mut local)?;
            let tail = if spec.family == ROW {
                cells.emit(node, part.start, styles, &mut local)?
            } else {
                String::new()
            };
            if let Some(node) = node {
                if part != span {
                    repeat(node, spec.repeat, &part, &mut local)?;
                }
                if !tail.is_empty() {
                    local.append(node, tail)?;
                }
                append(xml, &local.apply_node(node)?)?;
            } else {
                let repeat = count(spec.repeat, &part);
                if spec.family == ROW {
                    let contents = if tail.is_empty() {
                        "<table:table-cell/>"
                    } else {
                        &tail
                    };
                    append(
                        xml,
                        &format!(
                            r#"<table:table-row xmlns:table="{TABLE}"{repeat}{attrs}>{contents}</table:table-row>"#
                        ),
                    )?;
                } else {
                    append(
                        xml,
                        &format!(r#"<table:table-column xmlns:table="{TABLE}"{repeat}{attrs}/>"#),
                    )?;
                }
            }
            self.group_end(part.end, xml)?;
        }
        Ok(())
    }

    fn emit(
        &self,
        sheet: Node<'_, '_>,
        cells: &mut cells::Cells<'_>,
        styles: &mut Writer<'_, '_, '_>,
        edits: &mut Edits,
    ) -> Result<()> {
        let spec = self.spec;
        if self.old == self.new && self.points.is_empty() {
            return Ok(());
        }
        if !self.old.groups().eq(self.new.groups()) {
            Group::strip(sheet, self.spec, edits)?;
        }
        let mut next = 0;
        let mut last = None;
        let mut remaining = MAX_EXPANDED_BYTES;
        for (step, node) in axis(sheet, spec.family, spec.groups).enumerate() {
            checkpoint(step)?;
            let span = extent(node, spec.repeat, &mut next, spec.limit)?;
            let mut xml = String::new();
            self.append_run(Some(node), span, cells, styles, &mut xml)?;
            if xml != node.document().input_text()[node.range()] {
                remaining = remaining.checked_sub(xml.len()).ok_or(Error::Limit)?;
                edits.replace(node.range(), xml);
            }
            last = node.ancestors().take_while(|&n| n != sheet).last();
        }
        let end = self.points.last().copied().unwrap_or_default();
        if next < end {
            let mut tail = String::new();
            self.append_run(None, next..end, cells, styles, &mut tail)?;
            let insert = last.map(|node| node.range().end).or_else(|| {
                sheet
                    .children()
                    .find(|n| {
                        n.has_tag_name((TABLE, "named-expressions"))
                            || spec.family == COLUMN
                                && (n.has_tag_name((TABLE, ROW))
                                    || n.tag_name().namespace() == Some(TABLE)
                                        && ROW_GROUPS.contains(&n.tag_name().name()))
                    })
                    .map(|n| n.range().start)
            });
            if let Some(at) = insert {
                edits.replace(at..at, tail);
            } else {
                edits.append(sheet, tail)?;
            }
        }
        Ok(())
    }
}

pub(super) fn patch(
    sheet: Node<'_, '_>,
    old: &WorksheetGrid,
    new: &WorksheetGrid,
    numbers: numbers::Formats,
    bindings: rules::Bindings,
    styles: &mut Writer<'_, '_, '_>,
    edits: &mut Edits,
) -> Result<()> {
    let mut cells = cells::Cells::new(sheet, old, new, numbers, bindings)?;
    let mut columns = Plan::new(COLUMN_AXIS, &old.columns, &new.columns);
    let width = cells.width();
    if width > super::super::column_count(sheet)? {
        columns.points.insert(width);
    }
    let mut rows = Plan::new(ROW_AXIS, &old.rows, &new.rows);
    rows.points.extend(cells.rows());
    columns.emit(sheet, &mut cells, styles, edits)?;
    rows.emit(sheet, &mut cells, styles, edits)
}

pub(super) fn equivalent(
    sheet: Node<'_, '_>,
    expected: &WorksheetGrid,
    actual: &WorksheetGrid,
) -> Result<bool> {
    Ok(expected.rows == actual.rows
        && expected.columns == actual.columns
        && expected.panes() == actual.panes()
        && expected.rtl == actual.rtl
        && cells::Cells::new(
            sheet,
            expected,
            actual,
            numbers::Formats::default(),
            rules::Bindings::default(),
        )?
        .equivalent())
}
