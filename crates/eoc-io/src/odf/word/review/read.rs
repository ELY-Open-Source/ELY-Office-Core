use super::*;

fn body_text(n: Node<'_, '_>) -> bool {
    text::plain(n)
        || (n.has_tag_name((TEXT, "span"))
            && n.attributes().all(|a| {
                a.namespace() == Some(TEXT) && matches!(a.name(), "style-name" | "class-names")
            }))
}

fn deletion(
    node: Node<'_, '_>,
    direct: &properties::Direct<'_, '_>,
    budget: &mut usize,
) -> Result<RevisionKind> {
    let mut blocks = node
        .children()
        .filter(|n| n.is_element() && !n.has_tag_name((OFFICE, "change-info")));
    let p = blocks
        .next()
        .filter(|n| n.has_tag_name((TEXT, "p")))
        .ok_or(Error::Unsupported)?;
    if blocks.next().is_some() || !p.descendants().skip(1).all(body_text) {
        return Err(Error::Unsupported);
    }
    let value = text::read(p, *budget)?;
    if value.is_empty() {
        return Err(Error::Unsupported);
    }
    charge(budget, value.len())?;
    let formats = direct.read(p, &value, budget)?;
    Ok(RevisionKind::Deletion {
        text: value,
        formats,
    })
}

impl<'a, 'i> Reader<'a, 'i> {
    fn pairings(
        &self,
        p: Node<'a, 'i>,
        value: &str,
        mut spans: Option<&mut Vec<Range<usize>>>,
    ) -> Result<Vec<Pair<'a, 'i>>> {
        let area = p.range();
        let first = self.restricted.partition_point(|s| s.end <= area.start);
        if self.restricted[first..]
            .iter()
            .take_while(|s| s.start < area.end)
            .any(|s| s.start < area.start || s.end > area.end)
        {
            return Err(Error::Unsupported);
        }
        let mut leaves = Vec::new();
        let decoded = text::decode(p, value.len(), |n, _, _, r| {
            if !r.is_empty() {
                if leaves.len() >= MAX_EXPANDED_BYTES / size_of::<(usize, usize)>() {
                    return Err(Error::Limit);
                }
                leaves.try_reserve(1).map_err(|_| Error::Limit)?;
                let end = r.end.min(value.len());
                leaves.push((n.range().start, end));
                if let Some(output) = &mut spans
                    && r.start < end
                {
                    output.try_reserve(1).map_err(|_| Error::Limit)?;
                    output.push(r.start..end);
                }
            }
            Ok(())
        })?;
        if decoded != value {
            return Err(Error::Unsupported);
        }
        let mut keys = BTreeMap::new();
        let mut result = Vec::<Pair<'a, 'i>>::new();
        let mut until = 0;
        for n in p.descendants().skip(1) {
            if n.range().start < until || body_text(n) {
                continue;
            }
            if !marker(n) {
                return Err(Error::Unsupported);
            }
            let annotation = n.tag_name().namespace() == Some(OFFICE);
            let attr = if annotation {
                (OFFICE, "name")
            } else {
                (TEXT, "change-id")
            };
            let name = key(n, attr)?;
            let index = leaves.partition_point(|(at, _)| *at < n.range().start);
            let at = if index == 0 { 0 } else { leaves[index - 1].1 };
            let count = self
                .counts
                .get(&(annotation, name))
                .ok_or(Error::Unsupported)?;
            if n.has_tag_name((OFFICE, "annotation")) {
                until = n.range().end;
            } else if n.has_children() || n.attributes().len() != 1 {
                return Err(Error::Unsupported);
            }
            let point = n.has_tag_name((TEXT, "change"));
            let expected = if point { [0, 0, 1] } else { [1, 1, 0] };
            if *count != expected {
                return Err(Error::Unsupported);
            }
            if matches!(n.tag_name().name(), "annotation-end" | "change-end") {
                let index: usize = keys.remove(&(annotation, name)).ok_or(Error::Unsupported)?;
                if result[index].bytes.start == at {
                    return Err(Error::Unsupported);
                }
                result[index].bytes.end = at;
                result[index].close = Some(n);
            } else {
                if !point {
                    keys.insert((annotation, name), result.len());
                }
                result.try_reserve(1).map_err(|_| Error::Limit)?;
                result.push(Pair {
                    open: n,
                    close: None,
                    bytes: at..at,
                });
            }
        }
        if !keys.is_empty() {
            return Err(Error::Unsupported);
        }
        Ok(result)
    }

    fn change(&self, pair: Pair<'a, 'i>, budget: &mut usize) -> Result<Change<'a, 'i>> {
        let name = key(pair.open, (TEXT, "change-id"))?;
        let region = self
            .regions
            .get(name)
            .copied()
            .flatten()
            .ok_or(Error::Unsupported)?;
        if !region
            .attributes()
            .all(|a| a.name() == "id" && matches!(a.namespace(), Some(XML | TEXT)))
        {
            return Err(Error::Unsupported);
        }
        let mut types = region.children().filter(Node::is_element);
        let kind = types.next().ok_or(Error::Unsupported)?;
        if types.next().is_some() || kind.attributes().len() != 0 {
            return Err(Error::Unsupported);
        }
        let mut infos = kind
            .children()
            .filter(|n| n.has_tag_name((OFFICE, "change-info")));
        let info = infos.next().ok_or(Error::Unsupported)?;
        if infos.next().is_some()
            || info.attributes().len() != 0
            || info.children().filter(Node::is_element).any(|n| {
                !n.has_tag_name((DC, "creator"))
                    && !n.has_tag_name((DC, "date"))
                    && !n.has_tag_name((TEXT, "p"))
            })
        {
            return Err(Error::Unsupported);
        }
        let (author, time) = metadata(info, budget)?;
        let kind = if kind.has_tag_name((TEXT, "insertion"))
            && pair.close.is_some()
            && kind.children().filter(Node::is_element).count() == 1
        {
            RevisionKind::Insertion
        } else if kind.has_tag_name((TEXT, "deletion")) && pair.close.is_none() {
            deletion(
                kind,
                self.direct.as_ref().ok_or(Error::Unsupported)?,
                budget,
            )?
        } else {
            // ODF §5.5.6 explicitly omits the pre-change formatting.
            return Err(Error::Unsupported);
        };
        charge(budget, size_of::<Revision>())?;
        Ok(Change {
            pair,
            region,
            kind,
            author,
            time,
        })
    }

    pub(super) fn parse(
        &self,
        p: Node<'a, 'i>,
        id: ObjectId,
        value: &str,
        budget: &mut usize,
        spans: Option<&mut Vec<Range<usize>>>,
    ) -> Result<Parsed<'a, 'i>> {
        let pairs = self.pairings(p, value, spans)?;
        let mut parsed = Parsed::default();
        let mut parents = BTreeMap::new();
        for pair in pairs {
            if pair.open.has_tag_name((OFFICE, "annotation")) {
                comments::read(
                    pair,
                    id,
                    self.extended,
                    &mut parents,
                    &mut parsed.discussions,
                    budget,
                )?;
            } else {
                parsed.changes.try_reserve(1).map_err(|_| Error::Limit)?;
                parsed.changes.push(self.change(pair, budget)?);
            }
        }
        parsed
            .changes
            .sort_by_key(|r| (r.pair.bytes.start, r.pair.bytes.end));
        Ok(parsed)
    }
}
