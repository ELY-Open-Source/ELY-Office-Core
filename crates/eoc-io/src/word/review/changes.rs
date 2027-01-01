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
        let known = match tag {
            "ins" | "del" | "moveFrom" | "moveTo" => {
                grouped(n, p, w)
                    && n.children().all(|child| {
                        whitespace(child)
                            || child.has_tag_name((w, "proofErr"))
                            || matches!(tag, "ins" | "moveTo")
                                && comments::mark(child, w)
                                && !child.has_tag_name((w, "commentReference"))
                            || changed_run(child, w, tag)
                    })
            }
            "rPrChange" => n
                .parent_element()
                .and_then(|pr| pr.parent_element())
                .is_some_and(|run| run.has_tag_name((w, "r")) && grouped(run, p, w)),
            "moveFromRangeStart" | "moveToRangeStart" | "moveFromRangeEnd" | "moveToRangeEnd" => {
                n.parent_element() == Some(p)
            }
            _ => false,
        };
        if !known {
            return Err(Error::Unsupported);
        }
    }
    Ok(())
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

pub(super) fn read(
    book: &Opc<'_>,
    p: Node<'_, '_>,
    segments: &[Segment<'_, '_>],
    moves: &mut Option<Moves>,
    budget: &mut usize,
) -> Result<Vec<Revision>> {
    let w = book.class.word();
    readable(p, w)?;
    let mut revisions: Vec<Revision> = Vec::new();
    let mut last_format = None;
    for n in p.descendants().filter(|n| tracked(*n, w)) {
        let tag = n.tag_name().name();
        let id = if tag.starts_with("move") {
            if moves.is_none() {
                *moves = Some(Moves::load(book, p)?);
            }
            let id = moves
                .as_ref()
                .and_then(|m| m.0.get(&n.range().start))
                .copied()
                .ok_or(Error::Unsupported)?;
            if !matches!(tag, "moveFrom" | "moveTo") {
                continue;
            }
            id
        } else {
            RevisionId::new()?
        };
        number(n, w)?;
        let (author, created_unix_ms) = metadata(n, w)?;
        let mut bytes = span(n, segments);
        let kind = match tag {
            "ins" => RevisionKind::Insertion,
            "moveTo" => RevisionKind::MoveTo,
            "del" | "moveFrom" => {
                let (text, formats) = contents(n, w, budget)?;
                if tag == "del" {
                    RevisionKind::Deletion { text, formats }
                } else {
                    RevisionKind::MoveFrom { text, formats }
                }
            }
            "rPrChange" => {
                let run = n
                    .parent_element()
                    .and_then(|pr| pr.parent_element())
                    .ok_or(Error::Unsupported)?;
                bytes = span(run, segments);
                if bytes.is_empty() {
                    continue;
                }
                let current = one(run, w, "rPr")?.ok_or(Error::Unsupported)?;
                let current = properties::read_format(current, w)?;
                let prior = one(n, w, "rPr")?.ok_or(Error::Unsupported)?;
                let mut previous = Vec::new();
                push_format(
                    &mut previous,
                    0..bytes.len(),
                    properties::read_format(prior, w)?,
                    budget,
                )?;
                // Word divides one change of format at every run and shows it as one.
                if last_format.replace(current.clone()) == Some(current)
                    && let Some(last) = revisions.last_mut()
                    && last.bytes.end == bytes.start
                    && (last.author.as_str(), last.created_unix_ms) == (author, created_unix_ms)
                    && let RevisionKind::Formatting { previous: runs } = &mut last.kind
                    && runs.first().map(|run| &run.format)
                        == previous.first().map(|run| &run.format)
                {
                    last.bytes.end = bytes.end;
                    if let Some(run) = runs.last_mut() {
                        run.bytes.end = last.bytes.len();
                    }
                    continue;
                }
                RevisionKind::Formatting { previous }
            }
            _ => return Err(Error::Unsupported),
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
    Ok(revisions)
}
