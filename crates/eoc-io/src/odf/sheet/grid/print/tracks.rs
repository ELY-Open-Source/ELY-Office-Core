use super::*;

fn header(axis: Axis) -> &'static str {
    if axis.family == ROW {
        "table-header-rows"
    } else {
        "table-header-columns"
    }
}

fn breaks(
    catalog: &styles::Catalog<'_, '_>,
    spec: Axis,
    name: Option<&str>,
    modern: bool,
) -> Result<(bool, bool, bool)> {
    let flag = |key| match catalog.property(spec.family, name, FO, key)?.map(str::trim) {
        None | Some("auto") => Ok(Some(false)),
        Some("page") => Ok(Some(true)),
        Some("column") => Ok(None),
        Some("even-page" | "odd-page") if modern => Ok(None),
        _ => Err(Error::InvalidXml),
    };
    let before = flag("break-before")?;
    let after = flag("break-after")?;
    Ok((
        before.unwrap_or(false),
        after.unwrap_or(false),
        before.is_none() || after.is_none(),
    ))
}

pub(super) fn read(
    sheet: Node<'_, '_>,
    spec: Axis,
    catalog: &styles::Catalog<'_, '_>,
    remaining: &mut usize,
    unknown: &mut bool,
) -> Result<(Option<Range<u32>>, Vec<u32>)> {
    let mut title: Option<Range<u32>> = None;
    let mut result = Vec::new();
    let mut next = 0;
    let mut groups = BTreeSet::new();
    let mut previous = None;
    let modern = sheet
        .document()
        .root_element()
        .attribute((OFFICE, "version"))
        == Some("1.4");
    for wrapper in axis(sheet, header(spec), spec.groups) {
        if !wrapper
            .children()
            .any(|n| n.has_tag_name((TABLE, spec.family)))
        {
            return Err(Error::InvalidPackage);
        }
    }
    for node in axis(sheet, spec.family, spec.groups) {
        let span = extent(node, spec.repeat, &mut next, spec.limit)?;
        if let Some(parent) = node
            .parent_element()
            .filter(|p| p.has_tag_name((TABLE, header(spec))))
        {
            if previous != Some(parent) {
                let owner = parent.parent_element().ok_or(Error::InvalidPackage)?;
                if owner != sheet && !owner.has_tag_name((TABLE, spec.group))
                    || !groups.insert(owner.range().start)
                {
                    return Err(Error::InvalidPackage);
                }
            }
            previous = Some(parent);
            match &mut title {
                None => title = Some(span.clone()),
                Some(r) if r.end == span.start => r.end = span.end,
                _ => return Err(Error::InvalidPackage),
            }
        }
        let (before, after, other) =
            breaks(catalog, spec, node.attribute((TABLE, "style-name")), modern)?;
        *unknown |= other;
        if !before && !after {
            continue;
        }
        let start = span.start + u32::from(!before);
        let end = span.end + u32::from(after);
        *unknown |= start == 0 || end > spec.limit;
        let start = start.max(1);
        let points = start + u32::from(result.last() == Some(&start))..end.min(spec.limit);
        *remaining = remaining
            .checked_sub(points.len() * size_of::<u32>())
            .ok_or(Error::Limit)?;
        result.try_reserve(points.len()).map_err(|_| Error::Limit)?;
        result.extend(points);
    }
    Ok((title, result))
}

// Keep bindings that were in scope on the header, including prefixes used only inside cells.
fn bindings(node: Node<'_, '_>, header: Node<'_, '_>) -> Result<Option<(usize, String)>> {
    use quick_xml::{Reader, events::Event};
    let owner = header.parent_element().ok_or(Error::InvalidPackage)?;
    let mut inherited = header
        .namespaces()
        .filter(|ns| owner.lookup_namespace_uri(ns.name()) != Some(ns.uri()))
        .peekable();
    if inherited.peek().is_none() {
        return Ok(None);
    }
    let mut reader = Reader::from_str(&node.document().input_text()[node.range()]);
    let start = match reader.read_event().map_err(|_| Error::InvalidXml)? {
        Event::Start(start) | Event::Empty(start) => start,
        _ => return Err(Error::InvalidXml),
    };
    let mut declared = BTreeSet::new();
    for attr in start.attributes() {
        let attr = attr.map_err(|_| Error::InvalidXml)?;
        if attr.key.as_ref().starts_with(b"xmlns") {
            declared.insert(attr.key.as_ref().to_owned());
        }
    }
    let mut extra = String::new();
    for ns in inherited {
        let key = ns
            .name()
            .map(|name| format!("xmlns:{name}"))
            .unwrap_or_else(|| "xmlns".into());
        if !declared.contains(key.as_bytes()) {
            append(
                &mut extra,
                &format!(r#" {key}="{}""#, crate::xml::escape(ns.uri())?),
            )?;
        }
    }
    let at = node.range().start + 1 + start.name().as_ref().len();
    Ok((!extra.is_empty()).then_some((at, extra)))
}

fn unwrap(node: Node<'_, '_>, spec: Axis, edits: &mut Edits) -> Result<()> {
    if node.attributes().len() != 0 {
        return Err(Error::Unrepresentable);
    }
    for child in node
        .children()
        .filter(|n| n.is_element() && !n.has_tag_name((TABLE, spec.family)))
    {
        if let Some((at, extra)) = bindings(child, node)? {
            edits.replace(at..at, extra);
        }
    }
    let first = node.first_child().ok_or(Error::InvalidPackage)?;
    let last = node.last_child().ok_or(Error::InvalidPackage)?;
    edits.replace(node.range().start..first.range().start, String::new());
    edits.replace(last.range().end..node.range().end, String::new());
    Ok(())
}

fn settings(value: &SheetPrintSettings, spec: Axis) -> (Option<Range<u32>>, &[u32]) {
    if spec.family == ROW {
        (value.repeat_rows.clone(), &value.row_breaks)
    } else {
        (value.repeat_columns.clone(), &value.column_breaks)
    }
}

#[derive(Default)]
struct Headers {
    stripped: BTreeSet<usize>,
    spans: BTreeMap<usize, (Range<u32>, String)>,
}

impl Headers {
    // Each table or group may own at most one header. Adjacent headers form one repeat range.
    fn add(&mut self, spec: Axis, owner: Node<'_, '_>, part: Range<u32>) -> Result<()> {
        if !(owner.has_tag_name((TABLE, "table")) || owner.has_tag_name((TABLE, spec.group))) {
            return Err(Error::Unrepresentable);
        }
        let key = owner.range().start;
        if let Some((range, _)) = self.spans.get_mut(&key) {
            if range.end != part.start {
                return Err(Error::Unrepresentable);
            }
            range.end = part.end;
        } else {
            let prefix = owner.lookup_prefix(TABLE).ok_or(Error::Unrepresentable)?;
            self.spans
                .insert(key, (part, format!("{prefix}:{}", header(spec))));
        }
        Ok(())
    }

    fn plan(
        &mut self,
        sheet: Node<'_, '_>,
        spec: Axis,
        title: Option<Range<u32>>,
        edits: &mut Edits,
    ) -> Result<()> {
        let mut next = 0;
        let list = if spec.family == ROW {
            "table-rows"
        } else {
            "table-columns"
        };
        for node in axis(sheet, spec.family, spec.groups) {
            let span = extent(node, spec.repeat, &mut next, spec.limit)?;
            let selected = title
                .as_ref()
                .map(|title| span.start.max(title.start)..span.end.min(title.end))
                .filter(|r| !r.is_empty());
            let mut owner = node.parent_element().ok_or(Error::InvalidPackage)?;
            if owner.has_tag_name((TABLE, header(spec)))
                || selected.is_some() && owner.has_tag_name((TABLE, list))
            {
                if self.stripped.insert(owner.range().start) {
                    unwrap(owner, spec, edits)?;
                }
                owner = owner.parent_element().ok_or(Error::InvalidPackage)?;
            }
            if let Some(part) = selected {
                self.add(spec, owner, part)?;
            }
        }
        if let Some(title) = title.filter(|r| r.end > next) {
            self.add(spec, sheet, next.max(title.start)..title.end)?;
        }
        Ok(())
    }
}

struct Change<'a> {
    spec: Axis,
    cuts: BTreeSet<u32>,
    headers: Headers,
    pages: Option<&'a [u32]>,
}

pub(super) struct Writer<'e, 'r, 'a, 'i> {
    pub(super) styles: &'e mut styles::Writer<'r, 'a, 'i>,
    pub(super) catalog: &'r styles::Catalog<'a, 'i>,
    pub(super) edits: &'e mut Edits,
    pub(super) remaining: &'e mut usize,
}

impl Writer<'_, '_, '_, '_> {
    fn render<'a, 'i>(
        &mut self,
        change: &Change<'_>,
        sheet: Node<'a, 'i>,
        source: Option<Node<'a, 'i>>,
        span: Range<u32>,
    ) -> Result<String> {
        let spec = change.spec;
        let mut out = String::new();
        let base = source.and_then(|node| node.attribute((TABLE, "style-name")));
        let modern = sheet
            .document()
            .root_element()
            .attribute((OFFICE, "version"))
            == Some("1.4");
        let (before, after, unknown) = breaks(self.catalog, spec, base, modern)?;
        if unknown {
            return Err(Error::Unrepresentable);
        }
        let mut parent = source.and_then(|n| n.parent_element()).unwrap_or(sheet);
        let mut namespaces = None;
        if change.headers.stripped.contains(&parent.range().start) {
            if let Some(node) = source {
                namespaces = bindings(node, parent)?;
            }
            parent = parent.parent_element().ok_or(Error::InvalidPackage)?;
        }
        let header = change.headers.spans.get(&parent.range().start);
        for part in emit::segments(span.clone(), &change.cuts) {
            if let Some((_, tag)) = header.filter(|(r, _)| r.start == part.start) {
                // A soft break precedes its row inside a header as well as in an ordinary row list.
                if part.start == span.start
                    && let Some(marker) = source
                        .and_then(|node| node.prev_sibling_element())
                        .filter(|n| n.has_tag_name((crate::odf::TEXT, "soft-page-break")))
                {
                    let at = marker.range().start;
                    self.edits.replace(at..at, format!("<{tag}>"));
                } else {
                    append(&mut out, &format!("<{tag}>"))?;
                }
            }
            let mut replacement = None;
            if let Some(pages) = change.pages {
                let page = pages.binary_search(&part.start).is_ok();
                if page != before || after {
                    replacement = Some(self.styles.page_break(
                        spec.family,
                        base,
                        (page != before).then_some(page),
                        after,
                    )?);
                }
            }
            if let Some(node) = source {
                let mut edits = Edits::default();
                if let Some((at, extra)) = &namespaces {
                    edits.replace(*at..*at, extra.clone());
                }
                if part != span {
                    if node.descendants().any(|n| n.is_comment() || n.is_pi()) {
                        return Err(Error::Unrepresentable);
                    }
                    emit::repeat(node, spec.repeat, &part, &mut edits)?;
                }
                if let Some(name) = replacement {
                    styles::attr(node, TABLE, "style-name", Some(&name), &mut edits)?;
                }
                append(&mut out, &edits.apply_node(node)?)?;
            } else {
                let count = emit::count(spec.repeat, &part);
                let style = replacement
                    .map(|name| format!(r#" table:style-name="{name}""#))
                    .unwrap_or_default();
                let tag = spec.family;
                let tail = if spec.family == ROW {
                    "><table:table-cell/></table:table-row>"
                } else {
                    "/>"
                };
                append(
                    &mut out,
                    &format!(r#"<table:{tag} xmlns:table="{TABLE}"{count}{style}{tail}"#),
                )?;
            }
            if let Some((_, tag)) = header.filter(|(r, _)| r.end == part.end) {
                append(&mut out, &format!("</{tag}>"))?;
            }
        }
        Ok(out)
    }

    pub(super) fn patch(
        &mut self,
        sheet: Node<'_, '_>,
        spec: Axis,
        source: &SheetPrintSettings,
        target: &SheetPrintSettings,
    ) -> Result<()> {
        let (old_title, old_pages) = settings(source, spec);
        let (title, pages) = settings(target, spec);
        if old_title == title && old_pages == pages {
            return Ok(());
        }
        let mut cuts = BTreeSet::new();
        let mut headers = Headers::default();
        if title != old_title {
            if let Some(area) = &title {
                cuts.extend([area.start, area.end]);
            }
            headers.plan(sheet, spec, title, self.edits)?;
        }
        let pages = (pages != old_pages).then_some(pages);
        if let Some(pages) = pages {
            let mut end = None;
            for &start in pages {
                if end != Some(start) {
                    cuts.extend(end);
                    cuts.insert(start);
                }
                end = Some(start + 1);
            }
            cuts.extend(end);
        }
        let end = cuts.last().copied().unwrap_or_default();
        let change = Change {
            spec,
            cuts,
            headers,
            pages,
        };
        let mut next = 0;
        let mut last = None;
        for node in axis(sheet, spec.family, spec.groups) {
            let span = extent(node, spec.repeat, &mut next, spec.limit)?;
            let xml = self.render(&change, sheet, Some(node), span)?;
            if xml != node.document().input_text()[node.range()] {
                *self.remaining = self.remaining.checked_sub(xml.len()).ok_or(Error::Limit)?;
                self.edits.replace(node.range(), xml);
            }
            last = node.ancestors().take_while(|&p| p != sheet).last();
        }
        if next < end {
            let tail = self.render(&change, sheet, None, next..end)?;
            let at = last.map(|n| n.range().end).or_else(|| {
                sheet
                    .children()
                    .find(|n| {
                        n.has_tag_name((TABLE, "named-expressions"))
                            || n.tag_name().namespace() == Some(crate::odf::CALCEXT)
                            || spec.family == COLUMN
                                && (n.has_tag_name((TABLE, ROW))
                                    || n.tag_name().namespace() == Some(TABLE)
                                        && ROW_GROUPS.contains(&n.tag_name().name()))
                    })
                    .map(|n| n.range().start)
            });
            if let Some(at) = at {
                self.edits.replace(at..at, tail);
            } else {
                self.edits.append(sheet, tail)?;
            }
        }
        Ok(())
    }
}
