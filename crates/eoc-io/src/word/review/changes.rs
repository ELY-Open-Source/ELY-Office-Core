use super::*;

pub(super) fn tracked(n: Node<'_, '_>, w: &str) -> bool {
    n.tag_name().namespace() == Some(w)
        && matches!(
            n.tag_name().name(),
            "ins"
                | "del"
                | "moveFrom"
                | "moveTo"
                | "rPrChange"
                | "pPrChange"
                | "sectPrChange"
                | "moveFromRangeStart"
                | "moveFromRangeEnd"
                | "moveToRangeStart"
                | "moveToRangeEnd"
        )
}

fn attrs(n: Node<'_, '_>, w: &str, keys: &[&str]) -> bool {
    n.attributes()
        .all(|a| a.namespace() == Some(w) && keys.contains(&a.name()))
}

pub(super) fn one<'a, 'i>(n: Node<'a, 'i>, w: &str, tag: &str) -> Result<Option<Node<'a, 'i>>> {
    crate::word::sections::one(n, w, tag).map_err(|_| Error::Unsupported)
}

fn direct(pr: Node<'_, '_>, w: &str, allow_change: bool) -> Result<Format> {
    if pr.attributes().len() != 0 {
        return Err(Error::Unsupported);
    }
    let format = properties::read_format(pr, w)?;
    let mut names = BTreeSet::new();
    for n in pr.children().filter(|n| !whitespace(*n)) {
        let key = n.tag_name().name();
        if n.tag_name().namespace() != Some(w) || !names.insert(key) {
            return Err(Error::Unsupported);
        }
        if key == "rPrChange" && allow_change {
            let prior = one(n, w, "rPr")?.ok_or(Error::Unsupported)?;
            if !attrs(n, w, &["id", "author", "date"])
                || !n.children().all(|c| c == prior || whitespace(c))
            {
                return Err(Error::Unsupported);
            }
            direct(prior, w, false)?;
            continue;
        }
        if !n.children().all(whitespace) {
            return Err(Error::Unsupported);
        }
        let value = n.attribute((w, "val"));
        let supported = match key {
            "b" => format.bold.is_some(),
            "i" => format.italic.is_some(),
            "vanish" => format.hidden.is_some(),
            "lang" => format.language.is_some(),
            "bCs" => {
                Some(crate::word::sections::on(value, true).map_err(|_| Error::Unsupported)?)
                    == format.bold
            }
            "iCs" => {
                Some(crate::word::sections::on(value, true).map_err(|_| Error::Unsupported)?)
                    == format.italic
            }
            "vertAlign" => format.script.is_some(),
            "color" => format.color_rgb.is_some(),
            "highlight" => format.highlight_rgb.is_some() && one(pr, w, "shd")?.is_none(),
            "sz" => format.font_size_hundredths_pt.is_some(),
            "szCs" => {
                one(pr, w, "sz")?.and_then(|n| n.attribute((w, "val"))) == value && value.is_some()
            }
            "shd" if format.highlight_rgb.is_some() && attrs(n, w, &["val", "fill"]) => continue,
            "rFonts"
                if format.font_family.is_some()
                    && attrs(n, w, &["ascii", "hAnsi", "eastAsia", "cs"]) =>
            {
                continue;
            }
            _ => false,
        };
        if !supported || !attrs(n, w, &["val"]) {
            return Err(Error::Unsupported);
        }
    }
    Ok(format)
}

fn run(run: Node<'_, '_>, w: &str, parent: &str) -> Result<Format> {
    if !run.has_tag_name((w, "r")) || run.attributes().len() != 0 {
        return Err(Error::Unsupported);
    }
    let pr = one(run, w, "rPr")?;
    let format = pr
        .map(|p| direct(p, w, parent == "p"))
        .transpose()?
        .unwrap_or_default();
    for n in run.children().filter(|n| !whitespace(*n) && Some(*n) != pr) {
        if n.has_tag_name((w, "commentReference"))
            && matches!(parent, "p" | "ins" | "moveTo")
            && attrs(n, w, &["id"])
            && n.children().all(whitespace)
        {
            continue;
        }
        if n.has_tag_name((w, "delText")) && parent == "del" {
            if !n.children().all(|n| n.is_text())
                || !n
                    .attributes()
                    .all(|a| (a.namespace(), a.name()) == (Some(crate::word::SPACE.0), "space"))
            {
                return Err(Error::Unsupported);
            }
            continue;
        }
        if !crate::word::simple_content(n, w)
            || parent == "del" && n.has_tag_name((w, "t"))
            || matches!(parent, "del" | "moveFrom")
                && n.has_tag_name((w, "br"))
                && n.has_attribute((w, "type"))
        {
            return Err(Error::Unsupported);
        }
    }
    Ok(format)
}

pub(super) fn ordinary(p: Node<'_, '_>, w: &str) -> Result<()> {
    if p.ancestors().any(crate::word::wrapper) {
        return Err(Error::Unsupported);
    }
    let pr = one(p, w, "pPr")?;
    for n in p.children().filter(|n| !whitespace(*n)) {
        if n.tag_name().namespace() != Some(w) {
            return Err(Error::Unsupported);
        }
        let tag = n.tag_name().name();
        match tag {
            "pPr"
                if Some(n) == pr
                    && p.first_element_child() == Some(n)
                    && !n.descendants().any(|c| tracked(c, w)) => {}
            "r" if note_run(n, w)? => {
                if n.descendants().any(|c| tracked(c, w)) {
                    return Err(Error::Unsupported);
                }
            }
            "r" => {
                run(n, w, "p")?;
            }
            "ins" | "del" | "moveFrom" | "moveTo" => {
                if !attrs(n, w, &["id", "author", "date"]) {
                    return Err(Error::Unsupported);
                }
                number(n, w)?;
                metadata(n, w)?;
                for child in n.children().filter(|n| !whitespace(*n)) {
                    if matches!(tag, "ins" | "moveTo")
                        && comments::mark(child, w)
                        && !child.has_tag_name((w, "commentReference"))
                        && attrs(child, w, &["id"])
                        && child.children().all(whitespace)
                    {
                        continue;
                    }
                    run(child, w, tag)?;
                }
            }
            "bookmarkStart" if attrs(n, w, &["id", "name"]) && n.children().all(whitespace) => {}
            "bookmarkEnd" if attrs(n, w, &["id"]) && n.children().all(whitespace) => {}
            "moveFromRangeStart" | "moveToRangeStart"
                if attrs(n, w, &["id", "author", "date", "name"])
                    && n.children().all(whitespace) => {}
            "moveFromRangeEnd" | "moveToRangeEnd" | "commentRangeStart" | "commentRangeEnd"
                if attrs(n, w, &["id"]) && n.children().all(whitespace) => {}
            _ => return Err(Error::Unsupported),
        }
    }
    Ok(())
}

/// Elements between a paragraph and its runs that only group them.
pub(super) fn groups_runs(node: Node<'_, '_>, w: &str) -> bool {
    node.tag_name().namespace() == Some(w)
        && matches!(
            node.tag_name().name(),
            "hyperlink"
                | "smartTag"
                | "customXml"
                | "fldSimple"
                | "sdt"
                | "sdtContent"
                | "dir"
                | "bdo"
        )
}

fn grouped(node: Node<'_, '_>, p: Node<'_, '_>, w: &str) -> bool {
    node.ancestors()
        .skip(1)
        .take_while(|n| *n != p)
        .all(|n| groups_runs(n, w))
}

fn changed_run(run: Node<'_, '_>, w: &str, tag: &str) -> bool {
    let kept = matches!(tag, "ins" | "moveTo");
    run.has_tag_name((w, "r"))
        && run.children().all(|n| {
            n.has_tag_name((w, "rPr"))
                || kept && n.has_tag_name((w, "commentReference"))
                || tag == "del"
                    && n.has_tag_name((w, "delText"))
                    && n.children().all(|n| n.is_text())
                || crate::word::simple_content(n, w)
                    && !(tag == "del" && n.has_tag_name((w, "t")))
                    && (kept || !(n.has_tag_name((w, "br")) && n.has_attribute((w, "type"))))
        })
}

/// Every change has to be shown and decided. Other markup of the paragraph only has to stay.
fn readable(p: Node<'_, '_>, w: &str) -> Result<()> {
    if p.ancestors().any(crate::word::wrapper) || p.descendants().any(crate::word::wrapper) {
        return Err(Error::Unsupported);
    }
    for n in p.descendants().filter(|n| tracked(*n, w)) {
        let tag = n.tag_name().name();
        let role = role(n, p, w).ok_or(Error::Unsupported)?;
        let known = role != Role::Runs
            || n.children().all(|child| {
                whitespace(child)
                    || child.has_tag_name((w, "proofErr"))
                    || matches!(tag, "ins" | "moveTo")
                        && comments::mark(child, w)
                        && !child.has_tag_name((w, "commentReference"))
                    || changed_run(child, w, tag)
            });
        if !known {
            return Err(Error::Unsupported);
        }
    }
    Ok(())
}

/// What a tracked element stands for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role<'a, 'i> {
    /// Inserted, removed or moved runs.
    Runs,
    /// The start or end of moved text.
    Range,
    /// The earlier format of this run, which can lie in any other change.
    Format(Node<'a, 'i>),
    /// The earlier format of the paragraph mark.
    Mark,
    /// The earlier format of the paragraph.
    Paragraph,
}

pub(super) fn role<'a, 'i>(n: Node<'a, 'i>, p: Node<'a, 'i>, w: &str) -> Option<Role<'a, 'i>> {
    let parent = n.parent_element()?;
    let own = |pr: Node<'a, 'i>| pr.has_tag_name((w, "pPr")) && pr.parent_element() == Some(p);
    match n.tag_name().name() {
        "ins" | "del" | "moveFrom" | "moveTo" => grouped(n, p, w).then_some(Role::Runs),
        "pPrChange" => own(parent).then_some(Role::Paragraph),
        "rPrChange" => {
            let holder = parent.parent_element()?;
            if own(holder) {
                return Some(Role::Mark);
            }
            if !holder.has_tag_name((w, "r")) {
                return None;
            }
            let around = holder.parent_element()?;
            let outer = if tracked(around, w) { around } else { holder };
            grouped(outer, p, w).then_some(Role::Format(holder))
        }
        "moveFromRangeStart" | "moveToRangeStart" | "moveFromRangeEnd" | "moveToRangeEnd" => {
            (parent == p).then_some(Role::Range)
        }
        _ => None,
    }
}

fn push_format(
    formats: &mut Vec<TextFormat>,
    bytes: Range<usize>,
    format: Format,
    budget: &mut usize,
) -> Result<()> {
    if bytes.is_empty() || format == Format::default() {
        return Ok(());
    }
    if let Some(previous) = formats.last_mut()
        && previous.bytes.end == bytes.start
        && previous.format == format
    {
        previous.bytes.end = bytes.end;
        return Ok(());
    }
    charge(
        budget,
        size_of::<TextFormat>() + properties::format_bytes(&format),
    )?;
    formats.push(TextFormat { bytes, format });
    Ok(())
}

fn append_run(out: &mut String, run: Node<'_, '_>, budget: &mut usize) -> Result<()> {
    for child in run.children().filter(Node::is_element) {
        match child.tag_name().name() {
            "rPr" | "commentReference" | "lastRenderedPageBreak" => {}
            "t" | "delText" => {
                let value: String = child.children().filter_map(|t| t.text()).collect();
                let kept = if crate::word::preserves_space(child)? {
                    &value
                } else {
                    value.trim_matches(crate::word::xml_space)
                };
                append(out, kept, budget)?;
            }
            "tab" => append(out, "\t", budget)?,
            "br" | "cr" => append(out, "\n", budget)?,
            "noBreakHyphen" => append(out, "\u{2011}", budget)?,
            "softHyphen" => append(out, "\u{ad}", budget)?,
            _ => return Err(Error::Unsupported),
        }
    }
    Ok(())
}

/// The text of one removed run.
pub(super) fn run_text(run: Node<'_, '_>) -> Result<String> {
    let (mut text, mut budget) = (String::new(), MAX_EXPANDED_BYTES);
    append_run(&mut text, run, &mut budget)?;
    Ok(text)
}

fn contents(
    wrapper: Node<'_, '_>,
    w: &str,
    budget: &mut usize,
) -> Result<(String, Vec<TextFormat>)> {
    let mut text = String::new();
    let mut formats = Vec::new();
    for run in wrapper.children().filter(|n| n.has_tag_name((w, "r"))) {
        let start = text.len();
        append_run(&mut text, run, budget)?;
        if let Some(pr) = one(run, w, "rPr")? {
            push_format(
                &mut formats,
                start..text.len(),
                properties::read_format(pr, w)?,
                budget,
            )?;
        }
    }
    if text.is_empty() {
        return Err(Error::Unsupported);
    }
    Ok((text, formats))
}

#[derive(Default)]
pub(super) struct Moves(BTreeMap<usize, RevisionId>);

fn move_name<'a>(node: Node<'a, '_>, w: &str) -> Result<&'a str> {
    let (begin, finish) = if node.has_tag_name((w, "moveFrom")) {
        ("moveFromRangeStart", "moveFromRangeEnd")
    } else {
        ("moveToRangeStart", "moveToRangeEnd")
    };
    let left = node
        .prev_sibling_element()
        .filter(|n| n.has_tag_name((w, begin)))
        .ok_or(Error::Unsupported)?;
    let right = node
        .next_sibling_element()
        .filter(|n| n.has_tag_name((w, finish)))
        .ok_or(Error::Unsupported)?;
    if number(left, w)? != number(right, w)? || metadata(left, w)?.1.is_none() {
        return Err(Error::Unsupported);
    }
    left.attribute((w, "name"))
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::Unsupported)
}

impl Moves {
    fn load(book: &Opc<'_>, p: Node<'_, '_>) -> Result<Self> {
        let w = book.class.word();
        let body = p
            .ancestors()
            .find(|n| n.has_tag_name((w, "body")))
            .ok_or(Error::Unsupported)?;
        let mut grouped = BTreeMap::<_, Vec<_>>::new();
        for para in crate::word::blocks(body, w).filter(|p| p.has_tag_name((w, "p"))) {
            let mut candidates = para
                .children()
                .filter(|n| n.has_tag_name((w, "moveFrom")) || n.has_tag_name((w, "moveTo")))
                .peekable();
            if candidates.peek().is_none() || readable(para, w).is_err() {
                continue;
            }
            for node in candidates {
                if let Ok(name) = move_name(node, w) {
                    grouped.entry(name).or_default().push(node);
                }
            }
        }
        let mut result = Self::default();
        let mut budget = MAX_EXPANDED_BYTES;
        for (name, pair) in grouped {
            let [first, second] = pair.as_slice() else {
                continue;
            };
            if first.tag_name() == second.tag_name()
                || metadata(*first, w)? != metadata(*second, w)?
            {
                continue;
            }
            let value = |node, budget: &mut usize| -> Result<Option<String>> {
                match contents(node, w, budget) {
                    Ok((text, _)) => Ok(Some(text)),
                    Err(Error::Unsupported) => Ok(None),
                    Err(e) => Err(e),
                }
            };
            let Some(text) = value(*first, &mut budget)? else {
                continue;
            };
            if value(*second, &mut budget)?.as_deref() != Some(text.as_str()) {
                continue;
            }
            let id = book.move_revision(name)?;
            for item in pair {
                result.0.insert(item.range().start, id);
                result.0.insert(
                    item.prev_sibling_element()
                        .ok_or(Error::Unsupported)?
                        .range()
                        .start,
                    id,
                );
                result.0.insert(
                    item.next_sibling_element()
                        .ok_or(Error::Unsupported)?
                        .range()
                        .start,
                    id,
                );
            }
        }
        Ok(result)
    }
}

/// A change of format without the values that it replaced.
#[derive(PartialEq, Eq)]
struct Delta<'a> {
    set: Vec<&'a str>,
    cleared: Vec<&'a str>,
}

fn delta<'a, 'i>(pr: Node<'a, 'i>, change: Node<'a, 'i>, prior: Node<'a, 'i>) -> Delta<'a> {
    let raw = |n: Node<'a, 'i>| &n.document().input_text()[n.range()];
    let items = |parent: Node<'a, 'i>| -> Vec<(&'a str, &'a str)> {
        parent
            .children()
            .filter(|n| n.is_element() && *n != change)
            .map(|n| (n.tag_name().name(), raw(n)))
            .collect()
    };
    let (new, old) = (items(pr), items(prior));
    let mut set: Vec<_> = new
        .iter()
        .filter(|n| !old.contains(n))
        .map(|n| n.1)
        .collect();
    let mut cleared: Vec<_> = old
        .iter()
        .filter(|(name, _)| new.iter().all(|(other, _)| other != name))
        .map(|n| n.0)
        .collect();
    set.sort_unstable();
    cleared.sort_unstable();
    Delta { set, cleared }
}

/// The removal around a run, with the place of the run in the removed text.
pub(super) fn removed_place<'a, 'i>(
    run: Node<'a, 'i>,
    w: &str,
) -> Result<Option<(Node<'a, 'i>, Range<usize>)>> {
    let Some(around) = run
        .parent_element()
        .filter(|n| n.has_tag_name((w, "del")) || n.has_tag_name((w, "moveFrom")))
    else {
        return Ok(None);
    };
    let mut start = 0;
    for before in around.children().filter(|n| n.has_tag_name((w, "r"))) {
        if before == run {
            break;
        }
        start += run_text(before)?.len();
    }
    Ok(Some((around, start..start + run_text(run)?.len())))
}

/// Length of the text that one element removes.
fn removed_len(around: Node<'_, '_>, w: &str) -> Result<usize> {
    let runs = around.children().filter(|n| n.has_tag_name((w, "r")));
    runs.map(|run| run_text(run).map(|text| text.len())).sum()
}

pub(super) fn read(
    book: &Opc<'_>,
    p: Node<'_, '_>,
    segments: &[Segment<'_, '_>],
    (model, default): (&Model, Option<StyleId>),
    moves: &mut Option<Moves>,
    budget: &mut usize,
) -> Result<Vec<Revision>> {
    let w = book.class.word();
    readable(p, w)?;
    let mut revisions: Vec<Revision> = Vec::new();
    // The latest change of format, where it ends in the text with everything removed, and what it did.
    let mut latest: Option<(usize, usize, Delta<'_>)> = None;
    let mut mark = None;
    let mut removed = 0;
    for n in p.descendants().filter(|n| tracked(*n, w)) {
        let tag = n.tag_name().name();
        let role = role(n, p, w).ok_or(Error::Unsupported)?;
        let id = if tag.starts_with("move") {
            if moves.is_none() {
                *moves = Some(Moves::load(book, p)?);
            }
            let id = moves
                .as_ref()
                .and_then(|m| m.0.get(&n.range().start))
                .copied()
                .ok_or(Error::Unsupported)?;
            if role == Role::Range {
                continue;
            }
            id
        } else {
            RevisionId::new()?
        };
        number(n, w)?;
        let (author, created_unix_ms) = metadata(n, w)?;
        let mut bytes = span(n, segments);
        let kind = match role {
            Role::Range => return Err(Error::Unsupported),
            Role::Runs => match tag {
                "ins" => RevisionKind::Insertion,
                "moveTo" => RevisionKind::MoveTo,
                _ => {
                    let (text, formats) = contents(n, w, budget)?;
                    removed += text.len();
                    if tag == "del" {
                        RevisionKind::Deletion { text, formats }
                    } else {
                        RevisionKind::MoveFrom { text, formats }
                    }
                }
            },
            Role::Paragraph => {
                let prior = one(n, w, "pPr")?.ok_or(Error::Unsupported)?;
                let flow = crate::word::flow::read_style(prior, w);
                bytes = 0..0;
                RevisionKind::Paragraph {
                    previous: Box::new(PriorParagraph {
                        style: properties::paragraph_style(model, prior, w, default)?,
                        format: properties::paragraph_format(prior, w),
                        flow: flow.map_err(|_| Error::Unsupported)?,
                    }),
                }
            }
            Role::Mark | Role::Format(_) => {
                let pr = n.parent_element().ok_or(Error::Unsupported)?;
                let prior = one(n, w, "rPr")?.ok_or(Error::Unsupported)?;
                let format = properties::read_format(prior, w)?;
                let delta = delta(pr, n, prior);
                let Role::Format(run) = role else {
                    mark = Some((id, author, created_unix_ms, format, delta));
                    continue;
                };
                bytes = span(run, segments);
                let inside = removed_place(run, w)?;
                let (from, len) = match &inside {
                    Some((around, place)) => {
                        let whole = removed_len(*around, w)?;
                        (bytes.start + removed - whole + place.start, place.len())
                    }
                    None => (bytes.start + removed, bytes.len()),
                };
                if len == 0 {
                    continue;
                }
                let holder = revisions
                    .iter()
                    .rev()
                    .find(|r| r.kind.removed_text().is_some());
                let holder = holder.map(|r| r.id);
                // Word divides a change of format at every run and lists what one author did as one,
                // with the time of its first part.
                let open = latest.take().filter(|(index, to, known)| {
                    let last = &revisions[*index];
                    *to == from && *known == delta && last.author == author
                });
                let index = match open {
                    Some((index, _, _)) => index,
                    None => {
                        charge(budget, size_of::<Revision>() + author.len())?;
                        revisions.push(Revision {
                            id,
                            bytes: bytes.start..bytes.start,
                            kind: RevisionKind::formatting(Vec::new()),
                            author: author.into(),
                            created_unix_ms,
                        });
                        revisions.len() - 1
                    }
                };
                latest = Some((index, from + len, delta));
                let entry = &mut revisions[index];
                let RevisionKind::Formatting {
                    previous, removed, ..
                } = &mut entry.kind
                else {
                    return Err(Error::Unsupported);
                };
                match inside {
                    Some((_, place)) => {
                        let holder = holder.ok_or(Error::Unsupported)?;
                        if removed.last().is_none_or(|part| part.revision != holder) {
                            charge(budget, size_of::<RemovedFormat>())?;
                            removed.push(RemovedFormat {
                                revision: holder,
                                bytes: place.start..place.start,
                                previous: Vec::new(),
                            });
                        }
                        let part = removed.last_mut().ok_or(Error::Unsupported)?;
                        let start = part.bytes.start;
                        part.bytes.end = place.end;
                        let range = place.start - start..place.end - start;
                        push_format(&mut part.previous, range, format, budget)?;
                    }
                    None => {
                        let start = entry.bytes.start;
                        entry.bytes.end = bytes.end;
                        push_format(
                            previous,
                            bytes.start - start..bytes.end - start,
                            format,
                            budget,
                        )?;
                    }
                }
                continue;
            }
        };
        charge(budget, size_of::<Revision>() + author.len())?;
        revisions.push(Revision {
            id,
            bytes,
            kind,
            author: author.into(),
            created_unix_ms,
        });
    }
    if let Some((id, author, created_unix_ms, format, delta)) = mark {
        let end = segments.last().map_or(0, |s| s.bytes.end);
        // The mark belongs to a change that reaches the end of the paragraph.
        let open = latest.filter(|(index, to, known)| {
            let last = &revisions[*index];
            *to == end + removed && *known == delta && last.author == author
        });
        let index = match open {
            Some((index, _, _)) => index,
            None => {
                charge(budget, size_of::<Revision>() + author.len())?;
                revisions.push(Revision {
                    id,
                    bytes: end..end,
                    kind: RevisionKind::formatting(Vec::new()),
                    author: author.into(),
                    created_unix_ms,
                });
                revisions.len() - 1
            }
        };
        if let RevisionKind::Formatting { mark, .. } = &mut revisions[index].kind {
            *mark = Some(format);
        }
    }
    revisions.sort_by_key(|r| (r.bytes.start, !r.bytes.is_empty()));
    Ok(revisions)
}
