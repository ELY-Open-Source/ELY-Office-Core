use super::*;

pub(in crate::word) fn tracked(n: Node<'_, '_>, w: &str) -> bool {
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
            "strike" | "dstrike" => format.strike.is_some(),
            "caps" => format.caps.is_some(),
            "smallCaps" => format.small_caps.is_some(),
            "u" if format.underline.is_some() && attrs(n, w, &["val", "color"]) => continue,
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

/// Whether the end of a paragraph can go away. Its text then needs a place to go to.
fn end_can_go(p: Node<'_, '_>, w: &str, empty: bool) -> bool {
    let beside = |forward: bool| {
        let mut next = p;
        loop {
            next = if forward {
                next.next_sibling_element()?
            } else {
                next.prev_sibling_element()?
            };
            if next.has_tag_name((w, "p")) {
                return Some(next);
            }
            if !joined::may_go_between(next, w) {
                return None;
            }
        }
    };
    // A picture or an equation can stand in place of a paragraph.
    let holds_text = |p: Node<'_, '_>| {
        let object = |n: Node<'_, '_>| matches!(n.tag_name().name(), "drawing" | "pict" | "oMath");
        !p.descendants().any(object) || collect(p, w).is_ok_and(|p| !p.text.is_empty())
    };
    match (beside(true), beside(false)) {
        (Some(next), _) => holds_text(next),
        (None, Some(before)) => empty && holds_text(before),
        (None, None) => false,
    }
}

/// Elements around runs that were inserted, removed or moved.
fn wraps_changed(node: Node<'_, '_>, w: &str) -> bool {
    tracked(node, w)
        && matches!(
            node.tag_name().name(),
            "ins" | "del" | "moveFrom" | "moveTo"
        )
}

/// A deletion can lie in an insertion, when one author removed what another one had added.
fn grouped(node: Node<'_, '_>, p: Node<'_, '_>, w: &str) -> bool {
    node.ancestors()
        .skip(1)
        .take_while(|n| *n != p)
        .all(|n| groups_runs(n, w) || wraps_changed(n, w))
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
                    || wraps_changed(child, w)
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
    /// The end of the paragraph was inserted or removed.
    End,
    /// The earlier format of the paragraph.
    Paragraph,
}

pub(super) fn role<'a, 'i>(n: Node<'a, 'i>, p: Node<'a, 'i>, w: &str) -> Option<Role<'a, 'i>> {
    let parent = n.parent_element()?;
    let own = |pr: Node<'a, 'i>| pr.has_tag_name((w, "pPr")) && pr.parent_element() == Some(p);
    match n.tag_name().name() {
        "ins" | "del" if parent.has_tag_name((w, "rPr")) => parent
            .parent_element()
            .is_some_and(own)
            .then_some(Role::End),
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
            grouped(holder, p, w).then_some(Role::Format(holder))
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
        for para in crate::word::paragraphs(body, w) {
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
#[derive(Clone, PartialEq, Eq)]
struct Delta<'a> {
    set: Vec<&'a str>,
    cleared: Vec<&'a str>,
}

fn delta<'a, 'i>(
    pr: Node<'a, 'i>,
    change: Node<'a, 'i>,
    prior: Node<'a, 'i>,
    w: &str,
) -> Delta<'a> {
    let raw = |n: Node<'a, 'i>| &n.document().input_text()[n.range()];
    let items = |parent: Node<'a, 'i>| -> Vec<(&'a str, &'a str)> {
        parent
            .children()
            .filter(|n| n.is_element() && *n != change && !wraps_changed(*n, w))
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

/// The text of one run with the changes around it.
pub(super) struct Scanned<'a, 'i> {
    pub run: Node<'a, 'i>,
    pub text: String,
    pub inserted: Option<Node<'a, 'i>>,
    pub removed: Option<Node<'a, 'i>>,
    /// The mark of a changed format in the properties of the run.
    pub changed: Option<Node<'a, 'i>>,
}

/// Runs with text in the order of the file. Removed text stands where it was.
pub(super) fn scan<'a, 'i>(
    p: Node<'a, 'i>,
    w: &str,
    segments: &[Segment<'a, 'i>],
    text: &str,
    budget: &mut usize,
) -> Result<Vec<Scanned<'a, 'i>>> {
    let mut found = Vec::new();
    let mut next = segments.iter().peekable();
    for run in p
        .descendants()
        .filter(|n| n.has_tag_name((w, "r")) && xml::selected(*n))
    {
        let (mut inserted, mut removed) = (None, None);
        for outer in run.ancestors().skip(1).take_while(|n| *n != p) {
            if !wraps_changed(outer, w) {
                continue;
            }
            let known = match outer.tag_name().name() {
                "ins" | "moveTo" => inserted.replace(outer),
                _ => removed.replace(outer),
            };
            if known.is_some() {
                return Err(Error::Unsupported);
            }
        }
        let mut own = String::new();
        if removed.is_some() {
            append_run(&mut own, run, budget)?;
        } else {
            while let Some(segment) = next.next_if(|s| s.node.parent_element() == Some(run)) {
                let value = text.get(segment.bytes.clone()).ok_or(Error::Unsupported)?;
                append(&mut own, value, budget)?;
            }
        }
        if own.is_empty() {
            continue;
        }
        let changed = match one(run, w, "rPr")? {
            Some(pr) => one(pr, w, "rPrChange")?,
            None => None,
        };
        charge(budget, size_of::<Scanned<'_, '_>>())?;
        found.push(Scanned {
            run,
            text: own,
            inserted,
            removed,
            changed,
        });
    }
    if next.next().is_some() {
        return Err(Error::Unsupported);
    }
    Ok(found)
}

/// Gives each tracked element of a paragraph its mark.
struct Marks<'b> {
    w: &'b str,
    moves: BTreeMap<usize, RevisionId>,
    known: BTreeMap<usize, ReviewMark>,
}

impl Marks<'_> {
    fn new_mark(&self, node: Node<'_, '_>, id: RevisionId) -> Result<ReviewMark> {
        number(node, self.w)?;
        let (author, time) = metadata(node, self.w)?;
        Ok(ReviewMark {
            id,
            author: author.to_owned(),
            time,
            moved: node.tag_name().name().starts_with("move"),
        })
    }

    fn of(&mut self, node: Option<Node<'_, '_>>) -> Result<Option<ReviewMark>> {
        let Some(node) = node else { return Ok(None) };
        let at = node.range().start;
        if let Some(mark) = self.known.get(&at) {
            return Ok(Some(mark.clone()));
        }
        let id = if node.tag_name().name().starts_with("move") {
            *self.moves.get(&at).ok_or(Error::Unsupported)?
        } else {
            RevisionId::new()?
        };
        let mark = self.new_mark(node, id)?;
        self.known.insert(at, mark.clone());
        Ok(Some(mark))
    }
}

pub(super) fn read(
    book: &Opc<'_>,
    p: Node<'_, '_>,
    segments: &[Segment<'_, '_>],
    (model, default, text): (&Model, Option<StyleId>, &str),
    moves: &mut Option<Moves>,
    budget: &mut usize,
) -> Result<Vec<Revision>> {
    let w = book.class.word();
    readable(p, w)?;
    let mut marks = Marks {
        w,
        moves: BTreeMap::new(),
        known: BTreeMap::new(),
    };
    for node in p.descendants().filter(|n| tracked(*n, w)) {
        if node.tag_name().name().starts_with("move") {
            if moves.is_none() {
                *moves = Some(Moves::load(book, p)?);
            }
            let at = node.range().start;
            let id = moves.as_ref().and_then(|m| m.0.get(&at));
            marks.moves.insert(at, *id.ok_or(Error::Unsupported)?);
        }
    }
    let format_of = |pr: Option<Node<'_, '_>>| -> Result<Format> {
        Ok(pr
            .map(|pr| properties::read_format(pr, w))
            .transpose()?
            .unwrap_or_default())
    };
    let mut parts = Vec::new();
    // What the change of format on the part before did, and its mark.
    let mut latest: Option<(Delta<'_>, ReviewMark)> = None;
    for item in scan(p, w, segments, text, budget)? {
        let len = item.text.len();
        let whole = |format: Format, budget: &mut usize| -> Result<Vec<TextFormat>> {
            let mut formats = Vec::new();
            push_format(&mut formats, 0..len, format, budget)?;
            Ok(formats)
        };
        let pr = one(item.run, w, "rPr")?;
        let own = whole(format_of(pr)?, budget)?;
        let mut part = ReviewPart::new(item.text, own);
        part.inserted = marks.of(item.inserted)?;
        part.removed = marks.of(item.removed)?;
        latest = match (pr, item.changed) {
            (Some(pr), Some(change)) => {
                let prior = one(change, w, "rPr")?.ok_or(Error::Unsupported)?;
                let delta = delta(pr, change, prior, w);
                let mut mark = marks.new_mark(change, RevisionId::new()?)?;
                // Word divides a change of format at every run and lists what one author did as one,
                // with the time of its first part.
                if let Some((known, last)) = latest
                    && known == delta
                    && last.author == mark.author
                {
                    mark = last;
                }
                let previous = whole(format_of(Some(prior))?, budget)?;
                part.changed = Some((mark.clone(), previous));
                Some((delta, mark))
            }
            _ => None,
        };
        parts.push(part);
    }
    let mut outside = None;
    let mut mark = None;
    let mut end = ReviewEnd::default();
    for node in p.descendants().filter(|n| tracked(*n, w)) {
        match role(node, p, w).ok_or(Error::Unsupported)? {
            // An insertion without text would not be in the list.
            Role::Runs if !marks.known.contains_key(&node.range().start) => {
                return Err(Error::Unsupported);
            }
            Role::Runs | Role::Range => {}
            // A run without text has no entry, but its mark has to be a valid one.
            Role::Format(_) => {
                marks.new_mark(node, RevisionId::new()?)?;
                one(node, w, "rPr")?.ok_or(Error::Unsupported)?;
            }
            Role::End => {
                let inserted = node.has_tag_name((w, "ins"));
                let empty = if inserted {
                    parts.iter().all(|part| part.inserted.is_some())
                } else {
                    text.is_empty()
                };
                if !end_can_go(p, w, empty) {
                    return Err(Error::Unsupported);
                }
                let side = if inserted {
                    &mut end.inserted
                } else {
                    &mut end.removed
                };
                let author = marks.new_mark(node, RevisionId::new()?)?;
                if side.replace(author).is_some() {
                    return Err(Error::Unsupported);
                }
            }
            Role::Paragraph => {
                let prior = one(node, w, "pPr")?.ok_or(Error::Unsupported)?;
                let flow = crate::word::flow::read_style(prior, w, model.theme());
                let previous = Box::new(PriorParagraph {
                    style: properties::paragraph_style(model, prior, w, default)?,
                    format: properties::paragraph_format(prior, w),
                    flow: flow.map_err(|_| Error::Unsupported)?,
                });
                let author = marks.new_mark(node, RevisionId::new()?)?;
                outside = Some(entry(author, 0, RevisionKind::Paragraph { previous }));
            }
            Role::Mark => {
                let pr = node.parent_element().ok_or(Error::Unsupported)?;
                let prior = one(node, w, "rPr")?.ok_or(Error::Unsupported)?;
                let author = marks.new_mark(node, RevisionId::new()?)?;
                let delta = delta(pr, node, prior, w);
                mark = Some((delta, author, format_of(Some(prior))?));
            }
        }
    }
    let mut revisions = review_list(parts, end)?;
    if let Some((delta, author, format)) = mark {
        // The mark belongs to a change that reaches the end of the paragraph.
        let open = latest.filter(|(known, last)| *known == delta && last.author == author.author);
        let index = open.and_then(|(_, last)| revisions.iter().position(|r| r.id == last.id));
        let index = index.unwrap_or(revisions.len());
        if index == revisions.len() {
            let kind = RevisionKind::formatting(Vec::new());
            revisions.push(entry(author, text.len(), kind));
        }
        if let RevisionKind::Formatting { mark, .. } = &mut revisions[index].kind {
            *mark = Some(format);
        }
    }
    revisions.extend(outside);
    for revision in &revisions {
        charge(budget, size_of::<Revision>() + revision.author.len())?;
    }
    revisions.sort_by_key(|r| (r.bytes.start, !r.bytes.is_empty()));
    Ok(revisions)
}

fn entry(mark: ReviewMark, at: usize, kind: RevisionKind) -> Revision {
    Revision {
        id: mark.id,
        bytes: at..at,
        end: false,
        removed: Vec::new(),
        author: mark.author,
        created_unix_ms: mark.time,
        kind,
    }
}
