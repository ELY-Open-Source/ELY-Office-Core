use super::*;
use eoc_model::{DiagnosticKind, Location, ModelError};

#[derive(Default)]
pub(in crate::word) struct Reader<'a> {
    notes: notes::Sources<'a>,
    spans: Option<(Vec<Range<usize>>, Lists)>,
}

fn hyperlink(book: &Opc<'_>, node: Node<'_, '_>, remaining: &mut usize) -> Result<ReferenceKind> {
    let w = book.class.word();
    let target = if let Some(id) = node.attribute((book.class.rel(), "id")) {
        let link = book
            .links
            .get(book.main)
            .and_then(|rels| rels.get(id))
            .filter(|r| r.matches(book.class, "hyperlink"))
            .ok_or(Error::Unsupported)?;
        if !valid(&link.target) || link.external == link.target.starts_with('#') {
            return Err(Error::Unsupported);
        }
        charge(remaining, link.target.len())?;
        link.target.clone()
    } else {
        let key = node
            .attribute((w, "anchor"))
            .filter(|s| valid(s))
            .ok_or(Error::Unsupported)?;
        charge(remaining, key.len() + 1)?;
        format!("#{key}")
    };
    Ok(ReferenceKind::Hyperlink(target))
}

fn index_entry(code: &str) -> Option<String> {
    let (command, rest) = code.trim().split_once(char::is_whitespace)?;
    if !command.eq_ignore_ascii_case("XE") {
        return None;
    }
    let argument = rest.trim();
    let value = if let Some(quoted) = argument.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut text = String::new();
        let mut chars = quoted.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next()? {
                    escaped @ ('\\' | '"') => text.push(escaped),
                    _ => return None,
                },
                '"' => return None,
                _ => text.push(c),
            }
        }
        text
    } else if !argument.contains(char::is_whitespace) && !argument.contains(['\\', '"']) {
        argument.into()
    } else {
        return None;
    };
    valid(&value).then_some(value)
}

fn field(
    node: Node<'_, '_>,
    w: &str,
    instruction: String,
    range: &Range<usize>,
    remaining: &mut usize,
) -> Result<ReferenceKind> {
    let body = BodyField {
        instruction,
        locked: on(node, w, "fldLock")?,
        dirty: on(node, w, "dirty")?,
    };
    if body.code().is_some() {
        charge(remaining, body.instruction.len())?;
        return Ok(ReferenceKind::Field(body));
    }
    if range.is_empty()
        && !body.locked
        && !body.dirty
        && let Some(value) = index_entry(&body.instruction)
    {
        charge(remaining, value.len())?;
        return Ok(ReferenceKind::IndexEntry(value));
    }
    Err(Error::Unsupported)
}

fn edge(segments: &[Segment<'_, '_>], at: usize) -> usize {
    let i = segments.partition_point(|s| s.node.range().start < at);
    if i == 0 { 0 } else { segments[i - 1].bytes.end }
}

fn relevant(n: Node<'_, '_>, w: &str) -> bool {
    n.tag_name().namespace() == Some(w)
        && matches!(
            n.tag_name().name(),
            "bookmarkStart"
                | "bookmarkEnd"
                | "hyperlink"
                | "footnoteReference"
                | "endnoteReference"
                | "fldSimple"
                | "fldChar"
                | "instrText"
                | "delInstrText"
        )
        && xml::selected(n)
}

struct Complex<'a, 'i> {
    start: Node<'a, 'i>,
    simple: Option<Node<'a, 'i>>,
    begin: usize,
    result: bool,
    instruction: String,
}

impl<'input> Reader<'input> {
    pub(super) fn special_note(
        &mut self,
        book: &Opc<'input>,
        kind: notes::Kind,
        tag: &str,
    ) -> Result<Option<Node<'_, 'input>>> {
        self.notes.special(book, kind, tag)
    }

    pub(in crate::word) fn read(
        &mut self,
        book: &Opc<'input>,
        p: Node<'_, '_>,
        segments: &[Segment<'_, '_>],
        id: ObjectId,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<()> {
        let w = book.class.word();
        if self.spans.is_none() {
            let body = p
                .ancestors()
                .find(|n| n.has_tag_name((w, "body")))
                .unwrap_or(p);
            self.spans = Some((crate::word::runs::fields(body, w), Lists::new(body, w)?));
        }
        let (spans, lists) = self.spans.as_ref().ok_or(Error::InvalidPackage)?;
        let role = lists.role(p);
        if role.is_none() && !p.descendants().any(|n| relevant(n, w)) {
            return Ok(());
        }
        let first = spans.partition_point(|r| r.end <= p.range().start);
        if role.is_none()
            && spans[first..]
                .iter()
                .take_while(|r| r.start < p.range().end)
                .any(|r| r.start < p.range().start || r.end > p.range().end)
        {
            return Ok(());
        }
        let mut budget = *remaining;
        let continues = matches!(role, Some(Role::Middle | Role::Last));
        match self.scan(book, p, segments, role, &mut budget) {
            Ok(found) if found.is_empty() && !continues => Ok(()),
            Ok(found) => {
                let mut props = model.paragraph_properties(id)?.clone();
                props.references = found;
                props.continues_contents = continues;
                match model.set_paragraph_properties(id, props) {
                    Ok(()) => *remaining = budget,
                    Err(ModelError::InvalidLocation) => {
                        model.report(DiagnosticKind::UnsupportedObject, Location::Object(id))?;
                    }
                    Err(error) => return Err(error.into()),
                }
                Ok(())
            }
            Err(Error::Unsupported) => {
                if p.descendants().any(|n| {
                    (note_kind(n, w).is_some()
                        || n.has_tag_name((w, "fldSimple"))
                            && !n
                                .descendants()
                                .any(|r| r.has_tag_name((w, "r")) && xml::selected(r)))
                        && xml::selected(n)
                }) {
                    model.report(DiagnosticKind::UnsupportedObject, Location::Object(id))?;
                }
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    pub(super) fn scan(
        &mut self,
        book: &Opc<'input>,
        p: Node<'_, '_>,
        segments: &[Segment<'_, '_>],
        role: Option<Role>,
        remaining: &mut usize,
    ) -> Result<Vec<TextReference>> {
        let w = book.class.word();
        let mut items = Vec::new();
        let mut marks = BTreeMap::new();
        let mut active = Vec::<Complex<'_, '_>>::new();
        let mut closes = true;
        for n in p.descendants().filter(|n| relevant(*n, w)) {
            let mut simple = None;
            let mut depth = active.len();
            for parent in n.ancestors().skip(1).take_while(|a| *a != p) {
                if parent.has_tag_name((w, "fldSimple")) {
                    simple.get_or_insert(parent);
                    depth += 1;
                } else if !parent.has_tag_name((w, "r")) && !parent.has_tag_name((w, "hyperlink")) {
                    return Err(Error::Unsupported);
                }
            }
            let opening = fields::opening(n, w);
            if opening && depth >= 64 {
                return Err(Error::Limit);
            }
            if opening && active.last().is_some_and(|f| !f.result) {
                return Err(Error::Unsupported);
            }
            let at = edge(segments, n.range().start);
            let end = edge(segments, n.range().end);
            let (source, bytes, kind) = match n.tag_name().name() {
                "bookmarkStart" => {
                    let id = notes::id(n, w)?;
                    if marks.insert(id, (n, at)).is_some() {
                        return Err(Error::Unsupported);
                    }
                    continue;
                }
                "bookmarkEnd" => {
                    let (start, begin) =
                        marks.remove(&notes::id(n, w)?).ok_or(Error::Unsupported)?;
                    let key = start
                        .attribute((w, "name"))
                        .filter(|k| valid(k))
                        .ok_or(Error::Unsupported)?;
                    charge(remaining, key.len())?;
                    (start, begin..at, ReferenceKind::Bookmark(key.into()))
                }
                "hyperlink" if at < end => (n, at..end, hyperlink(book, n, remaining)?),
                "footnoteReference" | "endnoteReference" => {
                    let kind = note_kind(n, w).ok_or(Error::Unsupported)?;
                    let note = self.notes.read(book, n, kind, remaining)?;
                    (n, at..at, note)
                }
                "fldSimple" => {
                    let code = n.attribute((w, "instr")).ok_or(Error::Unsupported)?;
                    let range = at..end;
                    let kind = field(n, w, code.into(), &range, remaining)?;
                    (n, range, kind)
                }
                "fldChar" if n.children().all(whitespace) => {
                    match n.attribute((w, "fldCharType")) {
                        Some("begin") => {
                            active.push(Complex {
                                start: n,
                                simple,
                                begin: at,
                                result: false,
                                instruction: String::new(),
                            });
                            continue;
                        }
                        Some("separate") => {
                            let code = active.last_mut().ok_or(Error::Unsupported)?;
                            if code.simple != simple || code.result || code.begin != at {
                                return Err(Error::Unsupported);
                            }
                            code.result = true;
                            continue;
                        }
                        Some("end")
                            if active.is_empty()
                                && closes
                                && matches!(role, Some(Role::Last | Role::Close)) =>
                        {
                            closes = false;
                            continue;
                        }
                        Some("end") => {
                            let code = active.pop().ok_or(Error::Unsupported)?;
                            if code.simple != simple
                                || !code.result && (code.begin != at || depth > 1)
                            {
                                return Err(Error::Unsupported);
                            }
                            let range = code.begin..at;
                            let kind = field(code.start, w, code.instruction, &range, remaining)?;
                            (code.start, range, kind)
                        }
                        _ => return Err(Error::Unsupported),
                    }
                }
                "instrText" => {
                    let code = active
                        .last_mut()
                        .filter(|f| !f.result && f.simple == simple)
                        .ok_or(Error::Unsupported)?;
                    for text in n.children() {
                        if !text.is_text() {
                            return Err(Error::Unsupported);
                        }
                        let text = text.text().ok_or(Error::Unsupported)?;
                        if code.instruction.len() + text.len() > *remaining {
                            return Err(Error::Limit);
                        }
                        code.instruction.push_str(text);
                    }
                    continue;
                }
                _ => return Err(Error::Unsupported),
            };
            charge(remaining, size_of::<TextReference>())?;
            items.push((source.range().start, TextReference { bytes, kind }));
        }
        if role == Some(Role::First)
            && let Some(code) = active.pop_if(|code| code.result && code.simple.is_none())
        {
            let range = code.begin..edge(segments, p.range().end);
            let kind = field(code.start, w, code.instruction, &range, remaining)?;
            charge(remaining, size_of::<TextReference>())?;
            items.push((
                code.start.range().start,
                TextReference { bytes: range, kind },
            ));
        }
        if !active.is_empty() || !marks.is_empty() {
            return Err(Error::Unsupported);
        }
        items.sort_unstable_by_key(|(source, _)| *source);
        Ok(items.into_iter().map(|(_, item)| item).collect())
    }
}
